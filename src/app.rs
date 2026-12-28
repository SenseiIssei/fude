//! Application state, tools, input handling and frame rendering.

mod commands;
mod document;
mod filters;
mod frame;
mod input;
mod palette;
mod select;
mod snap;
mod types;
mod view;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use winit::window::Window;

use crate::brush::{self, Brush, PressureCurve, Sample, StrokeEngine};
use crate::canvas::{Canvas, StrokeStyle};
use crate::depth::Depth;
use crate::gpu::{Gpu, StampInstance};
use crate::pen::{self, PenEvent};
use crate::raster::SelMode;
use crate::settings::{self, Settings};

pub use palette::*;
pub use types::*;
pub use view::*;

/// Width of the rulers in points.
pub const RULER: f32 = 18.0;
/// Thumbnail key bit for a layer's mask (layer ids never come near it).
pub const MASK_THUMB: u64 = 1 << 62;
/// Thumbnail key of the navigator's picture of the whole document.
pub const NAV_THUMB: u64 = u64::MAX;
/// Size of the navigator picture.
pub const NAV_SIZE: [u32; 2] = [240, 170];

const GROUP_NO_PIXELS: &str = "A group holds layers but has no pixels. Pick a layer inside it";
const ADJUST_NO_PIXELS: &str = "An adjustment layer has no pixels: paint on its mask with a brush or the eraser, or double-click it to change its settings";
pub(crate) const TRANSFORM_HELP: &str = "Drag the box: corners scale (Shift: free), edges stretch, outside rotates. Enter applies, Esc cancels";
const FILL_NO_PIXELS: &str = "A fill layer has no pixels of its own. Paint on it to paint its mask, or rasterize it first";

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
    pub(crate) pen_ui: bool,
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
    /// The next click on the canvas moves the symmetry centre.
    pub sym_pick: bool,
    /// Clone stamp and healing brush: the source point (Alt+click), and once a stroke has
    /// started from it, the offset every later stroke keeps (aligned, as in Photoshop).
    pub clone_src: Option<[f32; 2]>,
    pub clone_off: Option<[f32; 2]>,
    /// Dodge, burn and sponge settings.
    pub tone: crate::tone::Tone,
    /// Filter settings seen last, and what the open filter window shows.
    pub fx: crate::fxui::State,
    pub(crate) poly: Option<crate::seltools::Poly>,
    /// Alt was down when the freehand lasso started (so it subtracts, not straight lines).
    poly_alt0: bool,
    /// Pulled string stabiliser length in points on screen, 0 for off.
    pub string_len: f32,
    /// Averaging stabiliser: over how many points, 0 or 1 for off.
    pub average: usize,
    pub(crate) pace: crate::stabilizer::Pace,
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
    pub style_lib: crate::stylelib::Lib,
    /// The documents around the object being edited, outermost first.
    pub outer: Vec<crate::object::Outer>,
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
    /// Gradient tool: shape and own colours, foreground to transparent instead of to
    /// the background colour, and its opacity.
    pub grad: crate::gradlib::Tool,
    pub(crate) gradlib: Option<Vec<crate::gradlib::Named>>,
    /// Colour panel: sliders, harmony and gamut mask, and the mixing pad.
    pub colour: crate::ui::colour_tools::State,
    pub mixer: crate::mixer::Mixer,
    /// Pixel art mode, the quick shape of the stroke being drawn, fingers on the canvas,
    /// and whether the last two are wanted.
    pub pixel: crate::pixelart::Mode,
    pub(crate) quick: Option<crate::quickshape::Quick>,
    pub quick_on: bool,
    pub(crate) touch: crate::touch::Touch,
    pub touch_on: bool,
    pub grad_clear: bool,
    pub grad_opacity: f32,
    /// Shape tool: which shape and whether it is filled instead of outlined.
    pub shape: ShapeKind,
    pub shape_fill: bool,
    /// Magic wand: tolerance, connected area only, sample all layers.
    pub wand_tolerance: u8,
    pub wand_contiguous: bool,
    pub wand_merged: bool,
    /// Magnetic lasso and selection brush, and the outline the lasso is drawing.
    pub sel_opts: crate::selbrush::Opts,
    pub(crate) mag: Option<crate::maglasso::Mag>,
    /// Transform options, and what a transform that is about to begin is for.
    pub xform_opts: crate::xformui::Opts,
    pub(crate) xform_next: Option<crate::xformui::Act>,
    pub crop_opts: crate::crop::Opts,
    pub(crate) crop: Option<crate::crop::Crop>,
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
    pub snap: bool,
    pub show_rulers: bool,
    pub show_navigator: bool,
    /// Reference image window, None until one is opened.
    pub reference: Option<crate::reference::Reference>,
    /// Strokes snap to the perspective guide.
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
    /// The text tool and the text being written.
    pub text: crate::textui::TextTool,
    /// Read the pen through Wintab (full pressure range) instead of Windows Ink.
    pub wintab: bool,
    /// Which tip and paper texture sit in video memory now, and whether they are used.
    pub(crate) tools_loaded: Option<crate::lapse::Tools>,
    pub(crate) tools_on: [bool; 2],
    /// Search, tags and pictures of the list of brushes.
    pub(crate) library: crate::brushlib::Library,

    pub(crate) engine: StrokeEngine,
    pub(crate) stamps: Vec<StampInstance>,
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
    pub(crate) anim_import: Option<crate::animin::Import>,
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
        let mut canvas = Canvas::new(&gpu, dw, dh, Some([1.0, 1.0, 1.0]), start_depth);
        canvas.sampling = crate::canvas::Sampling::from_index(settings.f32("xform_sampling", 0.0) as u32);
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
            sym_pick: false,
            clone_src: None,
            clone_off: None,
            tone: crate::tone::Tone::load(&settings),
            fx: crate::fxui::State::load(&settings),
            poly: None,
            poly_alt0: false,
            ui_hidden: false,
            focus_mode: false,
            alt_tap: false,
            dialog,
            adj_old: None,
            style_old: None,
            style_clip: None,
            style_lib: Default::default(),
            outer: Vec::new(),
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
            grad: Default::default(),
            gradlib: None,
            colour: crate::ui::colour_tools::State::load(&settings),
            mixer: Default::default(),
            pixel: crate::pixelart::Mode { grid: settings.usize("pixel_grid", 0) == 1, square: settings.usize("pixel_square", 0) == 1, ..Default::default() },
            quick: None,
            quick_on: settings.usize("quick_shape", 1) == 1,
            touch: Default::default(),
            touch_on: settings.usize("touch", 1) == 1,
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
            sel_opts: Default::default(),
            mag: None,
            xform_opts: Default::default(),
            xform_next: None,
            crop_opts: Default::default(),
            crop: None,
            key_capture: None,
            palette_sel: settings.text("palette").parse().ok().filter(|&i: &usize| i < palettes.len()),
            palettes,
            show_grid: false,
            grid_size: settings.f32("grid_size", 64.0).clamp(4.0, 2000.0),
            grid_sub: settings.usize("grid_sub", 4).clamp(1, 16) as u32,
            show_guides: true,
            snap: settings.usize("snap", 1) == 1,
            string_len: settings.f32("string_len", 0.0).clamp(0.0, crate::stabilizer::MAX_STRING),
            average: settings.f32("average", 0.0).clamp(0.0, brush::MAX_AVERAGE as f32) as usize,
            pace: Default::default(),
            show_rulers: settings.usize("rulers", 0) == 1,
            show_navigator: settings.usize("navigator", 0) == 1,
            reference: None,
            persp_snap: true,
            persp_start: None,
            persp_dir: None,
            assist_lock: None,
            autosave_min: settings.f32("autosave_min", 2.0).clamp(0.5, 60.0),
            undo_mb: settings.usize("undo_mb", 320).clamp(64, 4096) as u32,
            ui_scale,
            text: crate::textui::TextTool::load(&settings),
            wintab: {
                let on = settings.usize("wintab", 1) == 1;
                pen::set_wintab(on);
                on
            },
            tools_loaded: None,
            tools_on: [false; 2],
            keymap,
            engine: StrokeEngine::default(),
            library: Default::default(),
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
            anim_import: None,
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
        self.text_color(c);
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
        self.recent.truncate(36);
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
        let b = &self.pixel_brush(b);
        let mut t = crate::lapse::Tools { tip: b.tip, tip_file: b.tip_picture(), paper: b.texture, paper_file: b.texture_file.clone(), ..Default::default() };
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
                ceiling: b.opacity_dynamics(),
                colors: (b.colour_dynamics() && !erase).then(|| crate::dynamics::DynColors {
                    fg: self.color,
                    bg: self.bg,
                    jitter: [b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter],
                    tint: b.dy.colours(),
                }),
                noise: b.dy.noise,
                wet: b.dy.wet,
                rim: if b.dy.wet > 0.0 { crate::wetedge::rim(b.size) } else { 0.0 },
            },
        }
    }
}
