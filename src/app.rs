//! Application state, tools, input handling and frame rendering.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key, NamedKey};
use winit::window::Window;

use crate::depth::Depth;
use crate::brush::{self, Brush, PressureCurve, Sample, StrokeEngine};
use crate::canvas::{Canvas, Filter, StrokeStyle, XMode};
use crate::gpu::{self, Gpu, StampInstance, Tex, ViewUniform};
use crate::io;
use crate::liquify;
use crate::pen::{self, PenEvent, PenPhase};
use crate::raster::{self, SelMode};
use crate::settings::{self, Settings};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Brush,
    Eraser,
    Fill,
    /// Drag around an area: it fills with the foreground colour on release.
    LassoFill,
    Gradient,
    Shape,
    /// Shape layers, point by point (vectorui.rs).
    Path,
    Picker,
    Move,
    RectSel,
    EllipseSel,
    Lasso,
    /// Click corners; double click, Enter or the first corner closes it.
    PolyLasso,
    Wand,
    Hand,
    Zoom,
    Rotate,
    Text,
    /// Alt+click sets the source, painting copies from there.
    Clone,
    /// Like the clone stamp, with the copy taking on the colour and light of the spot.
    Heal,
    /// Dodge, burn and sponge (tone.rs).
    Tone,
}

pub const TOOLS: [(Tool, &str, &str); 20] = [
    (Tool::Brush, "Brush", "B"),
    (Tool::Eraser, "Eraser", "E"),
    (Tool::Clone, "Clone stamp", "S  (Alt+click sets the source)"),
    (Tool::Heal, "Healing brush", "J  (Alt+click sets the source)"),
    (Tool::Tone, "Dodge, burn, sponge", "O  (again: the next one, Alt swaps)"),
    (Tool::Fill, "Fill", "G"),
    (Tool::LassoFill, "Lasso fill", "Shift+L  (drag around an area)"),
    (Tool::Gradient, "Gradient", "Shift+G  (drag, Shift snaps to 15°)"),
    (Tool::Shape, "Line and shapes", "U  (Shift: 15°, square, circle)"),
    (Tool::Path, "Path", "P  (click points, drag curves, Enter ends, Alt+click: corner or curve)"),
    (Tool::Picker, "Eyedropper", "I  (or hold Alt)"),
    (Tool::Move, "Move layer", "V"),
    (Tool::RectSel, "Rectangle select", "M"),
    (Tool::EllipseSel, "Ellipse select", "Shift+M"),
    (Tool::Lasso, "Lasso", "L  (Alt while drawing: straight lines)"),
    (Tool::PolyLasso, "Polygon lasso", "L twice  (click corners, double click or Enter closes)"),
    (Tool::Wand, "Magic wand", "W  (select by colour)"),
    (Tool::Text, "Text", "T  (click to place, Enter for a new line)"),
    (Tool::Hand, "Hand", "H  (or hold Space)"),
    (Tool::Zoom, "Zoom", "Z  (drag left/right)"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarrelAction {
    Pan,
    Picker,
    Eraser,
    Rotate,
    Palette,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Src {
    Pen,
    Mouse(MouseButton),
}

#[derive(Clone, Copy)]
pub(crate) struct Pointer {
    pub pos: [f32; 2],
    pub pressure: f32,
    pub tilt: [f32; 2],
    pub barrel: bool,
    pub eraser: bool,
    pub src: Src,
}

pub(crate) enum Drag {
    None,
    Stroke { erase: bool },
    Pan { start: [f32; 2], pan0: [f32; 2] },
    /// Ctrl+Alt + drag: brush size, measured from where the drag started.
    Size { x0: f32, size0: f32, at: [f32; 2] },
    Rotate { angle0: f32, rot0: f32, center: [f32; 2], anchor: [f32; 2] },
    Zoom { start: [f32; 2], zoom0: f32, anchor_doc: [f32; 2], anchor: [f32; 2] },
    Pick,
    Move { start: [f32; 2], id: u64 },
    /// Free transform handle drag; the box as it was when the drag began.
    Xform { grab: Grab, start: [f32; 2], center0: [f32; 2], sx0: f32, sy0: f32, rot0: f32, pts0: [[f32; 2]; 16] },
    Shape { a: [f32; 2], b: [f32; 2], ellipse: bool, mode: SelMode },
    Lasso { pts: Vec<[f32; 2]>, mode: SelMode },
    /// Lasso fill: the outline being drawn.
    LassoFill { pts: Vec<[f32; 2]> },
    Gradient { a: [f32; 2] },
    /// Line or shape tool: drawn from `a` to `b`.
    Draw { a: [f32; 2], b: [f32; 2] },
    /// A point, handle or path of a shape layer.
    Vector(Box<crate::vectorui::VecDrag>),
    /// A guide being placed or moved (index into `guides`).
    Guide { k: usize },
    /// A perspective vanishing point being moved.
    Vp { k: usize },
    /// An assistant's handle being moved, with the assistants from before for undo.
    Assist { k: usize, h: usize, before: Vec<crate::assist::Assist> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Line,
    Rect,
    Ellipse,
}

/// What a press on the transform box grabbed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grab {
    Move,
    Rotate,
    /// Top left, top right, bottom right, bottom left.
    Corner(usize),
    /// Top, right, bottom, left.
    Edge(usize),
    /// A perspective corner or warp point.
    Point(usize),
}

impl Grab {
    /// Which side of the box the handle sits on, in the box's own axes.
    pub fn signs(self) -> [f32; 2] {
        match self {
            Grab::Corner(k) => [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]][k],
            Grab::Edge(k) => [[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]][k],
            _ => [0.0, 0.0],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    pub zoom: f32,
    pub rot: f32,
    pub flip: bool,
    /// Screen position (physical px) of the document centre.
    pub pan: [f32; 2],
}

impl View {
    pub fn doc_to_screen(&self, d: [f32; 2], doc: [f32; 2]) -> [f32; 2] {
        let mut v = [(d[0] - doc[0] * 0.5) * self.zoom, (d[1] - doc[1] * 0.5) * self.zoom];
        if self.flip {
            v[0] = -v[0];
        }
        let (s, c) = self.rot.sin_cos();
        [v[0] * c - v[1] * s + self.pan[0], v[0] * s + v[1] * c + self.pan[1]]
    }

    pub fn screen_to_doc(&self, p: [f32; 2], doc: [f32; 2]) -> [f32; 2] {
        let v = [p[0] - self.pan[0], p[1] - self.pan[1]];
        let (s, c) = self.rot.sin_cos();
        let mut r = [v[0] * c + v[1] * s, -v[0] * s + v[1] * c];
        if self.flip {
            r[0] = -r[0];
        }
        [r[0] / self.zoom + doc[0] * 0.5, r[1] / self.zoom + doc[1] * 0.5]
    }

    /// Moves the view so document point `d` lands on screen point `p`.
    pub fn pin(&mut self, d: [f32; 2], p: [f32; 2], doc: [f32; 2]) {
        let now = self.doc_to_screen(d, doc);
        self.pan[0] += p[0] - now[0];
        self.pan[1] += p[1] - now[1];
    }
}

/// Where an animated view change is heading. Zoom and rotation ease toward their goals
/// while `anchor_doc` stays under the screen point `anchor`, which itself eases toward
/// `anchor_goal` (the same point for wheel zoom, the window centre for "fit").
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ViewGoal {
    pub zoom: f32,
    pub rot: f32,
    pub anchor_doc: [f32; 2],
    pub anchor: [f32; 2],
    pub anchor_goal: [f32; 2],
}

pub const MIN_ZOOM: f32 = 0.01;
pub const MAX_ZOOM: f32 = 64.0;
/// Time constant of the view easing. About 3 of these until the change is done.
const EASE: f32 = 0.05;
/// Output equals input: the channel tables levels leaves alone.
static IDENTITY_TABLE: [f32; 256] = {
    let mut t = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
};
/// Width of the rulers in points.
pub const RULER: f32 = 18.0;
/// Thumbnail key bit for a layer's mask (layer ids never come near it).
pub const MASK_THUMB: u64 = 1 << 62;
/// Thumbnail key of the navigator's picture of the whole document.
pub const NAV_THUMB: u64 = u64::MAX;
/// Size of the navigator picture.
pub const NAV_SIZE: [u32; 2] = [240, 170];
const MASK_NO_TOOL: &str = "Paint the mask with a brush or the eraser (black hides, white shows)";
const GROUP_NO_PIXELS: &str ="A group holds layers but has no pixels. Pick a layer inside it";
const CLONE_NO_SOURCE: &str = "Alt+click where to copy from first";
const ADJUST_NO_PIXELS: &str = "An adjustment layer has no pixels: paint on its mask with a brush or the eraser, or double-click it to change its settings";
pub(crate) const TRANSFORM_HELP: &str = "Drag the box: corners scale (Shift: free), edges stretch, outside rotates. Enter applies, Esc cancels";
const FILL_NO_PIXELS: &str = "A fill layer has no pixels of its own. Paint on it to paint its mask, or rasterize it first";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FilterKind {
    HueSat,
    BrightContrast,
    Blur,
    Posterize,
    Sharpen,
    MotionBlur,
    Noise,
    Unsharp,
    Pixelate,
    GradientMap,
}

/// Gradient map presets: name and colour stops (position, colour).
pub const GRADIENT_MAPS: [(&str, &[(f32, [f32; 3])]); 6] = [
    ("Foreground to background", &[]),
    ("Sepia", &[(0.0, [0.12, 0.07, 0.04]), (0.55, [0.62, 0.45, 0.3]), (1.0, [1.0, 0.95, 0.85])]),
    ("Sunset", &[(0.0, [0.1, 0.03, 0.2]), (0.4, [0.75, 0.2, 0.35]), (0.75, [0.98, 0.6, 0.3]), (1.0, [1.0, 0.95, 0.7])]),
    ("Night", &[(0.0, [0.02, 0.03, 0.08]), (0.5, [0.15, 0.3, 0.55]), (1.0, [0.85, 0.95, 1.0])]),
    ("Forest", &[(0.0, [0.03, 0.08, 0.05]), (0.5, [0.3, 0.5, 0.25]), (1.0, [0.95, 0.97, 0.8])]),
    ("Black and white", &[(0.0, [0.0, 0.0, 0.0]), (1.0, [1.0, 1.0, 1.0])]),
];

/// A saved palette: a name and its colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub name: String,
    pub colors: Vec<[f32; 3]>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum After {
    Quit,
    Close,
    New,
    Open,
    OpenPath,
}

pub enum Dialog {
    None,
    NewDoc { w: u32, h: u32, bg: usize, depth: Depth, prof: Box<crate::color::Picker> },
    /// Assign or convert to a profile.
    Profile(Box<crate::color::ProfileDialog>),
    Proof(Box<crate::color::ProofDialog>),
    Press(Box<crate::color::PressDialog>),
    Filter { kind: FilterKind, a: f32, b: f32, c: f32 },
    Confirm { after: After },
    ImageSize { w: u32, h: u32, keep: bool },
    SelModify { kind: u8, r: f32 },
    ColourRange(Box<crate::colour_range::State>),
    ContentFill(Box<crate::content_fill::State>),
    /// `anchor` 0..9, row major: where the old picture sits in the new canvas.
    CanvasSize { w: u32, h: u32, anchor: usize },
    Recovery,
    Shortcuts,
    About,
    /// Input black, input white, gamma, output black, output white; histogram of the layer.
    Levels { v: [f32; 5], hist: Vec<u32> },
    /// The liquify window; its state lives in `App::liquify`.
    Liquify,
    /// Colour balance or photo filter.
    Tint(crate::adjust::Adjust),
    /// The layer style window: the settings shown and the effect picked.
    Style { set: Box<crate::style::Style>, sel: usize },
    /// The fill layer window with the settings shown.
    Fill(Box<crate::fill::Fill>),
    /// Points per channel (0 all, 1 red, 2 green, 3 blue), the channel shown, the point
    /// being dragged.
    Curves { pts: [Vec<[f32; 2]>; 4], ch: usize, drag: Option<usize>, hist: Vec<u32> },
    /// Preferences window and its open tab.
    Preferences { tab: usize },
    /// Name for the current dock layout.
    SaveWorkspace { name: String },
    /// Animation export: what kind and the size in percent; shows progress once running.
    ExportFrames { kind: crate::frames::Kind, pct: u32, secs: Option<u32> },
    /// Text being typed at a document point, shown live on its own new layer.
    Text { at: [f32; 2], text: String, layer: Option<u64> },
}

/// The picture formats of the Export menu: action, menu entry, name in the file dialog,
/// ending. The menu, the dialog and the self test all go by this list.
pub const EXPORTS: [(Action, &str, &str, &str); 6] = [
    (Action::ExportPng, "PNG...", "PNG", "png"),
    (Action::ExportJpeg, "JPEG...", "JPEG", "jpg"),
    (Action::ExportPsd, "Photoshop PSD...", "Photoshop", "psd"),
    (Action::ExportOra, "OpenRaster ORA...", "OpenRaster", "ora"),
    (Action::ExportTiff, "TIFF...", "TIFF", "tif"),
    (Action::ExportWebp, "WebP...", "WebP", "webp"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    New,
    NewConfirmed,
    Open,
    OpenConfirmed,
    OpenPath(PathBuf),
    Save,
    SaveAs,
    ExportPng,
    ExportJpeg,
    ExportPsd,
    ExportOra,
    ExportTiff,
    ExportWebp,
    /// The animation as GIF, APNG or PNG files (frames.rs).
    ExportFrames,
    /// Time lapse (lapse.rs): record on or off, export, throw away.
    LapseRecord,
    LapseExport,
    LapseDelete,
    PlaceImage,
    Close,
    Undo,
    Redo,
    NewLayer,
    DuplicateLayer,
    DeleteLayer,
    MergeDown,
    GroupLayer,
    Ungroup,
    MoveLayerUp,
    MoveLayerDown,
    /// 1 turn right, 2 half turn, 3 turn left, 4 mirror left-right, 5 mirror top-bottom.
    Reorient(u8),
    SelectLayerPixels,
    MergeVisible,
    FlattenImage,
    LevelsDialog,
    /// New adjustment layer of kind `adjust::KINDS[k]`.
    NewAdjust(u8),
    /// Opens the settings of the active adjustment layer.
    EditAdjust,
    /// Fill layers (fillui.rs): a new one by kind, settings, pattern from the picture.
    NewFill(u8),
    EditFill,
    DefinePattern,
    RasterizeLayer,
    /// File layers (files.rs).
    PlaceFile,
    OpenFile,
    ReloadFile,
    RelinkFile,
    /// Layer styles (styleui.rs).
    StyleDialog,
    CopyStyle,
    PasteStyle,
    ClearStyle,
    ToggleStyle,
    RasterizeStyle,
    CurvesDialog,
    /// Colour balance or photo filter on the layer's pixels, by its place in `adjust::KINDS`.
    Tint(u8),
    ToggleClip,
    /// Blend mode of the active layer, by index, and one step on or back in the menu.
    Blend(u32),
    BlendStep(bool),
    Copy,
    CopyMerged,
    Cut,
    Paste,
    ImageSizeDialog,
    CanvasSizeDialog,
    ResizeImage { w: u32, h: u32 },
    ResizeCanvas { w: u32, h: u32, dx: i32, dy: i32 },
    CropToSelection,
    /// Opens the grow (0), shrink (1) or feather (2) dialog.
    SelModifyDialog(u8),
    ColourRange,
    ContentFill,
    ModifySel { r: f32, soft: bool },
    Transform,
    TransformApply,
    TransformCancel,
    ClearLayer,
    FillFg,
    FillBg,
    /// Makes the layer above (true) or below the active one active, skipping folded groups.
    StepLayer(bool),
    /// Brush size and hardness one step up (true) or down.
    BrushSize(bool),
    BrushHardness(bool),
    /// Brush opacity in tenths (1 = 10 %, 10 = 100 %), or one tenth up or down.
    Opacity(u8),
    OpacityStep(bool),
    SelectAll,
    Deselect,
    InvertSel,
    QuickMask,
    /// A second view of the document beside the first, or back to one.
    SplitView,
    RadialSym,
    SymCenter,
    Filter(FilterKind),
    /// Opens the liquify window on the active layer.
    Liquify,
    Invert,
    Desaturate,
    FlipLayerH,
    FlipLayerV,
    Fit,
    ActualSize,
    ZoomIn,
    ZoomOut,
    ResetRotation,
    RotateBy(f32),
    FlipView,
    ToggleUi,
    Quit,
    RestoreRecovery,
    DiscardRecovery,
    Preferences,
    /// Layer masks: add (from the selection when there is one), delete, apply to the
    /// pixels, invert, and paint on the mask (true) or the pixels (false).
    AddMask,
    DeleteMask,
    ApplyMask,
    InvertMask,
    EditMask(bool),
    ToggleGrid,
    ToggleGuides,
    ToggleRulers,
    ToggleNavigator,
    OpenReference,
    ClearGuides,
    /// Perspective guide: 0 off, 1 one vanishing point, 2 two, 3 three.
    Perspective(u8),
    /// A drawing assistant in the middle of the view, or all of them away.
    AddAssist(crate::assist::Kind),
    ClearAssists,
    /// Tile mode: the picture repeats around itself and strokes wrap over the edges.
    TileMode,
    /// The selected part of the picture becomes the brush tip / the paper texture.
    DefineTip,
    DefineTexture,
    SavePalette,
    ImportPalette,
    /// Reads a Photoshop .abr file into new brush presets.
    ImportBrushes,
    /// Search box over every command (Ctrl+Shift+P).
    CommandPalette,
    /// Light (true) or dark (false) interface.
    /// Dark (false), light (true) or None: the same as Windows.
    Theme(Option<bool>),
    /// Shows or hides the dock on the right.
    ToggleDock,
    Shortcuts,
    About,
    /// Only the picture: every bar and panel hidden, borderless full screen (F11, Esc leaves).
    FocusMode,
    /// Loads a workspace (dock layout) by name.
    Workspace(String),
    /// Asks for a name and keeps the current layout under it.
    SaveWorkspaceDialog,
    DeleteWorkspace(String),
    Color(crate::color::Cmd),
    /// Timeline and animation (timeline.rs).
    Time(crate::timeline::Act),
}

pub struct Thumb {
    pub tex: Tex,
    pub id: egui::TextureId,
    pub rev: u64,
}

pub struct SaveResult {
    pub message: String,
    pub ok: bool,
    pub path: Option<PathBuf>,
    pub revision: u64,
    pub recovery: bool,
    /// An export, not the document's own file.
    pub export: bool,
}

/// The liquify window's state: the warp so far and the brush.
pub struct LiquifySession {
    pub field: liquify::Field,
    pub mode: liquify::Mode,
    /// Brush diameter in document pixels and strength 0..1.
    pub size: f32,
    pub strength: f32,
    /// Where the pen is while pressed, and when the last dab was.
    last: Option<[f32; 2]>,
    at: Instant,
    buf: Vec<u8>,
}

pub struct App {
    pub window: Arc<Window>,
    pub gpu: Gpu,
    pub canvas: Canvas,
    pub ctx: egui::Context,
    pub renderer: egui_wgpu::Renderer,
    pub view: View,
    pub tool: Tool,
    pub brushes: Vec<Brush>,
    pub brush_idx: usize,
    pub brush: Brush,
    pub erasers: Vec<Brush>,
    pub eraser_idx: usize,
    pub eraser: Brush,
    pub color: [f32; 3],
    pub bg: [f32; 3],
    pub hsv: [f32; 3],
    pub recent: Vec<[f32; 3]>,
    pub curve: PressureCurve,
    pub barrel: BarrelAction,
    /// Tablet turned 180 degrees for left-handed use, handled here instead of in the driver.
    pub lefty: bool,
    pub pen_in_range: bool,
    pen_ui: bool,
    pub fill_tolerance: u8,
    pub fill_expand: i32,
    /// Openings in line art up to this many pixels wide count as closed (0: off).
    pub fill_gap: u32,
    pub fill_merged: bool,
    pub pick_merged: bool,
    pub sel_mode: SelMode,
    pub sym_x: bool,
    pub sym_y: bool,
    pub sym_radial: bool,
    pub sym_axes: u8,
    /// Where the symmetry axes cross, in document pixels (None: the middle).
    pub sym_center: Option<[f32; 2]>,
    /// The next click on the canvas moves the symmetry centre.
    pub sym_pick: bool,
    /// Clone stamp and healing brush: the source point (Alt+click), and once a stroke has
    /// started from it, the offset every later stroke keeps (aligned, as in Photoshop).
    pub clone_src: Option<[f32; 2]>,
    pub clone_off: Option<[f32; 2]>,
    /// Dodge, burn and sponge settings.
    pub tone: crate::tone::Tone,
    pub(crate) poly: Option<crate::seltools::Poly>,
    /// Alt was down when the freehand lasso started (so it subtracts, not straight lines).
    poly_alt0: bool,
    /// Pulled string stabiliser length in points on screen, 0 for off.
    pub string_len: f32,
    pub ui_hidden: bool,
    /// Focus mode: only the picture, full screen.
    pub focus_mode: bool,
    /// Alt went down with nothing else yet: releasing it opens the menu bar.
    pub alt_tap: bool,
    pub dialog: Dialog,
    /// While an adjustment layer's settings dialog is open: its id and the settings
    /// before, for cancel and for the history step.
    pub adj_old: Option<(u64, crate::adjust::Adjust)>,
    /// The same for the layer style window, and the style copied last.
    pub style_old: Option<(u64, Option<crate::style::Style>)>,
    pub style_clip: Option<Box<crate::style::Style>>,
    /// The same for the fill window, and the pattern defined last (PNG data).
    pub fill_old: Option<crate::fillui::FillEdit>,
    pub pattern: Option<std::sync::Arc<[u8]>>,
    /// Watching and reading the files of file layers, while there are any.
    pub(crate) files: Option<Box<crate::files::Files>>,
    pub(crate) vector: crate::vectorui::VecTool,
    /// While the liquify window is open.
    pub liquify: Option<Box<LiquifySession>>,
    pub actions: Vec<Action>,
    pub thumbs: HashMap<u64, Thumb>,
    pub path: Option<PathBuf>,
    pub status: String,
    status_at: Instant,
    pub canvas_rect: Rc<Cell<egui::Rect>>,
    /// The whole canvas area, both panes with a second view.
    pub canvas_all: Rc<Cell<egui::Rect>>,
    pub(crate) split: Option<crate::splitview::Split>,
    pub hover: Option<[f32; 2]>,
    pub last_pen: Option<PenEvent>,
    pub exit: bool,
    pub pending_open: Option<PathBuf>,
    pub saved_revision: u64,
    pub settings: Settings,
    pub ui: crate::ui::UiState,
    /// Animated view change in progress.
    pub goal: Option<ViewGoal>,
    pub last_tick: Instant,
    /// Short on-canvas notice (zoom, rotation, brush size) and when it was shown.
    pub osd: Option<(String, Instant)>,
    /// Start screen instead of a document.
    pub home: bool,
    pub recent_files: Vec<PathBuf>,
    /// Pop-up palette centre in points, and whether it opened this frame.
    pub palette: Option<egui::Pos2>,
    pub palette_fresh: bool,
    /// Write settings, recent files and thumbnails (off in the self test).
    pub persist: bool,
    thumb_due: Option<PathBuf>,
    /// Extra UI input for the self test (clicks without a mouse).
    pub(crate) test_events: Vec<egui::Event>,
    /// Gradient tool: radial instead of linear, foreground to transparent instead of to
    /// the background colour, and its opacity.
    pub grad_radial: bool,
    pub grad_clear: bool,
    pub grad_opacity: f32,
    /// Shape tool: which shape and whether it is filled instead of outlined.
    pub shape: ShapeKind,
    pub shape_fill: bool,
    /// Magic wand: tolerance, connected area only, sample all layers.
    pub wand_tolerance: u8,
    pub wand_contiguous: bool,
    pub wand_merged: bool,
    /// Where the last copy came from, so pasting the same size lands in the same place.
    last_copy: Option<crate::canvas::IRect>,
    /// Canvas colours on the way to this monitor.
    pub(crate) display: crate::display::Display,
    /// The self test copies here instead of the system clipboard.
    pub(crate) test_clipboard: Option<(u32, u32, Vec<u8>)>,
    copied: Option<crate::depth::Copied>,
    /// Shortcuts, and the command waiting for a new key in the preferences.
    pub keymap: crate::keys::Keymap,
    pub key_capture: Option<usize>,
    pub palettes: Vec<Palette>,
    /// Palette shown under the colour picker: None for the recent colours.
    pub palette_sel: Option<usize>,
    /// Grid, guides, rulers and navigator.
    pub show_grid: bool,
    pub grid_size: f32,
    pub grid_sub: u32,
    pub show_guides: bool,
    /// Guides: vertical (x) or horizontal (y) and their document position.
    pub guides: Vec<(bool, f32)>,
    pub snap: bool,
    pub show_rulers: bool,
    pub show_navigator: bool,
    /// Reference image window, None until one is opened.
    pub reference: Option<crate::reference::Reference>,
    /// Perspective guide: how many vanishing points (0 off), where they are, and whether
    /// strokes snap to it.
    pub persp: u8,
    pub vps: [[f32; 2]; 3],
    pub persp_snap: bool,
    /// Perspective stroke: where it started and, once the direction is clear, the line
    /// it follows.
    persp_start: Option<[f32; 2]>,
    persp_dir: Option<[f32; 2]>,
    /// The assistant a stroke follows.
    pub(crate) assist_lock: Option<crate::assist::Lock>,
    /// Preferences.
    pub autosave_min: f32,
    pub undo_mb: u32,
    pub ui_scale: f32,
    /// Text tool: font (index into `text::fonts()`), size in px, bold-ish outline.
    pub text_font: usize,
    pub text_size: f32,
    pub text_align: u8,
    /// Read the pen through Wintab (full pressure range) instead of Windows Ink.
    pub wintab: bool,
    /// Which tip and paper texture sit in video memory now, and whether they are used.
    pub(crate) tools_loaded: Option<crate::lapse::Tools>,
    pub(crate) tools_on: [bool; 2],

    pub(crate) engine: StrokeEngine,
    stamps: Vec<StampInstance>,
    pen_buf: Vec<PenEvent>,
    pub(crate) drag: Drag,
    pub(crate) drag_src: Option<Src>,
    pub(crate) last_end: Option<Sample>,
    mouse: [f32; 2],
    pub(crate) mods: winit::keyboard::ModifiersState,
    space: bool,
    rkey: bool,
    pub(crate) save_tx: mpsc::Sender<SaveResult>,
    pub(crate) save_rx: mpsc::Receiver<SaveResult>,
    pub(crate) saving: bool,
    last_autosave: Instant,
    /// Last input or command; idle layers are shrunk only a while after it.
    last_busy: Instant,
    /// Histogram panel.
    pub hist: crate::histogram::State,
    title: String,
    needs_fit: bool,
    pub timeline: crate::timeline::Timeline,
    pub(crate) frame_export: Option<crate::frames::Export>,
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.rem_euclid(1.0)) * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn palettes_path() -> PathBuf {
    settings::dir("APPDATA").join("palettes.txt")
}

pub fn hex(c: [f32; 3]) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("{:02X}{:02X}{:02X}", b(c[0]), b(c[1]), b(c[2]))
}

pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0])
}

/// Palettes file: one palette per line, name and colours as hex.
pub fn load_palettes() -> Vec<Palette> {
    let Ok(text) = std::fs::read_to_string(palettes_path()) else { return Vec::new() };
    text.lines()
        .filter_map(|l| {
            let (name, cols) = l.split_once('\t')?;
            let colors: Vec<[f32; 3]> = cols.split(',').filter_map(parse_hex).collect();
            Some(Palette { name: name.to_string(), colors })
        })
        .collect()
}

pub fn save_palettes(p: &[Palette]) {
    let text: String = p
        .iter()
        .map(|p| {
            let name: String = p.name.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
            format!("{name}\t{}\n", p.colors.iter().map(|&c| hex(c)).collect::<Vec<_>>().join(","))
        })
        .collect();
    let path = palettes_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(path, text);
}

/// Reads a GIMP / Krita / Inkscape `.gpl` palette.
pub fn parse_gpl(text: &str, fallback: &str) -> Option<Palette> {
    let mut name = fallback.to_string();
    let mut colors = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(n) = l.strip_prefix("Name:") {
            name = n.trim().to_string();
            continue;
        }
        if l.is_empty() || l.starts_with('#') || l.starts_with("GIMP") || l.starts_with("Columns:") {
            continue;
        }
        let nums: Vec<u8> = l.split_whitespace().take(3).filter_map(|s| s.parse().ok()).collect();
        if nums.len() == 3 {
            colors.push([nums[0] as f32 / 255.0, nums[1] as f32 / 255.0, nums[2] as f32 / 255.0]);
        }
    }
    (!colors.is_empty()).then_some(Palette { name, colors })
}

