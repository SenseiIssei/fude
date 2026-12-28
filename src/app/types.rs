//! Tools, dialogs, actions and the other small types the app is made of.

use std::path::PathBuf;
use std::time::Instant;

use winit::event::MouseButton;

use crate::depth::Depth;
use crate::gpu::Tex;
use crate::liquify;
use crate::raster::SelMode;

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
    /// The outline runs along the edges in the picture (maglasso.rs).
    MagLasso,
    Wand,
    /// Paints a selection that spreads to the nearest edge (selbrush.rs).
    SelBrush,
    /// The box to crop to (crop.rs).
    Crop,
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
    /// Comic panels: draw them, cut them (comic.rs).
    Panel,
}

pub const TOOLS: [(Tool, &str, &str); 24] = [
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
    (Tool::MagLasso, "Magnetic lasso", "L three times  (click or draw along an edge, Enter closes, Backspace takes back)"),
    (Tool::Wand, "Magic wand", "W  (select by colour)"),
    (Tool::SelBrush, "Selection brush", "W twice  (paint over a thing, Alt takes away)"),
    (Tool::Crop, "Crop", "C  (drag the box, Enter crops, Esc puts it back)"),
    (Tool::Text, "Text", "T  (click to write, drag for a frame, Esc ends)"),
    (Tool::Panel, "Comic panels", "(drag a frame, drag a line across panels to cut them)"),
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
    /// Ctrl+Alt + drag: brush size, measured from where the drag started. Alt + right
    /// button: up and down changes the hardness too, which was `hard0`.
    Size { size0: f32, hard0: Option<f32>, at: [f32; 2] },
    Rotate { angle0: f32, rot0: f32, center: [f32; 2], anchor: [f32; 2] },
    Zoom { start: [f32; 2], zoom0: f32, anchor_doc: [f32; 2], anchor: [f32; 2] },
    Pick,
    Move { start: [f32; 2], id: u64 },
    /// Free transform handle drag; the box as it was when the drag began.
    Xform { grab: Grab, start: [f32; 2], center0: [f32; 2], sx0: f32, sy0: f32, rot0: f32, pts0: Vec<[f32; 2]> },
    Shape { a: [f32; 2], b: [f32; 2], ellipse: bool, mode: SelMode },
    Lasso { pts: Vec<[f32; 2]>, mode: SelMode },
    /// The selection itself on its way to another place.
    MoveSel(crate::selcmd::Moved),
    /// The magnetic lasso with the pen down; the outline is in `App::mag`.
    Mag,
    SelBrush(Box<crate::selbrush::Paint>),
    Crop(Box<crate::crop::Pull>),
    /// Lasso fill: the outline being drawn.
    LassoFill { pts: Vec<[f32; 2]> },
    Gradient { a: [f32; 2] },
    /// Line or shape tool: drawn from `a` to `b`.
    Draw { a: [f32; 2], b: [f32; 2] },
    /// A point, handle or path of a shape layer.
    Vector(Box<crate::vectorui::VecDrag>),
    /// Writing: a selection, a new frame or a handle of a text.
    Text(Box<crate::textui::TextDrag>),
    /// A new panel or a cut, or the middle of focus lines.
    Comic { a: [f32; 2], b: [f32; 2], what: crate::comic::Pull },
    /// A guide being placed or moved (index into `guides`), and where it was (None: new).
    Guide { k: usize, from: Option<f32> },
    /// A perspective vanishing point being moved, and where it was.
    Vp { k: usize, from: [f32; 2] },
    /// An assistant's handle being moved, with the assistants from before for undo.
    Assist { k: usize, h: usize, before: Vec<crate::assist::Assist> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Line,
    Rect,
    Ellipse,
    Polygon,
    Star,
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
    /// The reference point.
    Pivot,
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
pub enum FilterKind {
    BrightContrast,
    Posterize,
    GradientMap,
    /// One of the filters in fx.rs.
    Fx(crate::fx::Kind),
}

#[allow(non_upper_case_globals)]
impl FilterKind {
    pub const Blur: Self = Self::Fx(crate::fx::Kind::Blur);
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
    Gradient(Box<crate::gradlib::Edit>),
    Press(Box<crate::color::PressDialog>),
    Filter { kind: FilterKind, v: [f32; crate::fx::VALUES] },
    /// Mixing the last step with what was there before.
    Fade { opacity: f32, mode: u32, name: &'static str },
    Confirm { after: After },
    ImageSize { w: u32, h: u32, keep: bool },
    SelModify { kind: u8, r: f32 },
    ColourRange(Box<crate::colour_range::State>),
    /// The saved selections.
    Saved(Box<crate::channels::State>),
    Refine(Box<crate::refine::State>),
    Seam(Box<crate::seam::State>),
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
    /// Colour balance, photo filter and the other adjustments tint.rs has a window for.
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
    /// Name for the picked frames of the timeline.
    FrameName { name: String },
    /// Name for the current dock layout.
    SaveWorkspace { name: String },
    /// Animation export; shows progress once running.
    ExportFrames(Box<crate::frames::Choice>),
    /// An animation being read (animin.rs).
    ImportFrames,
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
    ImportFrames,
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
    /// Arranging, locks, links, marks and comps (layercmd.rs).
    Layers(crate::layercmd::LayerCmd),
    /// Picks every layer in the panel (canvas/multi.rs).
    PickLayers,
    MergeVisible,
    FlattenImage,
    LevelsDialog,
    /// The last filter with the same settings.
    LastFilter,
    /// Mixes what the last filter or adjustment did with the pixels from before.
    Fade,
    /// Levels by themselves: 0 tone, 1 contrast, 2 colour.
    AutoLevels(u8),
    /// New adjustment layer of kind `adjust::KINDS[k]`.
    NewAdjust(u8),
    /// Opens the settings of the active adjustment layer.
    EditAdjust,
    /// Fill layers (fillui.rs): a new one by kind, settings, pattern from the picture.
    NewFill(u8),
    EditFill,
    DefinePattern,
    RasterizeLayer,
    /// Paths, shapes, balloons, speed lines, panels (pathui.rs).
    Path(crate::pathui::Cmd),
    /// File layers (files.rs).
    PlaceFile,
    OpenFile,
    ReloadFile,
    RelinkFile,
    /// Embedded objects (object.rs).
    Object(crate::object::Cmd),
    /// Layer styles (styleui.rs).
    StyleDialog,
    CopyStyle,
    PasteStyle,
    ClearStyle,
    ToggleStyle,
    RasterizeStyle,
    CurvesDialog,
    /// An adjustment with a window in tint.rs on the layer's pixels, by its place in
    /// `adjust::KINDS`.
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
    CropToContent,
    SeamScale,
    /// Opens the grow (0), shrink (1) or feather (2) dialog.
    SelModifyDialog(u8),
    Sel(crate::selcmd::Act),
    ColourRange,
    ContentFill,
    ModifySel { r: f32, soft: bool },
    Transform,
    Xf(crate::xformui::Act),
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
    ExportPalette,
    PaletteFromPicture,
    PixelMode,
    PixelGrid,
    EditGradient,
    ImportGradients,
    /// Reads a file of brushes from fude, Photoshop or Krita into new presets.
    ImportBrushes,
    /// Writes the presets the list shows to a file.
    ExportBrushes,
    /// The brush before this one.
    LastBrush,
    /// The brush in hand: back to its preset, into its preset, as a new preset.
    DiscardBrush,
    StoreBrush,
    NewBrush,
    /// Adds the built-in presets that are missing.
    BuiltInBrushes,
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
    pub(super) last: Option<[f32; 2]>,
    pub(super) at: Instant,
    pub(super) buf: Vec<u8>,
}
