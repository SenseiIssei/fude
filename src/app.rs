//! Application state, tools, input handling and frame rendering.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key, NamedKey};
use winit::window::Window;

use crate::brush::{self, Brush, PressureCurve, Sample, StrokeEngine};
use crate::canvas::{Canvas, Filter, StrokeStyle};
use crate::gpu::{self, Gpu, StampInstance, Tex, ViewUniform};
use crate::io;
use crate::pen::{self, PenEvent, PenPhase};
use crate::raster::{self, SelMode};
use crate::settings::{self, Settings};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Brush,
    Eraser,
    Fill,
    Gradient,
    Shape,
    Picker,
    Move,
    RectSel,
    EllipseSel,
    Lasso,
    Wand,
    Hand,
    Zoom,
    Rotate,
}

pub const TOOLS: [(Tool, &str, &str); 13] = [
    (Tool::Brush, "Brush", "B"),
    (Tool::Eraser, "Eraser", "E"),
    (Tool::Fill, "Fill", "G"),
    (Tool::Gradient, "Gradient", "Shift+G  (drag, Shift snaps to 15°)"),
    (Tool::Shape, "Line and shapes", "U  (Shift: 15°, square, circle)"),
    (Tool::Picker, "Eyedropper", "I  (or hold Alt)"),
    (Tool::Move, "Move layer", "V"),
    (Tool::RectSel, "Rectangle select", "M"),
    (Tool::EllipseSel, "Ellipse select", "Shift+M"),
    (Tool::Lasso, "Lasso", "L"),
    (Tool::Wand, "Magic wand", "W  (select by colour)"),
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

enum Drag {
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
    Xform { grab: Grab, start: [f32; 2], center0: [f32; 2], sx0: f32, sy0: f32, rot0: f32 },
    Shape { a: [f32; 2], b: [f32; 2], ellipse: bool, mode: SelMode },
    Lasso { pts: Vec<[f32; 2]>, mode: SelMode },
    Gradient { a: [f32; 2] },
    /// Line or shape tool: drawn from `a` to `b`.
    Draw { a: [f32; 2], b: [f32; 2] },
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
const GROUP_NO_PIXELS: &str ="A group holds layers but has no pixels. Pick a layer inside it";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FilterKind {
    HueSat,
    BrightContrast,
    Blur,
    Posterize,
    Sharpen,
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
    NewDoc { w: u32, h: u32, bg: usize },
    Filter { kind: FilterKind, a: f32, b: f32, c: f32 },
    Confirm { after: After },
    ImageSize { w: u32, h: u32, keep: bool },
    SelModify { kind: u8, r: f32 },
    /// `anchor` 0..9, row major: where the old picture sits in the new canvas.
    CanvasSize { w: u32, h: u32, anchor: usize },
    Recovery,
    Shortcuts,
    /// Input black, input white, gamma, output black, output white; histogram of the layer.
    Levels { v: [f32; 5], hist: Vec<u32> },
    /// Points per channel (0 all, 1 red, 2 green, 3 blue), the channel shown, the point
    /// being dragged.
    Curves { pts: [Vec<[f32; 2]>; 4], ch: usize, drag: Option<usize>, hist: Vec<u32> },
}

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
    CurvesDialog,
    ToggleClip,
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
    ModifySel { r: f32, soft: bool },
    Transform,
    TransformApply,
    TransformCancel,
    ClearLayer,
    FillFg,
    SelectAll,
    Deselect,
    InvertSel,
    Filter(FilterKind),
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
    pub fill_merged: bool,
    pub pick_merged: bool,
    pub sel_mode: SelMode,
    pub sym_x: bool,
    pub sym_y: bool,
    pub ui_hidden: bool,
    pub dialog: Dialog,
    pub actions: Vec<Action>,
    pub thumbs: HashMap<u64, Thumb>,
    pub path: Option<PathBuf>,
    pub status: String,
    status_at: Instant,
    pub canvas_rect: Rc<Cell<egui::Rect>>,
    pub hover: Option<[f32; 2]>,
    pub last_pen: Option<PenEvent>,
    pub exit: bool,
    pub pending_open: Option<PathBuf>,
    pub saved_revision: u64,
    pub settings: Settings,
    pub ui: crate::ui::UiState,
    /// Animated view change in progress.
    pub goal: Option<ViewGoal>,
    last_tick: Instant,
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
    /// The self test copies here instead of the system clipboard.
    pub(crate) test_clipboard: Option<(u32, u32, Vec<u8>)>,

    engine: StrokeEngine,
    stamps: Vec<StampInstance>,
    pen_buf: Vec<PenEvent>,
    drag: Drag,
    drag_src: Option<Src>,
    last_end: Option<Sample>,
    mouse: [f32; 2],
    mods: winit::keyboard::ModifiersState,
    space: bool,
    rkey: bool,
    save_tx: mpsc::Sender<SaveResult>,
    save_rx: mpsc::Receiver<SaveResult>,
    saving: bool,
    last_autosave: Instant,
    title: String,
    needs_fit: bool,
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
        // FUDE_DOC=WxH starts straight on a canvas; otherwise the start screen holds only a
        // tiny placeholder canvas so nothing big sits in video memory before it is needed.
        let start_doc: Option<(u32, u32)> = std::env::var("FUDE_DOC").ok().and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        });
        let home = start_doc.is_none();
        let (dw, dh) = start_doc.unwrap_or((16, 16));
        let canvas = Canvas::new(&gpu, dw, dh, Some([1.0, 1.0, 1.0]));
        let recent_files = settings
            .text("recent_files")
            .split('|')
            .filter(|s| !s.trim().is_empty())
            .map(|s| PathBuf::from(s.trim()))
            .collect();
        let brushes = brush::presets();
        let erasers = brush::eraser_presets();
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
            fill_merged: true,
            pick_merged: true,
            sel_mode: SelMode::Replace,
            sym_x: false,
            sym_y: false,
            ui_hidden: false,
            dialog,
            actions: Vec::new(),
            thumbs: HashMap::new(),
            path: None,
            status: String::new(),
            status_at: Instant::now(),
            canvas_rect: Rc::new(Cell::new(egui::Rect::NOTHING)),
            hover: None,
            last_pen: None,
            exit: false,
            pending_open: None,
            saved_revision: 0,
            settings,
            ui: Default::default(),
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
            test_clipboard: None,
            shape: ShapeKind::Line,
            shape_fill: false,
            wand_tolerance: 24,
            wand_contiguous: true,
            wand_merged: false,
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
            title: String::new(),
            needs_fit: true,
            gpu,
        }
    }

    pub fn doc_size(&self) -> [f32; 2] {
        [self.canvas.w as f32, self.canvas.h as f32]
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

    fn remember_color(&mut self) {
        let c = self.color;
        self.recent.retain(|r| (r[0] - c[0]).abs() + (r[1] - c[1]).abs() + (r[2] - c[2]).abs() > 0.01);
        self.recent.insert(0, c);
        self.recent.truncate(24);
    }

    pub fn canvas_hit(&self, x_px: f32, y_px: f32) -> bool {
        hit_test(&self.ctx, &self.canvas_rect, x_px, y_px)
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

    fn area_center(&self) -> [f32; 2] {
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

    /// Strokes the shape with the current brush as a live, not yet committed stroke.
    fn preview_shape(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.canvas.cancel_stroke();
        if (b[0] - a[0]).abs() < 0.5 && (b[1] - a[1]).abs() < 0.5 {
            return;
        }
        let brush = Brush { smoothing: 0.0, ..self.brush.clone() };
        let style = StrokeStyle { color: self.color, opacity: brush.opacity, erase: false, grain: brush.grain, grain_scale: brush.grain_scale };
        if !self.canvas.begin_stroke(&self.gpu, style) {
            return;
        }
        let doc = self.doc_size();
        self.engine.mirror_x = self.sym_x.then_some(doc[0] * 0.5);
        self.engine.mirror_y = self.sym_y.then_some(doc[1] * 0.5);
        let mut pts = self.shape_path(a, b);
        if self.shape != ShapeKind::Line {
            pts.push(pts[0]);
        }
        let s = |q: [f32; 2]| Sample { x: q[0], y: q[1], pressure: 1.0, tilt: [0.0, 0.0] };
        self.stamps.clear();
        self.engine.begin(s(pts[0]), &brush, &mut self.stamps);
        for &q in &pts[1..] {
            self.engine.add(s(q), &brush, &mut self.stamps);
        }
        self.engine.end(&brush, &mut self.stamps);
        self.canvas.add_stamps(&mut self.gpu, &self.stamps);
    }

    /// Selects by colour around a document point, combined with the current selection.
    pub(crate) fn magic_wand(&mut self, d: [f32; 2]) {
        let (x, y) = (d[0].floor() as i32, d[1].floor() as i32);
        let px = if self.wand_merged || self.canvas.active_is_group() {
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
        self.canvas.set_selection(&self.gpu, mask, outlines);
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

    pub(crate) fn pointer_down(&mut self, p: Pointer) {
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
        let plain = !p.barrel && !self.space && !self.rkey && matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left));
        if plain && matches!(self.tool, Tool::Brush | Tool::Eraser) && self.mods.control_key() && self.mods.alt_key() {
            self.drag = Drag::Size { x0: p.pos[0], size0: self.current_brush().size, at: p.pos };
            self.window.request_redraw();
            return;
        }
        // While transforming, every editing tool works the box; view tools stay view tools.
        if let Some(x) = &self.canvas.xform {
            if !matches!(tool, Tool::Hand | Tool::Zoom | Tool::Rotate) {
                let grab = self.xform_hit(p.pos);
                self.drag = Drag::Xform { grab, start: d, center0: x.center, sx0: x.sx, sy0: x.sy, rot0: x.rot };
                self.window.request_redraw();
                return;
            }
        }
        // Painting tools need a layer with pixels, not a group.
        if self.canvas.active_is_group() && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::Shape | Tool::Gradient) {
            self.say(GROUP_NO_PIXELS);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        match tool {
            t @ (Tool::Brush | Tool::Eraser) => {
                let erase = t == Tool::Eraser;
                let b = if erase { self.eraser.clone() } else { self.brush.clone() };
                let smudge = !erase && b.smudge;
                let ok = if smudge {
                    self.canvas.begin_smudge(&self.gpu, b.opacity)
                } else {
                    let style = StrokeStyle { color: self.color, opacity: b.opacity, erase, grain: b.grain, grain_scale: b.grain_scale };
                    self.canvas.begin_stroke(&self.gpu, style)
                };
                if !ok {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                // Mirrored dabs would smear against each other, so smudge ignores symmetry.
                self.engine.mirror_x = self.sym_x.then_some(doc[0] * 0.5).filter(|_| !smudge);
                self.engine.mirror_y = self.sym_y.then_some(doc[1] * 0.5).filter(|_| !smudge);
                let s = self.sample(&p);
                self.stamps.clear();
                match self.last_end.filter(|_| self.mods.shift_key()) {
                    Some(last) => {
                        let straight = Brush { smoothing: 0.0, ..b.clone() };
                        self.engine.begin(last, &straight, &mut self.stamps);
                        self.engine.add(s, &straight, &mut self.stamps);
                    }
                    None => self.engine.begin(s, &b, &mut self.stamps),
                }
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.last_end = Some(s);
                self.drag = Drag::Stroke { erase };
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
                if let Some(l) = self.canvas.active_layer() {
                    self.drag = Drag::Move { start: d, id: l.id };
                    self.canvas.move_offset = Some((l.id, [0, 0]));
                }
            }
            Tool::RectSel | Tool::EllipseSel => {
                let mode = self.sel_mode_now();
                self.drag = Drag::Shape { a: d, b: d, ellipse: self.tool == Tool::EllipseSel, mode };
            }
            Tool::Lasso => {
                let mode = self.sel_mode_now();
                self.drag = Drag::Lasso { pts: vec![d], mode };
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
        match &mut self.drag {
            Drag::None => {}
            Drag::Stroke { erase } => {
                let erase = *erase;
                let s = self.sample(&p);
                self.stamps.clear();
                let b = if erase { &self.eraser } else { &self.brush };
                self.engine.add(s, b, &mut self.stamps);
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.last_end = Some(s);
            }
            Drag::Xform { grab, start, center0, sx0, sy0, rot0 } => {
                let (grab, start, center0, sx0, sy0, rot0) = (*grab, *start, *center0, *sx0, *sy0, *rot0);
                let d = self.view.screen_to_doc(p.pos, doc);
                let shift = self.mods.shift_key();
                if let Some(x) = self.canvas.xform.as_mut() {
                    let [w, h] = x.size();
                    match grab {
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
                        Grab::Move => None,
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
                let mut d = self.view.screen_to_doc(p.pos, doc);
                if self.mods.shift_key() {
                    // Square / circle
                    let s = (d[0] - a[0]).abs().max((d[1] - a[1]).abs());
                    d = [a[0] + s * (d[0] - a[0]).signum(), a[1] + s * (d[1] - a[1]).signum()];
                }
                *b = d;
            }
            Drag::Draw { a, .. } => {
                let a = *a;
                let nb = self.shape_end(a, self.view.screen_to_doc(p.pos, doc));
                self.drag = Drag::Draw { a, b: nb };
                if !self.shape_fill {
                    self.preview_shape(a, nb);
                }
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
            Drag::Lasso { pts, .. } => {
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

    pub(crate) fn pointer_up(&mut self, _p: Pointer) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.drag_src = None;
        match drag {
            Drag::Stroke { erase } => {
                self.stamps.clear();
                let b = if erase { &self.eraser } else { &self.brush };
                self.engine.end(b, &mut self.stamps);
                let smudge = self.canvas.smudging();
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.end_stroke(&mut self.gpu, if erase { "Erase" } else { "Brush stroke" });
                if !erase && !smudge {
                    self.remember_color();
                }
            }
            Drag::Move { .. } => self.canvas.commit_move(&mut self.gpu),
            Drag::Draw { a, b } => {
                let tiny = (b[0] - a[0]).abs() < 1.0 && (b[1] - a[1]).abs() < 1.0;
                if self.shape_fill {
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
                            let style = StrokeStyle { color: self.color, opacity: self.brush.opacity, erase: false, grain: 0.0, grain_scale: 1.0 };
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
                        self.canvas.clear_selection();
                    }
                } else {
                    let poly = if ellipse { raster::ellipse_poly(a, b) } else { raster::rect_poly(a, b) };
                    self.apply_selection(poly, mode);
                }
            }
            Drag::Lasso { pts, mode } => {
                if pts.len() >= 3 {
                    self.apply_selection(pts, mode);
                } else if mode == SelMode::Replace {
                    self.canvas.clear_selection();
                }
            }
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
        self.canvas.set_selection(&self.gpu, mask, outlines);
    }

    fn pick(&mut self, d: [f32; 2]) {
        let merged = self.pick_merged || self.canvas.active_is_group();
        if let Some(c) = self.canvas.pick(&mut self.gpu, d[0].floor() as i32, d[1].floor() as i32, merged) {
            if c[3] > 0.0 {
                self.set_color([c[0], c[1], c[2]]);
            }
        }
    }

    pub(crate) fn flood_fill(&mut self, d: [f32; 2]) {
        let (x, y) = (d[0].floor() as i32, d[1].floor() as i32);
        if x < 0 || y < 0 || x >= self.canvas.w as i32 || y >= self.canvas.h as i32 {
            return;
        }
        if let Some(s) = &self.canvas.sel {
            if s.mask[(y as u32 * self.canvas.w + x as u32) as usize] == 0 {
                return;
            }
        }
        let pixels = if self.fill_merged {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        };
        let sel = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let res = raster::flood_fill(&pixels, self.canvas.w, self.canvas.h, x, y, self.fill_tolerance, self.fill_expand, sel);
        drop(pixels);
        if let Some((r, cov)) = res {
            let style = StrokeStyle { color: self.color, opacity: 1.0, erase: false, grain: 0.0, grain_scale: 1.0 };
            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Fill");
            self.remember_color();
        }
    }

    /// Handles queued pen samples. Returns pointer events for egui: in left-handed mode the
    /// pen never reaches the UI as a mouse, so hover and clicks are passed on from here.
    pub fn process_pen(&mut self) -> Vec<egui::Event> {
        let mut ui_events = Vec::new();
        let mut buf = std::mem::take(&mut self.pen_buf);
        pen::drain(&mut buf);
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

    /// A key press for the self test, through the same path as the keyboard.
    pub(crate) fn shortcut_test(&mut self, k: NamedKey) {
        self.shortcut(&Key::Named(k), false);
    }

    fn mouse_pointer(&self, b: MouseButton) -> Pointer {
        Pointer { pos: self.mouse, pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(b) }
    }

    /// Window events the canvas cares about. egui has already seen them.
    pub fn on_window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = [position.x as f32, position.y as f32];
                if let Some(Src::Mouse(b)) = self.drag_src {
                    let p = self.mouse_pointer(b);
                    self.pointer_move(p);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => {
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
                match &event.logical_key {
                    Key::Named(NamedKey::Space) => self.space = down,
                    Key::Character(c) if c.eq_ignore_ascii_case("r") && !self.mods.control_key() => {
                        if !self.ctx.egui_wants_keyboard_input() {
                            if down && self.mods.shift_key() {
                                self.actions.push(Action::ResetRotation);
                            }
                            self.rkey = down;
                        }
                    }
                    _ => {}
                }
                if down && !self.ctx.egui_wants_keyboard_input() {
                    self.shortcut(&event.logical_key, event.repeat);
                }
            }
            WindowEvent::Focused(false) => {
                self.space = false;
                self.rkey = false;
            }
            WindowEvent::DroppedFile(path) => {
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if ext == "fude" {
                    self.actions.push(Action::OpenPath(path.clone()));
                } else {
                    self.place_image(path.clone());
                }
            }
            _ => {}
        }
    }

    fn shortcut(&mut self, key: &Key, repeat: bool) {
        let ctrl = self.mods.control_key();
        let shift = self.mods.shift_key();
        let alt = self.mods.alt_key();
        let a = match key {
            Key::Named(NamedKey::Tab) if !repeat => Some(Action::ToggleUi),
            Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) if alt => Some(Action::FillFg),
            Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) => Some(Action::ClearLayer),
            Key::Named(NamedKey::Enter) if self.canvas.xform.is_some() && !repeat => Some(Action::TransformApply),
            Key::Named(NamedKey::Escape) => {
                if self.palette.is_some() {
                    self.palette = None;
                } else if self.canvas.xform.is_some() && matches!(self.drag, Drag::None | Drag::Xform { .. }) {
                    self.drag = Drag::None;
                    self.drag_src = None;
                    self.actions.push(Action::TransformCancel);
                } else if self.canvas.smudging() {
                    // A smudge has already changed the layer: finish it so it can be undone.
                    self.canvas.end_stroke(&mut self.gpu, "Smudge");
                    self.drag = Drag::None;
                    self.drag_src = None;
                } else if !matches!(self.drag, Drag::None) {
                    self.canvas.cancel_gradient();
                    self.canvas.cancel_stroke();
                    self.canvas.move_offset = None;
                    self.canvas.mark_all_dirty();
                    self.drag = Drag::None;
                    self.drag_src = None;
                } else if self.canvas.sel.is_some() {
                    self.canvas.clear_selection();
                }
                None
            }
            Key::Character(c) => {
                let c = c.to_ascii_lowercase();
                match (ctrl, c.as_str()) {
                    (true, "z") if shift => Some(Action::Redo),
                    (true, "z") => Some(Action::Undo),
                    (true, "y") => Some(Action::Redo),
                    (true, "s") if shift => Some(Action::SaveAs),
                    (true, "s") => Some(Action::Save),
                    (true, "o") => Some(Action::Open),
                    (true, "n") if shift => Some(Action::NewLayer),
                    (true, "n") => Some(Action::New),
                    (true, "e") if shift => Some(Action::ExportPng),
                    (true, "e") => Some(Action::MergeDown),
                    (true, "j") => Some(Action::DuplicateLayer),
                    (true, "g") if alt => Some(Action::ToggleClip),
                    (true, "g") if shift => Some(Action::Ungroup),
                    (true, "g") => Some(Action::GroupLayer),
                    (true, "c") if alt => Some(Action::CanvasSizeDialog),
                    (true, "i") if alt => Some(Action::ImageSizeDialog),
                    (true, "c") if shift => Some(Action::CopyMerged),
                    (true, "c") => Some(Action::Copy),
                    (true, "x") => Some(Action::Cut),
                    (true, "v") => Some(Action::Paste),
                    (true, "t") => Some(Action::Transform),
                    (true, "a") => Some(Action::SelectAll),
                    (true, "d") => Some(Action::Deselect),
                    (true, "i") if shift => Some(Action::InvertSel),
                    (true, "i") => Some(Action::Invert),
                    (true, "u") => Some(Action::Filter(FilterKind::HueSat)),
                    (true, "l") => Some(Action::LevelsDialog),
                    (true, "m") => Some(Action::CurvesDialog),
                    (true, "0") => Some(Action::Fit),
                    (true, "1") => Some(Action::ActualSize),
                    (true, "+") | (true, "=") => Some(Action::ZoomIn),
                    (true, "-") => Some(Action::ZoomOut),
                    (true, "w") => Some(Action::Close),
                    (true, "[") => Some(Action::RotateBy(-15.0)),
                    (true, "]") => Some(Action::RotateBy(15.0)),
                    (true, _) => None,
                    (false, k) => {
                        if !repeat {
                            match k {
                                "b" => self.tool = Tool::Brush,
                                "e" => self.tool = Tool::Eraser,
                                "g" => self.tool = if shift { Tool::Gradient } else { Tool::Fill },
                                "i" => self.tool = Tool::Picker,
                                "v" => self.tool = Tool::Move,
                                "m" => self.tool = if shift { Tool::EllipseSel } else { Tool::RectSel },
                                "l" => self.tool = Tool::Lasso,
                                "w" => self.tool = Tool::Wand,
                                "u" => self.tool = Tool::Shape,
                                "h" => self.tool = Tool::Hand,
                                "z" => self.tool = Tool::Zoom,
                                "x" => {
                                    std::mem::swap(&mut self.color, &mut self.bg);
                                    let c = self.color;
                                    self.set_color(c);
                                }
                                "d" => {
                                    self.set_color([0.0, 0.0, 0.0]);
                                    self.bg = [1.0, 1.0, 1.0];
                                }
                                "f" => self.actions.push(Action::FlipView),
                                _ => {}
                            }
                        }
                        match k {
                            "[" if shift => {
                                let b = self.current_brush_mut();
                                b.hardness = (b.hardness - 0.1).max(0.0);
                            }
                            "]" if shift => {
                                let b = self.current_brush_mut();
                                b.hardness = (b.hardness + 0.1).min(1.0);
                            }
                            "[" => {
                                let b = self.current_brush_mut();
                                b.size = (b.size / 1.15).max(1.0);
                            }
                            "]" => {
                                let b = self.current_brush_mut();
                                b.size = (b.size * 1.15).min(2000.0);
                            }
                            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && !repeat => {
                                let n = (d.as_bytes()[0] - b'0') as f32;
                                let v = if n == 0.0 { 1.0 } else { n / 10.0 };
                                self.current_brush_mut().opacity = v;
                                self.say(format!("Opacity {}%", (v * 100.0) as i32));
                            }
                            _ => {}
                        }
                        None
                    }
                }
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
        }
    }

    fn run_action(&mut self, a: Action) {
        if self.canvas.stroke_active() && !matches!(a, Action::ToggleUi | Action::FlipView) {
            return;
        }
        // The start screen has no document: only what leads to one, or out.
        if self.home
            && !matches!(
                a,
                Action::New | Action::NewConfirmed | Action::Open | Action::OpenConfirmed | Action::OpenPath(_) | Action::Quit | Action::RestoreRecovery | Action::DiscardRecovery
            )
        {
            return;
        }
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
                | Action::ToggleUi => {}
                _ => self.canvas.apply_transform(&mut self.gpu),
            }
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
                    | Action::Filter(_)
                    | Action::Invert
                    | Action::Desaturate
                    | Action::FlipLayerH
                    | Action::FlipLayerV
                    | Action::ToggleClip
                    | Action::LevelsDialog
                    | Action::CurvesDialog
            )
        {
            self.say(GROUP_NO_PIXELS);
            return;
        }
        match a {
            Action::Transform => {
                if self.canvas.begin_transform(&mut self.gpu) {
                    self.say("Drag the box: corners scale (Shift: free), edges stretch, outside rotates. Enter applies, Esc cancels");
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
            Action::ModifySel { r, soft } => self.modify_selection(r, soft),
            Action::CropToSelection => match self.canvas.sel.as_ref().map(|s| s.bounds) {
                Some(r) if !r.is_empty() => {
                    self.canvas.resize(&mut self.gpu, r.w(), r.h(), Some([-r.x0, -r.y0]), "Crop");
                    self.fit_view();
                    self.say(format!("Cropped to {} x {} px", r.w(), r.h()));
                }
                _ => self.say("Select the area to crop to first"),
            },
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
            Action::NewConfirmed => self.dialog = Dialog::NewDoc { w: self.canvas.w, h: self.canvas.h, bg: 0 },
            Action::Open => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Open };
                } else {
                    self.run_action(Action::OpenConfirmed);
                }
            }
            Action::OpenConfirmed => {
                let file = rfd::FileDialog::new()
                    .add_filter("Images", &["fude", "png", "jpg", "jpeg"])
                    .add_filter("Fude", &["fude"])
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
            Action::ExportPng | Action::ExportJpeg | Action::ExportPsd => {
                let (ext, label) = match a {
                    Action::ExportPng => ("png", "PNG"),
                    Action::ExportJpeg => ("jpg", "JPEG"),
                    _ => ("psd", "Photoshop"),
                };
                let name = self.path.as_deref().map(io::file_stem).unwrap_or_else(|| "Untitled".into());
                if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file() {
                    self.export(io::ensure_ext(p, ext), ext);
                }
            }
            Action::PlaceImage => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg"]).pick_file() {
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
                if self.canvas.active_is_group() {
                    self.say(GROUP_NO_PIXELS);
                } else {
                    let mask = self.canvas.alpha_mask(&self.gpu, i);
                    let mode = self.sel_mode_now();
                    self.set_selection_mask(mask, mode);
                    if self.canvas.sel.is_none() {
                        self.say("The layer is empty");
                    }
                }
            }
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
                let style = StrokeStyle { color: self.color, opacity: 1.0, erase: false, grain: 0.0, grain_scale: 1.0 };
                self.canvas.apply_full(&mut self.gpu, style, "Fill");
            }
            Action::SelectAll => {
                let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                let mask = vec![255u8; (self.canvas.w * self.canvas.h) as usize];
                self.canvas.set_selection(&self.gpu, mask, vec![vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]]);
            }
            Action::Deselect => self.canvas.clear_selection(),
            Action::InvertSel => {
                let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                let (mask, mut outlines) = match &self.canvas.sel {
                    Some(s) => (s.mask.iter().map(|v| 255 - v).collect(), s.outlines.clone()),
                    None => (vec![255u8; (self.canvas.w * self.canvas.h) as usize], Vec::new()),
                };
                outlines.push(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
                self.canvas.set_selection(&self.gpu, mask, outlines);
            }
            Action::Filter(kind) => {
                let (a, b, c) = match kind {
                    FilterKind::Blur => (4.0, 0.0, 0.0),
                    FilterKind::Posterize => (6.0, 0.0, 0.0),
                    FilterKind::Sharpen => (0.5, 0.0, 0.0),
                    _ => (0.0, 0.0, 0.0),
                };
                self.dialog = Dialog::Filter { kind, a, b, c };
                self.update_filter_preview();
            }
            Action::Invert => self.canvas.apply_filter(&mut self.gpu, Filter::Invert, "Invert"),
            Action::Desaturate => self.canvas.apply_filter(&mut self.gpu, Filter::Desaturate, "Desaturate"),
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
                match io::load_fude(&p) {
                    Ok(doc) => {
                        self.load_doc(doc);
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
        }
        self.window.request_redraw();
    }

    pub fn update_filter_preview(&mut self) {
        let lut = match &self.dialog {
            Dialog::Levels { v, .. } => {
                let t = raster::levels_table(*v);
                Some(raster::pack_lut(&t, [&IDENTITY_TABLE; 3]))
            }
            Dialog::Curves { pts, .. } => {
                let [m, r, g, b] = [0, 1, 2, 3].map(|k| raster::curve_table(&pts[k]));
                Some(raster::pack_lut(&m, [&r, &g, &b]))
            }
            _ => None,
        };
        if let Some(lut) = lut {
            self.canvas.set_lut(&self.gpu, &lut);
            self.canvas.preview_filter(&mut self.gpu, Filter::Lut);
            return;
        }
        if let Dialog::Filter { kind, a, b, c } = self.dialog {
            let f = match kind {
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
        for (_, t) in self.thumbs.drain() {
            self.renderer.free_texture(&t.id);
        }
        self.canvas = c;
        self.goal = None;
        self.palette = None;
        self.drag = Drag::None;
        self.drag_src = None;
        self.last_end = None;
        self.saved_revision = 0;
    }

    pub fn new_document(&mut self, w: u32, h: u32, bg: Option<[f32; 3]>) {
        let max = self.gpu.max_tex.min(16384);
        let (w, h) = (w.clamp(16, max), h.clamp(16, max));
        // Free the old document's video memory before the new one is made.
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None));
        self.replace_canvas(Canvas::new(&self.gpu, w, h, bg));
        self.path = None;
        self.home = false;
        self.fit_view();
    }

    /// Back to the start screen, with only a tiny placeholder canvas in memory.
    pub fn go_home(&mut self) {
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None));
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
        let _ = std::thread::Builder::new().name("thumb".into()).spawn(move || {
            for p in px.chunks_exact_mut(4) {
                p[3] = 255;
            }
            if let Some(d) = dest.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = image::save_buffer(&dest, &px, tw, th, image::ExtendedColorType::Rgba8);
        });
    }

    fn load_doc(&mut self, doc: io::DocData) {
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None));
        let mut c = Canvas::new(&self.gpu, doc.w, doc.h, None);
        c.remove_all_layers();
        for l in &doc.layers {
            let i = if l.group {
                let g = c.create_group(&self.gpu, &l.name);
                c.layers.push(g);
                c.layers.len() - 1
            } else {
                let i = c.push_layer_raw(&self.gpu, &l.name);
                c.upload_layer(&self.gpu, i, &l.rgba);
                i
            };
            let layer = &mut c.layers[i];
            layer.opacity = l.opacity;
            layer.blend = l.blend;
            layer.visible = l.visible;
            layer.lock_alpha = l.lock_alpha;
            layer.clip = l.clip;
            layer.open = l.open;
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
        self.replace_canvas(c);
        self.home = false;
        self.fit_view();
    }

    pub fn open_path(&mut self, p: PathBuf) {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if ext == "fude" {
            match io::load_fude(&p) {
                Ok(doc) => {
                    self.load_doc(doc);
                    self.say(format!("Opened {}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p.clone());
                    self.path = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else {
            match io::import_image(&p) {
                Ok((w, h, data)) => {
                    self.new_document(w, h, None);
                    self.canvas.upload_layer(&self.gpu, 0, &data);
                    self.canvas.layers[0].name = io::file_stem(&p);
                    self.saved_revision = 0;
                    self.say(format!("Opened {}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        }
    }

    /// Copies the selection (or everything painted) to the clipboard as a picture.
    fn copy(&mut self, merged: bool, cut: bool) {
        let Some((r, px)) = self.canvas.copy_pixels(&mut self.gpu, merged) else {
            self.say("Nothing to copy here");
            return;
        };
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
            let style = StrokeStyle { color: [0.0; 3], opacity: 1.0, erase: true, grain: 0.0, grain_scale: 1.0 };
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
        io::premultiply(&mut px);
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

    fn place_image(&mut self, p: PathBuf) {
        match io::import_image(&p) {
            Ok((w, h, data)) => {
                self.canvas.add_layer_with_pixels(&self.gpu, &io::file_stem(&p), w, h, &data);
                if w > self.canvas.w || h > self.canvas.h {
                    self.say("The image is larger than the canvas and was cropped");
                }
            }
            Err(e) => self.say(format!("Could not place image: {e}")),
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
                    rgba: if l.group { Vec::new() } else { self.canvas.read_layer(&self.gpu, i) },
                }
            })
            .collect();
        io::DocData { w: self.canvas.w, h: self.canvas.h, active: self.canvas.active, layers }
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
            let r = io::save_fude(&path, &doc);
            drop(doc);
            let res = match r {
                Ok(()) => SaveResult { message: format!("Saved {}", path.display()), ok: true, path: Some(path), revision, recovery },
                Err(e) => SaveResult { message: format!("Save failed: {e}"), ok: false, path: None, revision, recovery },
            };
            let _ = tx.send(res);
            window.request_redraw();
        });
    }

    fn export(&mut self, path: PathBuf, ext: &str) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        let merged = self.canvas.read_composite(&mut self.gpu);
        let doc = if ext == "psd" { Some(self.collect_doc()) } else { None };
        let tx = self.save_tx.clone();
        let window = self.window.clone();
        let ext = ext.to_string();
        let revision = self.canvas.revision;
        self.say("Exporting...");
        let _ = std::thread::Builder::new().name("export".into()).spawn(move || {
            let r = match (ext.as_str(), doc) {
                ("psd", Some(doc)) => io::export_psd(&path, &doc, merged),
                ("jpg", _) => io::export_jpeg(&path, merged, w, h),
                _ => io::export_png(&path, merged, w, h),
            };
            let message = match &r {
                Ok(()) => format!("Exported {}", path.display()),
                Err(e) => format!("Export failed: {e}"),
            };
            let _ = tx.send(SaveResult { message, ok: false, path: None, revision, recovery: true });
            window.request_redraw();
        });
    }

    pub(crate) fn poll_saves(&mut self) {
        while let Ok(r) = self.save_rx.try_recv() {
            if r.path.is_some() || !r.ok {
                self.saving = false;
            }
            if r.ok && !r.recovery {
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

    /// Writes a recovery copy every few minutes while there are unsaved changes.
    pub fn autosave_due(&mut self) -> Option<Instant> {
        if !self.is_dirty() || self.saved_revision == u64::MAX && self.canvas.revision == 0 {
            return None;
        }
        let due = self.last_autosave + Duration::from_secs(180);
        if Instant::now() >= due && matches!(self.drag, Drag::None) && !self.saving {
            self.last_autosave = Instant::now();
            self.save_to(settings::recovery_path(), true);
            return Some(self.last_autosave + Duration::from_secs(180));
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
            .map(|s| s.outlines.iter().map(|o| o.iter().map(to).collect()).collect())
            .unwrap_or_default();
        let (active, closed) = match &self.drag {
            Drag::Shape { a, b, ellipse, .. } => {
                let poly = if *ellipse { raster::ellipse_poly(*a, *b) } else { raster::rect_poly(*a, *b) };
                (poly.iter().map(to).collect(), true)
            }
            Drag::Lasso { pts, .. } => (pts.iter().map(to).collect(), false),
            Drag::Draw { a, b } if self.shape_fill => (self.shape_path(*a, *b).iter().map(to).collect(), true),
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
        let ids: Vec<u64> = self.canvas.layers.iter().map(|l| l.id).collect();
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
            if Some(l.id) == stroke_layer || budget == 0 || l.group {
                continue;
            }
            if self.thumbs.get(&l.id).map(|t| t.rev == l.rev).unwrap_or(false) {
                continue;
            }
            budget -= 1;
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
            let u = ViewUniform {
                m: [k, 0.0, 0.0, k],
                t: [w * 0.5 - k * tw as f32 * 0.5, h * 0.5 - k * th as f32 * 0.5],
                doc_size: [w, h],
                paste: [0.16, 0.165, 0.18, 1.0],
                target_size: [tw as f32, th as f32],
                scale: k,
                checker: 4.0,
            };
            let off = self.gpu.arena.push(&u);
            let bind = self.gpu.view_bind(&l.tex.view);
            let t = self.thumbs.get_mut(&l.id).unwrap();
            t.rev = l.rev;
            let mut pass = gpu::load_pass(enc, &t.tex.view, "thumb");
            pass.set_pipeline(&self.gpu.thumb_pipeline);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
        if budget == 0 {
            self.window.request_redraw();
        }
    }

    pub fn view_uniform(&self) -> ViewUniform {
        let z = self.view.zoom;
        let (s, c) = self.view.rot.sin_cos();
        let fx = if self.view.flip { -1.0 } else { 1.0 };
        let m = [fx * c / z, fx * s / z, -s / z, c / z];
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let p = self.view.pan;
        let t = [w * 0.5 - (m[0] * p[0] + m[1] * p[1]), h * 0.5 - (m[2] * p[0] + m[3] * p[1])];
        ViewUniform {
            m,
            t,
            doc_size: [w, h],
            paste: [0.106, 0.11, 0.122, 1.0],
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
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        self.update_title();
    }

    /// Canvas view plus UI into any target of the surface format.
    pub fn draw_frame(&mut self, target: &wgpu::TextureView, size: [u32; 2], full: egui::FullOutput) {
        let mut enc = self.gpu.encoder("frame");
        if !self.home {
            self.canvas.render(&mut self.gpu, &mut enc);
            self.update_thumbs(&mut enc);
        }
        let bind = (!self.home).then(|| {
            let vu = self.view_uniform();
            (self.gpu.arena.push(&vu), self.gpu.view_bind(&self.canvas.final_tex().view))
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
                pass.set_pipeline(&self.gpu.view_pipeline);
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