pub fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let d = mx - mn;
    let h = if d <= 0.0 {
        0.0
    } else if mx == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0) / 6.0
    } else if mx == c[1] {
        ((c[2] - c[0]) / d + 2.0) / 6.0
    } else {
        ((c[0] - c[1]) / d + 4.0) / 6.0
    };
    let s = if mx <= 0.0 { 0.0 } else { d / mx };
    [h, s, mx]
}

impl App {
    pub fn new(window: Arc<Window>, gpu: Gpu, ctx: egui::Context) -> Self {
        let renderer = egui_wgpu::Renderer::new(&gpu.device, gpu.config.format, egui_wgpu::RendererOptions::default());
        let settings = Settings::load();
        // FUDE_DOC=WxH or WxHxBITS starts straight on a canvas; otherwise the start screen holds only a
        // tiny placeholder canvas so nothing big sits in video memory before it is needed.
        let mut start_depth = Depth::U8;
        let start_doc: Option<(u32, u32)> = std::env::var("FUDE_DOC").ok().and_then(|v| {
            let mut n = v.split('x').map(|n| n.parse().ok());
            let size = (n.next()??, n.next()??);
            start_depth = n.next().flatten().and_then(Depth::from_bits).filter(|&d| gpu.offers(d)).unwrap_or_default();
            Some(size)
        });
        let home = start_doc.is_none();
        let (dw, dh) = start_doc.unwrap_or((16, 16));
        let canvas = Canvas::new(&gpu, dw, dh, Some([1.0, 1.0, 1.0]), start_depth);
        let recent_files = settings
            .text("recent_files")
            .split('|')
            .filter(|s| !s.trim().is_empty())
            .map(|s| PathBuf::from(s.trim()))
            .collect();
        let (brushes, erasers) = brush::load_presets().unwrap_or_else(|| (brush::presets(), brush::eraser_presets()));
        let keymap = crate::keys::Keymap::new(&settings);
        // Until a theme is picked, fude follows the light or dark setting of Windows.
        let light = if settings.has("theme") { settings.usize("theme", 0) == 1 } else { window.theme() == Some(winit::window::Theme::Light) };
        crate::theme::set_light(&ctx, light);
        let palettes = load_palettes();
        // Interface size as a share of 96 dpi (1.0 = 100 %), 0 = follow Windows. Older
        // settings kept a factor on top of Windows' scale; turn that into the same size.
        let native = window.scale_factor() as f32;
        let ui_scale = match settings.f32("ui_size", -1.0) {
            v if v >= 0.0 => v,
            _ => match settings.f32("ui_scale", 1.0) {
                k if (k - 1.0).abs() > 0.01 => (native * k).clamp(1.0, 2.0),
                _ => 0.0,
            },
        };
        let ui_scale = crate::ui::scale_override().unwrap_or(ui_scale);
        if ui_scale > 0.0 {
            ctx.set_zoom_factor(ui_scale / native);
        }
        let brush_idx = settings.usize("brush", 1).min(brushes.len() - 1);
        let eraser_idx = settings.usize("eraser", 0).min(erasers.len() - 1);
        let mut brush = brushes[brush_idx].clone();
        brush.size = settings.f32("brush_size", brush.size).clamp(1.0, 2000.0);
        let mut eraser = erasers[eraser_idx].clone();
        eraser.size = settings.f32("eraser_size", eraser.size).clamp(1.0, 2000.0);
        let col = settings.floats("color");
        let color = if col.len() == 3 { [col[0], col[1], col[2]] } else { [0.08, 0.08, 0.1] };
        let cv = settings.floats("curve");
        let curve = if cv.len() == 4 { PressureCurve::new([cv[0], cv[1]], [cv[2], cv[3]]) } else { PressureCurve::default() };
        let barrel = match settings.usize("barrel", 0) {
            1 => BarrelAction::Picker,
            2 => BarrelAction::Eraser,
            3 => BarrelAction::Rotate,
            4 => BarrelAction::Palette,
            _ => BarrelAction::Pan,
        };
        let rc = settings.floats("recent");
        let mut recent: Vec<[f32; 3]> = rc.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        if recent.is_empty() {
            recent = vec![
                [0.08, 0.08, 0.1],
                [1.0, 1.0, 1.0],
                [0.5, 0.5, 0.52],
                [0.9, 0.33, 0.24],
                [0.98, 0.78, 0.35],
                [0.35, 0.62, 0.45],
                [0.27, 0.48, 0.82],
                [0.55, 0.36, 0.7],
            ];
        }
        let (save_tx, save_rx) = mpsc::channel();
        let dialog = if settings::recovery_path().exists() { Dialog::Recovery } else { Dialog::None };
        Self {
            window,
            renderer,
            canvas,
            ctx,
            view: View { zoom: 0.5, rot: 0.0, flip: false, pan: [800.0, 500.0] },
            tool: Tool::Brush,
            brushes,
            brush_idx,
            brush,
            erasers,
            eraser_idx,
            eraser,
            hsv: rgb_to_hsv(color),
            color,
            bg: [1.0, 1.0, 1.0],
            recent,
            curve,
            barrel,
            lefty: settings.usize("lefty", 0) == 1,
            pen_in_range: false,
            pen_ui: false,
            fill_tolerance: 24,
            fill_expand: 2,
            fill_gap: 0,
            fill_merged: true,
            pick_merged: true,
            sel_mode: SelMode::Replace,
            sym_x: false,
            sym_y: false,
            sym_radial: false,
            sym_axes: 6,
            sym_center: None,
            sym_pick: false,
            clone_src: None,
            clone_off: None,
            tone: crate::tone::Tone::load(&settings),
            poly: None,
            poly_alt0: false,
            ui_hidden: false,
            focus_mode: false,
            alt_tap: false,
            dialog,
            adj_old: None,
            style_old: None,
            style_clip: None,
            fill_old: None,
            pattern: None,
            files: None,
            vector: Default::default(),
            liquify: None,
            actions: Vec::new(),
            thumbs: HashMap::new(),
            path: None,
            status: String::new(),
            status_at: Instant::now(),
            canvas_rect: Rc::new(Cell::new(egui::Rect::NOTHING)),
            canvas_all: Rc::new(Cell::new(egui::Rect::NOTHING)),
            split: None,
            hover: None,
            last_pen: None,
            exit: false,
            pending_open: None,
            saved_revision: 0,
            ui: crate::ui::UiState::new(&settings),
            goal: None,
            last_tick: Instant::now(),
            osd: None,
            home,
            recent_files,
            palette: None,
            palette_fresh: false,
            persist: true,
            thumb_due: None,
            test_events: Vec::new(),
            grad_radial: false,
            grad_clear: false,
            grad_opacity: 1.0,
            last_copy: None,
            display: crate::display::Display::new(settings.f32("monitor_colors", 1.0) > 0.5, App::saved_proof(&settings)),
            test_clipboard: None,
            copied: None,
            shape: ShapeKind::Line,
            shape_fill: false,
            wand_tolerance: 24,
            wand_contiguous: true,
            wand_merged: false,
            key_capture: None,
            palette_sel: settings.text("palette").parse().ok().filter(|&i: &usize| i < palettes.len()),
            palettes,
            show_grid: false,
            grid_size: settings.f32("grid_size", 64.0).clamp(4.0, 2000.0),
            grid_sub: settings.usize("grid_sub", 4).clamp(1, 16) as u32,
            show_guides: true,
            guides: Vec::new(),
            snap: settings.usize("snap", 1) == 1,
            string_len: settings.f32("string_len", 0.0).clamp(0.0, crate::stabilizer::MAX_STRING),
            show_rulers: settings.usize("rulers", 0) == 1,
            show_navigator: settings.usize("navigator", 0) == 1,
            reference: None,
            persp: 0,
            vps: [[0.0; 2]; 3],
            persp_snap: true,
            persp_start: None,
            persp_dir: None,
            assist_lock: None,
            autosave_min: settings.f32("autosave_min", 2.0).clamp(0.5, 60.0),
            undo_mb: settings.usize("undo_mb", 320).clamp(64, 4096) as u32,
            ui_scale,
            text_font: settings.usize("text_font", 0),
            text_size: settings.f32("text_size", 48.0).clamp(4.0, 1000.0),
            text_align: 0,
            wintab: {
                let on = settings.usize("wintab", 1) == 1;
                pen::set_wintab(on);
                on
            },
            tools_loaded: None,
            tools_on: [false; 2],
            keymap,
            engine: StrokeEngine::default(),
            stamps: Vec::with_capacity(512),
            pen_buf: Vec::with_capacity(256),
            drag: Drag::None,
            drag_src: None,
            last_end: None,
            mouse: [0.0, 0.0],
            mods: Default::default(),
            space: false,
            rkey: false,
            save_tx,
            save_rx,
            saving: false,
            last_autosave: Instant::now(),
            last_busy: Instant::now(),
            hist: Default::default(),
            title: String::new(),
            needs_fit: true,
            timeline: crate::timeline::Timeline::new(settings.usize("timeline", 0) == 1),
            frame_export: None,
            settings,
            gpu,
        }
    }

    pub fn doc_size(&self) -> [f32; 2] {
        [self.canvas.w as f32, self.canvas.h as f32]
    }

    /// How long no pointer or command has changed anything.
    pub fn idle_for(&self) -> Duration {
        self.last_busy.elapsed()
    }

    pub fn ppp(&self) -> f32 {
        self.ctx.pixels_per_point()
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.status = s.into();
        self.status_at = Instant::now();
    }

    pub fn status_text(&self) -> &str {
        if self.status_at.elapsed() < Duration::from_secs(6) { &self.status } else { "" }
    }

    pub fn is_dirty(&self) -> bool {
        self.canvas.revision != self.saved_revision
    }

    pub fn current_brush(&self) -> &Brush {
        if self.tool == Tool::Eraser { &self.eraser } else { &self.brush }
    }

    pub fn current_brush_mut(&mut self) -> &mut Brush {
        if self.tool == Tool::Eraser { &mut self.eraser } else { &mut self.brush }
    }

    pub fn set_color(&mut self, c: [f32; 3]) {
        self.color = c;
        let hsv = rgb_to_hsv(c);
        // Keep the hue when the colour is grey so the wheel does not jump.
        if hsv[1] > 0.001 && hsv[2] > 0.001 {
            self.hsv = hsv;
        } else {
            self.hsv[1] = hsv[1];
            self.hsv[2] = hsv[2];
        }
    }

    pub(crate) fn remember_color(&mut self) {
        let c = self.color;
        self.recent.retain(|r| (r[0] - c[0]).abs() + (r[1] - c[1]).abs() + (r[2] - c[2]).abs() > 0.01);
        self.recent.insert(0, c);
        self.recent.truncate(24);
    }

    pub fn canvas_hit(&self, x_px: f32, y_px: f32) -> bool {
        hit_test(&self.ctx, &self.canvas_all, x_px, y_px)
    }

    pub fn fit_view(&mut self) {
        let r = self.canvas_rect.get();
        if !r.is_positive() {
            self.needs_fit = true;
            return;
        }
        let ppp = self.ppp();
        let (aw, ah) = (r.width() * ppp, r.height() * ppp);
        let z = (aw / self.canvas.w as f32).min(ah / self.canvas.h as f32) * 0.92;
        self.view = View { zoom: z.max(0.01), rot: 0.0, flip: false, pan: [r.center().x * ppp, r.center().y * ppp] };
    }

    pub(crate) fn area_center(&self) -> [f32; 2] {
        let r = self.canvas_rect.get();
        let ppp = self.ppp();
        [r.center().x * ppp, r.center().y * ppp]
    }

    pub fn zoom_at(&mut self, factor: f32, at: [f32; 2]) {
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(at, doc);
        self.view.zoom = (self.view.zoom * factor).clamp(0.01, 64.0);
        self.view.pin(d, at, doc);
    }

    pub fn set_zoom(&mut self, z: f32) {
        let c = self.area_center();
        self.zoom_at(z / self.view.zoom, c);
    }

    pub fn set_rotation(&mut self, rot: f32) {
        let doc = self.doc_size();
        let c = self.area_center();
        let d = self.view.screen_to_doc(c, doc);
        self.view.rot = rot;
        self.view.pin(d, c, doc);
    }

    // ---------- smooth view ----------

    pub fn goal_zoom(&self) -> f32 {
        self.goal.map_or(self.view.zoom, |g| g.zoom)
    }

    pub fn goal_rot(&self) -> f32 {
        self.goal.map_or(self.view.rot, |g| g.rot)
    }

    fn start_goal(&mut self, g: ViewGoal) {
        if self.goal.is_none() {
            // Count the first frame as one display frame so the motion starts right away.
            self.last_tick = Instant::now() - Duration::from_millis(8);
        }
        self.goal = Some(g);
        self.window.request_redraw();
    }

    /// Eases the zoom to `z`, keeping the document point under `at` in place.
    pub fn animate_zoom(&mut self, z: f32, at: [f32; 2]) {
        let mut z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        // Settle on exactly 100% when passing close to it, so pixels stay crisp.
        if (z - 1.0).abs() < 0.03 {
            z = 1.0;
        }
        let d = self.view.screen_to_doc(at, self.doc_size());
        let rot = self.goal_rot();
        self.start_goal(ViewGoal { zoom: z, rot, anchor_doc: d, anchor: at, anchor_goal: at });
        self.show_osd(zoom_label(z));
    }

    /// Eases the rotation around the middle of the canvas area.
    pub fn animate_rotation(&mut self, rot: f32) {
        let c = self.area_center();
        let d = self.view.screen_to_doc(c, self.doc_size());
        let zoom = self.goal_zoom();
        self.start_goal(ViewGoal { zoom, rot, anchor_doc: d, anchor: c, anchor_goal: c });
        self.show_osd(rot_label(rot));
    }

    /// Eases to the whole document centred in the window, unrotated.
    pub fn animate_fit(&mut self) {
        let r = self.canvas_rect.get();
        if !r.is_positive() {
            return;
        }
        let ppp = self.ppp();
        let z = ((r.width() * ppp / self.canvas.w as f32).min(r.height() * ppp / self.canvas.h as f32) * 0.92).max(MIN_ZOOM);
        let doc = self.doc_size();
        let mid = [doc[0] * 0.5, doc[1] * 0.5];
        let now = self.view.doc_to_screen(mid, doc);
        // Rotate the short way round.
        let rot = self.view.rot - wrap_pi(self.view.rot);
        self.start_goal(ViewGoal { zoom: z, rot, anchor_doc: mid, anchor: now, anchor_goal: self.area_center() });
        self.show_osd(zoom_label(z));
    }

    /// Advances the view animation. Returns true while it still runs.
    pub fn tick(&mut self) -> bool {
        self.play_tick();
        self.export_tick();
        // Steps made with the pen or in a panel; a slider being dragged is not finished.
        if self.canvas.lapse.is_some() && !self.canvas.stroke_active() && self.ui.props_before.is_none() && self.style_old.is_none() && self.fill_old.is_none() {
            self.lapse_poll();
        }
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        let Some(mut g) = self.goal else { return false };
        let k = 1.0 - (-dt / EASE).exp();
        let lz = self.view.zoom.ln();
        let gz = g.zoom.ln();
        let dr = wrap_pi(g.rot - self.view.rot);
        let da = [g.anchor_goal[0] - g.anchor[0], g.anchor_goal[1] - g.anchor[1]];
        let done = (gz - lz).abs() * (1.0 - k) < 0.002 && dr.abs() * (1.0 - k) < 0.0008 && (da[0].abs() + da[1].abs()) * (1.0 - k) < 0.4;
        if done {
            self.view.zoom = g.zoom;
            self.view.rot = g.rot;
            g.anchor = g.anchor_goal;
            self.goal = None;
        } else {
            self.view.zoom = (lz + (gz - lz) * k).exp();
            self.view.rot += dr * k;
            g.anchor = [g.anchor[0] + da[0] * k, g.anchor[1] + da[1] * k];
            self.goal = Some(g);
        }
        let doc = self.doc_size();
        self.view.pin(g.anchor_doc, g.anchor, doc);
        self.goal.is_some()
    }

    /// Jumps to the end of a running view animation (before strokes and view drags).
    pub fn finish_view_anim(&mut self) {
        if let Some(g) = self.goal.take() {
            self.view.zoom = g.zoom;
            self.view.rot = g.rot;
            let doc = self.doc_size();
            self.view.pin(g.anchor_doc, g.anchor_goal, doc);
        }
    }

    pub fn show_osd(&mut self, s: String) {
        self.osd = Some((s, Instant::now()));
    }

    // ---------- input ----------

    fn effective_tool(&self, p: &Pointer) -> Tool {
        match p.src {
            Src::Mouse(MouseButton::Middle) => return Tool::Hand,
            Src::Mouse(MouseButton::Right) => return Tool::Picker,
            _ => {}
        }
        if p.barrel {
            return match self.barrel {
                BarrelAction::Pan => Tool::Hand,
                BarrelAction::Picker => Tool::Picker,
                BarrelAction::Eraser => Tool::Eraser,
                BarrelAction::Rotate | BarrelAction::Palette => Tool::Rotate,
            };
        }
        if self.space {
            return if self.mods.control_key() {
                Tool::Zoom
            } else if self.mods.shift_key() {
                Tool::Rotate
            } else {
                Tool::Hand
            };
        }
        if self.rkey {
            return Tool::Rotate;
        }
        if self.mods.alt_key() && matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::Gradient) {
            return Tool::Picker;
        }
        if p.eraser && self.tool == Tool::Brush {
            return Tool::Eraser;
        }
        self.tool
    }

    fn sample(&self, p: &Pointer) -> Sample {
        let d = self.view.screen_to_doc(p.pos, self.doc_size());
        let pressure = match p.src {
            Src::Pen => self.curve.eval(p.pressure),
            Src::Mouse(_) => 1.0,
        };
        // Tilt follows the view so a tilted pen shades the same way on a rotated canvas.
        let (s, c) = (-self.view.rot).sin_cos();
        let mut t = [p.tilt[0] * c - p.tilt[1] * s, p.tilt[0] * s + p.tilt[1] * c];
        if self.view.flip {
            t[0] = -t[0];
        }
        Sample { x: d[0], y: d[1], pressure, tilt: t }
    }

    /// Transform handle under a screen point (physical px): corners and edge middles first,
    /// then inside the box moves and outside rotates.
    pub fn xform_hit(&self, at: [f32; 2]) -> Grab {
        let Some(x) = &self.canvas.xform else { return Grab::Move };
        let doc = self.doc_size();
        let reach = 11.0 * self.ppp();
        let near = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            (s[0] - at[0]).hypot(s[1] - at[1]) <= reach
        };
        if x.mode != XMode::Free {
            // Perspective and warp: points can be dragged, anywhere else moves it all.
            return match x.points().iter().position(|q| near(*q)) {
                Some(k) => Grab::Point(k),
                None => Grab::Move,
            };
        }
        let [w, h] = x.size();
        for k in 0..4 {
            let [gx, gy] = Grab::Corner(k).signs();
            if near(x.to_doc([gx * w * 0.5, gy * h * 0.5])) {
                return Grab::Corner(k);
            }
        }
        for k in 0..4 {
            let [gx, gy] = Grab::Edge(k).signs();
            if near(x.to_doc([gx * w * 0.5, gy * h * 0.5])) {
                return Grab::Edge(k);
            }
        }
        let l = x.to_local(self.view.screen_to_doc(at, doc));
        if l[0].abs() <= w * 0.5 && l[1].abs() <= h * 0.5 {
            Grab::Move
        } else {
            Grab::Rotate
        }
    }

    /// Shift keeps lines at 15° steps and makes rectangles and ellipses square and round.
    fn shape_end(&self, a: [f32; 2], p: [f32; 2]) -> [f32; 2] {
        if !self.mods.shift_key() {
            return p;
        }
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        match self.shape {
            ShapeKind::Line => {
                let q = 15f32.to_radians();
                let ang = (dy.atan2(dx) / q).round() * q;
                let len = dx.hypot(dy);
                [a[0] + len * ang.cos(), a[1] + len * ang.sin()]
            }
            _ => {
                let s = dx.abs().max(dy.abs());
                [a[0] + s.copysign(dx), a[1] + s.copysign(dy)]
            }
        }
    }

    /// The shape's outline in document pixels (closed shapes without the repeated start).
    pub fn shape_path(&self, a: [f32; 2], b: [f32; 2]) -> Vec<[f32; 2]> {
        match self.shape {
            ShapeKind::Line => vec![a, b],
            ShapeKind::Rect => vec![a, [b[0], a[1]], b, [a[0], b[1]]],
            ShapeKind::Ellipse => raster::ellipse_poly(a, b),
        }
    }

    /// Pulls a document point onto a guide or grid line when it is within a few screen
    /// pixels of it (and snapping is on).
    pub(crate) fn snap_point(&self, d: [f32; 2]) -> [f32; 2] {
        if !self.snap {
            return d;
        }
        let tol = 8.0 * self.ppp() / self.view.zoom.max(1e-6);
        let mut out = d;
        // Guides first (they were put there on purpose), then the grid, then the edges;
        // an axis that found something keeps it.
        let mut done = [false; 2];
        let mut pass = |cands: &mut dyn Iterator<Item = (usize, f32)>, done: &mut [bool; 2]| {
            let mut best = [(tol, None); 2];
            for (axis, v) in cands {
                let e = (d[axis] - v).abs();
                if !done[axis] && e <= best[axis].0 {
                    best[axis] = (e, Some(v));
                }
            }
            for axis in 0..2 {
                if let Some(v) = best[axis].1 {
                    out[axis] = v;
                    done[axis] = true;
                }
            }
        };
        if self.show_guides {
            pass(&mut self.guides.iter().map(|&(vertical, at)| (if vertical { 0 } else { 1 }, at)), &mut done);
        }
        if self.show_grid {
            let step = (self.grid_size / self.grid_sub.max(1) as f32).max(1.0);
            pass(&mut (0..2).map(|axis| (axis, (d[axis] / step).round() * step)), &mut done);
        }
        let doc = self.doc_size();
        pass(&mut [(0, 0.0), (0, doc[0]), (1, 0.0), (1, doc[1])].into_iter(), &mut done);
        out
    }

    fn vp_hit(&self, at: [f32; 2]) -> Option<usize> {
        if self.persp == 0 {
            return None;
        }
        let doc = self.doc_size();
        let reach = 9.0 * self.ppp();
        (0..self.persp as usize).find(|&k| {
            let s = self.view.doc_to_screen(self.vps[k], doc);
            (s[0] - at[0]).hypot(s[1] - at[1]) <= reach
        })
    }

    fn guide_hit(&self, at: [f32; 2]) -> Option<usize> {
        if !self.show_guides {
            return None;
        }
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(at, doc);
        let tol = 5.0 * self.ppp() / self.view.zoom.max(1e-6);
        self.guides.iter().position(|&(vertical, v)| (if vertical { d[0] } else { d[1] } - v).abs() <= tol)
    }

    /// The perspective line a stroke from `o` heading along `dir` should follow: toward one
    /// of the vanishing points, or level and upright where the guide has no point for them.
    fn persp_direction(&self, o: [f32; 2], dir: [f32; 2]) -> [f32; 2] {
        let mut cands: Vec<[f32; 2]> = Vec::with_capacity(5);
        for vp in &self.vps[..self.persp as usize] {
            let v = [vp[0] - o[0], vp[1] - o[1]];
            let l = v[0].hypot(v[1]);
            if l > 1e-3 {
                cands.push([v[0] / l, v[1] / l]);
            }
        }
        if self.persp < 3 {
            cands.push([0.0, 1.0]);
        }
        if self.persp < 2 {
            cands.push([1.0, 0.0]);
        }
        cands.into_iter().max_by(|a, b| {
            let da = (a[0] * dir[0] + a[1] * dir[1]).abs();
            let db = (b[0] * dir[0] + b[1] * dir[1]).abs();
            da.total_cmp(&db)
        }).unwrap_or(dir)
    }

    /// Writes the brush and eraser presets to disk (not in the self test).
    pub(crate) fn store_presets(&mut self) {
        if !self.persist {
            return;
        }
        if let Err(e) = brush::save_presets(&self.brushes, &self.erasers) {
            self.say(format!("Could not save the presets: {e}"));
        }
    }

    /// The stroke settings for a brush. Loads its tip and paper texture into video memory
    /// when they differ from the ones there (only when the brush changes).
    pub(crate) fn brush_style(&mut self, b: &Brush, erase: bool) -> StrokeStyle {
        let mut t = crate::lapse::Tools { tip: b.tip, tip_file: b.tip_file.clone(), paper: b.texture, paper_file: b.texture_file.clone(), ..Default::default() };
        let dual = crate::dual::style(&self.gpu, b);
        if dual.is_some() {
            (t.second, t.second_file) = (b.dual.tip, b.dual.tip_file.clone());
        }
        let [tip, paper, _] = crate::frames::load_tools(&mut self.gpu, &mut self.tools_loaded, &mut self.tools_on, &t);
        self.canvas.lapse_tools(|| t);
        StrokeStyle {
            color: self.color,
            opacity: b.opacity,
            erase,
            grain: b.grain,
            grain_scale: b.grain_scale,
            tip,
            paper,
            grain_mode: b.grain_mode,
            grain_invert: b.grain_invert,
            dual,
            extra: crate::dynamics::Wants {
                ceiling: b.opacity_pressure > 0.0,
                colors: (b.colour_dynamics() && !erase).then(|| crate::dynamics::DynColors {
                    fg: self.color,
                    bg: self.bg,
                    jitter: [b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter],
                }),
            },
        }
    }

    /// Strokes the shape with the current brush as a live, not yet committed stroke.
    fn preview_shape(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.canvas.cancel_stroke();
        if (b[0] - a[0]).abs() < 0.5 && (b[1] - a[1]).abs() < 0.5 {
            return;
        }
        let brush = Brush { smoothing: 0.0, ..self.brush.clone() };
        let style = self.brush_style(&brush, false);
        if !self.canvas.begin_stroke(&self.gpu, style) {
            return;
        }
        let c = self.sym_c();
        self.engine.mirror_x = self.sym_x.then_some(c[0]);
        self.engine.mirror_y = self.sym_y.then_some(c[1]);
        self.canvas.radial = self.radial_now();
        let mut pts = self.shape_path(a, b);
        if self.shape != ShapeKind::Line {
            pts.push(pts[0]);
        }
        let s = |q: [f32; 2]| Sample { x: q[0], y: q[1], pressure: 1.0, tilt: [0.0, 0.0] };
        self.stamps.clear();
        self.engine.string = 0.0;
        self.engine.begin(s(pts[0]), &brush, &mut self.stamps);
        for &q in &pts[1..] {
            self.engine.add(s(q), &brush, &mut self.stamps);
        }
        self.engine.end(&brush, &mut self.stamps);
        self.canvas.add_stamps(&mut self.gpu, &self.stamps);
        self.canvas.add_second(self.engine.second_dabs());
    }

    /// Selects by colour around a document point, combined with the current selection.
    pub(crate) fn magic_wand(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let (x, y) = (d[0].floor() as i32, d[1].floor() as i32);
        let px = if self.wand_merged || self.canvas.active_no_pixels() {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        };
        let new = raster::wand_mask(&px, self.canvas.w, self.canvas.h, x, y, self.wand_tolerance, self.wand_contiguous);
        drop(px);
        if let Some(new) = new {
            let mode = self.sel_mode_now();
            self.set_selection_mask(new, mode);
        }
    }

    /// Replaces or combines the selection with a mask; the ants follow the mask's edge.
    pub(crate) fn set_selection_mask(&mut self, new: Vec<u8>, mode: SelMode) {
        let base = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let mask = raster::combine(base, new, mode);
        let outlines = raster::mask_outline(&mask, self.canvas.w, self.canvas.h).unwrap_or_default();
        self.canvas.select(&self.gpu, mask, outlines, "Selection");
    }

    /// Grow (> 0), shrink (< 0) or feather (`soft`) the selection by `r` pixels.
    pub(crate) fn modify_selection(&mut self, r: f32, soft: bool) {
        let Some(s) = &self.canvas.sel else {
            self.say("Nothing is selected");
            return;
        };
        let (w, h) = (self.canvas.w, self.canvas.h);
        let mask = if soft { raster::feather_mask(&s.mask, w, h, r) } else { raster::grow_mask(&s.mask, w, h, r) };
        self.set_selection_mask(mask, SelMode::Replace);
        if self.canvas.sel.is_none() {
            self.say("The selection shrank to nothing");
        }
    }

    /// The gradient the tool's options describe, from `a` to `b`.
    pub fn gradient(&self, a: [f32; 2], b: [f32; 2]) -> crate::canvas::Gradient {
        let c = self.color;
        let c1 = if self.grad_clear { [c[0], c[1], c[2], 0.0] } else { [self.bg[0], self.bg[1], self.bg[2], 1.0] };
        crate::canvas::Gradient { a, b, c0: [c[0], c[1], c[2], 1.0], c1, radial: self.grad_radial, opacity: self.grad_opacity }
    }

    pub fn xform_drag_grab(&self) -> Option<Grab> {
        match self.drag {
            Drag::Xform { grab, .. } => Some(grab),
            _ => None,
        }
    }

    fn sel_mode_now(&self) -> SelMode {
        if self.mods.shift_key() && self.mods.alt_key() {
            SelMode::Intersect
        } else if self.mods.shift_key() {
            SelMode::Add
        } else if self.mods.alt_key() {
            SelMode::Subtract
        } else {
            self.sel_mode
        }
    }

    /// No drag is going on (pointer up, nothing being dragged on the canvas).
    /// Space or R is held: a press moves the view.
    pub(crate) fn view_keys_down(&self) -> bool {
        self.space || self.rkey
    }

    pub(crate) fn pointer_idle(&self) -> bool {
        matches!(self.drag, Drag::None)
    }

    pub(crate) fn pointer_down(&mut self, p: Pointer) {
        self.alt_tap = false;
        self.play_yields_to_press(&p);
        let ppp = self.ppp();
        self.split_follow(egui::pos2(p.pos[0] / ppp, p.pos[1] / ppp));
        self.last_busy = Instant::now();
        // The colour range window samples where the picture is pressed.
        if matches!(self.dialog, Dialog::ColourRange(_)) {
            if matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space {
                self.colour_range_click(self.view.screen_to_doc(p.pos, self.doc_size()));
            }
            return;
        }
        // The fill window moves the place to copy from.
        if matches!(self.dialog, Dialog::ContentFill(_)) {
            let plain = matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space;
            self.content_fill_press(plain.then(|| self.view.screen_to_doc(p.pos, self.doc_size())));
            return;
        }
        // The liquify window takes plain presses on the canvas.
        if self.liquify.is_some() {
            if matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space {
                let d = self.view.screen_to_doc(p.pos, self.doc_size());
                if let Some(l) = self.liquify.as_mut() {
                    l.last = Some(d);
                    l.at = Instant::now();
                }
                self.drag_src = Some(p.src);
                // A held mode starts working at once.
                if self.liquify.as_ref().is_some_and(|l| l.mode.while_held()) {
                    if let Some(l) = self.liquify.as_mut() {
                        l.at -= Duration::from_millis(16);
                    }
                    self.liquify_to(d);
                }
                self.window.request_redraw();
            }
            return;
        }
        let filter_preview = self.canvas.preview.is_some() && self.canvas.xform.is_none();
        if !matches!(self.drag, Drag::None) || filter_preview || !matches!(self.dialog, Dialog::None) || self.home {
            return;
        }
        // A press anywhere outside the pop-up palette closes it and does nothing else.
        if self.palette.is_some() {
            self.palette = None;
            self.window.request_redraw();
            return;
        }
        let ppp = self.ppp();
        let wants_palette = p.src == Src::Mouse(MouseButton::Right) || (p.barrel && self.barrel == BarrelAction::Palette);
        if wants_palette {
            self.palette = Some(egui::pos2(p.pos[0] / ppp, p.pos[1] / ppp));
            self.palette_fresh = true;
            self.window.request_redraw();
            return;
        }
        self.finish_view_anim();
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(p.pos, doc);
        self.drag_src = Some(p.src);
        let tool = self.effective_tool(&p);
        let left = !p.barrel && matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left));
        if self.sym_pick && left {
            self.sym_pick = false;
            self.sym_center = Some(d);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.poly.is_some() && !matches!(tool, Tool::Lasso | Tool::PolyLasso) {
            self.poly = None;
        }
        if left && (tool == Tool::PolyLasso || (tool == Tool::Lasso && self.poly.is_some())) {
            let mode = self.sel_mode_now();
            self.poly_click(d, mode);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.canvas.qm_on && !self.quick_mask_allows(tool) {
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        let plain = !p.barrel && !self.space && !self.rkey && matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left));
        if plain && matches!(self.tool, Tool::Brush | Tool::Eraser) && self.mods.control_key() && self.mods.alt_key() {
            self.drag = Drag::Size { x0: p.pos[0], size0: self.current_brush().size, at: p.pos };
            self.window.request_redraw();
            return;
        }
        if plain && self.canvas.xform.is_none() {
            // Rulers: a press there pulls out a new guide.
            if self.show_rulers {
                let r = self.canvas_rect.get();
                let (x, y) = (p.pos[0] / ppp, p.pos[1] / ppp);
                let (in_top, in_left) = (y < r.min.y + RULER, x < r.min.x + RULER);
                if in_top || in_left {
                    if in_top != in_left {
                        self.guides.push((in_left, if in_left { d[0].round() } else { d[1].round() }));
                        self.show_guides = true;
                        self.drag = Drag::Guide { k: self.guides.len() - 1 };
                    } else {
                        self.drag_src = None;
                    }
                    self.window.request_redraw();
                    return;
                }
            }
            if let Some(k) = self.vp_hit(p.pos) {
                self.drag = Drag::Vp { k };
                self.window.request_redraw();
                return;
            }
            if let Some((k, h)) = self.assist_hit(p.pos) {
                self.drag = Drag::Assist { k, h, before: self.canvas.assists.clone() };
                self.window.request_redraw();
                return;
            }
            if tool == Tool::Move {
                if let Some(k) = self.guide_hit(p.pos) {
                    self.drag = Drag::Guide { k };
                    self.window.request_redraw();
                    return;
                }
            }
        }
        // Snap the starting point of selections and shapes.
        let d = if matches!(tool, Tool::RectSel | Tool::EllipseSel | Tool::Shape | Tool::Path | Tool::Gradient) { self.snap_point(d) } else { d };
        // While transforming, every editing tool works the box; view tools stay view tools.
        if let Some(x) = &self.canvas.xform {
            if !matches!(tool, Tool::Hand | Tool::Zoom | Tool::Rotate) {
                let grab = self.xform_hit(p.pos);
                let mut pts0 = [[0.0; 2]; 16];
                for (k, q) in x.points().iter().enumerate() {
                    pts0[k] = *q;
                }
                self.drag = Drag::Xform { grab, start: d, center0: x.center, sx0: x.sx, sy0: x.sy, rot0: x.rot, pts0 };
                self.window.request_redraw();
                return;
            }
        }
        // Painting tools need a layer with pixels, not a group.
        // Alt+click with the clone stamp or healing brush sets where it copies from.
        if matches!(tool, Tool::Clone | Tool::Heal) && left && self.mods.alt_key() {
            self.clone_src = Some(d);
            self.clone_off = None;
            self.drag_src = None;
            self.say("Source set. Paint to copy from there");
            self.window.request_redraw();
            return;
        }
        // Shapes on layers of their own do not care what the active layer is.
        if tool == Tool::Path || (tool == Tool::Shape && self.vector.shapes) {
            if tool == Tool::Path {
                self.vec_press(self.view.screen_to_doc(p.pos, doc), d);
            } else {
                self.drag = Drag::Draw { a: d, b: d };
            }
            self.window.request_redraw();
            return;
        }
        if !self.canvas.qm_on && self.canvas.active_is_group() && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone) {
            self.say(GROUP_NO_PIXELS);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        // An adjustment or fill layer is painted on through its mask, made white on first use.
        if !self.canvas.qm_on && self.canvas.active_computed() && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone) {
            let paints = match tool {
                Tool::Brush => !self.brush.smudge,
                Tool::Eraser => true,
                Tool::Shape => !self.shape_fill,
                _ => false,
            };
            if !paints {
                self.say(self.no_pixels_msg());
                self.drag_src = None;
                self.window.request_redraw();
                return;
            }
            if !self.canvas.painting_mask() {
                self.canvas.add_mask_from(&self.gpu, false);
            }
        }
        // Pixels drawn from a file or a shape are not painted on, only their mask.
        if self.canvas.active_source().is_some()
            && !self.canvas.qm_on
            && !self.canvas.painting_mask()
            && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone)
        {
            self.say(crate::source::LOCKED);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.canvas.painting_mask() && (matches!(tool, Tool::Fill | Tool::LassoFill | Tool::Gradient) || (tool == Tool::Shape && self.shape_fill)) {
            self.say(MASK_NO_TOOL);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        // These draw one shape where it is dragged; only dabs go on across the edges.
        if self.canvas.wrap && self.canvas.fold(d) != d && matches!(tool, Tool::LassoFill | Tool::Shape | Tool::Gradient) {
            self.say("In tile mode this tool works in the middle picture");
        }
        match tool {
            t @ (Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Heal | Tool::Tone) => {
                let erase = t == Tool::Eraser;
                let clone = matches!(t, Tool::Clone | Tool::Heal);
                let tone = t == Tool::Tone;
                let b = if erase { self.eraser.clone() } else if clone || tone { Brush { smudge: false, ..self.brush.clone() } } else { self.brush.clone() };
                let smudge = !erase && (b.smudge || clone);
                if (smudge || tone) && (self.canvas.painting_mask() || self.canvas.qm_on) {
                    self.say(MASK_NO_TOOL);
                    self.drag_src = None;
                    return;
                }
                let source = if clone {
                    let Some(src) = self.clone_src else {
                        self.say(CLONE_NO_SOURCE);
                        self.drag_src = None;
                        return;
                    };
                    let off = *self.clone_off.get_or_insert([d[0] - src[0], d[1] - src[1]]);
                    Some(crate::clone::Source { offset: off, heal: t == Tool::Heal })
                } else {
                    None
                };
                let ok = if tone {
                    let style = self.brush_style(&b, false);
                    let t = if self.mods.alt_key() { self.tone.swapped() } else { self.tone };
                    self.canvas.begin_tone(&self.gpu, style, t)
                } else if smudge {
                    self.canvas.begin_smudge(&self.gpu, b.opacity, [self.color[0], self.color[1], self.color[2], if clone { 0.0 } else { b.paint_load }], source)
                } else {
                    let style = self.brush_style(&b, erase);
                    self.canvas.begin_stroke(&self.gpu, style)
                };
                if !ok {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                // Mirrored dabs would smear against each other, so smudge ignores symmetry.
                let c = self.sym_c();
                self.engine.mirror_x = self.sym_x.then_some(c[0]).filter(|_| !smudge);
                self.engine.mirror_y = self.sym_y.then_some(c[1]).filter(|_| !smudge);
                self.canvas.radial = self.radial_now().filter(|_| !smudge);
                let mut s = self.sample(&p);
                if let Some(q) = self.assist_begin([s.x, s.y]).filter(|_| !smudge) {
                    (s.x, s.y) = (q[0], q[1]);
                } else {
                    self.assist_lock = None;
                }
                self.stamps.clear();
                // A Shift line goes straight to the pen; the string applies from there on.
                self.engine.string = 0.0;
                match self.last_end.filter(|_| self.mods.shift_key()) {
                    Some(last) => {
                        let straight = Brush { smoothing: 0.0, ..b.clone() };
                        self.engine.begin(last, &straight, &mut self.stamps);
                        self.engine.add(s, &straight, &mut self.stamps);
                    }
                    None => self.engine.begin(s, &b, &mut self.stamps),
                }
                self.engine.string = self.string_doc_len();
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.add_second(self.engine.second_dabs());
                self.last_end = Some(s);
                self.persp_dir = None;
                self.persp_start = (self.persp > 0 && self.persp_snap && !smudge && self.assist_lock.is_none()).then_some([s.x, s.y]);
                self.drag = Drag::Stroke { erase };
            }
            // Went to the path tool above.
            Tool::Path => {}
            Tool::Text => {
                self.drag_src = None;
                if self.canvas.active_no_pixels() || self.canvas.layers.is_empty() {
                    self.say(self.no_pixels_msg());
                    return;
                }
                if !matches!(self.dialog, Dialog::Text { .. }) {
                    self.dialog = Dialog::Text { at: d, text: String::new(), layer: None };
                }
            }
            Tool::Fill => {
                self.drag_src = None;
                self.flood_fill(d);
            }
            Tool::Wand => {
                self.drag_src = None;
                self.magic_wand(d);
            }
            Tool::Shape => {
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                if !self.shape_fill && self.brush.smudge {
                    self.say("Pick a painting brush to draw shapes with");
                    self.drag_src = None;
                    return;
                }
                self.drag = Drag::Draw { a: d, b: d };
            }
            Tool::Gradient => {
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                self.drag = Drag::Gradient { a: d };
            }
            Tool::Picker => {
                self.pick(d);
                self.drag = Drag::Pick;
            }
            Tool::Move => {
                if !self.canvas.moves() {
                    self.say(self.no_pixels_msg());
                    self.drag_src = None;
                } else if let Some(l) = self.canvas.active_layer() {
                    self.drag = Drag::Move { start: d, id: l.id };
                    self.canvas.move_offset = Some((l.id, [0, 0]));
                }
            }
            Tool::RectSel | Tool::EllipseSel => {
                let mode = self.sel_mode_now();
                self.drag = Drag::Shape { a: d, b: d, ellipse: self.tool == Tool::EllipseSel, mode };
            }
            Tool::Lasso | Tool::PolyLasso => {
                let mode = self.sel_mode_now();
                self.poly_alt0 = self.mods.alt_key();
                self.drag = Drag::Lasso { pts: vec![d], mode };
            }
            Tool::LassoFill => {
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                self.drag = Drag::LassoFill { pts: vec![d] };
            }
            Tool::Hand => self.drag = Drag::Pan { start: p.pos, pan0: self.view.pan },
            Tool::Zoom => self.drag = Drag::Zoom { start: p.pos, zoom0: self.view.zoom, anchor_doc: d, anchor: p.pos },
            Tool::Rotate => {
                let c = self.area_center();
                let angle0 = (p.pos[1] - c[1]).atan2(p.pos[0] - c[0]);
                let anchor = self.view.screen_to_doc(c, doc);
                self.drag = Drag::Rotate { angle0, rot0: self.view.rot, center: c, anchor };
            }
        }
        self.window.request_redraw();
    }

    pub(crate) fn pointer_move(&mut self, p: Pointer) {
        let doc = self.doc_size();
        if self.liquify.as_ref().is_some_and(|l| l.last.is_some()) {
            let d = self.view.screen_to_doc(p.pos, doc);
            self.liquify_to(d);
            self.window.request_redraw();
            return;
        }
        if self.content_fill_drag(self.view.screen_to_doc(p.pos, doc)) {
            return;
        }
        // Snapped position for the drags that use it (selections, shapes, guides).
        let snapped = if matches!(self.drag, Drag::Shape { .. } | Drag::Draw { .. }) { self.snap_point(self.view.screen_to_doc(p.pos, doc)) } else { [0.0; 2] };
        match &mut self.drag {
            Drag::None => {}
            Drag::Stroke { erase } => {
                let erase = *erase;
                let mut s = self.sample(&p);
                if let Some(q) = self.assist_snap([s.x, s.y]) {
                    (s.x, s.y) = (q[0], q[1]);
                }
                if let Some(o) = self.persp_start {
                    // Perspective: once the pen has moved a little, the stroke keeps to the
                    // guide line closest to its direction.
                    if self.persp_dir.is_none() {
                        let v = [s.x - o[0], s.y - o[1]];
                        let len = v[0].hypot(v[1]);
                        // Wait for 24 screen pixels so a shaky start does not pick the wrong line.
                        if len * self.view.zoom < 24.0 * self.ppp() {
                            self.window.request_redraw();
                            return;
                        }
                        self.persp_dir = Some(self.persp_direction(o, [v[0] / len, v[1] / len]));
                    }
                    if let Some(dir) = self.persp_dir {
                        let t = (s.x - o[0]) * dir[0] + (s.y - o[1]) * dir[1];
                        s.x = o[0] + dir[0] * t;
                        s.y = o[1] + dir[1] * t;
                    }
                }
                self.stamps.clear();
                let b = if erase { &self.eraser } else { &self.brush };
                self.engine.add(s, b, &mut self.stamps);
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.add_second(self.engine.second_dabs());
                self.last_end = Some(s);
            }
            Drag::Xform { grab, start, center0, sx0, sy0, rot0, pts0 } => {
                let (grab, start, center0, sx0, sy0, rot0, pts0) = (*grab, *start, *center0, *sx0, *sy0, *rot0, *pts0);
                let d = self.view.screen_to_doc(p.pos, doc);
                let shift = self.mods.shift_key();
                if let Some(x) = self.canvas.xform.as_mut() {
                    let [w, h] = x.size();
                    let dv = [d[0] - start[0], d[1] - start[1]];
                    match grab {
                        Grab::Move if x.mode != XMode::Free => {
                            for (k, q) in x.points_mut().iter_mut().enumerate() {
                                *q = [pts0[k][0] + dv[0], pts0[k][1] + dv[1]];
                            }
                        }
                        Grab::Point(k) => {
                            if let Some(q) = x.points_mut().get_mut(k) {
                                *q = [pts0[k][0] + dv[0], pts0[k][1] + dv[1]];
                            }
                        }
                        Grab::Move => x.center = [center0[0] + d[0] - start[0], center0[1] + d[1] - start[1]],
                        Grab::Rotate => {
                            let a0 = (start[1] - center0[1]).atan2(start[0] - center0[0]);
                            let a = (d[1] - center0[1]).atan2(d[0] - center0[0]);
                            let mut r = rot0 + wrap_pi(a - a0);
                            if shift {
                                let q = 15f32.to_radians();
                                r = (r / q).round() * q;
                            }
                            x.rot = wrap_pi(r);
                        }
                        Grab::Corner(_) | Grab::Edge(_) => {
                            let [gx, gy] = grab.signs();
                            let (s, c) = rot0.sin_cos();
                            let rotate = |v: [f32; 2]| [v[0] * c - v[1] * s, v[0] * s + v[1] * c];
                            // The opposite corner or edge stays put.
                            let o = rotate([-gx * w * sx0 * 0.5, -gy * h * sy0 * 0.5]);
                            let opp = [center0[0] + o[0], center0[1] + o[1]];
                            let dv = [d[0] - opp[0], d[1] - opp[1]];
                            let v = [dv[0] * c + dv[1] * s, -dv[0] * s + dv[1] * c];
                            let min = 1.0 / w.max(h);
                            let keep = |n: f32, old: f32| if n.abs() < min { min.copysign(old) } else { n };
                            let (mut sx, mut sy) = (sx0, sy0);
                            if matches!(grab, Grab::Corner(_)) && !shift {
                                let diag = [gx * w * sx0, gy * h * sy0];
                                let k = (v[0] * diag[0] + v[1] * diag[1]) / (diag[0] * diag[0] + diag[1] * diag[1]).max(1e-6);
                                sx = keep(sx0 * k, sx0);
                                sy = keep(sy0 * k, sy0);
                            } else {
                                if gx != 0.0 {
                                    sx = keep(v[0] / (gx * w), sx0);
                                }
                                if gy != 0.0 {
                                    sy = keep(v[1] / (gy * h), sy0);
                                }
                            }
                            let m = rotate([gx * w * sx * 0.5, gy * h * sy * 0.5]);
                            x.center = [opp[0] + m[0], opp[1] + m[1]];
                            x.sx = sx;
                            x.sy = sy;
                        }
                    }
                    let label = match grab {
                        Grab::Move | Grab::Point(_) => None,
                        Grab::Rotate => Some(format!("{:.1}°", x.rot.to_degrees())),
                        _ => Some(format!("{:.0}% × {:.0}%", x.sx * 100.0, x.sy * 100.0)),
                    };
                    self.canvas.update_transform();
                    if let Some(l) = label {
                        self.show_osd(l);
                    }
                }
            }
            Drag::Pan { start, pan0 } => {
                self.view.pan = [pan0[0] + p.pos[0] - start[0], pan0[1] + p.pos[1] - start[1]];
            }
            Drag::Size { x0, size0, .. } => {
                let s = (*size0 * ((p.pos[0] - *x0) * 0.006).exp()).clamp(1.0, 2000.0);
                self.current_brush_mut().size = s;
                self.show_osd(format!("Size {s:.0} px"));
            }
            Drag::Rotate { angle0, rot0, center, anchor } => {
                let a = (p.pos[1] - center[1]).atan2(p.pos[0] - center[0]);
                let mut r = *rot0 + a - *angle0;
                // Gentle snap to right angles.
                let q = std::f32::consts::FRAC_PI_2;
                let near = (r / q).round() * q;
                if (r - near).abs() < 0.035 {
                    r = near;
                }
                let (anchor, center) = (*anchor, *center);
                self.view.rot = r;
                self.view.pin(anchor, center, doc);
                self.show_osd(rot_label(r));
            }
            Drag::Zoom { start, zoom0, anchor_doc, anchor } => {
                // Right or up zooms in.
                let amount = (p.pos[0] - start[0]) - (p.pos[1] - start[1]);
                let z = (*zoom0 * (amount * 0.005).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
                self.view.zoom = z;
                let (ad, a) = (*anchor_doc, *anchor);
                self.view.pin(ad, a, doc);
                self.show_osd(zoom_label(z));
            }
            Drag::Pick => {
                let d = self.view.screen_to_doc(p.pos, doc);
                self.pick(d);
            }
            Drag::Move { start, id } => {
                let d = self.view.screen_to_doc(p.pos, doc);
                let off = [(d[0] - start[0]).round() as i32, (d[1] - start[1]).round() as i32];
                self.canvas.move_offset = Some((*id, off));
                self.canvas.mark_all_dirty();
            }
            Drag::Shape { a, b, .. } => {
                let mut d = snapped;
                if self.mods.shift_key() {
                    // Square / circle
                    let s = (d[0] - a[0]).abs().max((d[1] - a[1]).abs());
                    d = [a[0] + s * (d[0] - a[0]).signum(), a[1] + s * (d[1] - a[1]).signum()];
                }
                *b = d;
            }
            Drag::Draw { a, .. } => {
                let a = *a;
                let nb = self.shape_end(a, snapped);
                self.drag = Drag::Draw { a, b: nb };
                if !self.shape_fill && !self.vector.shapes {
                    self.preview_shape(a, nb);
                }
            }
            Drag::Vector(_) => {
                let d = self.view.screen_to_doc(p.pos, doc);
                self.vec_move(d);
            }
            Drag::Gradient { a } => {
                let a = *a;
                let mut b = self.view.screen_to_doc(p.pos, doc);
                if self.mods.shift_key() {
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let q = 15f32.to_radians();
                    let ang = (dy.atan2(dx) / q).round() * q;
                    let len = dx.hypot(dy);
                    b = [a[0] + len * ang.cos(), a[1] + len * ang.sin()];
                }
                if (b[0] - a[0]).hypot(b[1] - a[1]) >= 1.0 {
                    let g = self.gradient(a, b);
                    self.canvas.set_gradient(&self.gpu, g);
                }
            }
            Drag::Guide { k } => {
                let k = *k;
                let d = self.view.screen_to_doc(p.pos, doc);
                if let Some(g) = self.guides.get_mut(k) {
                    g.1 = if g.0 { d[0].round() } else { d[1].round() };
                }
            }
            Drag::Vp { k } => {
                let k = *k;
                self.vps[k] = self.view.screen_to_doc(p.pos, doc);
            }
            Drag::Assist { k, h, .. } => {
                let (k, h) = (*k, *h);
                self.assist_drag(k, h, p.pos);
            }
            Drag::Lasso { pts, .. } | Drag::LassoFill { pts } => {
                let d = self.view.screen_to_doc(p.pos, doc);
                let last = *pts.last().unwrap();
                let min = 1.5 / self.view.zoom;
                if (d[0] - last[0]).abs() + (d[1] - last[1]).abs() > min {
                    pts.push(d);
                }
            }
        }
        self.window.request_redraw();
    }

    pub(crate) fn pointer_up(&mut self, p: Pointer) {
        self.last_busy = Instant::now();
        if let Some(l) = self.liquify.as_mut().filter(|l| l.last.is_some()) {
            l.last = None;
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.content_fill_press(None) {
            return;
        }
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.drag_src = None;
        self.persp_start = None;
        self.assist_lock = None;
        match drag {
            Drag::Assist { k, before, .. } => self.assist_drop(k, p.pos, before),
            Drag::Guide { k } => {
                // Dropped back on a ruler or outside the canvas: the guide goes away.
                let r = self.canvas_rect.get();
                let ppp = self.ppp();
                let (x, y) = (p.pos[0] / ppp, p.pos[1] / ppp);
                let off = !r.contains(egui::pos2(x, y)) || (self.show_rulers && (x < r.min.x + RULER || y < r.min.y + RULER));
                if off && k < self.guides.len() {
                    self.guides.remove(k);
                }
            }
            Drag::Stroke { erase } => {
                self.stamps.clear();
                let b = if erase { &self.eraser } else { &self.brush };
                self.engine.end(b, &mut self.stamps);
                let smudge = self.canvas.smudging();
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.add_second(self.engine.second_dabs());
                let label = if smudge { self.canvas.smudge_label() } else if erase { "Erase" } else { "Brush stroke" };
                self.canvas.end_stroke(&mut self.gpu, label);
                if !erase && !smudge {
                    self.remember_color();
                }
            }
            Drag::Move { .. } => self.canvas.commit_move(&mut self.gpu),
            Drag::Draw { a, b } => {
                let tiny = (b[0] - a[0]).abs() < 1.0 && (b[1] - a[1]).abs() < 1.0;
                if self.vector.shapes {
                    if !tiny {
                        self.vec_shape(a, b);
                    }
                } else if self.shape_fill {
                    if !tiny && self.shape != ShapeKind::Line {
                        let poly = self.shape_path(a, b);
                        let mask = raster::polygon_mask(self.canvas.w, self.canvas.h, &poly);
                        let mut r = crate::canvas::IRect::EMPTY;
                        for q in &poly {
                            r.add_circle(q[0], q[1], 1.0);
                        }
                        let r = r.intersect(&self.canvas.full());
                        if !r.is_empty() {
                            let (w, rw) = (self.canvas.w as usize, r.w() as usize);
                            let mut cov = Vec::with_capacity(rw * r.h() as usize);
                            for y in r.y0 as usize..r.y1 as usize {
                                cov.extend(mask[y * w + r.x0 as usize..y * w + r.x1 as usize].iter().map(|&m| m as f32 / 255.0));
                            }
                            let style = StrokeStyle::plain(self.color, self.brush.opacity, false);
                            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Shape");
                            self.remember_color();
                        }
                    }
                } else if self.canvas.stroke_active() {
                    let label = if self.shape == ShapeKind::Line { "Line" } else { "Shape" };
                    self.canvas.end_stroke(&mut self.gpu, label);
                    self.remember_color();
                }
            }
            Drag::Gradient { .. } => {
                if self.canvas.grad.is_some() {
                    self.canvas.apply_gradient(&mut self.gpu);
                    self.remember_color();
                }
            }
            Drag::Shape { a, b, ellipse, mode } => {
                let tiny = (a[0] - b[0]).abs() < 2.0 && (a[1] - b[1]).abs() < 2.0;
                if tiny {
                    if mode == SelMode::Replace {
                        self.canvas.deselect(&self.gpu);
                    }
                } else {
                    let poly = if ellipse { raster::ellipse_poly(a, b) } else { raster::rect_poly(a, b) };
                    self.apply_selection(poly, mode);
                }
            }
            Drag::Lasso { pts, mode } if self.mods.alt_key() && !self.poly_alt0 => self.poly_from_lasso(pts, mode),
            Drag::Lasso { pts, mode } => {
                if pts.len() >= 3 {
                    self.apply_selection(pts, mode);
                } else if mode == SelMode::Replace {
                    self.canvas.deselect(&self.gpu);
                }
            }
            Drag::LassoFill { pts } => self.lasso_fill(&pts),
            Drag::Vector(d) => self.vec_release(*d),
            _ => {}
        }
        self.window.request_redraw();
    }

    pub(crate) fn apply_selection(&mut self, poly: Vec<[f32; 2]>, mode: SelMode) {
        let new = raster::polygon_mask(self.canvas.w, self.canvas.h, &poly);
        let base = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let mut outlines = if mode == SelMode::Replace {
            Vec::new()
        } else {
            self.canvas.sel.as_ref().map(|s| s.outlines.clone()).unwrap_or_default()
        };
        let mask = raster::combine(base, new, mode);
        outlines.push(poly);
        self.canvas.select(&self.gpu, mask, outlines, "Selection");
    }

    fn pick(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let merged = self.pick_merged || self.canvas.active_no_pixels();
        if let Some(c) = self.canvas.pick(&mut self.gpu, d[0].floor() as i32, d[1].floor() as i32, merged) {
            if c[3] > 0.0 {
                self.set_color([c[0], c[1], c[2]]);
            }
        }
    }

    pub(crate) fn flood_fill(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let (x, y) = (d[0].floor() as i32, d[1].floor() as i32);
        if x < 0 || y < 0 || x >= self.canvas.w as i32 || y >= self.canvas.h as i32 {
            return;
        }
        if let Some(s) = &self.canvas.sel {
            if s.mask[(y as u32 * self.canvas.w + x as u32) as usize] == 0 {
                self.say("Click inside the selection to fill it");
                return;
            }
        }
        let pixels = if self.fill_merged {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        };
        let sel = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let res = raster::flood_fill(&pixels, self.canvas.w, self.canvas.h, x, y, self.fill_tolerance, self.fill_gap, self.fill_expand, sel);
        drop(pixels);
        if let Some((r, cov)) = res {
            let style = StrokeStyle::plain(self.color, 1.0, false);
            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Fill");
            self.remember_color();
        }
    }

    /// Fills the inside of a drawn outline with the foreground colour, inside the
    /// selection when there is one. One history step.
    pub(crate) fn lasso_fill(&mut self, poly: &[[f32; 2]]) {
        if poly.len() < 3 {
            return;
        }
        let (w, h) = (self.canvas.w, self.canvas.h);
        let mut r = crate::canvas::IRect::EMPTY;
        for p in poly {
            r.add_circle(p[0], p[1], 1.0);
        }
        let r = r.intersect(&crate::canvas::IRect::full(w, h));
        if r.is_empty() {
            return;
        }
        let mask = raster::polygon_mask(w, h, poly);
        let sel = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let (rw, rh) = (r.w() as usize, r.h() as usize);
        let mut cov = vec![0f32; rw * rh];
        let mut any = false;
        for y in 0..rh {
            for x in 0..rw {
                let i = (r.y0 as usize + y) * w as usize + r.x0 as usize + x;
                let mut c = mask[i] as f32 / 255.0;
                if let Some(s) = sel {
                    c *= s[i] as f32 / 255.0;
                }
                any |= c > 0.0;
                cov[y * rw + x] = c;
            }
        }
        drop(mask);
        if any {
            let style = StrokeStyle::plain(self.color, 1.0, false);
            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Lasso fill");
            self.remember_color();
        }
    }

    /// Handles queued pen samples. Returns pointer events for egui: in left-handed mode the
    /// pen never reaches the UI as a mouse, so hover and clicks are passed on from here.
    pub fn process_pen(&mut self) -> Vec<egui::Event> {
        let mut ui_events = Vec::new();
        let mut buf = std::mem::take(&mut self.pen_buf);
        pen::drain(&mut buf);
        if !buf.is_empty() {
            crate::lat::input();
        }
        let ppp = self.ppp();
        let mods = egui::Modifiers {
            alt: self.mods.alt_key(),
            ctrl: self.mods.control_key(),
            shift: self.mods.shift_key(),
            mac_cmd: false,
            command: self.mods.control_key(),
        };
        for e in buf.drain(..) {
            let pos = egui::pos2(e.x / ppp, e.y / ppp);
            match e.phase {
                PenPhase::Hover => {
                    self.pen_in_range = true;
                    self.last_pen = Some(e);
                    ui_events.push(egui::Event::PointerMoved(pos));
                    continue;
                }
                PenPhase::Leave => {
                    self.pen_in_range = false;
                    ui_events.push(egui::Event::PointerGone);
                    continue;
                }
                _ => {}
            }
            self.last_pen = Some(e);
            if self.lefty {
                self.pen_in_range = true;
                // A contact that starts on the UI stays a UI click until the pen lifts.
                let to_ui = match e.phase {
                    PenPhase::Down => {
                        self.pen_ui = !self.canvas_hit(e.x, e.y) || !matches!(self.drag, Drag::None);
                        self.pen_ui
                    }
                    _ => self.pen_ui,
                };
                if to_ui {
                    ui_events.push(egui::Event::PointerMoved(pos));
                    match e.phase {
                        PenPhase::Down | PenPhase::Up => ui_events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: e.phase == PenPhase::Down,
                            modifiers: mods,
                        }),
                        _ => {}
                    }
                    if e.phase == PenPhase::Up {
                        self.pen_ui = false;
                    }
                    continue;
                }
                if e.phase == PenPhase::Down {
                    ui_events.push(egui::Event::PointerMoved(pos));
                }
            }
            let p = Pointer { pos: [e.x, e.y], pressure: e.pressure, tilt: e.tilt, barrel: e.barrel, eraser: e.eraser, src: Src::Pen };
            match e.phase {
                PenPhase::Hover | PenPhase::Leave => {}
                PenPhase::Down => self.pointer_down(p),
                PenPhase::Move => {
                    if self.drag_src == Some(Src::Pen) {
                        self.pointer_move(p)
                    }
                }
                PenPhase::Up => {
                    if self.drag_src == Some(Src::Pen) {
                        self.pointer_move(p);
                        self.pointer_up(p)
                    }
                    if self.lefty {
                        ui_events.push(egui::Event::PointerMoved(pos));
                    }
                }
            }
        }
        self.pen_buf = buf;
        // Keys the interface queued for itself (menus entered by keyboard, F6).
        ui_events.append(&mut self.ui.inject);
        ui_events
    }

    pub fn set_lefty(&mut self, on: bool) {
        self.lefty = on;
        self.pen_in_range = false;
        self.pen_ui = false;
        pen::set_rotate180(on);
    }

    pub(crate) fn set_test_mods(&mut self, ctrl: bool, alt: bool) {
        let mut m = winit::keyboard::ModifiersState::empty();
        m.set(winit::keyboard::ModifiersState::CONTROL, ctrl);
        m.set(winit::keyboard::ModifiersState::ALT, alt);
        self.mods = m;
    }

    /// A character key with modifiers for the self test, through the keyboard path.
    /// `altgr` marks it as typed with AltGr (which Windows reports as Ctrl+Alt).
    pub(crate) fn key_test(&mut self, ch: &str, ctrl: bool, shift: bool, alt: bool, altgr: bool) {
        let old = self.mods;
        let mut m = winit::keyboard::ModifiersState::empty();
        m.set(winit::keyboard::ModifiersState::CONTROL, ctrl || altgr);
        m.set(winit::keyboard::ModifiersState::SHIFT, shift);
        m.set(winit::keyboard::ModifiersState::ALT, alt || altgr);
        self.mods = m;
        self.shortcut_with(&Key::Character(ch.into()), false, altgr);
        self.mods = old;
        self.run_actions();
    }

    /// A key press for the self test, through the same path as the keyboard.
    pub(crate) fn shortcut_test(&mut self, k: NamedKey) {
        self.shortcut(&Key::Named(k), false);
    }

    fn mouse_pointer(&self, b: MouseButton) -> Pointer {
        Pointer { pos: self.mouse, pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(b) }
    }

    /// Window events the canvas cares about. egui has already seen them.
    pub fn on_window_event(&mut self, event: &WindowEvent) {
        if self.display.on_event(&self.window, event) {
            self.window.request_redraw();
        }
        match event {
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                if matches!(self.drag, Drag::None) {
                    self.poly_mods(self.mods.alt_key());
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                crate::lat::input();
                self.mouse = [position.x as f32, position.y as f32];
                if let Some(Src::Mouse(b)) = self.drag_src {
                    let p = self.mouse_pointer(b);
                    self.pointer_move(p);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => {
                    // Alt + click picks a colour; that is not a tap on Alt.
                    self.alt_tap = false;
                    if self.drag_src.is_none() && self.canvas_hit(self.mouse[0], self.mouse[1]) {
                        let p = self.mouse_pointer(*button);
                        self.pointer_down(p);
                    }
                }
                ElementState::Released => {
                    if self.drag_src == Some(Src::Mouse(*button)) {
                        let p = self.mouse_pointer(*button);
                        self.pointer_up(p);
                    }
                }
            },
            WindowEvent::MouseWheel { delta, .. } => {
                if !self.canvas_hit(self.mouse[0], self.mouse[1]) {
                    return;
                }
                let ppp = self.ppp();
                self.split_follow(egui::pos2(self.mouse[0] / ppp, self.mouse[1] / ppp));
                if self.home || !matches!(self.drag, Drag::None) {
                    return;
                }
                match delta {
                    // Mouse wheel notches: eased zoom toward the pointer. Notches that come
                    // quickly stack onto the goal, so a fast spin zooms far but stays smooth.
                    MouseScrollDelta::LineDelta(_, y) => {
                        let at = self.mouse;
                        let z = self.goal_zoom() * 1.2f32.powf(*y);
                        self.animate_zoom(z, at);
                    }
                    // Touchpads already send smooth deltas: follow them directly.
                    MouseScrollDelta::PixelDelta(d) => {
                        self.finish_view_anim();
                        if self.mods.control_key() {
                            let at = self.mouse;
                            self.zoom_at((d.y as f32 * 0.004).exp(), at);
                            self.show_osd(zoom_label(self.view.zoom));
                        } else {
                            self.view.pan[0] += d.x as f32;
                            self.view.pan[1] += d.y as f32;
                        }
                    }
                }
                self.window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let down = event.state == ElementState::Pressed;
                // Keyboard access to menus and areas, as in Visual Studio: a tap on Alt or
                // F10 goes to the menu bar, Alt+letter opens a menu, F6 moves between areas.
                let plain_alt = self.mods.alt_key() && !self.mods.control_key() && !self.mods.shift_key();
                // While a key is being bound in the preferences, every key goes to that.
                let menu_keys = self.key_capture.is_none();
                match &event.logical_key {
                    _ if !menu_keys => {}
                    Key::Named(NamedKey::Alt) => {
                        if down && !event.repeat {
                            self.alt_tap = !self.mods.control_key() && !self.mods.shift_key();
                        } else if !down && std::mem::take(&mut self.alt_tap) {
                            self.keyboard_menu(None);
                        }
                        return;
                    }
                    Key::Named(NamedKey::F10) if down && !event.repeat && !self.mods.shift_key() && !self.mods.control_key() => {
                        self.alt_tap = false;
                        self.keyboard_menu(None);
                        return;
                    }
                    Key::Named(NamedKey::F6) if down && !self.mods.control_key() => {
                        self.alt_tap = false;
                        self.cycle_area(self.mods.shift_key());
                        return;
                    }
                    Key::Character(c) if down && plain_alt && !event.repeat => {
                        self.alt_tap = false;
                        if let Some(ch) = c.chars().next().filter(|ch| ch.is_ascii_alphabetic()) {
                            if self.keyboard_menu(Some(ch)) {
                                return;
                            }
                        }
                    }
                    _ if down => self.alt_tap = false,
                    _ => {}
                }
                match &event.logical_key {
                    Key::Named(NamedKey::Space) => self.space = down,
                    Key::Character(c) if c.eq_ignore_ascii_case("r") && !self.mods.control_key() && !self.mods.shift_key() => {
                        if !self.ctx.egui_wants_keyboard_input() {
                            self.rkey = down;
                        }
                    }
                    _ => {}
                }
                if down && !self.ctx.egui_wants_keyboard_input() {
                    let key = Self::shortcut_key(event, self.mods);
                    self.shortcut_with(&key.0, event.repeat, key.1);
                }
            }
            // Windows switched between light and dark (WM_SETTINGCHANGE, no polling).
            WindowEvent::ThemeChanged(t) => {
                if !self.settings.has("theme") {
                    crate::theme::set_light(&self.ctx, *t == winit::window::Theme::Light);
                    self.window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => {
                self.space = false;
                self.alt_tap = false;
                self.rkey = false;
            }
            WindowEvent::DroppedFile(path) => {
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if matches!(ext.as_str(), "fude" | "psd" | "ora" | "kra") {
                    self.actions.push(Action::OpenPath(path.clone()));
                } else {
                    self.place_image(path.clone());
                }
            }
            _ => {}
        }
    }

    /// The key as the keymap names it, None for keys that cannot be bound.
    fn key_name(key: &Key) -> Option<String> {
        Some(match key {
            Key::Character(c) => c.to_string(),
            Key::Named(n) => match n {
                NamedKey::Delete => "Delete".into(),
                NamedKey::Backspace => "Backspace".into(),
                NamedKey::Tab => "Tab".into(),
                NamedKey::Insert => "Insert".into(),
                NamedKey::Home => "Home".into(),
                NamedKey::End => "End".into(),
                NamedKey::PageUp => "PageUp".into(),
                NamedKey::PageDown => "PageDown".into(),
                NamedKey::F1 => "F1".into(),
                NamedKey::F2 => "F2".into(),
                NamedKey::F3 => "F3".into(),
                NamedKey::F4 => "F4".into(),
                NamedKey::F5 => "F5".into(),
                NamedKey::F6 => "F6".into(),
                NamedKey::F7 => "F7".into(),
                NamedKey::F8 => "F8".into(),
                NamedKey::F9 => "F9".into(),
                NamedKey::F10 => "F10".into(),
                NamedKey::F11 => "F11".into(),
                NamedKey::F12 => "F12".into(),
                NamedKey::ArrowLeft => "Left".into(),
                NamedKey::ArrowRight => "Right".into(),
                NamedKey::ArrowUp => "Up".into(),
                NamedKey::ArrowDown => "Down".into(),
                NamedKey::Enter => "Enter".into(),
                _ => return None,
            },
            _ => return None,
        })
    }

    fn set_opacity(&mut self, v: f32) {
        if self.tone_exposure(v) {
            return;
        }
        self.current_brush_mut().opacity = v;
        self.say(format!("Opacity {}%", (v * 100.0).round() as i32));
    }

    /// The next layer up or down the layer list, as shown: rows inside folded groups are skipped.
    fn step_layer(&mut self, up: bool) {
        let n = self.canvas.layers.len();
        let mut folded = vec![false; n];
        for i in (0..n).rev() {
            let p = self.canvas.layers[i].parent;
            if let Some(j) = self.canvas.index_of(p).filter(|&j| p != 0 && j > i) {
                folded[i] = folded[j] || !self.canvas.layers[j].open;
            }
        }
        let a = self.canvas.active;
        let next = if up { (a + 1..n).find(|&i| !folded[i]) } else { (0..a).rev().find(|&i| !folded[i]) };
        if let Some(i) = next {
            self.canvas.active = i;
            self.canvas.edit_mask = false;
        }
    }

    /// Runs a keymap command.
    pub fn run_command(&mut self, t: crate::keys::Target) {
        use crate::keys::Target;
        match t {
            Target::Act(a) => self.actions.push(a),
            Target::Tool(tool) => {
                // The key again picks the next of dodge, burn and sponge.
                if tool == Tool::Tone && self.tool == Tool::Tone {
                    self.tone.next();
                    self.say(self.tone.label());
                }
                // The lasso key again switches between freehand and polygon.
                self.tool = match (tool, self.tool) {
                    (Tool::Lasso, Tool::Lasso) => Tool::PolyLasso,
                    (Tool::Lasso, Tool::PolyLasso) => Tool::Lasso,
                    _ => tool,
                };
                if !matches!(self.tool, Tool::Lasso | Tool::PolyLasso) {
                    self.poly = None;
                }
            }
            Target::SwapColors => {
                std::mem::swap(&mut self.color, &mut self.bg);
                let c = self.color;
                self.set_color(c);
            }
            Target::ResetColors => {
                self.set_color([0.0, 0.0, 0.0]);
                self.bg = [1.0, 1.0, 1.0];
            }
        }
    }

    /// The key a shortcut is named after, and whether it came through AltGr. Keys are
    /// named without Shift (Shift+[ is "Shift+[", not "{"), except for characters typed
    /// with AltGr (Ctrl+Alt on Windows), which count as the character alone: on a German
    /// keyboard AltGr+8 is "[" and resizes the brush.
    fn shortcut_key(event: &winit::event::KeyEvent, mods: winit::keyboard::ModifiersState) -> (Key, bool) {
        use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
        let bare = event.key_without_modifiers();
        match (&event.logical_key, &bare) {
            (Key::Character(typed), Key::Character(plain)) if mods.control_key() && mods.alt_key() && typed.to_lowercase() != plain.to_lowercase() => (event.logical_key.clone(), true),
            (Key::Character(_), Key::Character(_)) => (bare, false),
            _ => (event.logical_key.clone(), false),
        }
    }

    fn shortcut(&mut self, key: &Key, repeat: bool) {
        self.shortcut_with(key, repeat, false);
    }

    fn shortcut_with(&mut self, key: &Key, repeat: bool, altgr: bool) {
        let ctrl = self.mods.control_key() && !altgr;
        let shift = self.mods.shift_key();
        let alt = self.mods.alt_key() && !altgr;
        // Waiting for a key in the preferences: this press becomes the binding.
        if let Some(i) = self.key_capture {
            if let Key::Named(NamedKey::Escape) = key {
                self.key_capture = None;
            } else if let Some(k) = Self::key_name(key) {
                let combo = crate::keys::combo(ctrl, shift, alt, &k);
                if crate::keys::RESERVED.contains(&combo.as_str()) {
                    self.say(format!("{combo} is kept for panning, turning the view and moving between areas"));
                } else if let Some(lost) = self.keymap.assign(i, combo.clone(), &mut self.settings) {
                    self.say(format!("{combo} was taken from \"{lost}\""));
                }
                self.key_capture = None;
                if self.persist {
                    self.settings.save();
                }
            }
            self.window.request_redraw();
            return;
        }
        if matches!(self.dialog, Dialog::None) && !repeat && (self.poly_key(key) || self.vec_key(key)) {
            return;
        }
        if let Some(k) = Self::key_name(key) {
            let combo = crate::keys::combo(ctrl, shift, alt, &k);
            if let Some(t) = self.keymap.find(&combo).map(|c| c.target.clone()) {
                let is_tool = matches!(t, crate::keys::Target::Tool(_) | crate::keys::Target::SwapColors | crate::keys::Target::ResetColors);
                if !(repeat && (is_tool || matches!(t, crate::keys::Target::Act(Action::ToggleUi | Action::FlipView)))) {
                    self.run_command(t);
                }
                self.window.request_redraw();
                return;
            }
        }
        let a = match key {
            Key::Named(NamedKey::Enter) if matches!(self.dialog, Dialog::Text { .. }) && !repeat => None,
            Key::Named(NamedKey::Enter) if self.canvas.xform.is_some() && !repeat => Some(Action::TransformApply),
            Key::Named(NamedKey::Escape) => {
                let ui_focus = self.ctx.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(&self.ctx);
                if !matches!(self.dialog, Dialog::None) {
                    // The dialog's own Cancel takes Esc.
                } else if ui_focus {
                    // Esc closes the open menu or leaves the focused control, nothing else.
                    self.ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                } else if self.focus_mode {
                    self.actions.push(Action::FocusMode);
                } else if self.palette.is_some() {
                    self.palette = None;
                } else if self.canvas.xform.is_some() && matches!(self.drag, Drag::None | Drag::Xform { .. }) {
                    self.drag = Drag::None;
                    self.drag_src = None;
                    self.actions.push(Action::TransformCancel);
                } else if self.canvas.smudging() {
                    // A smudge has already changed the layer: finish it so it can be undone.
                    let label = self.canvas.smudge_label();
                    self.canvas.end_stroke(&mut self.gpu, label);
                    self.drag = Drag::None;
                    self.drag_src = None;
                } else if !matches!(self.drag, Drag::None) {
                    self.vec_cancel();
                    self.canvas.cancel_gradient();
                    self.canvas.cancel_stroke();
                    self.canvas.move_offset = None;
                    self.canvas.mark_all_dirty();
                    self.drag = Drag::None;
                    self.drag_src = None;
                } else if self.canvas.sel.is_some() {
                    self.canvas.deselect(&self.gpu);
                }
                None
            }
            _ => None,
        };
        if let Some(a) = a {
            self.actions.push(a);
        }
        self.window.request_redraw();
    }

    // ---------- actions ----------

    pub fn run_actions(&mut self) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            self.run_action(a);
            self.lapse_poll();
        }
    }

    fn run_action(&mut self, a: Action) {
        self.last_busy = Instant::now();
        if self.canvas.stroke_active() && !matches!(a, Action::ToggleUi | Action::FlipView) {
            return;
        }
        self.play_yields_to(&a);
        // The start screen has no document: only what leads to one, or out.
        if self.home
            && !matches!(
                a,
                Action::New | Action::NewConfirmed | Action::Open | Action::OpenConfirmed | Action::OpenPath(_) | Action::Quit | Action::RestoreRecovery | Action::DiscardRecovery | Action::Preferences
                    | Action::CommandPalette | Action::Theme(_) | Action::Shortcuts | Action::About | Action::FocusMode
                    | Action::Color(crate::color::Cmd::PickFile)
            )
        {
            return;
        }
        // A shape being changed is one step of its own before anything else happens.
        if matches!(self.drag, Drag::Vector(_)) {
            return;
        }
        self.vec_settle("Shape settings");
        // A running transform: undo throws it away, view changes leave it alone,
        // everything else commits it first.
        if self.canvas.xform.is_some() {
            match a {
                Action::Undo | Action::TransformCancel => {
                    self.canvas.cancel_transform();
                    self.say("Transform cancelled");
                    return;
                }
                Action::Transform | Action::TransformApply => {
                    self.canvas.apply_transform(&mut self.gpu);
                    self.say("Transformed");
                    return;
                }
                Action::Fit
                | Action::ActualSize
                | Action::ZoomIn
                | Action::ZoomOut
                | Action::ResetRotation
                | Action::RotateBy(_)
                | Action::FlipView
                | Action::SplitView
                | Action::ToggleUi
                | Action::ToggleGrid
                | Action::ToggleGuides
                | Action::ToggleRulers
                | Action::ToggleNavigator
                | Action::OpenReference
                | Action::Perspective(_)
                | Action::AddAssist(_)
                | Action::ClearAssists
                | Action::TileMode
                | Action::CommandPalette
                | Action::Theme(_)
                | Action::ToggleDock
                | Action::Shortcuts
                | Action::About
                | Action::FocusMode
                | Action::Workspace(_)
                | Action::SaveWorkspaceDialog
                | Action::DeleteWorkspace(_)
                | Action::Preferences => {}
                _ => self.canvas.apply_transform(&mut self.gpu),
            }
        }
        // Another action while liquify is open keeps the warp so far.
        if self.liquify.is_some()
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView | Action::BrushSize(_) | Action::Liquify)
        {
            self.liquify_done(true);
        }
        // The picture changes under a fill that is being worked out: drop it.
        if matches!(self.dialog, Dialog::ContentFill(_))
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView | Action::ToggleUi)
        {
            self.dialog = Dialog::None;
        }
        // Another dialog or layer action takes over: keep the adjustment edited so far.
        if self.adj_old.is_some()
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView)
        {
            self.filter_done(Some("Adjustment settings"));
            self.dialog = Dialog::None;
        }
        if (self.style_old.is_some() || self.fill_old.is_some())
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView)
        {
            self.style_done(true);
            self.fill_done(true);
        }
        // Quick mask: the film is the only thing being edited; filters would change the
        // layer behind it, limited by a selection that is half visible.
        if self.canvas.qm_on
            && matches!(
                a,
                Action::Filter(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Cut
                    | Action::Transform
                    | Action::FlipLayerH
                    | Action::FlipLayerV
            )
        {
            self.say("Quick mask only paints the selection. Q goes back to the layer");
            return;
        }
        // A group has no pixels of its own to change.
        if self.canvas.active_is_group()
            && matches!(
                a,
                Action::Transform
                    | Action::Copy
                    | Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::FlipLayerH
                    | Action::FlipLayerV
                    | Action::ToggleClip
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::AddMask
                    | Action::ApplyMask
                    | Action::InvertMask
            )
        {
            self.say(GROUP_NO_PIXELS);
            return;
        }
        if self.canvas.active_computed()
            && matches!(
                a,
                Action::Transform
                    | Action::Copy
                    | Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::FlipLayerH
                    | Action::FlipLayerV
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ApplyMask
            )
        {
            self.say(self.no_pixels_msg());
            return;
        }
        if self.canvas.active_source().is_some()
            && (!self.canvas.painting_mask() || matches!(a, Action::ApplyMask | Action::Cut))
            && matches!(
                a,
                Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ApplyMask
            )
        {
            self.say(crate::source::LOCKED);
            return;
        }
        // Filters and colour changes work on pixels, not on a mask being painted.
        if self.canvas.painting_mask()
            && matches!(a, Action::Filter(_) | Action::Liquify | Action::Invert | Action::Desaturate | Action::LevelsDialog | Action::CurvesDialog | Action::Tint(_) | Action::FillFg | Action::FillBg)
        {
            self.say("Switch from the mask to the layer pixels first (click the layer thumbnail)");
            return;
        }
        match a {
            Action::Transform if self.canvas.active_vector().is_some() => {
                if self.canvas.begin_vector_transform(&mut self.gpu) {
                    self.say(TRANSFORM_HELP);
                } else {
                    self.say("Nothing to transform on this layer");
                }
            }
            Action::Transform if self.canvas.active_source().is_some() => self.grab_file(),
            Action::Time(t) => self.time_act(t),
            Action::Transform => {
                if self.canvas.begin_transform(&mut self.gpu) {
                    self.say(TRANSFORM_HELP);
                } else if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                } else {
                    self.say("Nothing to transform on this layer");
                }
            }
            Action::TransformApply | Action::TransformCancel => {}
            Action::Copy => self.copy(false, false),
            Action::CopyMerged => self.copy(true, false),
            Action::Cut => self.copy(false, true),
            Action::Paste => self.paste(),
            Action::ImageSizeDialog => self.dialog = Dialog::ImageSize { w: self.canvas.w, h: self.canvas.h, keep: true },
            Action::CanvasSizeDialog => self.dialog = Dialog::CanvasSize { w: self.canvas.w, h: self.canvas.h, anchor: 4 },
            Action::ResizeImage { w, h } => {
                self.canvas.resize(&mut self.gpu, w, h, None, "Image size");
                self.fit_view();
                self.say(format!("Image is now {w} x {h} px"));
            }
            Action::ResizeCanvas { w, h, dx, dy } => {
                self.canvas.resize(&mut self.gpu, w, h, Some([dx, dy]), "Canvas size");
                self.fit_view();
                self.say(format!("Canvas is now {w} x {h} px"));
            }
            Action::SelModifyDialog(kind) => {
                if self.canvas.sel.is_some() {
                    self.dialog = Dialog::SelModify { kind, r: if kind == 2 { 8.0 } else { 4.0 } };
                } else {
                    self.say("Nothing is selected");
                }
            }
            Action::ColourRange => self.open_colour_range(),
            Action::ContentFill => self.open_content_fill(),
            Action::ModifySel { r, soft } => self.modify_selection(r, soft),
            Action::CropToSelection => match self.canvas.sel.as_ref().map(|s| s.bounds) {
                Some(r) if !r.is_empty() => {
                    self.canvas.resize(&mut self.gpu, r.w(), r.h(), Some([-r.x0, -r.y0]), "Crop");
                    self.fit_view();
                    self.say(format!("Cropped to {} x {} px", r.w(), r.h()));
                }
                _ => self.say("Select the area to crop to first"),
            },
            Action::Blend(m) => self.set_layer_blend(m),
            Action::BlendStep(next) => self.step_layer_blend(next),
            Action::ToggleClip => {
                if self.canvas.active == 0 {
                    self.say("The bottom layer has nothing below to clip to");
                } else {
                    self.canvas.toggle_clip();
                    let on = self.canvas.layers[self.canvas.active].clip;
                    self.say(if on { "Clipped to the layer below" } else { "Clipping released" });
                }
            }
            Action::New => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::New };
                } else {
                    self.run_action(Action::NewConfirmed);
                }
            }
            Action::Color(c) => self.color_cmd(c),
            Action::NewConfirmed => self.dialog = Dialog::NewDoc { w: self.canvas.w, h: self.canvas.h, bg: 0, depth: Depth::U8, prof: Box::new(crate::color::Picker::new(&None, false)) },
            Action::Open => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Open };
                } else {
                    self.run_action(Action::OpenConfirmed);
                }
            }
            Action::OpenConfirmed => {
                let file = rfd::FileDialog::new()
                    .add_filter("Images", &["fude", "psd", "ora", "kra", "png", "jpg", "jpeg", "tif", "tiff", "webp"])
                    .add_filter("Fude", &["fude"])
                    .add_filter("Photoshop", &["psd"])
                    .add_filter("OpenRaster", &["ora"])
                    .add_filter("Krita", &["kra"])
                    .pick_file();
                if let Some(p) = file {
                    self.open_path(p);
                }
            }
            Action::OpenPath(p) => {
                if self.is_dirty() {
                    self.pending_open = Some(p);
                    self.dialog = Dialog::Confirm { after: After::OpenPath };
                } else {
                    self.open_path(p);
                }
            }
            Action::Save => match self.path.clone() {
                Some(p) => self.save_to(p, false),
                None => self.run_action(Action::SaveAs),
            },
            Action::SaveAs => {
                let name = self.path.as_deref().map(io::file_stem).unwrap_or_else(|| "Untitled".into());
                if let Some(p) = rfd::FileDialog::new().add_filter("Fude", &["fude"]).set_file_name(format!("{name}.fude")).save_file() {
                    let p = io::ensure_ext(p, "fude");
                    self.path = Some(p.clone());
                    self.save_to(p, false);
                }
            }
            Action::ExportPng | Action::ExportJpeg | Action::ExportPsd | Action::ExportOra | Action::ExportTiff | Action::ExportWebp => {
                let Some((_, _, label, ext)) = EXPORTS.into_iter().find(|e| e.0 == a) else { return };
                let name = self.path.as_deref().map(io::file_stem).unwrap_or_else(|| "Untitled".into());
                if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file() {
                    self.export(io::ensure_ext(p, ext), ext);
                }
            }
            Action::ExportFrames => self.export_dialog(),
            Action::LapseRecord | Action::LapseExport | Action::LapseDelete => self.lapse_action(&a),
            Action::OpenReference => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Images", &io::IMAGE_EXTS).pick_file() {
                    self.open_reference(&p);
                }
            }
            Action::PlaceImage => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Images", &io::IMAGE_EXTS).pick_file() {
                    self.place_image(p);
                }
            }
            Action::Undo => match self.canvas.undo(&self.gpu) {
                Some(l) => self.say(format!("Undo: {l}")),
                None => self.say("Nothing to undo"),
            },
            Action::Redo => match self.canvas.redo(&self.gpu) {
                Some(l) => self.say(format!("Redo: {l}")),
                None => self.say("Nothing to redo"),
            },
            Action::NewLayer => self.canvas.add_layer(&self.gpu),
            Action::DuplicateLayer => self.canvas.duplicate_layer(&self.gpu),
            Action::DeleteLayer => self.canvas.delete_layer(),
            Action::MergeDown => {
                let group = self.canvas.active_is_group();
                match self.canvas.merge_down(&mut self.gpu) {
                    Ok(()) => self.say(if group { "Group flattened into one layer" } else { "Merged down" }),
                    Err(e) => self.say(e),
                }
            }
            Action::GroupLayer => {
                if self.canvas.group_layer(&self.gpu) {
                    self.say("Grouped. Ctrl+Shift+G ungroups");
                }
            }
            Action::Ungroup => {
                if !self.canvas.ungroup() {
                    self.say("Pick a group to ungroup");
                }
            }
            Action::MoveLayerUp => self.canvas.move_up(),
            Action::MoveLayerDown => self.canvas.move_down(),
            Action::Reorient(how) => {
                let label = match how {
                    1 => "Rotate 90° right",
                    2 => "Rotate 180°",
                    3 => "Rotate 90° left",
                    4 => "Flip image horizontally",
                    _ => "Flip image vertically",
                };
                self.canvas.reorient(&mut self.gpu, how, label);
                if how == 1 || how == 3 {
                    self.fit_view();
                }
                self.say(label);
            }
            Action::SelectLayerPixels => {
                let i = self.canvas.active;
                if self.canvas.active_no_pixels() {
                    self.say(self.no_pixels_msg());
                } else {
                    let mask = self.canvas.alpha_mask(&self.gpu, i);
                    let mode = self.sel_mode_now();
                    self.set_selection_mask(mask, mode);
                    if self.canvas.sel.is_none() {
                        self.say("The layer is empty");
                    }
                }
            }
            Action::MergeVisible | Action::FlattenImage if (0..self.canvas.layers.len()).any(|i| self.canvas.layers[i].track.is_some() && (a == Action::FlattenImage || self.canvas.shows(i))) => self.say(crate::anim::ONE_FRAME),
            Action::MergeVisible => {
                if self.canvas.merge_visible(&mut self.gpu) {
                    self.say("Visible layers merged");
                } else {
                    self.say("Fewer than two visible layers");
                }
            }
            Action::FlattenImage => {
                if self.canvas.flatten_image(&mut self.gpu) {
                    self.say("Flattened into one layer");
                }
            }
            Action::Liquify => {
                if self.liquify.is_some() {
                    return;
                }
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    return;
                }
                let field = liquify::Field::new(self.canvas.w, self.canvas.h);
                let size = (self.brush.size * 3.0).clamp(40.0, 400.0).round();
                self.liquify = Some(Box::new(LiquifySession { field, mode: liquify::Mode::Push, size, strength: 0.5, last: None, at: Instant::now(), buf: Vec::new() }));
                self.liquify_upload(None);
                self.dialog = Dialog::Liquify;
            }
            Action::NewAdjust(k) => {
                let adj = crate::adjust::Adjust::new(k as usize, self.color, self.bg);
                self.canvas.add_adjust(&self.gpu, adj);
                self.edit_adjust();
            }
            Action::EditAdjust => self.edit_adjust(),
            Action::PlaceFile | Action::OpenFile | Action::ReloadFile | Action::RelinkFile => self.file_action(&a),
            Action::NewFill(_) | Action::EditFill | Action::DefinePattern | Action::RasterizeLayer => self.fill_action(&a),
            Action::Tint(k) => {
                self.dialog = Dialog::Tint(crate::adjust::Adjust::new(k as usize, self.color, self.bg));
                self.update_filter_preview();
            }
            Action::StyleDialog | Action::CopyStyle | Action::PasteStyle | Action::ClearStyle | Action::ToggleStyle | Action::RasterizeStyle => self.style_action(&a),
            Action::LevelsDialog => {
                let hist = raster::histogram(&self.canvas.read_layer(&self.gpu, self.canvas.active));
                self.dialog = Dialog::Levels { v: [0.0, 255.0, 1.0, 0.0, 255.0], hist };
                self.update_filter_preview();
            }
            Action::CurvesDialog => {
                let hist = raster::histogram(&self.canvas.read_layer(&self.gpu, self.canvas.active));
                let line = vec![[0.0, 0.0], [1.0, 1.0]];
                self.dialog = Dialog::Curves { pts: [line.clone(), line.clone(), line.clone(), line], ch: 0, drag: None, hist };
                self.update_filter_preview();
            }
            Action::ClearLayer => self.canvas.clear_layer(&mut self.gpu),
            Action::FillFg => {
                let style = StrokeStyle::plain(self.color, 1.0, false);
                self.canvas.apply_full(&mut self.gpu, style, "Fill");
            }
            Action::FillBg => {
                let style = StrokeStyle::plain(self.bg, 1.0, false);
                self.canvas.apply_full(&mut self.gpu, style, "Fill with background");
            }
            Action::StepLayer(up) => self.step_layer(up),
            Action::BrushSize(up) if self.liquify.is_some() => {
                if let Some(l) = self.liquify.as_mut() {
                    l.size = if up { (l.size * 1.15).min(1500.0) } else { (l.size / 1.15).max(4.0) }.round();
                }
            }
            Action::BrushSize(up) => {
                let b = self.current_brush_mut();
                b.size = if up { (b.size * 1.15).min(2000.0) } else { (b.size / 1.15).max(1.0) };
            }
            Action::BrushHardness(up) => {
                let b = self.current_brush_mut();
                b.hardness = (b.hardness + if up { 0.1 } else { -0.1 }).clamp(0.0, 1.0);
            }
            Action::Opacity(n) => self.set_opacity(n as f32 / 10.0),
            Action::OpacityStep(up) => {
                let v = if self.tool == Tool::Tone { self.tone.exposure } else { self.current_brush().opacity };
                self.set_opacity(((v * 10.0).round() + if up { 1.0 } else { -1.0 }).clamp(1.0, 10.0) / 10.0);
            }
            Action::SelectAll => {
                let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                let mask = vec![255u8; (self.canvas.w * self.canvas.h) as usize];
                self.canvas.select(&self.gpu, mask, vec![vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]], "Select all");
            }
            Action::Deselect => self.canvas.deselect(&self.gpu),
            Action::QuickMask => {
                if self.canvas.qm_on {
                    self.canvas.quick_mask_off(&self.gpu);
                } else {
                    self.poly = None;
                    self.canvas.quick_mask_on(&self.gpu);
                    self.say("Quick mask: paint black to take away, white to add, Q to go back");
                }
            }
            Action::RadialSym => self.sym_radial = !self.sym_radial,
            Action::SplitView => self.toggle_split(),
            Action::SymCenter => self.sym_pick = !self.sym_pick,
            Action::InvertSel => {
                let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                let (mask, mut outlines) = match &self.canvas.sel {
                    Some(s) => (s.mask.iter().map(|v| 255 - v).collect(), s.outlines.clone()),
                    None => (vec![255u8; (self.canvas.w * self.canvas.h) as usize], Vec::new()),
                };
                outlines.push(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
                self.canvas.select(&self.gpu, mask, outlines, "Invert selection");
            }
            Action::Filter(kind) => {
                let (a, b, c) = match kind {
                    FilterKind::Blur => (4.0, 0.0, 0.0),
                    FilterKind::Posterize => (6.0, 0.0, 0.0),
                    FilterKind::Sharpen => (0.5, 0.0, 0.0),
                    // Angle in degrees, distance in px.
                    FilterKind::MotionBlur => (0.0, 20.0, 0.0),
                    // Amount in %, 1 = grey noise, seed.
                    FilterKind::Noise => (15.0, 1.0, (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1) % 997) as f32 + 1.0),
                    // Radius px, amount %, threshold (0..255).
                    FilterKind::Unsharp => (2.0, 100.0, 0.0),
                    FilterKind::Pixelate => (8.0, 0.0, 0.0),
                    // Preset index, reversed (1).
                    FilterKind::GradientMap => (0.0, 0.0, 0.0),
                    _ => (0.0, 0.0, 0.0),
                };
                self.dialog = Dialog::Filter { kind, a, b, c };
                self.update_filter_preview();
            }
            Action::Invert => self.canvas.apply_filter(&mut self.gpu, Filter::Invert, "Invert"),
            Action::Desaturate => self.canvas.apply_filter(&mut self.gpu, Filter::Desaturate, "Desaturate"),
            Action::FlipLayerH | Action::FlipLayerV if self.canvas.active_source().is_some() => self.canvas.flip_source(&mut self.gpu, matches!(a, Action::FlipLayerH)),
            Action::FlipLayerH => self.canvas.apply_filter(&mut self.gpu, Filter::FlipH, "Flip layer"),
            Action::FlipLayerV => self.canvas.apply_filter(&mut self.gpu, Filter::FlipV, "Flip layer"),
            Action::Fit => self.animate_fit(),
            Action::ActualSize => {
                let c = self.area_center();
                self.animate_zoom(1.0, c);
            }
            Action::ZoomIn | Action::ZoomOut => {
                let c = self.area_center();
                let z = next_zoom(self.goal_zoom(), a == Action::ZoomIn);
                self.animate_zoom(z, c);
            }
            Action::ResetRotation => {
                let r = self.goal_rot();
                self.animate_rotation(r - wrap_pi(r));
            }
            Action::RotateBy(deg) => {
                let r = self.goal_rot() + deg.to_radians();
                self.animate_rotation(r);
            }
            Action::FlipView => {
                self.finish_view_anim();
                let doc = self.doc_size();
                let c = self.area_center();
                let d = self.view.screen_to_doc(c, doc);
                self.view.flip = !self.view.flip;
                self.view.pin(d, c, doc);
                self.show_osd(if self.view.flip { "Mirrored".into() } else { "Not mirrored".into() });
            }
            Action::CommandPalette => {
                self.ui.cmd = if self.ui.cmd.is_some() { None } else { Some(Default::default()) };
            }
            Action::Theme(pick) => {
                match pick {
                    Some(light) => self.settings.set("theme", light as u8),
                    None => self.settings.remove("theme"),
                }
                let light = pick.unwrap_or_else(|| self.window.theme() == Some(winit::window::Theme::Light));
                crate::theme::set_light(&self.ctx, light);
                if self.persist {
                    self.settings.save();
                }
            }
            Action::ToggleDock => {
                self.ui.dock.hidden = !self.ui.dock.hidden;
                if self.persist {
                    self.save_settings();
                }
            }
            Action::Shortcuts => self.dialog = Dialog::Shortcuts,
            Action::FocusMode => {
                self.focus_mode = !self.focus_mode;
                self.ui_hidden = self.focus_mode;
                // Real full screen only in a normal run: the self test keeps its window where it is.
                if self.persist {
                    let fs = self.focus_mode.then_some(winit::window::Fullscreen::Borderless(None));
                    self.window.set_fullscreen(fs);
                }
                if self.focus_mode {
                    self.show_osd("Focus: F11 or Esc brings everything back".into());
                }
            }
            Action::Workspace(name) => {
                if let Some(d) = crate::ui::Dock::workspace(&self.settings, &name) {
                    let w = self.ui.dock.width;
                    self.ui.dock = d;
                    self.ui.dock.width = w;
                    self.settings.set("workspace", &name);
                    self.say(format!("Workspace \"{name}\""));
                    if self.persist {
                        self.save_settings();
                    }
                }
            }
            Action::SaveWorkspaceDialog => {
                let name = self.settings.text("workspace").to_string();
                let name = if crate::ui::Dock::is_builtin(&name) || name.is_empty() { "My workspace".to_string() } else { name };
                self.dialog = Dialog::SaveWorkspace { name };
            }
            Action::DeleteWorkspace(name) => {
                crate::ui::Dock::delete_workspace(&mut self.settings, &name);
                if self.persist {
                    self.settings.save();
                }
            }
            Action::About => self.dialog = Dialog::About,
            Action::ToggleUi => {
                self.ui_hidden = !self.ui_hidden;
                if self.ui_hidden {
                    self.show_osd("Tab brings the panels back".into());
                }
            }
            Action::Close => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Close };
                } else {
                    self.go_home();
                }
            }
            Action::Quit => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Quit };
                } else {
                    self.exit = true;
                }
            }
            Action::RestoreRecovery => {
                let p = settings::recovery_path();
                match io::load_fude_ext(&p).and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                    Ok((mut doc, ext)) => {
                        crate::files::find_files(&mut doc, &p);
                        self.load_doc(doc);
                        self.load_guides_chunk(&ext);
                        self.path = None;
                        self.saved_revision = u64::MAX;
                        self.say("Recovered your unsaved work. Save it to keep it.");
                    }
                    Err(e) => self.say(format!("Recovery failed: {e}")),
                }
                self.dialog = Dialog::None;
            }
            Action::DiscardRecovery => {
                let _ = std::fs::remove_file(settings::recovery_path());
                self.dialog = Dialog::None;
            }
            Action::Preferences => self.dialog = Dialog::Preferences { tab: 0 },
            Action::AddMask => {
                if self.canvas.add_mask(&self.gpu) {
                    self.say("Mask added: black hides, white shows. Click the layer thumbnail to paint pixels again");
                } else {
                    self.say("This layer already has a mask");
                }
            }
            Action::DeleteMask => {
                if self.canvas.delete_mask() {
                    self.say("Mask deleted");
                }
            }
            Action::ApplyMask => {
                if self.canvas.apply_layer_mask(&mut self.gpu) {
                    self.say("Mask applied to the pixels");
                } else {
                    self.say("This layer has no mask to apply");
                }
            }
            Action::InvertMask => {
                if self.canvas.invert_mask(&self.gpu) {
                    self.say("Mask inverted");
                }
            }
            Action::EditMask(on) => {
                let has = self.canvas.mask_index().is_some_and(|i| self.canvas.layers[i].mask.is_some());
                self.canvas.edit_mask = on && has;
            }
            Action::ToggleGrid => self.show_grid = !self.show_grid,
            Action::ToggleGuides => self.show_guides = !self.show_guides,
            Action::ToggleRulers => {
                self.show_rulers = !self.show_rulers;
                if self.persist {
                    self.save_settings();
                }
            }
            Action::ToggleNavigator => {
                self.show_navigator = !self.show_navigator;
                if self.persist {
                    self.save_settings();
                }
            }
            Action::ClearGuides => {
                self.guides.clear();
                self.say("Guides cleared");
            }
            Action::AddAssist(k) => self.assist_add(k),
            Action::ClearAssists => self.assist_clear(),
            Action::TileMode => {
                self.canvas.wrap = !self.canvas.wrap;
                self.say(if self.canvas.wrap { "Tile mode: the picture repeats, strokes wrap over the edges" } else { "Tile mode off" });
            }
            Action::Perspective(n) => {
                let n = n.min(3);
                if n != self.persp {
                    let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                    let horizon = h * 0.4;
                    self.vps = match n {
                        1 => [[w * 0.5, horizon], [0.0; 2], [0.0; 2]],
                        2 => [[-w * 0.25, horizon], [w * 1.25, horizon], [0.0; 2]],
                        _ => [[-w * 0.25, horizon], [w * 1.25, horizon], [w * 0.5, h * 2.2]],
                    };
                }
                self.persp = n;
                if n > 0 {
                    self.say("Drag the vanishing points. Strokes follow the nearest guide line while Snap is on");
                }
            }
            Action::DefineTip | Action::DefineTexture => {
                let tip = a == Action::DefineTip;
                if self.canvas.sel.is_none() {
                    self.say("Select the part of the picture to use first");
                } else if let Some((r, px)) = self.canvas.copy_straight(&mut self.gpu, true) {
                    match crate::tips::save_from_pixels(&px, r.w(), r.h(), tip) {
                        Ok(name) => {
                            let b = self.current_brush_mut();
                            if tip {
                                b.tip = brush::TIP_IMAGE;
                                b.tip_file = name;
                            } else {
                                b.texture = brush::TEX_IMAGE;
                                b.texture_file = name;
                                if b.grain < 0.3 {
                                    b.grain = 0.6;
                                }
                            }
                            self.say(if tip { "The selection is now the brush tip" } else { "The selection is now the paper texture" });
                        }
                        Err(e) => self.say(format!("Could not save it: {e}")),
                    }
                } else {
                    self.say("The selection is empty");
                }
            }
            Action::SavePalette => {
                if self.recent.is_empty() {
                    self.say("Paint with a few colours first, they become the palette");
                } else {
                    let name = format!("Palette {}", self.palettes.len() + 1);
                    self.palettes.push(Palette { name: name.clone(), colors: self.recent.clone() });
                    self.palette_sel = Some(self.palettes.len() - 1);
                    if self.persist {
                        save_palettes(&self.palettes);
                        self.save_settings();
                    }
                    self.say(format!("Saved as {name}"));
                }
            }
            Action::ImportBrushes => {
                if let Some(f) = rfd::FileDialog::new().add_filter("Photoshop brushes", &["abr"]).pick_file() {
                    self.import_abr(&f);
                }
            }
            Action::ImportPalette => {
                let file = rfd::FileDialog::new().add_filter("GIMP / Krita palette", &["gpl"]).pick_file();
                if let Some(f) = file {
                    let stem = io::file_stem(&f);
                    match std::fs::read_to_string(&f).ok().and_then(|t| parse_gpl(&t, &stem)) {
                        Some(p) => {
                            let n = p.colors.len();
                            self.palettes.push(p);
                            self.palette_sel = Some(self.palettes.len() - 1);
                            if self.persist {
                                save_palettes(&self.palettes);
                                self.save_settings();
                            }
                            self.say(format!("Imported {n} colours"));
                        }
                        None => self.say("No colours found in that file"),
                    }
                }
            }
        }
        self.window.request_redraw();
    }

    /// The adjustment the open Levels, Curves or filter dialog stands for.
    fn adjust_from_dialog(&self) -> Option<crate::adjust::Adjust> {
        use crate::adjust::Adjust;
        Some(match &self.dialog {
            Dialog::Levels { v, .. } => Adjust::Levels(*v),
            Dialog::Curves { pts, .. } => Adjust::Curves(Box::new(pts.clone())),
            Dialog::Tint(a) => a.clone(),
            Dialog::Filter { kind, a, b, c } => match kind {
                FilterKind::HueSat => Adjust::HueSat([*a, *b, *c]),
                FilterKind::BrightContrast => Adjust::BrightContrast([*a, *b]),
                FilterKind::Posterize => Adjust::Posterize(a.round()),
                FilterKind::GradientMap => {
                    let k = (a.round().max(0.0) as usize).min(GRADIENT_MAPS.len() - 1);
                    let stops = match GRADIENT_MAPS[k].1 {
                        [] => vec![(0.0, self.color), (1.0, self.bg)],
                        s => s.to_vec(),
                    };
                    Adjust::GradientMap { preset: k as u8, reverse: *b > 0.5, stops }
                }
                _ => return None,
            },
            _ => return None,
        })
    }

    /// Opens the dialog of the active adjustment layer's settings.
    fn edit_adjust(&mut self) {
        use crate::adjust::Adjust;
        let Some(a) = self.canvas.active_adjust().cloned() else {
            self.say("Pick an adjustment layer first");
            return;
        };
        if !a.editable() {
            self.say(format!("{} has no settings to change", a.name()));
            return;
        }
        let id = self.canvas.layers[self.canvas.active].id;
        // The histogram of the picture under the adjustment.
        let mut hist = || {
            let i = self.canvas.active;
            let v = std::mem::replace(&mut self.canvas.layers[i].visible, false);
            self.canvas.mark_all_dirty();
            let h = raster::histogram(&self.canvas.read_composite(&mut self.gpu));
            self.canvas.layers[i].visible = v;
            self.canvas.mark_all_dirty();
            h
        };
        self.dialog = match &a {
            Adjust::Levels(v) => Dialog::Levels { v: *v, hist: hist() },
            Adjust::Curves(c) => Dialog::Curves { pts: (**c).clone(), ch: 0, drag: None, hist: hist() },
            Adjust::HueSat([h, s, l]) => Dialog::Filter { kind: FilterKind::HueSat, a: *h, b: *s, c: *l },
            Adjust::BrightContrast([b, c]) => Dialog::Filter { kind: FilterKind::BrightContrast, a: *b, b: *c, c: 0.0 },
            Adjust::Posterize(n) => Dialog::Filter { kind: FilterKind::Posterize, a: *n, b: 0.0, c: 0.0 },
            Adjust::GradientMap { preset, reverse, .. } => Dialog::Filter { kind: FilterKind::GradientMap, a: *preset as f32, b: *reverse as u8 as f32, c: 0.0 },
            Adjust::ColourBalance { .. } | Adjust::PhotoFilter { .. } => Dialog::Tint(a.clone()),
            Adjust::Invert | Adjust::BlackWhite => return,
        };
        self.adj_old = Some((id, a));
    }

    /// Sends the liquify grid (the changed points, or all of it) to the GPU and redraws
    /// the warped layer.
    pub(crate) fn liquify_upload(&mut self, cells: Option<liquify::Cells>) {
        let Some(l) = self.liquify.as_mut() else { return };
        let c = cells.unwrap_or(l.field.all());
        l.field.bytes_of(c, &mut l.buf);
        let (gw, gh, cell) = (l.field.gw as u32, l.field.gh as u32, l.field.cell);
        let (x, y, w, h) = (c.i0 as u32, c.j0 as u32, (c.i1 - c.i0) as u32, (c.j1 - c.j0) as u32);
        self.canvas.set_liquify(&self.gpu, gw, gh, x, y, w, h, &l.buf);
        self.canvas.preview_filter(&mut self.gpu, Filter::Liquify { cell });
    }

    /// Liquify dabs from the last pen position to `d`; `held` also counts the time
    /// since the last dab (twirl, pinch, bloat and restore work while the pen rests).
    pub(crate) fn liquify_to(&mut self, d: [f32; 2]) {
        let Some(l) = self.liquify.as_mut() else { return };
        let Some(last) = l.last else { return };
        let now = Instant::now();
        let dt = now.duration_since(l.at).as_secs_f32();
        let delta = [d[0] - last[0], d[1] - last[1]];
        let dist = delta[0].hypot(delta[1]);
        let r = l.size * 0.5;
        let mut changed: Option<liquify::Cells> = None;
        if l.mode == liquify::Mode::Push {
            if dist < 0.5 {
                return;
            }
            // Short steps so a fast drag pushes smoothly instead of jumping.
            let n = (dist / (r * 0.2).max(1.0)).ceil().clamp(1.0, 64.0) as usize;
            for k in 1..=n {
                let t = k as f32 / n as f32;
                let c = [last[0] + delta[0] * t, last[1] + delta[1] * t];
                let step = [delta[0] / n as f32, delta[1] / n as f32];
                if let Some(cl) = l.field.dab(l.mode, c, r, l.strength, step, 0.0) {
                    changed = Some(changed.map_or(cl, |a| a.union(cl)));
                }
            }
        } else {
            if dt < 0.008 && dist < r * 0.1 {
                return;
            }
            changed = l.field.dab(l.mode, d, r, l.strength, delta, dt);
        }
        l.last = Some(d);
        l.at = now;
        if changed.is_some() {
            self.liquify_upload(changed);
        }
    }

    /// Ends the liquify window: `apply` bakes the warp into the layer as one step.
    pub fn liquify_done(&mut self, apply: bool) {
        let Some(l) = self.liquify.take() else { return };
        if apply && !l.field.is_identity() {
            self.canvas.apply_preview(&mut self.gpu, "Liquify");
        } else {
            self.canvas.cancel_preview();
        }
        self.dialog = Dialog::None;
    }

    /// Closes a Levels, Curves or filter dialog: `apply` keeps the change (with this
    /// history label), None puts back what was there.
    pub fn filter_done(&mut self, apply: Option<&'static str>) {
        match (self.adj_old.take(), apply) {
            (Some((id, old)), Some(_)) => self.canvas.commit_adjust(id, old),
            (Some((id, old)), None) => self.canvas.set_adjust(&self.gpu, id, old),
            (None, Some(label)) => self.canvas.apply_preview(&mut self.gpu, label),
            (None, None) => self.canvas.cancel_preview(),
        }
    }

    pub fn update_filter_preview(&mut self) {
        if let Some((id, _)) = self.adj_old {
            if let Some(a) = self.adjust_from_dialog() {
                self.canvas.set_adjust(&self.gpu, id, a);
            }
            return;
        }
        if let Dialog::Tint(a) = &self.dialog {
            let (table, keep) = (a.table(self.canvas.depth), a.shade() == crate::adjust::SHADE_KEEP);
            self.canvas.set_lut(&self.gpu, &table);
            self.canvas.preview_filter(&mut self.gpu, Filter::Lut { keep });
            return;
        }
        let fine = self.canvas.depth != Depth::U8;
        let lut = match &self.dialog {
            Dialog::Levels { v, .. } => {
                let t = raster::levels_table(*v);
                Some(raster::pack_lut(&t, [&IDENTITY_TABLE; 3], fine))
            }
            Dialog::Curves { pts, .. } => {
                let [m, r, g, b] = [0, 1, 2, 3].map(|k| raster::curve_table(&pts[k]));
                Some(raster::pack_lut(&m, [&r, &g, &b], fine))
            }
            _ => None,
        };
        if let Some(lut) = lut {
            self.canvas.set_lut(&self.gpu, &lut);
            self.canvas.preview_filter(&mut self.gpu, Filter::Lut { keep: false });
            return;
        }
        if let Dialog::Filter { kind: FilterKind::GradientMap, a, b, .. } = self.dialog {
            let k = (a.round().max(0.0) as usize).min(GRADIENT_MAPS.len() - 1);
            let stops: Vec<(f32, [f32; 3])> = match GRADIENT_MAPS[k].1 {
                [] => vec![(0.0, self.color), (1.0, self.bg)],
                s => s.to_vec(),
            };
            let lut = raster::gradient_table(&stops, b > 0.5);
            self.canvas.set_lut(&self.gpu, &lut);
            self.canvas.preview_filter(&mut self.gpu, Filter::GradientMap);
            return;
        }
        if let Dialog::Filter { kind, a, b, c } = self.dialog {
            let f = match kind {
                FilterKind::MotionBlur => Filter::MotionBlur { angle: a.to_radians(), distance: b.max(1.0) },
                FilterKind::Noise => Filter::Noise { amount: a / 100.0, mono: b > 0.5, seed: c },
                FilterKind::Unsharp => Filter::Unsharp { radius: a.round().max(1.0) as i32, amount: b / 100.0, threshold: c / 255.0 },
                FilterKind::Pixelate => Filter::Pixelate { size: a.round().max(2.0) },
                FilterKind::GradientMap => return,
                FilterKind::HueSat => Filter::HueSat { hue: a / 360.0, sat: b / 100.0, light: c / 100.0 },
                FilterKind::BrightContrast => Filter::BrightContrast { bright: a / 100.0, contrast: b / 100.0 },
                FilterKind::Blur => Filter::Blur { radius: a.round().max(1.0) as i32 },
                FilterKind::Posterize => Filter::Posterize { levels: a.round() },
                FilterKind::Sharpen => Filter::Sharpen { amount: a },
            };
            self.canvas.preview_filter(&mut self.gpu, f);
        }
    }

    /// Swaps in another document. Layer thumbnails belong to the old one, so free them.
    fn replace_canvas(&mut self, c: Canvas) {
        self.stop_playing();
        for (_, t) in self.thumbs.drain() {
            self.renderer.free_texture(&t.id);
        }
        self.canvas = c;
        self.canvas.undo_budget = self.undo_mb as u64 * 1024 * 1024;
        self.hist.counts = None;
        // A clone source belongs to the picture it was set on.
        (self.clone_src, self.clone_off) = (None, None);
        // So do guides and the centre of symmetry.
        self.guides.clear();
        (self.persp, self.sym_center) = (0, None);
        self.vector.forget();
        if self.style_old.take().is_some() | self.fill_old.take().is_some() {
            self.dialog = Dialog::None;
        }
        self.goal = None;
        self.palette = None;
        self.drag = Drag::None;
        self.drag_src = None;
        self.last_end = None;
        self.saved_revision = 0;
    }

    pub fn new_document(&mut self, w: u32, h: u32, bg: Option<[f32; 3]>) {
        self.new_document_in(w, h, bg, crate::selftest::depth());
    }

    pub fn new_document_in(&mut self, w: u32, h: u32, bg: Option<[f32; 3]>, depth: Depth) {
        let max = self.gpu.max_tex.min(16384);
        let (w, h) = (w.clamp(16, max), h.clamp(16, max));
        // Free the old document's video memory before the new one is made.
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
        self.replace_canvas(Canvas::new(&self.gpu, w, h, bg, depth));
        self.path = None;
        self.home = false;
        self.fit_view();
    }

    /// Back to the start screen, with only a tiny placeholder canvas in memory.
    pub fn go_home(&mut self) {
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
        self.path = None;
        self.home = true;
        self.ui.home_cache.clear();
    }

    pub fn add_recent(&mut self, p: &std::path::Path) {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let key = p.to_string_lossy().to_lowercase();
        self.recent_files.retain(|r| r.to_string_lossy().to_lowercase() != key);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(12);
        self.ui.home_cache.clear();
        if self.persist {
            self.save_settings();
        }
    }

    pub fn forget_recent(&mut self, p: &std::path::Path) {
        self.recent_files.retain(|r| r != p);
        self.ui.home_cache.clear();
        if self.persist {
            let _ = std::fs::remove_file(settings::thumb_path(p));
            self.save_settings();
        }
    }

    /// Renders a small preview of the whole document and writes it as PNG on a worker.
    pub fn write_thumb(&mut self, dest: PathBuf) {
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let k = (w / 320.0).max(h / 220.0).max(1.0);
        let (tw, th) = (((w / k).round() as u32).max(1), ((h / k).round() as u32).max(1));
        let tex = Tex::new(
            &self.gpu.device,
            "doc thumb",
            tw,
            th,
            gpu::THUMB_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let mut enc = self.gpu.encoder("doc thumb");
        self.canvas.render(&mut self.gpu, &mut enc);
        let u = ViewUniform {
            m: [k, 0.0, 0.0, k],
            t: [w * 0.5 - k * tw as f32 * 0.5, h * 0.5 - k * th as f32 * 0.5],
            doc_size: [w, h],
            paste: [0.16, 0.165, 0.18, 1.0],
            target_size: [tw as f32, th as f32],
            scale: k,
            checker: 6.0,
        };
        let off = self.gpu.arena.push(&u);
        let bind = self.gpu.view_bind(&self.canvas.final_tex().view);
        {
            let mut pass = gpu::load_pass(&mut enc, &tex.view, "doc thumb");
            pass.set_pipeline(&self.gpu.thumb_pipeline);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
        self.gpu.arena.flush(&self.gpu.queue);
        self.gpu.queue.submit(std::iter::once(enc.finish()));
        let mut px = self.gpu.read_rgba(&tex.texture, 0, 0, tw, th);
        drop(tex);
        let profile = self.canvas.profile.clone();
        let _ = std::thread::Builder::new().name("thumb".into()).spawn(move || {
            for p in px.chunks_exact_mut(4) {
                p[3] = 255;
            }
            let _ = crate::icc::convert_pixels(&mut px, Depth::U8, &profile, &None);
            if let Some(d) = dest.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = image::save_buffer(&dest, &px, tw, th, image::ExtendedColorType::Rgba8);
        });
    }

    /// The depth a file's picture gets here, and a word when the graphics card is too old.
    fn depth_here(&self, d: Depth) -> (Depth, &'static str) {
        if self.gpu.offers(d) { (d, "") } else { (Depth::U8, ". This graphics card only does 8 bit, so it became 8 bit") }
    }

    /// Returns something to say about it, mostly nothing.
    fn load_doc(&mut self, mut doc: io::DocData) -> &'static str {
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
        let (depth, less) = self.depth_here(doc.depth);
        if depth != doc.depth {
            doc.convert(depth);
        }
        let mut c = Canvas::new(&self.gpu, doc.w, doc.h, None, depth);
        c.remove_all_layers();
        c.profile = doc.profile.clone();
        for l in &doc.layers {
            let i = if l.group {
                let g = c.create_group(&self.gpu, &l.name);
                c.layers.push(g);
                c.layers.len() - 1
            } else if let Some(a) = &l.adjust {
                let g = c.create_adjust(&self.gpu, &l.name, a.clone());
                c.layers.push(g);
                let i = c.layers.len() - 1;
                if let Some(m) = &l.mask {
                    c.put_mask_raw(&self.gpu, i, m, l.mask_on);
                }
                i
            } else {
                let i = if let Some(f) = &l.extra.fill {
                    let g = c.create_fill(&self.gpu, &l.name, f.clone());
                    c.layers.push(g);
                    c.layers.len() - 1
                } else {
                    c.push_layer_raw(&self.gpu, &l.name)
                };
                if l.extra.fill.is_none() && !l.rgba.is_empty() {
                    c.upload_layer(&self.gpu, i, &l.rgba);
                }
                if let Some(m) = &l.mask {
                    c.put_mask_raw(&self.gpu, i, m, l.mask_on);
                }
                i
            };
            let layer = &mut c.layers[i];
            layer.opacity = l.opacity;
            layer.blend = l.blend;
            layer.visible = l.visible;
            layer.lock_alpha = l.lock_alpha;
            layer.clip = l.clip;
            layer.open = l.open;
            layer.style = l.extra.style.clone().filter(|_| !l.group).map(crate::stylegpu::Styled::new);
            layer.source = l.extra.source.clone().filter(|_| layer.pixels()).map(Box::new);
        }
        // Parents are stored as positions in the file; the canvas links by id.
        for (i, l) in doc.layers.iter().enumerate() {
            if let Some(p) = l.parent.filter(|&p| p < c.layers.len()) {
                c.layers[i].parent = c.layers[p].id;
            }
        }
        c.repair_tree();
        if c.layers.is_empty() {
            c.push_layer_raw(&self.gpu, "Layer 1");
        }
        c.active = doc.active.min(c.layers.len() - 1);
        if let Some(a) = doc.extra.anim.filter(|_| depth == Depth::U8) {
            c.set_anim_data(&self.gpu, a);
        }
        if let Some(l) = doc.extra.lapse {
            c.set_lapse_data(l);
        }
        self.replace_canvas(c);
        self.home = false;
        self.fit_view();
        less
    }

    fn fits(&self, w: u32, h: u32) -> Result<(), String> {
        crate::guard::fits(w, h, self.gpu.max_tex)
    }

    pub fn open_path(&mut self, p: PathBuf) {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "ora" || ext == "kra" {
            let read = if ext == "ora" { crate::ora::load_ora(&p) } else { crate::ora::load_kra(&p) };
            match read.and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                Ok((doc, notes)) => {
                    let n = doc.layers.len();
                    self.load_doc(doc);
                    self.path = None;
                    let what = if ext == "ora" { "Export writes OpenRaster again" } else { "Krita files are read only" };
                    let left = notes.text().map(|t| format!(". Left out: {t}")).unwrap_or_default();
                    self.say(format!("Opened {} ({n} layers). Save keeps it as a Fude file, {what}{left}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else if ext == "psd" {
            match io::load_psd(&p).and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                Ok((doc, notes)) => {
                    let n = doc.layers.len();
                    let left = [notes.text(), crate::extras::lost(&doc.layers)].into_iter().flatten().collect::<Vec<_>>().join(", ");
                    let left = if left.is_empty() { left } else { format!(". Left out: {left}") };
                    let note = crate::color::note(doc.note) + self.load_doc(doc);
                    // Saving goes to a .fude file next to it, never over the PSD.
                    self.path = None;
                    self.say(format!("Opened {} ({n} layers). Save keeps it as a Fude file, Export writes PSD again{left}{note}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else if ext == "fude" {
            match io::load_fude_ext(&p).and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                Ok((mut doc, ext)) => {
                    crate::files::find_files(&mut doc, &p);
                    let note = crate::color::note(doc.note) + self.load_doc(doc);
                    self.load_guides_chunk(&ext);
                    self.say(format!("Opened {}{note}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p.clone());
                    self.path = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else {
            match io::import_image(&p).and_then(|d| self.fits(d.w, d.h).map(|_| d)) {
                Ok(pic) => {
                    let (depth, less) = self.depth_here(pic.depth);
                    // Not new_document: that has a smallest size, a picture can be tinier.
                    self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
                    self.replace_canvas(Canvas::new(&self.gpu, pic.w, pic.h, None, depth));
                    self.path = None;
                    self.home = false;
                    self.fit_view();
                    self.canvas.upload_layer(&self.gpu, 0, &pic.depth.converted(pic.rgba, depth));
                    self.canvas.profile = pic.color.profile;
                    self.canvas.layers[0].name = io::file_stem(&p);
                    self.saved_revision = 0;
                    let note = io::import_note(&p).map(|n| format!(": {n}")).unwrap_or_default() + &crate::color::note(pic.color.note) + less;
                    self.say(format!("Opened {}{note}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        }
    }

    /// Copies the selection (or everything painted) to the clipboard as a picture.
    fn copy(&mut self, merged: bool, cut: bool) {
        let Some((r, mut px)) = self.canvas.copy_pixels(&mut self.gpu, merged) else {
            self.say("Nothing to copy here");
            return;
        };
        let d = self.canvas.depth;
        let fine = if d == Depth::U8 { Vec::new() } else { px.clone() };
        px = d.converted(px, Depth::U8);
        io::unpremultiply(&mut px);
        // Other programs take the clipboard for sRGB.
        let _ = crate::icc::convert_straight(&mut px, &self.canvas.profile, &None);
        self.copied = (d != Depth::U8).then(|| crate::depth::Copied::new(&px, d, self.canvas.profile.clone(), fine));
        let (w, h) = (r.w(), r.h());
        if self.persist {
            let img = arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(px) };
            if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_image(img)) {
                self.say(format!("Could not copy: {e}"));
                return;
            }
        } else {
            self.test_clipboard = Some((w, h, px));
        }
        self.last_copy = Some(r);
        if cut {
            let style = StrokeStyle::plain([0.0; 3], 1.0, true);
            self.canvas.apply_full(&mut self.gpu, style, "Cut");
            self.say(format!("Cut {w} x {h} px"));
        } else {
            self.say(format!("Copied {w} x {h} px{}", if merged { " of the whole picture" } else { "" }));
        }
    }

    /// Pastes a picture from the clipboard as a new layer: where it was copied from when
    /// the size matches, otherwise centred in the view.
    fn paste(&mut self) {
        let img = if self.persist {
            arboard::Clipboard::new()
                .and_then(|mut c| c.get_image())
                .ok()
                .map(|i| (i.width as u32, i.height as u32, i.bytes.into_owned()))
        } else {
            self.test_clipboard.clone()
        };
        let Some((w, h, mut px)) = img.filter(|(w, h, px)| *w > 0 && *h > 0 && px.len() == (*w * *h * 4) as usize) else {
            self.say("The clipboard holds no picture");
            return;
        };
        let d = self.canvas.depth;
        match self.copied.as_ref().and_then(|c| c.take(&px, d, &self.canvas.profile)) {
            Some(fine) => px = fine,
            None if d == Depth::U8 => {
                let _ = crate::icc::convert_straight(&mut px, &None, &self.canvas.profile);
                io::premultiply(&mut px);
            }
            None => {
                px = Depth::U8.converted(px, d);
                d.premultiply(&mut px);
                let _ = crate::icc::convert_pixels(&mut px, d, &None, &self.canvas.profile);
            }
        }
        let fits = |r: &crate::canvas::IRect| r.w() == w && r.h() == h && r.x1 <= self.canvas.w as i32 && r.y1 <= self.canvas.h as i32;
        let at = match self.last_copy.filter(fits) {
            Some(r) => [r.x0, r.y0],
            None => {
                let d = self.view.screen_to_doc(self.area_center(), self.doc_size());
                [(d[0] - w as f32 * 0.5).round() as i32, (d[1] - h as f32 * 0.5).round() as i32]
            }
        };
        let name = self.canvas.unique_name("Pasted");
        self.canvas.paste_layer(&self.gpu, &name, w, h, &px, at);
        self.say(format!("Pasted {w} x {h} px as a new layer. Ctrl+T transforms it"));
    }

    pub(crate) fn place_image(&mut self, p: PathBuf) {
        match io::import_image(&p) {
            Ok(pic) => {
                let (w, h, note) = (pic.w, pic.h, pic.color.note);
                let px = pic.fit(self.canvas.depth, &self.canvas.profile);
                self.canvas.add_layer_with_pixels(&self.gpu, &io::file_stem(&p), w, h, &px);
                if w > self.canvas.w || h > self.canvas.h {
                    self.say("The image is larger than the canvas and was cropped");
                } else if let Some(n) = note {
                    self.say(format!("Placed: {n}"));
                }
            }
            Err(e) => self.say(format!("Could not place image: {e}")),
        }
    }

    fn no_pixels_msg(&self) -> &'static str {
        if self.canvas.active_fill().is_some() {
            FILL_NO_PIXELS
        } else if self.canvas.active_adjust().is_some() {
            ADJUST_NO_PIXELS
        } else {
            GROUP_NO_PIXELS
        }
    }

    pub fn collect_doc(&mut self) -> io::DocData {
        let layers = (0..self.canvas.layers.len())
            .map(|i| {
                let l = &self.canvas.layers[i];
                io::LayerData {
                    name: l.name.clone(),
                    opacity: l.opacity,
                    blend: l.blend,
                    visible: l.visible,
                    lock_alpha: l.lock_alpha,
                    clip: l.clip,
                    group: l.group,
                    open: l.open,
                    parent: self.canvas.index_of(l.parent).filter(|_| l.parent != 0),
                    rgba: if l.pixels() { self.canvas.read_raw(&self.gpu, i) } else { Vec::new() },
                    mask: self.canvas.read_mask(&self.gpu, i),
                    mask_on: l.mask_on,
                    adjust: l.adjust.as_deref().cloned(),
                    extra: crate::extras::Extras { style: l.style.as_ref().map(|s| s.set.clone()), fill: l.fill.as_deref().cloned(), source: l.source.as_deref().cloned(), ..Default::default() },
                }
            })
            .collect();
        self.canvas.lapse_flush(&self.gpu, true);
        let extra = io::Extra { anim: self.canvas.anim_data(), lapse: self.canvas.lapse_data() };
        io::DocData { w: self.canvas.w, h: self.canvas.h, active: self.canvas.active, depth: self.canvas.depth, layers, profile: self.canvas.profile.clone(), note: None, extra }
    }

    pub fn save_to(&mut self, path: PathBuf, recovery: bool) {
        if self.saving {
            if !recovery {
                self.say("Still saving, try again in a moment");
            }
            return;
        }
        self.saving = true;
        if !recovery {
            self.add_recent(&path);
            self.thumb_due = Some(path.clone());
        }
        let doc = self.collect_doc();
        let ext = self.guides_chunk();
        let tx = self.save_tx.clone();
        let window = self.window.clone();
        let revision = self.canvas.revision;
        if !recovery {
            self.say("Saving...");
        }
        let _ = std::thread::Builder::new().name("save".into()).spawn(move || {
            if let Some(d) = path.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let r = io::save_fude_ext(&path, &doc, &ext);
            drop(doc);
            let res = match r {
                Ok(()) => SaveResult { message: format!("Saved {}", path.display()), ok: true, path: Some(path), revision, recovery, export: false },
                Err(e) => SaveResult { message: format!("Save failed: {e}"), ok: false, path: None, revision, recovery, export: false },
            };
            let _ = tx.send(res);
            window.request_redraw();
        });
    }

    pub(crate) fn export(&mut self, path: PathBuf, ext: &str) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        let depth = if ext == "psd" || ext == "png" { self.canvas.depth } else { Depth::U8 };
        let merged = if depth == Depth::U8 { self.canvas.read_composite(&mut self.gpu) } else { self.canvas.read_composite_raw(&mut self.gpu) };
        let mut doc = if ext == "psd" || ext == "ora" { Some(self.collect_doc()) } else { None };
        if let Some(d) = doc.as_mut() {
            self.bake_for_export(d, ext == "psd");
        }
        let ext = ext.to_string();
        let profile = self.canvas.profile.clone();
        let linked = doc.is_some() && self.canvas.layers.iter().any(|l| l.source.is_some());
        let left = move |t: Option<String>| {
            let what = "files and shapes of layers (kept as pixels)";
            if linked { Some(t.map_or(what.to_string(), |t| format!("{t}, {what}"))) } else { t }
        };
        self.export_job(path, move |path| match (ext.as_str(), doc) {
            ("psd", Some(doc)) => io::export_psd(path, &doc, merged).map(|_| left(None)),
            ("ora", Some(doc)) => crate::ora::export_ora(path, &doc, merged).map(|n| left(n.text())),
            ("jpg", _) => io::export_jpeg(path, merged, w, h, &profile).map(|_| None),
            ("tif", _) => crate::tiff::export(path, &merged, w, h, &profile).map(|_| None),
            ("webp", _) => crate::webp::export(path, merged, w, h, &profile).map(|_| None),
            ("png", _) if depth != Depth::U8 => io::export_png16(path, merged, depth, w, h, &profile).map(|_| None),
            ("png", _) => io::export_png(path, merged, w, h, &profile).map(|_| None),
            (ext, _) => Err(format!("there is no export for .{ext}")),
        });
    }

    /// Writes a file on a thread. The job returns what it had to leave out.
    pub(crate) fn export_job(&mut self, path: PathBuf, job: impl FnOnce(&Path) -> Result<Option<String>, String> + Send + 'static) {
        let tx = self.save_tx.clone();
        let window = self.window.clone();
        let revision = self.canvas.revision;
        self.say("Exporting...");
        let _ = std::thread::Builder::new().name("export".into()).spawn(move || {
            let message = match job(&path) {
                Ok(left) => format!("Exported {}{}", path.display(), left.map(|t| format!(". Left out: {t}")).unwrap_or_default()),
                Err(e) => format!("Export failed: {e}"),
            };
            let _ = tx.send(SaveResult { message, ok: false, path: None, revision, recovery: true, export: true });
            window.request_redraw();
        });
    }

    pub(crate) fn poll_saves(&mut self) {
        self.tend_files();
        self.tend_vector();
        while let Ok(r) = self.save_rx.try_recv() {
            // An export that ends says nothing about a save still being written.
            if !r.export {
                self.saving = false;
            }
            // Another document may be open by now.
            if r.ok && !r.recovery && r.path == self.path {
                self.saved_revision = r.revision;
                let _ = std::fs::remove_file(settings::recovery_path());
            }
            if !r.recovery || !r.ok {
                self.say(r.message);
            } else if r.message.starts_with("Export") {
                self.say(r.message);
            }
        }
    }

    /// Shrinks idle layers to their paint, one per wake-up, once nothing has happened for
    /// a moment. Returns when to look again, None when there is nothing left to shrink.
    pub fn compact_due(&mut self) -> Option<Instant> {
        // While an animation plays every frame looks different: nothing is idle.
        if self.home || self.playing() || !(self.canvas.shrink_pending() || self.canvas.style_idle_due()) {
            return None;
        }
        let at = self.last_busy + Duration::from_millis(1500);
        let now = Instant::now();
        if now < at {
            return Some(at);
        }
        if !matches!(self.drag, Drag::None) || !matches!(self.dialog, Dialog::None) || self.saving {
            return Some(now + Duration::from_millis(500));
        }
        if !self.canvas.style_idle(&mut self.gpu) {
            self.canvas.compact_idle(&self.gpu);
        }
        (self.canvas.shrink_pending() || self.canvas.style_idle_due()).then(|| now + Duration::from_millis(30))
    }

    /// Writes a recovery copy every few minutes while there are unsaved changes.
    pub fn autosave_due(&mut self) -> Option<Instant> {
        if !self.is_dirty() || self.saved_revision == u64::MAX && self.canvas.revision == 0 {
            return None;
        }
        let every = Duration::from_secs_f32(self.autosave_min * 60.0);
        let due = self.last_autosave + every;
        if Instant::now() >= due && matches!(self.drag, Drag::None) && !self.saving {
            self.last_autosave = Instant::now();
            self.save_to(settings::recovery_path(), true);
            return Some(self.last_autosave + every);
        }
        Some(due)
    }

    pub fn save_settings(&mut self) {
        let s = &mut self.settings;
        s.set("brush", self.brush_idx);
        s.set("eraser", self.eraser_idx);
        s.set("brush_size", self.brush.size);
        s.set("eraser_size", self.eraser.size);
        s.set_floats("color", &self.color);
        s.set_floats("curve", &[self.curve.p1[0], self.curve.p1[1], self.curve.p2[0], self.curve.p2[1]]);
        s.set(
            "barrel",
            match self.barrel {
                BarrelAction::Pan => 0,
                BarrelAction::Picker => 1,
                BarrelAction::Eraser => 2,
                BarrelAction::Rotate => 3,
                BarrelAction::Palette => 4,
            },
        );
        s.set("lefty", self.lefty as u8);
        let files: Vec<String> = self.recent_files.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        s.set("recent_files", files.join("|"));
        let flat: Vec<f32> = self.recent.iter().flatten().copied().collect();
        s.set_floats("recent", &flat);
        s.set("grid_size", self.grid_size);
        s.set("grid_sub", self.grid_sub);
        s.set("snap", self.snap as u8);
        s.set("string_len", self.string_len);
        self.tone.store(s);
        s.set("rulers", self.show_rulers as u8);
        s.set("navigator", self.show_navigator as u8);
        self.ui.dock.store(s);
        s.set("autosave_min", self.autosave_min);
        s.set("monitor_colors", self.display.on as u8);
        s.set("undo_mb", self.undo_mb);
        s.set("ui_size", self.ui_scale);
        s.remove("ui_scale");
        s.set("wintab", self.wintab as u8);
        s.set("text_font", self.text_font);
        s.set("text_size", self.text_size);
        match self.palette_sel {
            Some(i) => s.set("palette", i),
            None => s.remove("palette"),
        }
        s.save();
    }

    pub fn on_quit(&mut self) {
        if !self.persist {
            return;
        }
        self.save_settings();
        if !self.is_dirty() {
            let _ = std::fs::remove_file(settings::recovery_path());
        }
    }

    // ---------- per frame ----------

    pub fn update_title(&mut self) {
        let name = self.path.as_deref().map(io::file_stem).unwrap_or_else(|| "Untitled".into());
        let t = format!("{}{} - Fude", name, if self.is_dirty() { " *" } else { "" });
        if t != self.title {
            self.window.set_title(&t);
            self.title = t;
        }
    }

    /// Overlay geometry for the UI: selection outlines and drag shapes in screen points.
    pub fn overlay_shapes(&self) -> (Vec<Vec<egui::Pos2>>, Vec<egui::Pos2>, bool) {
        let doc = self.doc_size();
        let ppp = self.ppp();
        let to = |d: &[f32; 2]| {
            let s = self.view.doc_to_screen(*d, doc);
            egui::pos2(s[0] / ppp, s[1] / ppp)
        };
        let outlines = self
            .canvas
            .sel
            .as_ref()
            .filter(|_| !self.canvas.qm_on)
            .map(|s| s.outlines.iter().map(|o| o.iter().map(to).collect()).collect())
            .unwrap_or_default();
        if let Some(v) = self.poly_overlay() {
            return (outlines, v.iter().map(to).collect(), false);
        }
        let (active, closed) = match &self.drag {
            Drag::Shape { a, b, ellipse, .. } => {
                let poly = if *ellipse { raster::ellipse_poly(*a, *b) } else { raster::rect_poly(*a, *b) };
                (poly.iter().map(to).collect(), true)
            }
            Drag::Lasso { pts, .. } => (pts.iter().map(to).collect(), false),
            Drag::LassoFill { pts } => (pts.iter().map(to).collect(), true),
            Drag::Draw { a, b } if self.shape_fill || self.vector.shapes => (self.shape_path(*a, *b).iter().map(to).collect(), true),
            _ => (Vec::new(), false),
        };
        (outlines, active, closed)
    }

    pub fn stroking(&self) -> bool {
        matches!(self.drag, Drag::Stroke { .. })
    }

    pub fn sizing(&self) -> bool {
        matches!(self.drag, Drag::Size { .. })
    }

    pub fn dragging_view(&self) -> bool {
        matches!(self.drag, Drag::Pan { .. } | Drag::Rotate { .. } | Drag::Zoom { .. })
    }

    /// Where to draw the brush outline (screen px): the pen while drawing, else the hover.
    pub fn cursor_px(&self) -> Option<[f32; 2]> {
        if let Drag::Size { at, .. } = self.drag {
            return Some(at);
        }
        if self.drag_src == Some(Src::Pen) {
            return self.last_pen.map(|p| [p.x, p.y]);
        }
        self.hover
    }

    fn update_thumbs(&mut self, enc: &mut wgpu::CommandEncoder) {
        let mut ids: Vec<u64> = self.canvas.layers.iter().map(|l| l.id).collect();
        ids.extend(self.canvas.layers.iter().filter(|l| l.mask.is_some()).map(|l| l.id ^ MASK_THUMB));
        if (self.show_navigator || self.ui.nav_shown) && !self.ui_hidden {
            ids.push(NAV_THUMB);
        }
        let stale: Vec<u64> = self.thumbs.keys().filter(|k| !ids.contains(k)).copied().collect();
        for k in stale {
            if let Some(t) = self.thumbs.remove(&k) {
                self.renderer.free_texture(&t.id);
            }
        }
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let (tw, th) = (64u32, 44u32);
        let k = (w / tw as f32).max(h / th as f32);
        let stroke_layer = if self.stroking() { self.canvas.active_layer().map(|l| l.id) } else { None };
        let mut budget = 6;
        for i in 0..self.canvas.layers.len() {
            let l = &self.canvas.layers[i];
            // A pattern shows its tile.
            let tile = crate::fillui::tile_view(l, tw as f32, th as f32);
            let (pw, ph, k) = tile.unwrap_or((w, h, k));
            let pixels = l.pixels() || tile.is_some();
            if Some(l.id) == stroke_layer || budget == 0 || l.group || (!pixels && l.mask.is_none()) {
                continue;
            }
            let key = if pixels { l.id } else { l.id ^ MASK_THUMB };
            if self.thumbs.get(&key).map(|t| t.rev == l.rev).unwrap_or(false) {
                continue;
            }
            budget -= 1;
            // An adjustment layer shows an icon; only its mask gets a picture.
            if pixels {
                if !self.thumbs.contains_key(&l.id) {
                    let tex = Tex::new(
                        &self.gpu.device,
                        "thumb",
                        tw,
                        th,
                        gpu::THUMB_FORMAT,
                        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
                    self.thumbs.insert(l.id, Thumb { tex, id, rev: 0 });
                }
                // A layer kept small is drawn from its own corner, transparent around it.
                let full = self.canvas.is_full(i);
                let (o, size) = if full { ([0.0, 0.0], [pw, ph]) } else { ([l.origin[0] as f32, l.origin[1] as f32], [l.tex.w as f32, l.tex.h as f32]) };
                let u = ViewUniform {
                    m: [k, 0.0, 0.0, k],
                    t: [pw * 0.5 - k * tw as f32 * 0.5 - o[0], ph * 0.5 - k * th as f32 * 0.5 - o[1]],
                    doc_size: size,
                    paste: [0.16, 0.165, 0.18, if full { 1.0 } else { 0.0 }],
                    target_size: [tw as f32, th as f32],
                    scale: k,
                    checker: 4.0,
                };
                let off = self.gpu.arena.push(&u);
                let bind = self.gpu.view_bind(&l.tex.view);
                let t = self.thumbs.get_mut(&l.id).unwrap();
                t.rev = l.rev;
                let mut pass = gpu::load_pass(enc, &t.tex.view, "thumb");
                self.display.set_thumb(&mut pass, &self.gpu);
                pass.set_bind_group(0, &bind, &[off]);
                pass.draw(0..3, 0..1);
                drop(pass);
            }
            // The mask next to it, grey, square.
            if let Some(m) = &l.mask {
                let key = l.id ^ MASK_THUMB;
                if !self.thumbs.contains_key(&key) {
                    let tex = Tex::new(
                        &self.gpu.device,
                        "mask thumb",
                        th,
                        th,
                        gpu::THUMB_FORMAT,
                        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
                    self.thumbs.insert(key, Thumb { tex, id, rev: 0 });
                }
                let km = (w / th as f32).max(h / th as f32);
                let u = ViewUniform {
                    m: [km, 0.0, 0.0, km],
                    t: [w * 0.5 - km * th as f32 * 0.5, h * 0.5 - km * th as f32 * 0.5],
                    doc_size: [w, h],
                    paste: [0.0, 0.0, 0.0, 1.0],
                    target_size: [th as f32, th as f32],
                    scale: km,
                    checker: -1.0,
                };
                let off = self.gpu.arena.push(&u);
                let bind = self.gpu.view_bind(&m.view);
                let t = self.thumbs.get_mut(&key).unwrap();
                t.rev = l.rev;
                let mut pass = gpu::load_pass(enc, &t.tex.view, "mask thumb");
                pass.set_pipeline(&self.gpu.thumb_pipeline);
                pass.set_bind_group(0, &bind, &[off]);
                pass.draw(0..3, 0..1);
            }
        }
        // Navigator: the whole picture, redrawn after each change (not during a stroke).
        let rev = self.canvas.revision.wrapping_add(self.canvas.anim.as_ref().map_or(0, |a| (a.frame as u64) << 32));
        if ids.last() == Some(&NAV_THUMB) && self.thumbs.get(&NAV_THUMB).is_none_or(|t| t.rev != rev.wrapping_add(1)) && stroke_layer.is_none() {
            let [nw, nh] = NAV_SIZE;
            if !self.thumbs.contains_key(&NAV_THUMB) {
                let tex = Tex::new(
                    &self.gpu.device,
                    "navigator",
                    nw,
                    nh,
                    gpu::THUMB_FORMAT,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                );
                let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
                self.thumbs.insert(NAV_THUMB, Thumb { tex, id, rev: 0 });
            }
            let kn = (w / nw as f32).max(h / nh as f32);
            let u = ViewUniform {
                m: [kn, 0.0, 0.0, kn],
                t: [w * 0.5 - kn * nw as f32 * 0.5, h * 0.5 - kn * nh as f32 * 0.5],
                doc_size: [w, h],
                paste: crate::theme::editor_rgba(),
                target_size: [nw as f32, nh as f32],
                scale: kn,
                checker: 5.0,
            };
            let off = self.gpu.arena.push(&u);
            let bind = self.gpu.view_bind(&self.canvas.final_tex().view);
            let t = self.thumbs.get_mut(&NAV_THUMB).unwrap();
            t.rev = rev.wrapping_add(1);
            let mut pass = gpu::load_pass(enc, &t.tex.view, "navigator");
            self.display.set_thumb(&mut pass, &self.gpu);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
        if budget == 0 {
            self.window.request_redraw();
        }
    }

    pub fn view_uniform(&self) -> ViewUniform {
        self.view_uniform_of(&self.view)
    }

    pub fn view_uniform_of(&self, v: &View) -> ViewUniform {
        let z = v.zoom;
        let (s, c) = v.rot.sin_cos();
        let fx = if v.flip { -1.0 } else { 1.0 };
        let m = [fx * c / z, fx * s / z, -s / z, c / z];
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let p = v.pan;
        let mut paste = crate::theme::editor_rgba();
        if self.canvas.wrap {
            // Tells the view shader to repeat the picture.
            paste[3] = 2.0;
        }
        let t = [w * 0.5 - (m[0] * p[0] + m[1] * p[1]), h * 0.5 - (m[2] * p[0] + m[3] * p[1])];
        ViewUniform {
            m,
            t,
            doc_size: [w, h],
            paste,
            target_size: [0.0, 0.0],
            scale: 1.0 / z,
            checker: 8.0 * self.ppp(),
        }
    }

    /// Renders the canvas and the UI to the window.
    pub fn paint(&mut self, full: egui::FullOutput) {
        self.poll_saves();
        if self.needs_fit && self.canvas_rect.get().is_positive() {
            self.needs_fit = false;
            self.fit_view();
        }
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let (w, h) = (self.gpu.config.width, self.gpu.config.height);
                self.gpu.resize(w, h);
                self.window.request_redraw();
                self.skip_frame(full);
                return;
            }
            _ => {
                self.skip_frame(full);
                return;
            }
        };
        let target = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let size = [self.gpu.config.width, self.gpu.config.height];
        self.draw_frame(&target, size, full);
        crate::lat::mark(3);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        crate::lat::mark(4);
        self.update_title();
    }

    /// Canvas view plus UI into any target of the surface format.
    pub fn draw_frame(&mut self, target: &wgpu::TextureView, size: [u32; 2], full: egui::FullOutput) {
        // Twirl, pinch, bloat and restore keep working while the pen rests, so frames
        // keep coming only while it is pressed.
        if let Some(d) = self.liquify.as_ref().filter(|l| l.mode.while_held()).and_then(|l| l.last) {
            self.liquify_to(d);
            self.window.request_redraw();
        }
        let mut enc = self.gpu.encoder("frame");
        if !self.home {
            if self.display.prepare(&self.gpu, &self.window, &self.canvas.profile) {
                // The small pictures and the swatches follow.
                self.thumbs.values_mut().for_each(|t| t.rev = u64::MAX);
                self.window.request_redraw();
            }
            self.canvas.render(&mut self.gpu, &mut enc);
            if !self.playing() {
                self.update_thumbs(&mut enc);
            }
        }
        let bind = (!self.home).then(|| {
            let vu = self.view_uniform();
            (self.gpu.arena.push(&vu), self.gpu.view_bind(&self.canvas.final_tex().view))
        });
        let vu = self.view_uniform();
        let qm = if self.home { None } else { self.canvas.qm_prepare(&mut self.gpu, vu) };
        // A second view: same composite, its own uniform, each pane cut to its rectangle.
        let ppp = self.ppp();
        let panes = if self.home { None } else { self.split_other() }.map(|(v, r)| {
            let u = self.view_uniform_of(&v);
            let a = crate::splitview::scissor(self.canvas_rect.get(), ppp, size);
            (self.gpu.arena.push(&u), crate::splitview::scissor(r, ppp, size), a)
        });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("view"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some((off, bind)) = &bind {
                self.display.set_view(&mut pass, &self.gpu);
                if let Some((off2, (x, y, w, h), _)) = panes.filter(|p| p.1 .2 > 0 && p.1 .3 > 0) {
                    pass.set_scissor_rect(x, y, w, h);
                    pass.set_bind_group(0, bind, &[off2]);
                    pass.draw(0..3, 0..1);
                }
                if let Some((_, _, (x, y, w, h))) = panes {
                    pass.set_scissor_rect(x, y, w.max(1), h.max(1));
                }
                pass.set_bind_group(0, bind, &[*off]);
                pass.draw(0..3, 0..1);
            }
            if let (Some((off, bind)), Some(pipe)) = (&qm, self.canvas.qm_pipe.as_ref()) {
                pass.set_pipeline(pipe.pipeline());
                pass.set_bind_group(0, bind, &[*off]);
                pass.draw(0..3, 0..1);
            }
        }

        let mut full = full;
        for (id, deltas) in full.textures_delta.set.drain() {
            for delta in &deltas {
                self.renderer.update_texture(&self.gpu.device, &self.gpu.queue, id, delta);
            }
        }
        let shapes = std::mem::take(&mut full.shapes);
        let jobs = self.ctx.tessellate(shapes, full.pixels_per_point);
        let sd = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: full.pixels_per_point,
        };
        let extra = self.renderer.update_buffers(&self.gpu.device, &self.gpu.queue, &mut enc, &jobs, &sd);
        {
            let mut pass = gpu::load_pass(&mut enc, target, "egui").forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &sd);
        }
        self.gpu.arena.flush(&self.gpu.queue);
        self.gpu.queue.submit(extra.into_iter().chain(std::iter::once(enc.finish())));
        for id in full.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
        if let Some(p) = self.thumb_due.take() {
            if self.persist && !self.home {
                self.write_thumb(settings::thumb_path(&p));
            }
        }
    }

    /// Keeps egui's textures in sync when a frame cannot be drawn.
    fn skip_frame(&mut self, mut full: egui::FullOutput) {
        for (id, deltas) in full.textures_delta.set.drain() {
            for delta in &deltas {
                self.renderer.update_texture(&self.gpu.device, &self.gpu.queue, id, delta);
            }
        }
        for id in full.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
    }
}

pub fn hit_test(ctx: &egui::Context, rect: &Cell<egui::Rect>, x_px: f32, y_px: f32) -> bool {
    let ppp = ctx.pixels_per_point();
    let p = egui::pos2(x_px / ppp, y_px / ppp);
    if !rect.get().contains(p) {
        return false;
    }
    match ctx.layer_id_at(p) {
        Some(l) => l.order == egui::Order::Background,
        None => true,
    }
}

/// Angle folded into -pi..pi.
pub fn wrap_pi(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a + PI).rem_euclid(TAU) - PI
}

pub fn zoom_label(z: f32) -> String {
    if z < 0.1 { format!("{:.1}%", z * 100.0) } else { format!("{:.0}%", z * 100.0) }
}

pub fn rot_label(r: f32) -> String {
    let d = wrap_pi(r).to_degrees();
    let d = if d.abs() < 0.05 { 0.0 } else { d };
    format!("{d:.0}°")
}

fn next_zoom(z: f32, up: bool) -> f32 {
    const STEPS: [f32; 17] = [0.05, 0.0833, 0.125, 0.1667, 0.25, 0.333, 0.5, 0.667, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 16.0, 32.0];
    if up {
        STEPS.iter().copied().find(|&s| s > z * 1.01).unwrap_or(32.0)
    } else {
        STEPS.iter().rev().copied().find(|&s| s < z * 0.99).unwrap_or(0.05)
    }
}
