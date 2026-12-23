//! The interface: menu bar with command search, tool options, tool strip, the dock (colour,
//! navigator, brushes, brush, pen, layers, history), status bar and command palette.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

use crate::app::{hsv_to_rgb, rgb_to_hsv, wrap_pi, Action, After, App, BarrelAction, Dialog, FilterKind, Tool, MAX_ZOOM, MIN_ZOOM, TOOLS};
use crate::brush::{AngleMode, PressureCurve};
use crate::canvas::{BLEND_MENU, BLEND_NAMES};
use crate::raster::SelMode;
use crate::theme::{self, th, Btn, Icon, Tip};


const REPO_URL: &str = "https://github.com/SenseiIssei/fude";
const ISSUES_URL: &str = "https://github.com/SenseiIssei/fude/issues";
const KOFI_URL: &str = "https://ko-fi.com/senseiissei";

/// Opens a link in the default browser. The shell call can take a moment, so it runs on a
/// short-lived thread and never stalls a frame.
fn open_url(url: &'static str) {
    shell_open(url.to_string());
}

/// Opens a link or a file with the program Windows has for it.
pub(crate) fn shell_open(url: String) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(&url));
        unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
    });
    #[cfg(not(windows))]
    let _ = url;
}

/// A tool window that lives in the dock on the right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Colour,
    Navigator,
    Brushes,
    Brush,
    Pen,
    Layers,
    History,
    Reference,
    Histogram,
}

impl Pane {
    const ALL: [Pane; 9] = [Pane::Colour, Pane::Navigator, Pane::Brushes, Pane::Brush, Pane::Pen, Pane::Layers, Pane::History, Pane::Reference, Pane::Histogram];

    pub fn name(self) -> &'static str {
        match self {
            Pane::Colour => "Colour",
            Pane::Navigator => "Navigator",
            Pane::Brushes => "Brushes",
            Pane::Brush => "Brush",
            Pane::Pen => "Pen",
            Pane::Layers => "Layers",
            Pane::History => "History",
            Pane::Reference => "Reference",
            Pane::Histogram => "Histogram",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Pane::Colour => "colour",
            Pane::Navigator => "navigator",
            Pane::Brushes => "brushes",
            Pane::Brush => "brush",
            Pane::Pen => "pen",
            Pane::Layers => "layers",
            Pane::History => "history",
            Pane::Reference => "reference",
            Pane::Histogram => "histogram",
        }
    }

    /// Lists with their own scroll bar, happy to take whatever height is left.
    fn fills(self) -> bool {
        matches!(self, Pane::Layers | Pane::History)
    }

    /// Most height the pane takes when another group fills the rest.
    fn cap(self) -> f32 {
        match self {
            Pane::Colour => 380.0,
            Pane::Navigator => 230.0,
            Pane::Brushes => 152.0,
            Pane::Brush | Pane::Pen => 340.0,
            Pane::Layers => 280.0,
            Pane::History => 220.0,
            Pane::Reference => 360.0,
            Pane::Histogram => 200.0,
        }
    }
}

/// Three stacked tab groups. Tabs move between groups by dragging them onto another
/// group's header (or with their right-click menu); groups fold to their header.
pub struct Dock {
    pub groups: [Vec<Pane>; 3],
    pub open: [usize; 3],
    pub folded: [bool; 3],
    pub hidden: bool,
    pub width: f32,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            groups: [vec![Pane::Colour, Pane::Navigator, Pane::Reference], vec![Pane::Brushes, Pane::Brush, Pane::Pen], vec![Pane::Layers, Pane::History, Pane::Histogram]],
            open: [0; 3],
            folded: [false; 3],
            hidden: false,
            width: 300.0,
        }
    }
}

impl Dock {
    /// `dock=colour,navigator;brushes,brush,pen;layers,history`, open tabs and folds.
    pub fn load(s: &crate::settings::Settings) -> Self {
        let mut d = Self::default();
        let text = s.text("dock");
        let parts: Vec<&str> = text.split(';').collect();
        if parts.len() == 3 {
            let mut groups: [Vec<Pane>; 3] = Default::default();
            for (g, part) in parts.iter().enumerate() {
                for k in part.split(',') {
                    if let Some(p) = Pane::ALL.iter().find(|p| p.key() == k.trim()) {
                        if !groups.iter().any(|v| v.contains(p)) {
                            groups[g].push(*p);
                        }
                    }
                }
            }
            // A pane the file forgot goes back into the last group.
            for p in Pane::ALL {
                if !groups.iter().any(|v| v.contains(&p)) {
                    groups[2].push(p);
                }
            }
            d.groups = groups;
        }
        let open = s.floats("dock_open");
        for g in 0..3 {
            d.open[g] = open.get(g).map(|v| *v as usize).unwrap_or(0).min(d.groups[g].len().saturating_sub(1));
            d.folded[g] = s.text("dock_folded").as_bytes().get(g) == Some(&b'1');
        }
        d.hidden = s.usize("dock_hidden", 0) == 1;
        d.width = s.f32("dock_width", 300.0).clamp(240.0, 520.0);
        d
    }

    pub fn store(&self, s: &mut crate::settings::Settings) {
        let groups: Vec<String> = self.groups.iter().map(|g| g.iter().map(|p| p.key()).collect::<Vec<_>>().join(",")).collect();
        s.set("dock", groups.join(";"));
        s.set_floats("dock_open", &self.open.map(|v| v as f32));
        s.set("dock_folded", self.folded.iter().map(|f| if *f { '1' } else { '0' }).collect::<String>());
        s.set("dock_hidden", self.hidden as u8);
        s.set("dock_width", self.width.round());
    }

    /// One line: `colour,navigator;brushes,brush,pen;layers,history|0,0,0|000|0`.
    pub fn encode(&self) -> String {
        let groups: Vec<String> = self.groups.iter().map(|g| g.iter().map(|p| p.key()).collect::<Vec<_>>().join(",")).collect();
        let open: Vec<String> = self.open.iter().map(|v| v.to_string()).collect();
        let folded: String = self.folded.iter().map(|f| if *f { '1' } else { '0' }).collect();
        format!("{}|{}|{}|{}", groups.join(";"), open.join(","), folded, self.hidden as u8)
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split('|');
        let g: Vec<&str> = parts.next()?.split(';').collect();
        if g.len() != 3 {
            return None;
        }
        let mut d = Self { groups: Default::default(), ..Self::default() };
        for (k, part) in g.iter().enumerate() {
            for key in part.split(',') {
                if let Some(p) = Pane::ALL.iter().find(|p| p.key() == key.trim()) {
                    if !d.groups.iter().any(|v| v.contains(p)) {
                        d.groups[k].push(*p);
                    }
                }
            }
        }
        for p in Pane::ALL {
            if !d.groups.iter().any(|v| v.contains(&p)) {
                d.groups[2].push(p);
            }
        }
        let open: Vec<usize> = parts.next().unwrap_or("").split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let folded = parts.next().unwrap_or("").as_bytes().to_vec();
        for k in 0..3 {
            d.open[k] = open.get(k).copied().unwrap_or(0).min(d.groups[k].len().saturating_sub(1));
            d.folded[k] = folded.get(k) == Some(&b'1');
        }
        d.hidden = parts.next() == Some("1");
        Some(d)
    }

    /// Workspaces that come with fude.
    pub const BUILTIN: [&'static str; 2] = ["Painting", "Editing"];

    pub fn is_builtin(name: &str) -> bool {
        Self::BUILTIN.contains(&name)
    }

    /// Painting: colour and brushes up front. Editing: navigator, histogram, history and a tall layer list.
    fn builtin(name: &str) -> Option<Self> {
        match name {
            "Painting" => Some(Self::default()),
            "Editing" => Self::decode("navigator,colour,reference,histogram;history,brushes,brush,pen;layers|0,0,0|000|0"),
            _ => None,
        }
    }

    /// Names of the saved workspaces, in the order they were made.
    pub fn saved_names(s: &crate::settings::Settings) -> Vec<String> {
        s.text("workspaces").split('|').map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect()
    }

    pub fn workspace(s: &crate::settings::Settings, name: &str) -> Option<Self> {
        Self::builtin(name).or_else(|| Self::decode(s.text(&format!("workspace.{name}"))))
    }

    /// Keeps this layout under `name` (a built-in name gets its own saved copy).
    pub fn save_workspace(&self, s: &mut crate::settings::Settings, name: &str) {
        let name = name.replace(['|', '='], " ").trim().to_string();
        if name.is_empty() {
            return;
        }
        s.set(&format!("workspace.{name}"), self.encode());
        let mut names = Self::saved_names(s);
        if !names.contains(&name) && !Self::is_builtin(&name) {
            names.push(name.clone());
        }
        s.set("workspaces", names.join("|"));
        s.set("workspace", name);
    }

    pub fn delete_workspace(s: &mut crate::settings::Settings, name: &str) {
        let names: Vec<String> = Self::saved_names(s).into_iter().filter(|n| n != name).collect();
        s.set("workspaces", names.join("|"));
        s.remove(&format!("workspace.{name}"));
    }

    fn group_of(&self, p: Pane) -> Option<usize> {
        self.groups.iter().position(|g| g.contains(&p))
    }

    /// Brings `p` to the front of its group and unfolds the group.
    pub fn show(&mut self, p: Pane) {
        if let Some(g) = self.group_of(p) {
            self.open[g] = self.groups[g].iter().position(|x| *x == p).unwrap_or(0);
            self.folded[g] = false;
            self.hidden = false;
        }
    }

    fn move_to(&mut self, p: Pane, to: usize) {
        let Some(from) = self.group_of(p) else { return };
        if from == to {
            return;
        }
        self.groups[from].retain(|x| *x != p);
        self.open[from] = self.open[from].min(self.groups[from].len().saturating_sub(1));
        self.groups[to].push(p);
        self.open[to] = self.groups[to].len() - 1;
        self.folded[to] = false;
    }
}

/// Command palette: what is typed and which row is highlighted.
#[derive(Default)]
pub struct CmdPalette {
    pub query: String,
    pub sel: usize,
}

#[derive(Default)]
pub struct UiState {
    pub dock: Dock,
    /// A tab being dragged to another group.
    pub tab_drag: Option<Pane>,
    pub cmd: Option<CmdPalette>,
    /// The navigator pane was drawn this frame, so its picture is kept up to date.
    pub nav_shown: bool,
    /// Private bytes of the process and when they were read (read at most every 2 s,
    /// and only while frames are drawn anyway).
    pub mem: Option<(std::time::Instant, u64)>,
    /// Interface size while its slider is being dragged (applied when let go).
    pub scale_edit: Option<f32>,
    pub opts: OptionsFit,
    /// Columns of the tool bar: more than one when a short window has no room for all
    /// tools in one (0 is one).
    pub tool_cols: usize,
    /// Keyboard: focus (and maybe open) a menu of the title bar, by index.
    pub menu_req: Option<(usize, bool)>,
    /// Keyboard: F6 moves the focus into this area (see `AREA_*`).
    pub area_req: Option<usize>,
    /// Where each area was in the last frame, for F6.
    pub area_rects: Vec<(usize, Rect)>,
    /// A menu opened by keyboard: its popup and frames until Down enters it.
    pub menu_enter: Option<(egui::Id, u8)>,
    /// Synthetic keys for egui in the next frame (menu entered with Down, Tab into an area).
    pub inject: Vec<egui::Event>,
    /// Title bar of this frame: whole bar, maximize button, fude's controls (points).
    pub caption: Option<(Rect, Rect, Vec<Rect>)>,
    pub rename: Option<(u64, String)>,
    pub props_before: Option<(u64, crate::canvas::LayerProps)>,
    pub layer_drag: Option<usize>,
    pub hex: String,
    pub hex_for: [u8; 3],
    pub wheel_zone: u8,
    pub palette_zone: u8,
    /// Colour panel: 0 wheel, 1 sliders.
    pub color_mode: u8,
    /// Start screen cards: preview texture and "3 days ago", loaded once per visit.
    pub home_cache: HashMap<PathBuf, HomeEntry>,
    /// What the text tool last drew (text, font, size, colour, alignment), so it is only
    /// drawn again when something changed.
    pub text_sig: String,
    /// The Japanese font is in the UI fonts (only while the text dialog needs it).
    pub cjk_font: bool,
}

// Keyboard areas, in F6 order. Dock groups follow as AREA_DOCK + group.
pub const AREA_CANVAS: usize = 0;
pub const AREA_MENU: usize = 1;
pub const AREA_TOOLS: usize = 2;
pub const AREA_OPTIONS: usize = 3;
pub const AREA_DOCK: usize = 4;
/// The timeline, after the dock's three groups.
pub const AREA_TIMELINE: usize = 7;

const OPT_SLIDER: f32 = 96.0;
const OPT_MIN: f32 = 40.0;

/// How the options row fits: slider length, wrapped or not, for which tool.
#[derive(Default)]
pub struct OptionsFit {
    key: Option<(Tool, bool)>,
    pub slider: f32,
    pub wrap: bool,
    wrap_at: f32,
    /// Overhang of the last frame in points (positive: cut off).
    pub over: f32,
}

/// A menu taller than the window scrolls instead of being cut off at the bottom.
fn tall_menu<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    let h = (ui.ctx().content_rect().height() - TITLE_H - 24.0).max(120.0);
    egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).show(ui, f).inner
}

/// Marks a menu label as ticked; `item` draws the check mark.
const TICK: &str = "\u{1}";

/// A key press for egui, as if typed.
pub fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// Width of a tool bar button.
const TOOL_W: f32 = 34.0;

/// Height of the title bar, as in Visual Studio.
pub const TITLE_H: f32 = 32.0;

static SCALE_OVERRIDE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `--ui-scale 150` from the command line: interface size for this run only (tests on
/// other screen sizes without touching the settings).
pub fn set_scale_override(v: f32) {
    SCALE_OVERRIDE.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

pub fn scale_override() -> Option<f32> {
    let v = f32::from_bits(SCALE_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed));
    (v > 0.0).then_some(v)
}

impl UiState {
    pub fn new(s: &crate::settings::Settings) -> Self {
        Self { dock: Dock::load(s), ..Default::default() }
    }
}

pub struct HomeEntry {
    pub tex: Option<egui::TextureHandle>,
    pub age: String,
    pub exists: bool,
}

/// The Windows UI font when it is there (one file, read once), egui's own as fallback
/// for symbols it lacks. With `cjk` a Japanese font goes last in both families: it holds
/// 14 MB, so it is only loaded while a text needs it (see `wants_cjk`). Returns whether
/// the Japanese font could be loaded.
pub fn setup_fonts(ctx: &egui::Context, cjk: bool) -> bool {
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&fam) {
                let at = if fam == egui::FontFamily::Proportional { 0 } else { list.len() };
                list.insert(at, "segoe".into());
            }
        }
    }
    let mut loaded = false;
    if cjk {
        // Yu Gothic matches what the canvas text falls back to; MS Gothic is older but smaller.
        if let Some(bytes) = ["YuGothR.ttc", "msgothic.ttc"].iter().find_map(|f| std::fs::read(dir.join(f)).ok()) {
            fonts.font_data.insert("cjk".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for list in fonts.families.values_mut() {
                list.push("cjk".into());
            }
            loaded = true;
        }
    }
    ctx.set_fonts(fonts);
    loaded
}

/// Whether `text` has characters from the scripts the UI font lacks (kana, kanji, hangul,
/// CJK punctuation and full-width forms).
pub fn wants_cjk(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF))
}

pub fn setup_style(ctx: &egui::Context) {
    setup_fonts(ctx, false);
    theme::apply(ctx);
}

/// Private bytes of this process (what Task Manager calls the commit size).
#[cfg(windows)]
pub(crate) fn private_bytes() -> u64 {
    // The kernel32 entry point: the psapi.dll one would load a whole extra DLL.
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) };
    if ok != 0 { c.PrivateUsage as u64 } else { 0 }
}

#[cfg(not(windows))]
pub(crate) fn private_bytes() -> u64 {
    0
}

/// A modal dialog in the house style: title row, then `body` with even margins.
pub(crate) fn modal<R>(ctx: &egui::Context, id: &str, title: &str, width: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    let mut out = None;
    let mut body = Some(body);
    egui::Modal::new(egui::Id::unique(id)).frame(theme::dialog_frame()).show(ctx, |ui| {
        ui.set_width(width);
        theme::dialog_header(ui, title, false);
        egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 16, top: 12, bottom: 14 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(theme::PAD, 6.0);
            if let Some(f) = body.take() {
                out = Some(f(ui));
            }
        });
    });
    out.expect("a modal draws its body every frame")
}

/// A dialog that leaves the picture usable behind it (filters, preferences). Returns
/// whether its close button was clicked, and what `body` returned.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tool_dialog<R>(ctx: &egui::Context, id: &str, title: &str, width: f32, anchor: Align2, offset: egui::Vec2, closable: bool, body: impl FnOnce(&mut Ui) -> R) -> (bool, Option<R>) {
    let mut out = None;
    let mut closed = false;
    let mut body = Some(body);
    egui::Window::new(title)
        .id(egui::Id::unique(id))
        .title_bar(false)
        // Shrinks back to its content: a dialog never keeps a height it once needed.
        .auto_sized()
        .collapsible(false)
        .frame(theme::dialog_frame())
        .anchor(anchor, offset)
        .show(ctx, |ui| {
            ui.set_width(width);
            closed = theme::dialog_header(ui, title, closable);
            egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 16, top: 12, bottom: 14 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(theme::PAD, 6.0);
                if let Some(f) = body.take() {
                    out = Some(f(ui));
                }
            });
        });
    (closed, out)
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(title).size(theme::SMALL).color(th().text_dim).strong());
    ui.add_space(2.0);
}

/// A document colour the way the canvas shows it on this monitor.
pub(crate) fn c32(c: [f32; 3]) -> Color32 {
    let c = crate::display::on_screen(c);
    Color32::from_rgb((c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8)
}


impl App {
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let t = th();
        self.ui.nav_shown = false;
        // A fixed interface size stays the same on a screen with another Windows scale.
        let z = if self.ui_scale > 0.0 { self.ui_scale / ctx.native_pixels_per_point().unwrap_or(1.0) } else { 1.0 };
        if (ctx.zoom_factor() - z).abs() > 0.001 {
            ctx.set_zoom_factor(z);
        }
        let bar = |fill: Color32, x: i8, y: i8| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(x, y));
        // The title bar reaches the top right corner, where the window buttons sit.
        let title = egui::Frame::new().fill(t.chrome).inner_margin(egui::Margin { left: 8, right: 0, top: 0, bottom: 0 });
        self.ui.caption = None;
        self.ui.area_rects.clear();
        if self.home {
            self.canvas_rect.set(Rect::NOTHING);
            self.canvas_all.set(Rect::NOTHING);
            egui::Panel::top("menu").frame(title).show(ui, |ui| self.top_bar(ui));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(t.editor)).show(ui, |ui| self.home_screen(ui));
            self.command_palette(&ctx);
            self.dialogs(&ctx);
            self.pen_cursor(&ctx);
            self.publish_caption(&ctx);
            return;
        }
        if !self.ui_hidden {
            egui::Panel::top("menu").show_separator_line(false).frame(title).show(ui, |ui| self.top_bar(ui));
            let r = egui::Panel::top("options").frame(bar(t.chrome, 8, 4)).show(ui, |ui| self.options_bar(ui)).response.rect;
            self.ui.area_rects.push((AREA_OPTIONS, r));
            egui::Panel::bottom("status").frame(bar(t.chrome, 8, 1)).show(ui, |ui| self.status_bar(ui));
            let cols = self.ui.tool_cols.max(1) as f32;
            let w = 10.0 + cols * TOOL_W + (cols - 1.0) * 2.0;
            let r = egui::Panel::left("tools").resizable(false).exact_size(w).frame(bar(t.chrome, 4, 6)).show(ui, |ui| self.toolbar(ui)).response.rect;
            self.ui.area_rects.push((AREA_TOOLS, r));
            if !self.ui.dock.hidden {
                let w = egui::Panel::right("dock")
                    .default_size(self.ui.dock.width)
                    .size_range(240.0..=520.0)
                    .frame(egui::Frame::new().fill(t.panel))
                    .show(ui, |ui| self.dock(ui))
                    .response
                    .rect
                    .width();
                self.ui.dock.width = w;
            }
            self.timeline_panel(ui);
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas_area(ui));
        self.string_overlay(&ctx);
        self.popup_palette(&ctx);
        self.command_palette(&ctx);
        self.dialogs(&ctx);
        self.pen_cursor(&ctx);
        self.publish_caption(&ctx);
    }

    /// Tells the window frame which parts of the title bar drag the window. Open menus,
    /// pop-ups and floating windows over the bar count as fude's own controls.
    fn publish_caption(&mut self, ctx: &egui::Context) {
        let Some((bar, max, mut controls)) = self.ui.caption.take() else {
            crate::frame::set_caption(crate::frame::Caption::default());
            return;
        };
        let screen = ctx.content_rect();
        ctx.memory(|m| {
            for l in m.layer_ids() {
                if l.order == egui::Order::Background || !m.areas().is_visible(&l) {
                    continue;
                }
                if let Some(r) = m.area_rect(l.id) {
                    // A modal's backdrop covers everything; the bar still drags above it.
                    let backdrop = r.width() >= screen.width() * 0.95 && r.height() >= screen.height() * 0.95;
                    if r.intersects(bar) && !backdrop {
                        controls.push(r);
                    }
                }
            }
        });
        let k = ctx.pixels_per_point();
        let px = |r: Rect| Rect::from_min_max((r.min.to_vec2() * k).to_pos2(), (r.max.to_vec2() * k).to_pos2());
        crate::frame::set_caption(crate::frame::Caption { bar: px(bar), max: px(max), controls: controls.into_iter().map(px).collect() });
    }

    /// Minimize, maximize or restore, close: drawn like the caption buttons of Windows 11,
    /// in the theme's colours, close turns red.
    fn window_buttons(&mut self, ui: &mut Ui, h: f32) -> (Rect, Vec<Rect>) {
        let t = th();
        let (native_hover, native_down) = crate::frame::max_state();
        let maxed = crate::frame::is_maximized();
        let mut max = Rect::NOTHING;
        let mut own = Vec::new();
        ui.spacing_mut().item_spacing.x = 0.0;
        for k in 0..3 {
            let (r, resp) = ui.allocate_exact_size(vec2(46.0, h), Sense::click());
            let hov = resp.hovered() || (k == 1 && native_hover);
            let down = resp.is_pointer_button_down_on() || (k == 1 && native_down);
            let (bg, fg) = match k {
                0 if down => (Color32::from_rgb(241, 112, 122), Color32::WHITE),
                0 if hov => (Color32::from_rgb(196, 43, 28), Color32::WHITE),
                _ if down => (t.pressed, t.text),
                _ if hov => (t.hover, t.text),
                _ => (Color32::TRANSPARENT, t.text),
            };
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::ZERO, bg);
            // Thin glyphs as in Windows, on whole pixels at every interface size.
            let ppp = ui.ctx().pixels_per_point();
            let px = |v: f32| (v * ppp).round().max(1.0) / ppp;
            let st = Stroke::new(px(1.0), fg);
            let c = theme::crisp_pos(ppp, r.center(), st.width);
            let g = px(5.0);
            let two = px(2.0);
            match k {
                0 => {
                    p.line_segment([c + vec2(-g, -g), c + vec2(g, g)], st);
                    p.line_segment([c + vec2(-g, g), c + vec2(g, -g)], st);
                }
                1 if maxed => {
                    let back = Rect::from_min_max(c + vec2(-g + two, -g), c + vec2(g, g - two));
                    let front = Rect::from_min_max(c + vec2(-g, -g + two), c + vec2(g - two, g));
                    p.line_segment([back.left_top() + vec2(0.0, two), back.left_top()], st);
                    p.line_segment([back.left_top(), back.right_top()], st);
                    p.line_segment([back.right_top(), back.right_bottom()], st);
                    p.line_segment([back.right_bottom(), back.right_bottom() - vec2(two, 0.0)], st);
                    p.rect_stroke(front, CornerRadius::same(1), st, StrokeKind::Middle);
                }
                1 => {
                    p.rect_stroke(Rect::from_center_size(c, vec2(2.0 * g, 2.0 * g)), CornerRadius::same(1), st, StrokeKind::Middle);
                }
                _ => {
                    p.line_segment([c + vec2(-g, 0.0), c + vec2(g, 0.0)], st);
                }
            }
            theme::focus_ring(ui, &resp);
            let tip = match k {
                0 => "Close   Alt+F4",
                1 if maxed => "Restore down   Win+Down",
                1 => "Maximize   Win+Up",
                _ => "Minimize   Win+Down",
            };
            let clicked = resp.tip(tip).clicked();
            if k == 1 {
                max = r;
            } else {
                own.push(r);
            }
            if clicked {
                match k {
                    0 => self.actions.push(Action::Quit),
                    1 => crate::frame::toggle_maximized(),
                    _ => crate::frame::minimize(),
                }
            }
        }
        (max, own)
    }

    /// Left-handed mode: Windows draws its cursor at the unrotated spot, so hide it and
    /// draw our own where the pen really is.
    fn pen_cursor(&mut self, ctx: &egui::Context) {
        if !(self.lefty && self.pen_in_range) {
            return;
        }
        let Some(p) = self.last_pen else { return };
        ctx.set_cursor_icon(CursorIcon::None);
        let ppp = self.ppp();
        let c = pos2(p.x / ppp, p.y / ppp);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("pen-cursor")));
        let on_canvas = self.canvas_all.get().contains(c);
        if on_canvas {
            for (w, col) in [(3.0, Color32::from_black_alpha(140)), (1.2, Color32::WHITE)] {
                let s = Stroke::new(w, col);
                painter.line_segment([c - vec2(7.0, 0.0), c - vec2(2.5, 0.0)], s);
                painter.line_segment([c + vec2(2.5, 0.0), c + vec2(7.0, 0.0)], s);
                painter.line_segment([c - vec2(0.0, 7.0), c - vec2(0.0, 2.5)], s);
                painter.line_segment([c + vec2(0.0, 2.5), c + vec2(0.0, 7.0)], s);
            }
        } else {
            let arrow = vec![c, c + vec2(0.0, 15.0), c + vec2(4.0, 11.5), c + vec2(7.0, 17.0), c + vec2(9.0, 16.0), c + vec2(6.2, 10.6), c + vec2(11.0, 10.6)];
            painter.add(Shape::closed_line(arrow.clone(), Stroke::new(2.5, Color32::BLACK)));
            painter.add(Shape::convex_polygon(vec![c, c + vec2(0.0, 15.0), c + vec2(11.0, 10.6)], Color32::WHITE, Stroke::NONE));
            painter.add(Shape::convex_polygon(vec![c + vec2(4.0, 11.5), c + vec2(7.0, 17.0), c + vec2(9.0, 16.0), c + vec2(6.2, 10.6)], Color32::WHITE, Stroke::NONE));
        }
        ctx.request_repaint();
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let t = th();
        let mut controls = Vec::new();
        let mut max = Rect::NOTHING;
        let bar = ui.horizontal(|ui| {
            ui.set_min_height(TITLE_H);
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            draw_logo(ui.painter(), r);
            ui.add_space(2.0);
            let full = ui.max_rect();
            let menus_end = egui::MenuBar::new()
                .ui(ui, |ui| {
                    self.menus(ui);
                    ui.cursor().min.x
                })
                .inner;
            controls.push(Rect::from_min_max(full.min - vec2(8.0, 0.0), pos2(menus_end, full.max.y)));
            // Command search in the middle of the bar, like the search in Visual Studio,
            // never over the name and buttons at the right.
            let name_w = if self.home {
                0.0
            } else {
                let name = self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into());
                ui.painter().layout_no_wrap(format!("{name}  \u{25CF}"), FontId::proportional(theme::SMALL), t.text_dim).size().x + 12.0
            };
            let right_lim = full.max.x - (3.0 * 46.0 + 8.0 + 28.0 + name_w + 16.0);
            let w = 340.0f32.min(right_lim - menus_end - 32.0);
            if w > 140.0 {
                let x0 = (full.center().x - w * 0.5).max(menus_end + 16.0).min(right_lim - w);
                let r = Rect::from_min_size(pos2(x0, full.center().y - 11.0), vec2(w, 22.0));
                let resp = ui.interact(r, ui.scope_id().with("command-search"), Sense::click());
                controls.push(r);
                let p = ui.painter();
                p.rect_filled(r, CornerRadius::same(theme::RADIUS), if resp.hovered() { t.hover } else { t.raised });
                p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, if resp.hovered() { t.accent } else { t.line }), StrokeKind::Inside);
                theme::icon(p, Rect::from_center_size(pos2(r.min.x + 14.0, r.center().y), vec2(13.0, 13.0)), Icon::Search, t.text_dim);
                p.text(pos2(r.min.x + 28.0, r.center().y), Align2::LEFT_CENTER, "Search commands", FontId::proportional(theme::SMALL), t.text_dim);
                p.text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, "Ctrl+Shift+P", FontId::proportional(11.0), t.text_faint);
                if resp.on_hover_cursor(CursorIcon::Text).clicked() {
                    self.actions.push(Action::CommandPalette);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (m, own) = ui.scope(|ui| self.window_buttons(ui, TITLE_H)).inner;
                max = m;
                controls.extend(own);
                ui.add_space(8.0);
                let light = theme::is_light();
                let tip = if light { "Dark theme" } else { "Light theme" };
                let resp = theme::icon_button(ui, if light { Icon::Moon } else { Icon::Sun }, 24.0, false, tip);
                controls.push(resp.rect);
                if resp.clicked() {
                    self.actions.push(Action::Theme(Some(!light)));
                }
                if !self.home {
                    let name = self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into());
                    let dirty = if self.is_dirty() { "  \u{25CF}" } else { "" };
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(format!("{name}{dirty}")).size(theme::SMALL).color(t.text_dim));
                }
            });
        });
        let r = bar.response.rect;
        let bar = Rect::from_min_max(pos2(0.0, 0.0), pos2(ui.ctx().content_rect().max.x, r.max.y));
        self.ui.area_rects.push((AREA_MENU, bar));
        self.ui.caption = Some((bar, max, controls));
    }

    /// A tooltip with the command's current key, so it follows any change in the
    /// preferences; `fallback` only for commands the keymap does not have.
    pub(crate) fn kt(&self, name: &str, t: crate::keys::Target, fallback: &str) -> String {
        let keys = match self.keymap.label_target(&t) {
            Some(k) => k.unwrap_or("").replace("Plus", "+"),
            None => fallback.to_string(),
        };
        if keys.is_empty() { name.to_string() } else { format!("{name}   {keys}") }
    }

    pub(crate) fn ka(&self, name: &str, a: Action) -> String {
        self.kt(name, crate::keys::Target::Act(a), "")
    }

    /// Keyboard access to a menu of the title bar: Alt or F10 puts the focus on File,
    /// Alt+letter opens that menu, Down opens the focused one. Inside, egui moves with
    /// the arrow keys, Enter runs the entry and Esc closes.
    fn menu_key(&mut self, ui: &mut Ui, name: &str, resp: &egui::Response) {
        let i = self.menu_names().iter().position(|n| *n == name).unwrap_or(usize::MAX);
        let popup = egui::Popup::default_response_id(resp);
        let mut open = false;
        if let Some((k, o)) = self.ui.menu_req {
            if k == i {
                self.ui.menu_req = None;
                resp.request_focus();
                open = o;
            }
        }
        if resp.has_focus() && !egui::Popup::is_id_open(ui.ctx(), popup) && ui.input(|inp| inp.key_pressed(egui::Key::ArrowDown)) {
            open = true;
        }
        if open {
            egui::Popup::open_id(ui.ctx(), popup);
            // This Down must not also move the focus somewhere below the bar.
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.ui.menu_enter = Some((popup, 2));
        }
        // A new menu first lays itself out unseen; once it is shown, Down on its button
        // moves into it and focuses the first entry.
        if let Some((id, n)) = self.ui.menu_enter {
            if id == popup {
                if !egui::Popup::is_id_open(ui.ctx(), popup) {
                    self.ui.menu_enter = None;
                } else if n == 0 {
                    self.ui.menu_enter = None;
                    self.ui.inject.push(key_event(egui::Key::ArrowDown));
                } else {
                    self.ui.menu_enter = Some((id, n - 1));
                }
            }
        }
        if open || self.ui.menu_req.is_some() || self.ui.menu_enter.is_some() || !self.ui.inject.is_empty() {
            ui.ctx().request_repaint();
        }
    }

    pub fn menu_names(&self) -> &'static [&'static str] {
        if self.home { &["File", "Help"] } else { &["File", "Edit", "Image", "Layer", "Select", "View", "Help"] }
    }

    /// Alt or F10 (None) or Alt+letter: the first letter of a menu opens it.
    pub fn keyboard_menu(&mut self, letter: Option<char>) -> bool {
        // With the interface hidden (Tab, focus mode) there is no menu bar to go to.
        if self.ui_hidden && !self.home {
            return false;
        }
        match letter {
            None => {
                // A second tap leaves the menu bar again, as in Windows.
                let in_bar = self.focused_area() == Some(AREA_MENU);
                if in_bar {
                    self.ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                } else {
                    self.ui.menu_req = Some((0, false));
                }
            }
            Some(c) => {
                let Some(i) = self.menu_names().iter().position(|n| n.starts_with(c.to_ascii_uppercase())) else { return false };
                self.ui.menu_req = Some((i, true));
            }
        }
        self.window.request_redraw();
        true
    }

    /// The area that holds the keyboard focus, None for the canvas.
    pub fn focused_area(&self) -> Option<usize> {
        let id = self.ctx.memory(|m| m.focused())?;
        let r = self.ctx.read_response(id)?.rect;
        self.ui.area_rects.iter().find(|(_, a)| a.contains(r.center())).map(|a| a.0)
    }

    /// F6 / Shift+F6: canvas, menu bar, tools, tool options, each dock group, as in VS.
    pub fn cycle_area(&mut self, back: bool) {
        if self.ui_hidden && !self.home {
            return;
        }
        let mut order = vec![AREA_CANVAS];
        let mut have: Vec<usize> = self.ui.area_rects.iter().map(|a| a.0).collect();
        have.sort_unstable();
        have.dedup();
        order.extend(have);
        let cur = self.focused_area().unwrap_or(AREA_CANVAS);
        let k = order.iter().position(|&a| a == cur).unwrap_or(0);
        let n = order.len();
        let next = order[if back { (k + n - 1) % n } else { (k + 1) % n }];
        match next {
            AREA_CANVAS => {
                self.ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id)
                    }
                });
                if self.home {
                    self.ui.area_req = Some(AREA_CANVAS);
                }
            }
            AREA_MENU => self.ui.menu_req = Some((0, false)),
            a => self.ui.area_req = Some(a),
        }
        self.window.request_redraw();
    }

    /// A menu entry. Its shortcut comes from the keymap when the action has a command
    /// there (so changed keys show up), otherwise `keys` describes a fixed gesture.
    pub(crate) fn item(&mut self, ui: &mut Ui, label: &str, keys: &str, a: Action) {
        let keys = if self.keymap.knows(&a) { self.keymap.label_for(&a).unwrap_or("").replace("Plus", "+") } else { keys.to_string() };
        // Segoe UI has no check mark glyph: a ticked entry gets one drawn in its margin.
        let (ticked, text) = match label.strip_prefix(TICK) {
            Some(t) => (true, format!("    {t}")),
            None => (false, label.to_string()),
        };
        let resp = ui.add(egui::Button::new(text).shortcut_text(keys));
        if ticked {
            let ppp = ui.ctx().pixels_per_point();
            let w = theme::crisp_width(ppp);
            let c = theme::crisp_pos(ppp, resp.rect.left_center() + vec2(ui.spacing().button_padding.x + 5.0, 0.0), w);
            let pts = vec![c + vec2(-4.0, 0.0), c + vec2(-1.5, 2.5), c + vec2(4.0, -3.0)];
            ui.painter().add(egui::Shape::line(pts, Stroke::new(w, th().text)));
        }
        if resp.clicked() {
            self.actions.push(a);
            ui.close();
        }
    }

    fn menus(&mut self, ui: &mut Ui) {
        let r = ui.menu_button("File", |ui| tall_menu(ui, |ui| {
            self.item(ui, "New...", "Ctrl+N", Action::New);
            self.item(ui, "Open...", "Ctrl+O", Action::Open);
            if self.home {
                ui.separator();
                self.item(ui, "Preferences...", "Ctrl+K", Action::Preferences);
                ui.separator();
                self.item(ui, "Quit", "Alt+F4", Action::Quit);
                return;
            }
            self.item(ui, "Save", "Ctrl+S", Action::Save);
            self.item(ui, "Save as...", "Ctrl+Shift+S", Action::SaveAs);
            ui.separator();
            self.item(ui, "Place image as layer...", "", Action::PlaceImage);
            self.item(ui, "Place image as file layer...", "", Action::PlaceFile);
            self.item(ui, "Import brushes (ABR)...", "", Action::ImportBrushes);
            ui.separator();
            ui.menu_button("Export", |ui| {
                for (a, entry, ..) in crate::app::EXPORTS {
                    self.item(ui, entry, "", a);
                }
                self.item(ui, "For print (CMYK)...", "", Action::Color(crate::color::Cmd::Press));
                ui.separator();
                self.item(ui, "Animation...", "", Action::ExportFrames);
            });
            ui.menu_button("Time lapse", |ui| self.lapse_menu(ui));
            ui.separator();
            self.item(ui, "Preferences...", "Ctrl+K", Action::Preferences);
            ui.separator();
            self.item(ui, "Close", "Ctrl+W", Action::Close);
            self.item(ui, "Quit", "Alt+F4", Action::Quit);
        }));
        self.menu_key(ui, "File", &r.response);
        if self.home {
            // Nothing to edit yet: only File and Help on the start screen.
            ui.menu_button("Help", |ui| self.help_menu(ui));
            return;
        }
        let r = ui.menu_button("Edit", |ui| tall_menu(ui, |ui| {
            let u = self.canvas.undo.last().map(|e| format!("Undo {}", e.label)).unwrap_or_else(|| "Undo".into());
            let r = self.canvas.redo.last().map(|e| format!("Redo {}", e.label)).unwrap_or_else(|| "Redo".into());
            self.item(ui, &u, "Ctrl+Z", Action::Undo);
            self.item(ui, &r, "Ctrl+Shift+Z", Action::Redo);
            ui.separator();
            self.item(ui, "Cut", "Ctrl+X", Action::Cut);
            self.item(ui, "Copy", "Ctrl+C", Action::Copy);
            self.item(ui, "Copy merged", "Ctrl+Shift+C", Action::CopyMerged);
            self.item(ui, "Paste as new layer", "Ctrl+V", Action::Paste);
            ui.separator();
            self.item(ui, "Fill with colour", "Alt+Del", Action::FillFg);
            self.item(ui, "Fill with background colour", "", Action::FillBg);
            self.item(ui, "Clear", "Del", Action::ClearLayer);
            self.item(ui, "Content-aware fill...", "Shift+F5", Action::ContentFill);
            self.item(ui, "Define pattern", "", Action::DefinePattern);
            ui.separator();
            self.item(ui, "Free transform", "Ctrl+T", Action::Transform);
            ui.separator();
            self.item(ui, "Assign colour profile...", "", Action::Color(crate::color::Cmd::Assign));
            self.item(ui, "Convert to colour profile...", "", Action::Color(crate::color::Cmd::Convert));
        }));
        self.menu_key(ui, "Edit", &r.response);
        let r = ui.menu_button("Image", |ui| tall_menu(ui, |ui| {
            self.item(ui, "Image size...", "Ctrl+Alt+I", Action::ImageSizeDialog);
            self.item(ui, "Canvas size...", "Ctrl+Alt+C", Action::CanvasSizeDialog);
            self.item(ui, "Crop to selection", "", Action::CropToSelection);
            ui.menu_button("Rotate image", |ui| {
                self.item(ui, "90° clockwise", "", Action::Reorient(1));
                self.item(ui, "90° counter-clockwise", "", Action::Reorient(3));
                self.item(ui, "180°", "", Action::Reorient(2));
                ui.separator();
                self.item(ui, "Flip image horizontally", "", Action::Reorient(4));
                self.item(ui, "Flip image vertically", "", Action::Reorient(5));
            });
            ui.menu_button("Bit depth", |ui| {
                for d in crate::depth::Depth::ALL {
                    let tick = if d == self.canvas.depth { TICK } else { "    " };
                    ui.add_enabled_ui(self.gpu.offers(d), |ui| self.item(ui, &format!("{tick}{}", d.name()), "", Action::Color(crate::color::Cmd::Depth(d))));
                }
            });
            ui.separator();
            ui.menu_button("Adjustments", |ui| {
                self.item(ui, "Levels...", "Ctrl+L", Action::LevelsDialog);
                self.item(ui, "Curves...", "Ctrl+M", Action::CurvesDialog);
                self.item(ui, "Colour balance...", "Ctrl+B", Action::Tint(8));
                self.item(ui, "Photo filter...", "", Action::Tint(9));
                self.item(ui, "Hue / Saturation...", "Ctrl+U", Action::Filter(FilterKind::HueSat));
                self.item(ui, "Brightness / Contrast...", "", Action::Filter(FilterKind::BrightContrast));
                self.item(ui, "Posterize...", "", Action::Filter(FilterKind::Posterize));
                self.item(ui, "Gradient map...", "", Action::Filter(FilterKind::GradientMap));
                ui.separator();
                self.item(ui, "Invert", "Ctrl+I", Action::Invert);
                self.item(ui, "Desaturate", "", Action::Desaturate);
            });
            ui.menu_button("Filters", |ui| {
                self.item(ui, "Gaussian blur...", "", Action::Filter(FilterKind::Blur));
                self.item(ui, "Motion blur...", "", Action::Filter(FilterKind::MotionBlur));
                self.item(ui, "Sharpen...", "", Action::Filter(FilterKind::Sharpen));
                self.item(ui, "Unsharp mask...", "", Action::Filter(FilterKind::Unsharp));
                self.item(ui, "Add noise...", "", Action::Filter(FilterKind::Noise));
                self.item(ui, "Pixelate...", "", Action::Filter(FilterKind::Pixelate));
            });
            self.item(ui, "Liquify...", "Ctrl+Shift+X", Action::Liquify);
            ui.separator();
            self.item(ui, "Flip layer horizontally", "", Action::FlipLayerH);
            self.item(ui, "Flip layer vertically", "", Action::FlipLayerV);
        }));
        self.menu_key(ui, "Image", &r.response);
        let r = ui.menu_button("Layer", |ui| tall_menu(ui, |ui| {
            self.item(ui, "New layer", "Ctrl+Shift+N", Action::NewLayer);
            ui.menu_button("New adjustment layer", |ui| {
                for (k, name) in crate::adjust::KINDS.iter().enumerate() {
                    self.item(ui, name, "", Action::NewAdjust(k as u8));
                }
            });
            if self.canvas.active_adjust().is_some_and(|a| a.editable()) {
                self.item(ui, "Adjustment settings...", "", Action::EditAdjust);
            }
            self.fill_menu(ui);
            self.style_menu(ui);
            self.item(ui, "Duplicate", "Ctrl+J", Action::DuplicateLayer);
            self.item(ui, "Delete", "", Action::DeleteLayer);
            let group = self.canvas.active_is_group();
            self.item(ui, if group { "Flatten group" } else { "Merge down" }, "Ctrl+E", Action::MergeDown);
            self.item(ui, "Merge visible", "", Action::MergeVisible);
            self.item(ui, "Flatten image", "", Action::FlattenImage);
            ui.separator();
            self.item(ui, "Group", "Ctrl+G", Action::GroupLayer);
            if group {
                self.item(ui, "Ungroup", "Ctrl+Shift+G", Action::Ungroup);
            }
            ui.separator();
            let clip = self.canvas.layers.get(self.canvas.active).is_some_and(|l| l.clip);
            self.item(ui, if clip { "Release clipping mask" } else { "Clip to layer below" }, "Ctrl+Alt+G", Action::ToggleClip);
            ui.separator();
            let has_mask = self.canvas.mask_index().is_some_and(|i| self.canvas.layers[i].mask.is_some());
            if has_mask {
                let editing = self.canvas.edit_mask;
                self.item(ui, if editing { "Paint on layer pixels" } else { "Paint on layer mask" }, "", Action::EditMask(!editing));
                self.item(ui, "Invert mask", "", Action::InvertMask);
                self.item(ui, "Apply mask", "", Action::ApplyMask);
                self.item(ui, "Delete mask", "", Action::DeleteMask);
            } else {
                self.item(ui, if self.canvas.sel.is_some() { "Add mask from selection" } else { "Add layer mask" }, "", Action::AddMask);
            }
            ui.separator();
            ui.menu_button("Animation", |ui| self.animation_menu(ui));
        }));
        self.menu_key(ui, "Layer", &r.response);
        let r = ui.menu_button("Select", |ui| tall_menu(ui, |ui| {
            self.item(ui, "All", "Ctrl+A", Action::SelectAll);
            self.item(ui, "Deselect", "Ctrl+D", Action::Deselect);
            self.item(ui, "Invert selection", "Ctrl+Shift+I", Action::InvertSel);
            let qm = if self.canvas.qm_on { format!("{TICK}Quick mask") } else { "    Quick mask".to_string() };
            self.item(ui, &qm, "Q", Action::QuickMask);
            self.item(ui, "Layer pixels", "Ctrl+click layer", Action::SelectLayerPixels);
            self.item(ui, "Colour range...", "", Action::ColourRange);
            ui.separator();
            self.item(ui, "Grow...", "", Action::SelModifyDialog(0));
            self.item(ui, "Shrink...", "", Action::SelModifyDialog(1));
            self.item(ui, "Feather...", "", Action::SelModifyDialog(2));
        }));
        self.menu_key(ui, "Select", &r.response);
        let r = ui.menu_button("View", |ui| tall_menu(ui, |ui| {
            self.item(ui, "Fit to window", "Ctrl+0", Action::Fit);
            self.item(ui, "Actual pixels", "Ctrl+1", Action::ActualSize);
            self.item(ui, "Zoom in", "Ctrl++", Action::ZoomIn);
            self.item(ui, "Zoom out", "Ctrl+-", Action::ZoomOut);
            ui.separator();
            self.item(ui, "Rotate left", "", Action::RotateBy(-15.0));
            self.item(ui, "Rotate right", "", Action::RotateBy(15.0));
            self.item(ui, "Reset rotation", "", Action::ResetRotation);
            self.item(ui, "Mirror view", "F", Action::FlipView);
            let split = if self.split.is_some() { format!("{TICK}Second view") } else { "    Second view".to_string() };
            self.item(ui, &split, "", Action::SplitView);
            let tick = |on: bool, s: &str| if on { format!("{TICK}{s}") } else { format!("    {s}") };
            self.item(ui, &tick(self.canvas.wrap, "Tile mode"), "", Action::TileMode);
            ui.menu_button("Symmetry", |ui| {
                ui.checkbox(&mut self.sym_x, "Left / right");
                ui.checkbox(&mut self.sym_y, "Top / bottom");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.sym_radial, "Radial");
                    ui.add_enabled(self.sym_radial, egui::DragValue::new(&mut self.sym_axes).range(2..=16).suffix(" axes"));
                });
                self.item(ui, "Move the centre", "", Action::SymCenter);
            });
            ui.separator();
            use crate::color::Cmd;
            ui.menu_button("Soft proof", |ui| {
                self.item(ui, "    Proof setup...", "", Action::Color(Cmd::ProofSetup));
                self.item(ui, &tick(self.display.proof.on, "Proof colours"), "", Action::Color(Cmd::Proof));
                self.item(ui, &tick(self.display.proof.warn, "Gamut warning"), "", Action::Color(Cmd::Gamut));
            });
            self.item(ui, &tick(self.display.on, "Monitor colours"), "", Action::Color(Cmd::Monitor));
            self.item(ui, &tick(self.show_grid, "Grid"), "", Action::ToggleGrid);
            self.item(ui, &tick(self.show_guides, "Guides"), "", Action::ToggleGuides);
            self.item(ui, &tick(self.show_rulers, "Rulers"), "", Action::ToggleRulers);
            self.item(ui, &tick(self.show_navigator, "Navigator"), "", Action::ToggleNavigator);
            self.item(ui, "Reference image...", "", Action::OpenReference);
            ui.menu_button("Guides and assistants", |ui| {
                ui.checkbox(&mut self.snap, "Snap to guides and grid");
                if !self.guides.is_empty() {
                    self.item(ui, "Clear guides", "", Action::ClearGuides);
                }
                ui.separator();
                for (n, l) in [(0u8, "No perspective"), (1, "Perspective, one point"), (2, "Perspective, two point"), (3, "Perspective, three point")] {
                    self.item(ui, &tick(self.persp == n, l), "", Action::Perspective(n));
                }
                ui.separator();
                for k in crate::assist::Kind::ALL {
                    self.item(ui, &format!("    {}", k.label()), "", Action::AddAssist(k));
                }
                if !self.canvas.assists.is_empty() {
                    self.item(ui, "    Remove assistants", "", Action::ClearAssists);
                }
                ui.separator();
                ui.checkbox(&mut self.persp_snap, "Strokes follow perspective and assistants");
            });
            ui.separator();
            ui.menu_button("Panels", |ui| {
                ui.menu_button("Workspace", |ui| {
                    let cur = self.settings.text("workspace").to_string();
                    let saved = crate::ui::Dock::saved_names(&self.settings);
                    for n in crate::ui::Dock::BUILTIN.iter().map(|s| s.to_string()).chain(saved.iter().cloned()) {
                        let label = tick(cur == n, &n);
                        self.item(ui, &label, "", Action::Workspace(n));
                    }
                    ui.separator();
                    self.item(ui, "Save workspace as...", "", Action::SaveWorkspaceDialog);
                    if !saved.is_empty() {
                        ui.menu_button("Delete workspace", |ui| {
                            for n in &saved {
                                self.item(ui, n, "", Action::DeleteWorkspace(n.clone()));
                            }
                        });
                    }
                    ui.separator();
                    self.item(ui, &tick(self.focus_mode, "Focus mode"), "F11", Action::FocusMode);
                });
                ui.menu_button("Tool windows", |ui| {
                    for pane in Pane::ALL {
                        if ui.button(pane.name()).clicked() {
                            self.ui.dock.show(pane);
                            ui.close();
                        }
                    }
                });
                self.item(ui, &tick(!self.ui.dock.hidden, "Dock"), "", Action::ToggleDock);
                self.item(ui, &tick(self.timeline.open, "Timeline"), "", Action::Time(crate::timeline::Act::Show));
                self.item(ui, "Hide all panels", "Tab", Action::ToggleUi);
            });
            ui.menu_button("Theme", |ui| {
                let light = theme::is_light();
                let auto = !self.settings.has("theme");
                self.item(ui, &tick(auto, "Like Windows"), "", Action::Theme(None));
                self.item(ui, &tick(!auto && !light, "Dark"), "", Action::Theme(Some(false)));
                self.item(ui, &tick(!auto && light, "Light"), "", Action::Theme(Some(true)));
            });
        }));
        self.menu_key(ui, "View", &r.response);
        let r = ui.menu_button("Help", |ui| self.help_menu(ui));
        self.menu_key(ui, "Help", &r.response);
    }

    fn help_menu(&mut self, ui: &mut Ui) {
        self.item(ui, "Command palette...", "", Action::CommandPalette);
        self.item(ui, "Shortcuts and tablet setup", "", Action::Shortcuts);
        ui.separator();
        if ui.button("Report a problem...").clicked() {
            open_url(ISSUES_URL);
            ui.close();
        }
        if ui.button("Support Fude on Ko-fi...").clicked() {
            open_url(KOFI_URL);
            ui.close();
        }
        self.item(ui, "About Fude", "", Action::About);
    }

    /// The tool's options in one row. When the row does not fit (a narrow window or a
    /// large interface size) the sliders get shorter, down to 40 pt; only if that is still
    /// not enough does the row wrap. It settles within a few frames and then stays put.
    fn options_bar(&mut self, ui: &mut Ui) {
        let right = ui.max_rect().max.x;
        // F6 lands on this point and Tab moves on to the first option.
        let anchor = ui.interact(Rect::from_min_size(ui.max_rect().min, vec2(1.0, 1.0)), ui.scope_id().with("options-anchor"), Sense::focusable_noninteractive());
        if self.ui.area_req == Some(AREA_OPTIONS) {
            self.ui.area_req = None;
            anchor.request_focus();
            self.ui.inject.push(key_event(egui::Key::Tab));
            ui.ctx().request_repaint();
        }
        let key = (self.tool, self.canvas.xform.is_some());
        let o = &mut self.ui.opts;
        if o.key != Some(key) {
            *o = OptionsFit { key: Some(key), slider: OPT_SLIDER, ..Default::default() };
        }
        let wrap = o.wrap;
        let end = if wrap {
            ui.horizontal_wrapped(|ui| {
                ui.set_min_height(24.0);
                self.tool_options(ui);
                ui.min_rect().max.x
            })
            .inner
        } else {
            ui.horizontal(|ui| {
                ui.set_min_height(24.0);
                self.tool_options(ui);
                ui.min_rect().max.x
            })
            .inner
        };
        let o = &mut self.ui.opts;
        let over = end - right;
        o.over = over;
        let before = (o.slider, o.wrap);
        if !wrap {
            if over > 0.5 {
                if o.slider > OPT_MIN {
                    o.slider = (o.slider - (over / 3.0).max(4.0)).max(OPT_MIN);
                } else {
                    o.wrap = true;
                    o.wrap_at = right;
                }
            } else if over < -48.0 && o.slider < OPT_SLIDER {
                // Room again: grow slowly, so it can never overshoot into a wrap.
                o.slider = (o.slider + ((-over - 48.0) / 8.0).max(2.0)).min(OPT_SLIDER);
            }
        } else if right > o.wrap_at + 48.0 {
            o.wrap = false;
        }
        if (o.slider, o.wrap) != before {
            ui.ctx().request_repaint();
        }
    }

    fn tool_options(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = self.ui.opts.slider;
        if let Some(x) = self.canvas.xform.as_mut() {
            use crate::canvas::XMode;
            ui.label(egui::RichText::new("Transform").strong());
            ui.add_space(6.0);
            let mut mode = x.mode;
            ui.selectable_value(&mut mode, XMode::Free, "Free").tip("Move, scale and rotate");
            ui.selectable_value(&mut mode, XMode::Perspective, "Perspective").tip("Drag the four corners");
            ui.selectable_value(&mut mode, XMode::Warp, "Warp").tip("Bend the pixels with 16 points");
            let switched = mode != x.mode;
            if switched {
                x.set_mode(mode);
            }
            ui.separator();
            if mode != XMode::Free {
                if switched {
                    self.canvas.update_transform();
                }
                ui.add_space(8.0);
                if ui.add(egui::Button::new(egui::RichText::new("Apply").color(Color32::WHITE)).fill(th().accent)).tip("Enter").clicked() {
                    self.actions.push(Action::TransformApply);
                }
                if ui.button("Cancel").tip("Esc").clicked() {
                    self.actions.push(Action::TransformCancel);
                }
                ui.label(egui::RichText::new("Drag the points, drag anywhere else to move").color(th().text_dim));
                return;
            }
            if switched {
                self.canvas.update_transform();
            }
            let Some(x) = self.canvas.xform.as_mut() else { return };
            let (mut w, mut h, mut deg) = (x.sx * 100.0, x.sy * 100.0, x.rot.to_degrees());
            ui.label("W");
            let rw = ui.add(egui::DragValue::new(&mut w).speed(0.5).suffix("%").max_decimals(1));
            ui.label("H");
            let rh = ui.add(egui::DragValue::new(&mut h).speed(0.5).suffix("%").max_decimals(1));
            ui.label("Angle");
            let ra = ui.add(egui::DragValue::new(&mut deg).speed(0.5).range(-180.0..=180.0).suffix("°").max_decimals(1));
            let mut changed = rw.changed() || rh.changed() || ra.changed();
            if changed {
                let min = 100.0 / x.size()[0].max(x.size()[1]);
                x.sx = if w.abs() < min { min.copysign(x.sx) } else { w } / 100.0;
                x.sy = if h.abs() < min { min.copysign(x.sy) } else { h } / 100.0;
                x.rot = deg.to_radians();
            }
            if ui.button("Flip H").clicked() {
                x.sx = -x.sx;
                changed = true;
            }
            if ui.button("Flip V").clicked() {
                x.sy = -x.sy;
                changed = true;
            }
            if changed {
                self.canvas.update_transform();
            }
            ui.add_space(8.0);
            if ui.add(egui::Button::new(egui::RichText::new("Apply").color(Color32::WHITE)).fill(th().accent)).tip("Enter").clicked() {
                self.actions.push(Action::TransformApply);
            }
            if ui.button("Cancel").tip("Esc").clicked() {
                self.actions.push(Action::TransformCancel);
            }
            ui.label(egui::RichText::new("Shift: free corners, 15° steps").color(th().text_dim));
            return;
        }
        match self.tool {
            Tool::Brush | Tool::Eraser => {
                let name = self.current_brush().name.clone();
                ui.label(egui::RichText::new(name).color(th().text_dim));
                let b = self.current_brush_mut();
                ui.add_space(6.0);
                ui.label("Size");
                ui.add(egui::Slider::new(&mut b.size, 1.0..=1000.0).logarithmic(true).max_decimals(0).suffix(" px"));
                ui.label(if b.smudge { "Strength" } else { "Opacity" });
                pct_slider(ui, &mut b.opacity, "");
                ui.label("Flow");
                pct_slider(ui, &mut b.flow, "");
                ui.label("Hardness");
                pct_slider(ui, &mut b.hardness, "");
                ui.label("Stabilizer");
                pct_slider(ui, &mut b.smoothing, "");
                ui.label("String");
                ui.add(egui::Slider::new(&mut self.string_len, 0.0..=crate::stabilizer::MAX_STRING).max_decimals(0).suffix(" pt"))
                    .tip("Pulled string: the brush only moves once the pen is this far away, so small wobbles never reach the paper. 0 turns it off");
                self.symmetry_ui(ui);
            }
            Tool::LassoFill => {
                ui.label(egui::RichText::new("Drag around an area to fill it with the foreground colour").color(th().text_dim));
            }
            Tool::Tone => self.tone_options(ui),
            Tool::Clone | Tool::Heal => {
                let b = &mut self.brush;
                ui.label("Size");
                ui.add(egui::Slider::new(&mut b.size, 1.0..=1000.0).logarithmic(true).max_decimals(0).suffix(" px"));
                ui.label("Opacity");
                pct_slider(ui, &mut b.opacity, "");
                ui.label("Hardness");
                pct_slider(ui, &mut b.hardness, "");
                let hint = match (self.clone_src, self.tool) {
                    (None, _) => "Alt+click where to copy from",
                    (Some(_), Tool::Heal) => "Paint over the spot; the copy takes on its colour and light. Alt+click for a new source",
                    _ => "Paint to copy from the source. Alt+click for a new source",
                };
                ui.label(egui::RichText::new(hint).color(th().text_dim));
            }
            Tool::Fill => {
                let mut t = self.fill_tolerance as f32;
                ui.label("Tolerance");
                ui.add(egui::Slider::new(&mut t, 0.0..=255.0).max_decimals(0));
                self.fill_tolerance = t as u8;
                ui.label("Grow");
                ui.add(egui::Slider::new(&mut self.fill_expand, 0..=8).suffix(" px"));
                ui.label("Close gaps");
                ui.add(egui::Slider::new(&mut self.fill_gap, 0..=32).suffix(" px"))
                    .tip("Openings in the lines up to this wide count as closed. 0 turns it off");
                ui.checkbox(&mut self.fill_merged, "Sample all layers");
            }
            Tool::Wand => {
                for (m, l) in [(SelMode::Replace, "New"), (SelMode::Add, "Add"), (SelMode::Subtract, "Subtract"), (SelMode::Intersect, "Intersect")] {
                    ui.selectable_value(&mut self.sel_mode, m, l);
                }
                ui.separator();
                let mut t = self.wand_tolerance as f32;
                ui.label("Tolerance");
                ui.add(egui::Slider::new(&mut t, 0.0..=255.0).max_decimals(0));
                self.wand_tolerance = t as u8;
                ui.checkbox(&mut self.wand_contiguous, "Connected only");
                ui.checkbox(&mut self.wand_merged, "Sample all layers");
            }
            Tool::Shape => {
                use crate::app::ShapeKind;
                ui.selectable_value(&mut self.shape, ShapeKind::Line, "Line");
                ui.selectable_value(&mut self.shape, ShapeKind::Rect, "Rectangle");
                ui.selectable_value(&mut self.shape, ShapeKind::Ellipse, "Ellipse");
                ui.separator();
                ui.checkbox(&mut self.vector.shapes, "Shape layer").tip("Every shape gets a layer of its own and stays editable with the path tool");
                if self.vector.shapes {
                    self.vec_bar(ui);
                    return;
                }
                ui.selectable_value(&mut self.shape_fill, false, "Outline with brush");
                ui.add_enabled_ui(self.shape != ShapeKind::Line, |ui| {
                    ui.selectable_value(&mut self.shape_fill, true, "Filled");
                });
                if self.shape == ShapeKind::Line {
                    self.shape_fill = false;
                }
                ui.separator();
                let name = self.brush.name.clone();
                ui.label(egui::RichText::new(format!("{name}, {:.0} px", self.brush.size)).color(th().text_dim));
                ui.label(egui::RichText::new("Shift: 15° steps, square, circle").color(th().text_dim));
            }
            Tool::Path => self.vec_bar(ui),
            Tool::Gradient => {
                ui.selectable_value(&mut self.grad_radial, false, "Linear");
                ui.selectable_value(&mut self.grad_radial, true, "Radial");
                ui.separator();
                ui.selectable_value(&mut self.grad_clear, false, "To background colour");
                ui.selectable_value(&mut self.grad_clear, true, "To transparent");
                ui.separator();
                ui.label("Opacity");
                pct_slider(ui, &mut self.grad_opacity, "");
                ui.label(egui::RichText::new("Drag across the canvas, Shift snaps to 15°").color(th().text_dim));
            }
            Tool::Picker => {
                ui.checkbox(&mut self.pick_merged, "Sample all layers");
            }
            Tool::RectSel | Tool::EllipseSel | Tool::Lasso | Tool::PolyLasso => {
                for (m, l) in [(SelMode::Replace, "New"), (SelMode::Add, "Add"), (SelMode::Subtract, "Subtract"), (SelMode::Intersect, "Intersect")] {
                    ui.selectable_value(&mut self.sel_mode, m, l);
                }
                ui.label(egui::RichText::new("Shift adds, Alt subtracts").color(th().text_dim));
            }
            Tool::Move => {
                ui.label(egui::RichText::new("Drag to move the active layer").color(th().text_dim));
            }
            Tool::Text => {
                let fonts = crate::text::fonts();
                ui.label("Font");
                let cur = fonts.get(self.text_font).map(|f| f.0).unwrap_or("-");
                egui::ComboBox::from_id_salt("text font").selected_text(cur).width(150.0).show_ui(ui, |ui| {
                    for (k, (n, _)) in fonts.iter().enumerate() {
                        ui.selectable_value(&mut self.text_font, k, *n);
                    }
                });
                ui.label("Size");
                ui.add(egui::DragValue::new(&mut self.text_size).range(4.0..=1000.0).speed(0.5).suffix(" px"));
                ui.selectable_value(&mut self.text_align, 0, "Left");
                ui.selectable_value(&mut self.text_align, 1, "Centre");
                ui.selectable_value(&mut self.text_align, 2, "Right");
                ui.label(egui::RichText::new("Click on the canvas to place text in the foreground colour").color(th().text_dim));
            }
            Tool::Hand | Tool::Zoom | Tool::Rotate => {
                ui.label(egui::RichText::new("Wheel zooms  ·  Space pans  ·  Shift+Space or R rotates  ·  Ctrl+Space zooms by dragging").color(th().text_dim));
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let t = th();
        // Tools in groups, a line between them; the first tool of a group is one of these.
        let starts = |tool: &Tool| matches!(tool, Tool::Fill | Tool::Picker | Tool::RectSel | Tool::Text);
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (i, (tool, ..)) in TOOLS.iter().enumerate() {
            if i == 0 || starts(tool) {
                groups.push(Vec::new());
            }
            if let Some(g) = groups.last_mut() {
                g.push(i);
            }
        }
        // As many columns as a short window needs, at most three; past that it scrolls.
        let row = |cols: usize| if cols > 1 { 30.0 } else { 32.0 } + 2.0;
        let need = |cols: usize| groups.iter().map(|g| g.len().div_ceil(cols) as f32 * row(cols)).sum::<f32>() + (groups.len() - 1) as f32 * 7.0 + 44.0;
        let avail = ui.available_height();
        let cols = (1..=3).find(|&c| need(c) <= avail).unwrap_or(3);
        if cols != self.ui.tool_cols.max(1) {
            self.ui.tool_cols = cols;
            ui.ctx().request_repaint();
        }
        let left = ui.max_rect().min.x - 4.0;
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for (k, g) in groups.iter().enumerate() {
                if k > 0 {
                    ui.add_space(3.0);
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range().shrink(6.0), r.top() + 0.5, Stroke::new(1.0, t.line));
                    ui.add_space(4.0);
                }
                for chunk in g.chunks(cols) {
                    ui.horizontal(|ui| {
                        for &i in chunk {
                            self.tool_button(ui, i, cols, left, row(cols) - 2.0);
                        }
                    });
                }
            }
            self.color_swatches(ui);
        }));
    }

    /// One button of the tool bar.
    fn tool_button(&mut self, ui: &mut Ui, i: usize, cols: usize, left: f32, h: f32) {
        let t = th();
        let (tool, name, keys) = &TOOLS[i];
        {
            {
                let (rect, resp) = ui.allocate_exact_size(vec2(TOOL_W, h), Sense::click());
                let selected = self.tool == *tool;
                let p = ui.painter();
                let bg = if selected {
                    t.select
                } else if resp.is_pointer_button_down_on() {
                    t.pressed
                } else if resp.hovered() {
                    t.hover
                } else {
                    Color32::TRANSPARENT
                };
                p.rect_filled(rect, CornerRadius::same(theme::RADIUS), bg);
                if selected {
                    // At the panel's edge, or beside the button in a column further in.
                    let x = if cols > 1 { rect.min.x - 2.0 } else { left };
                    p.rect_filled(Rect::from_min_size(pos2(x, rect.min.y + 7.0), vec2(2.0, rect.height() - 14.0)), CornerRadius::same(1), t.accent);
                }
                let fg = if selected || resp.hovered() { t.text } else { t.text_dim };
                theme::icon(p, Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), Icon::Tool(*tool), fg);
                theme::focus_ring(ui, &resp);
                if (selected || i == 0) && self.ui.area_req == Some(AREA_TOOLS) && (selected || !TOOLS.iter().any(|x| x.0 == self.tool)) {
                    self.ui.area_req = None;
                    resp.request_focus();
                }
                if resp.clicked() {
                    self.tool = *tool;
                }
                resp.tip(self.kt(name, crate::keys::Target::Tool(*tool), keys));
            }
        }
    }

    /// Foreground and background colours under the tools.
    fn color_swatches(&mut self, ui: &mut Ui) {
        let t = th();
        {
            ui.add_space(10.0);
            // Foreground / background colours.
            let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            let bg_r = Rect::from_min_size(rect.min + vec2(13.0, 13.0), vec2(20.0, 20.0));
            let fg_r = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(20.0, 20.0));
            let p = ui.painter();
            let rim = Stroke::new(1.0, if t.light { Color32::from_black_alpha(70) } else { Color32::from_white_alpha(60) });
            p.rect_filled(bg_r, CornerRadius::same(2), c32(self.bg));
            p.rect_stroke(bg_r, CornerRadius::same(2), rim, StrokeKind::Inside);
            p.rect_filled(fg_r.expand(1.5), CornerRadius::same(3), t.chrome);
            p.rect_filled(fg_r, CornerRadius::same(2), c32(self.color));
            p.rect_stroke(fg_r, CornerRadius::same(2), rim, StrokeKind::Inside);
            if resp.clicked() {
                std::mem::swap(&mut self.color, &mut self.bg);
                let c = self.color;
                self.set_color(c);
            }
            let tip = format!("{}\n{}", self.kt("Swap colours", crate::keys::Target::SwapColors, ""), self.kt("Black and white", crate::keys::Target::ResetColors, ""));
            resp.tip(tip);
        }
    }

    /// The dock: up to three stacked tab groups. The last open group that holds a list
    /// (layers, history) takes the height that is left.
    fn dock(&mut self, ui: &mut Ui) {
        const HEADER: f32 = 28.0;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let groups: Vec<usize> = (0..3).filter(|&g| !self.ui.dock.groups[g].is_empty()).collect();
        let pane_of = |d: &Dock, g: usize| d.groups[g][d.open[g].min(d.groups[g].len() - 1)];
        let unfolded: Vec<usize> = groups.iter().copied().filter(|&g| !self.ui.dock.folded[g]).collect();
        let filler = unfolded.iter().rev().copied().find(|&g| pane_of(&self.ui.dock, g).fills()).or(unfolded.last().copied());
        let mut headers: Vec<(usize, Rect)> = Vec::with_capacity(3);
        let mut changed = false;
        for (k, &g) in groups.iter().enumerate() {
            let (hr, ch) = self.dock_header(ui, g, k == 0);
            headers.push((g, hr));
            self.ui.area_rects.push((AREA_DOCK + g, hr));
            changed |= ch;
            if self.ui.dock.folded[g] {
                continue;
            }
            let pane = pane_of(&self.ui.dock, g);
            let later = &groups[k + 1..];
            let mut reserve = later.len() as f32 * HEADER;
            if filler.is_some_and(|f| later.contains(&f)) {
                reserve += 140.0;
            }
            let avail = (ui.available_height() - reserve).max(60.0);
            let fill = Some(g) == filler;
            let h = if fill { avail } else { pane.cap().min(avail) };
            self.pane_body(ui, pane, h, fill);
            if let Some(a) = self.ui.area_rects.iter_mut().find(|a| a.0 == AREA_DOCK + g) {
                a.1.max.y = ui.cursor().min.y;
            }
        }
        // A tab dragged onto another group's header moves there.
        if let Some(pane) = self.ui.tab_drag {
            let pos = ui.ctx().pointer_latest_pos();
            if let Some(pos) = pos {
                if let Some((_, r)) = headers.iter().find(|(_, r)| r.contains(pos)) {
                    ui.painter().rect_stroke(*r, CornerRadius::ZERO, Stroke::new(1.0, th().accent), StrokeKind::Inside);
                }
                let g = ui.painter().layout_no_wrap(pane.name().into(), FontId::proportional(theme::SMALL), th().text);
                let lr = Rect::from_min_size(pos + vec2(12.0, 8.0), g.size() + vec2(16.0, 8.0));
                let fp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("tab-drag")));
                fp.rect_filled(lr, CornerRadius::same(theme::RADIUS), th().raised);
                fp.rect_stroke(lr, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, th().accent), StrokeKind::Inside);
                fp.galley(lr.min + vec2(8.0, 4.0), g, th().text);
            }
            if !ui.input(|i| i.pointer.any_down()) {
                if let Some((to, _)) = pos.and_then(|p| headers.iter().find(|(_, r)| r.contains(p))) {
                    self.ui.dock.move_to(pane, *to);
                    changed = true;
                }
                self.ui.tab_drag = None;
            }
        }
        if changed && self.persist {
            self.save_settings();
        }
    }

    /// Tabs of group `g` with a fold button on the right. Returns the header rectangle and
    /// whether the layout changed.
    fn dock_header(&mut self, ui: &mut Ui, g: usize, first: bool) -> (Rect, bool) {
        let t = th();
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::ZERO, t.chrome);
        if !first {
            p.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, t.line));
        }
        p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t.line));
        let mut changed = false;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.spacing_mut().item_spacing.x = 0.0;
        child.add_space(2.0);
        let folded = self.ui.dock.folded[g];
        let panes = self.ui.dock.groups[g].clone();
        let names = ["top", "middle", "bottom"];
        for (k, pane) in panes.iter().enumerate() {
            let on = k == self.ui.dock.open[g];
            let resp = theme::tab(&mut child, pane.name(), on && !folded);
            if on && self.ui.area_req == Some(AREA_DOCK + g) {
                self.ui.area_req = None;
                resp.request_focus();
            }
            if resp.clicked() {
                if on && !folded {
                    // A click on the open tab folds the group, like a header.
                    self.ui.dock.folded[g] = true;
                } else {
                    self.ui.dock.open[g] = k;
                    self.ui.dock.folded[g] = false;
                }
                changed = true;
            }
            if resp.drag_started() {
                self.ui.tab_drag = Some(*pane);
            }
            resp.context_menu(|ui| {
                for (to, n) in names.iter().enumerate() {
                    if to != g && ui.button(format!("Move to the {n} group")).clicked() {
                        self.ui.dock.move_to(*pane, to);
                        changed = true;
                        ui.close();
                    }
                }
            });
        }
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(4.0);
            let (ic, tip) = if folded { (Icon::ChevronRight, "Unfold") } else { (Icon::ChevronDown, "Fold") };
            if theme::icon_button(ui, ic, 20.0, false, tip).clicked() {
                self.ui.dock.folded[g] = !folded;
                changed = true;
            }
        });
        (rect, changed)
    }

    fn pane_body(&mut self, ui: &mut Ui, pane: Pane, h: f32, fill: bool) {
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6));
        if fill || pane.fills() {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            frame.show(&mut child, |ui| {
                if pane.fills() {
                    self.pane_ui(ui, pane);
                } else {
                    egui::ScrollArea::vertical().id_salt(pane.key()).auto_shrink([false, false]).show(ui, |ui| self.pane_ui(ui, pane));
                }
            });
        } else {
            egui::ScrollArea::vertical().id_salt(pane.key()).max_height(h).auto_shrink([false, true]).show(ui, |ui| {
                frame.show(ui, |ui| self.pane_ui(ui, pane));
            });
        }
    }

    fn pane_ui(&mut self, ui: &mut Ui, pane: Pane) {
        ui.spacing_mut().item_spacing = vec2(theme::PAD, theme::GAP);
        match pane {
            Pane::Colour => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (k, name) in [(0u8, "Wheel"), (1u8, "Sliders")] {
                        if theme::tab(ui, name, self.ui.color_mode == k).clicked() {
                            self.ui.color_mode = k;
                        }
                    }
                });
                ui.add_space(4.0);
                self.color_panel(ui);
            }
            Pane::Navigator => self.nav_pane(ui),
            Pane::Brushes => self.brush_panel(ui),
            Pane::Brush => self.brush_settings(ui),
            Pane::Pen => self.pen_panel(ui),
            Pane::Layers => self.layers_panel(ui),
            Pane::History => self.history_panel(ui),
            Pane::Reference => self.reference_pane(ui),
            Pane::Histogram => self.histogram_pane(ui),
        }
    }

    /// The whole picture with the visible part framed; a drag moves the view.
    fn nav_pane(&mut self, ui: &mut Ui) {
        self.ui.nav_shown = true;
        let [nw, nh] = crate::app::NAV_SIZE;
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, w * nh as f32 / nw as f32), Sense::click_and_drag());
        match self.thumbs.get(&crate::app::NAV_THUMB).map(|t| t.id) {
            Some(tid) => self.navigator_body(ui, r, resp, tid),
            None => {
                ui.painter().rect_filled(r, CornerRadius::ZERO, th().editor);
                // The picture is made with the next frame.
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if theme::icon_button(ui, Icon::Minus, 22.0, false, &self.ka("Zoom out", Action::ZoomOut)).clicked() {
                self.actions.push(Action::ZoomOut);
            }
            ui.spacing_mut().slider_width = (ui.available_width() - 30.0).max(40.0);
            let mut z = self.view.zoom;
            if ui.add(egui::Slider::new(&mut z, MIN_ZOOM..=MAX_ZOOM).logarithmic(true).show_value(false)).changed() {
                self.goal = None;
                self.set_zoom(z);
            }
            if theme::icon_button(ui, Icon::Add, 22.0, false, &self.ka("Zoom in", Action::ZoomIn)).clicked() {
                self.actions.push(Action::ZoomIn);
            }
        });
    }

    /// Every step that can be undone, oldest at the top; a click goes back or forward to it.
    fn history_panel(&mut self, ui: &mut Ui) {
        let done: Vec<&'static str> = self.canvas.undo.iter().map(|e| e.label).collect();
        let undone: Vec<&'static str> = self.canvas.redo.iter().rev().map(|e| e.label).collect();
        let mut target: Option<isize> = None;
        egui::ScrollArea::vertical().id_salt("history").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            let row = |ui: &mut Ui, text: &str, state: u8| -> bool {
                // state: 0 done, 1 current, 2 undone
                let w = ui.available_width();
                let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
                let p = ui.painter();
                let t = th();
                let bg = if state == 1 {
                    t.select
                } else if resp.hovered() {
                    t.hover
                } else {
                    Color32::TRANSPARENT
                };
                p.rect_filled(r, CornerRadius::same(theme::RADIUS), bg);
                let col = if state == 2 { t.text_faint } else { t.text };
                p.circle_filled(pos2(r.min.x + 12.0, r.center().y), 3.0, if state == 1 { t.accent } else { t.text_faint });
                p.text(pos2(r.min.x + 24.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(theme::SMALL), col);
                resp.clicked()
            };
            let n = done.len() as isize;
            if row(ui, "Opened or created", if n == 0 { 1 } else { 0 }) {
                target = Some(0);
            }
            for (k, l) in done.iter().enumerate() {
                let state = if k as isize == n - 1 { 1 } else { 0 };
                if row(ui, l, state) {
                    target = Some(k as isize + 1);
                }
            }
            for (k, l) in undone.iter().enumerate() {
                if row(ui, l, 2) {
                    target = Some(n + k as isize + 1);
                }
            }
        });
        if let Some(t) = target {
            let n = done.len() as isize;
            if t < n {
                for _ in 0..(n - t) {
                    self.actions.push(Action::Undo);
                }
            } else {
                for _ in 0..(t - n) {
                    self.actions.push(Action::Redo);
                }
            }
        }
    }

    fn color_panel(&mut self, ui: &mut Ui) {
        if self.ui.color_mode == 0 {
            let size = ui.available_width().min(212.0);
            ui.vertical_centered(|ui| {
                if color_wheel(ui, &mut self.hsv, size, &mut self.ui.wheel_zone) {
                    self.color = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
                }
            });
        } else {
            self.color_sliders(ui);
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(36.0, 22.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(5), c32(self.color));
            ui.painter().rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, Color32::from_white_alpha(30)), StrokeKind::Inside);
            let rgb = [(self.color[0] * 255.0).round() as u8, (self.color[1] * 255.0).round() as u8, (self.color[2] * 255.0).round() as u8];
            if rgb != self.ui.hex_for {
                self.ui.hex = format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                self.ui.hex_for = rgb;
            }
            ui.label("#");
            let resp = ui.add(egui::TextEdit::singleline(&mut self.ui.hex).desired_width(64.0).char_limit(6));
            if resp.changed() && self.ui.hex.len() == 6 {
                if let Ok(v) = u32::from_str_radix(&self.ui.hex, 16) {
                    let c = [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0];
                    self.set_color(c);
                    self.ui.hex_for = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                }
            }
            let hsv = rgb_to_hsv(self.color);
            ui.label(egui::RichText::new(format!("H{:.0} S{:.0} V{:.0}", self.hsv[0] * 360.0, hsv[1] * 100.0, hsv[2] * 100.0)).color(th().text_dim).size(11.0));
        });
        ui.add_space(4.0);
        // Palette row: recent colours or a saved palette.
        if self.palette_sel.is_some_and(|i| i >= self.palettes.len()) {
            self.palette_sel = None;
        }
        let mut save = false;
        ui.horizontal(|ui| {
            let name = self.palette_sel.map(|i| self.palettes[i].name.clone()).unwrap_or_else(|| "Recent colours".into());
            egui::ComboBox::from_id_salt("palette").selected_text(name).width(130.0).show_ui(ui, |ui| {
                save |= ui.selectable_value(&mut self.palette_sel, None, "Recent colours").changed();
                for (i, p) in self.palettes.iter().enumerate() {
                    save |= ui.selectable_value(&mut self.palette_sel, Some(i), &p.name).changed();
                }
            });
            match self.palette_sel {
                Some(i) => {
                    if ui.small_button("+").tip("Add the current colour").clicked() {
                        let c = self.color;
                        let cols = &mut self.palettes[i].colors;
                        if !cols.iter().any(|x| (0..3).all(|k| (x[k] - c[k]).abs() < 0.002)) {
                            cols.push(c);
                            save = true;
                        }
                    }
                    if ui.small_button("Delete").tip("Delete this palette").clicked() {
                        self.palettes.remove(i);
                        self.palette_sel = None;
                        save = true;
                    }
                }
                None => {
                    if ui.small_button("Save").tip("Keep the recent colours as a palette").clicked() {
                        self.actions.push(Action::SavePalette);
                    }
                }
            }
            if ui.small_button("Import").tip("Load a .gpl palette (GIMP, Krita, Inkscape)").clicked() {
                self.actions.push(Action::ImportPalette);
            }
        });
        if let Some(i) = self.palette_sel {
            if let Some(p) = self.palettes.get_mut(i) {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Name").color(th().text_dim).size(11.0));
                    save |= ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(140.0)).lost_focus();
                });
            }
        }
        // Swatches: an even grid across the panel, each with a faint rim so black and near
        // black still show on the dark panel. Recent colours fill two rows at most.
        let colors: Vec<[f32; 3]> = match self.palette_sel {
            Some(i) => self.palettes[i].colors.clone(),
            None => self.recent.clone(),
        };
        let gap = 4.0;
        let avail = ui.available_width();
        let cols = ((avail + gap) / (20.0 + gap)).floor().max(1.0) as usize;
        let cell = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
        let shown = colors.len().min(cols * if self.palette_sel.is_some() { 6 } else { 2 });
        let rows = shown.div_ceil(cols);
        let (area, _) = ui.allocate_exact_size(vec2(avail, (rows as f32 * (cell.min(22.0) + gap) - gap).max(0.0)), Sense::hover());
        let h = cell.min(22.0);
        let mut pick = None;
        let mut remove = None;
        for (k, c) in colors.iter().take(shown).enumerate() {
            let (row, col) = (k / cols, k % cols);
            let r = Rect::from_min_size(area.min + vec2(col as f32 * (cell + gap), row as f32 * (h + gap)), vec2(cell, h));
            let resp = ui.interact(r, ui.scope_id().with(("swatch", k)), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(4), c32(*c));
            let rim = if resp.hovered() { Stroke::new(1.5, th().text) } else { Stroke::new(1.0, if th().light { Color32::from_black_alpha(40) } else { Color32::from_white_alpha(26) }) };
            p.rect_stroke(r, CornerRadius::same(4), rim, StrokeKind::Inside);
            if resp.secondary_clicked() {
                remove = Some(k);
            }
            let tip = if self.palette_sel.is_some() { "
Right click removes it" } else { "" };
            if resp.tip(format!("#{:02X}{:02X}{:02X}{tip}", (c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8)).clicked() {
                pick = Some(*c);
            }
        }
        if let (Some(k), Some(i)) = (remove, self.palette_sel) {
            self.palettes[i].colors.remove(k);
            save = true;
        }
        if let Some(c) = pick {
            self.set_color(c);
        }
        if save && self.persist {
            crate::app::save_palettes(&self.palettes);
            self.save_settings();
        }
    }

    /// HSV and RGB sliders, each rail showing the colours it leads to.
    fn color_sliders(&mut self, ui: &mut Ui) {
        let [h, s, v] = self.hsv;
        let mut hsv = self.hsv;
        let mut changed = false;
        changed |= gradient_slider(ui, "H", &mut hsv[0], 360.0, |t| hsv_to_rgb(t, 1.0, 1.0));
        changed |= gradient_slider(ui, "S", &mut hsv[1], 100.0, |t| hsv_to_rgb(h, t, v.max(0.15)));
        changed |= gradient_slider(ui, "V", &mut hsv[2], 100.0, |t| hsv_to_rgb(h, s, t));
        if changed {
            self.hsv = hsv;
            self.color = hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
        }
        ui.add_space(4.0);
        let mut rgb = self.color;
        let c = self.color;
        let mut rgb_changed = false;
        rgb_changed |= gradient_slider(ui, "R", &mut rgb[0], 255.0, |t| [t, c[1], c[2]]);
        rgb_changed |= gradient_slider(ui, "G", &mut rgb[1], 255.0, |t| [c[0], t, c[2]]);
        rgb_changed |= gradient_slider(ui, "B", &mut rgb[2], 255.0, |t| [c[0], c[1], t]);
        if rgb_changed {
            self.set_color(rgb);
        }
    }

    fn brush_panel(&mut self, ui: &mut Ui) {
        let eraser = self.tool == Tool::Eraser;
        let list = if eraser { &self.erasers } else { &self.brushes };
        let sel = if eraser { self.eraser_idx } else { self.brush_idx };
        let w = (ui.available_width() - 6.0) / 2.0;
        let mut chosen = None;
        let n = list.len();
        for row in 0..n.div_ceil(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for col in 0..2 {
                    let i = row * 2 + col;
                    if i >= n {
                        break;
                    }
                    let b = &list[i];
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
                    let t = th();
                    let bg = if i == sel {
                        t.select
                    } else if resp.hovered() {
                        t.hover
                    } else {
                        t.raised
                    };
                    let p = ui.painter();
                    p.rect_filled(r, CornerRadius::same(theme::RADIUS), bg);
                    if i == sel {
                        p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, t.accent), StrokeKind::Inside);
                    }
                    brush_preview(p, Rect::from_min_max(r.min + vec2(8.0, 5.0), pos2(r.max.x - 8.0, r.min.y + 26.0)), b);
                    p.text(pos2(r.min.x + 8.0, r.max.y - 5.0), Align2::LEFT_BOTTOM, &b.name, FontId::proportional(11.0), th().text);
                    if resp.clicked() {
                        chosen = Some(i);
                    }
                }
            });
        }
        if let Some(i) = chosen {
            if eraser {
                let size = self.eraser.size;
                self.eraser_idx = i;
                self.eraser = self.erasers[i].clone();
                let _ = size;
            } else {
                self.brush_idx = i;
                self.brush = self.brushes[i].clone();
            }
        }
    }

    fn brush_settings(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = 130.0;
        let eraser = self.tool == Tool::Eraser;
        let b = self.current_brush_mut();
        egui::Grid::new("brush-grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Size");
            ui.add(egui::Slider::new(&mut b.size, 1.0..=1000.0).logarithmic(true).max_decimals(0));
            ui.end_row();
            ui.label(if b.smudge { "Strength" } else { "Opacity" });
            pct_slider(ui, &mut b.opacity, "");
            ui.end_row();
            ui.label("Flow");
            pct_slider(ui, &mut b.flow, "");
            ui.end_row();
            ui.label("Hardness");
            pct_slider(ui, &mut b.hardness, "");
            ui.end_row();
            ui.label("Spacing");
            ui.add(egui::Slider::new(&mut b.spacing, 0.02..=1.0).logarithmic(true).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
            ui.end_row();
            ui.label("Roundness");
            pct_slider(ui, &mut b.roundness, "");
            ui.end_row();
            ui.label("Angle");
            ui.add(egui::Slider::new(&mut b.angle, -180.0..=180.0).suffix("°").max_decimals(0));
            ui.end_row();
            ui.label("Angle from");
            egui::ComboBox::from_id_salt("angle-mode")
                .selected_text(match b.angle_mode {
                    AngleMode::Fixed => "Fixed",
                    AngleMode::Direction => "Stroke direction",
                    AngleMode::Tilt => "Pen tilt",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut b.angle_mode, AngleMode::Fixed, "Fixed");
                    ui.selectable_value(&mut b.angle_mode, AngleMode::Direction, "Stroke direction");
                    ui.selectable_value(&mut b.angle_mode, AngleMode::Tilt, "Pen tilt");
                });
            ui.end_row();
            ui.label("Pressure: size");
            pct_slider(ui, &mut b.size_pressure, "");
            ui.end_row();
            ui.label("Pressure: flow");
            pct_slider(ui, &mut b.flow_pressure, "");
            ui.end_row();
            ui.label("Pressure: opacity").tip("Light pressure paints lighter, and going over the same spot does not build it up");
            pct_slider(ui, &mut b.opacity_pressure, "");
            ui.end_row();
            if !b.smudge {
                ui.label("Colour: hue").tip("Each dab gets its own colour: how far its hue may wander around the wheel");
                pct_slider(ui, &mut b.hue_jitter, "");
                ui.end_row();
                ui.label("Colour: saturation").tip("How much each dab's saturation may vary");
                pct_slider(ui, &mut b.sat_jitter, "");
                ui.end_row();
                ui.label("Colour: brightness").tip("How much each dab's brightness may vary");
                pct_slider(ui, &mut b.val_jitter, "");
                ui.end_row();
                ui.label("Colour: background").tip("How far each dab may go towards the background colour");
                pct_slider(ui, &mut b.bg_jitter, "");
                ui.end_row();
            } else {
                ui.label("Paint load").tip("Wet mixing: how much paint of the brush colour the brush carries. It mixes with the paint it drags along and runs out along the stroke; 0 only smears");
                pct_slider(ui, &mut b.paint_load, "");
                ui.end_row();
            }
            ui.label("Tip");
            let tip_name = |b: &crate::brush::Brush| match b.tip {
                crate::brush::TIP_IMAGE => "Picture".to_string(),
                k => crate::brush::TIPS.get(k as usize).unwrap_or(&"Round").to_string(),
            };
            egui::ComboBox::from_id_salt("tip").selected_text(tip_name(b)).show_ui(ui, |ui| {
                for (k, n) in crate::brush::TIPS.iter().enumerate() {
                    ui.selectable_value(&mut b.tip, k as u32, *n);
                }
                if !b.tip_file.is_empty() {
                    ui.selectable_value(&mut b.tip, crate::brush::TIP_IMAGE, "Picture");
                }
            });
            ui.end_row();
            ui.label("Texture depth").tip("How strongly the paper texture shows; 0 turns it off");
            pct_slider(ui, &mut b.grain, "");
            ui.end_row();
            ui.label("Texture");
            let tex_name = |b: &crate::brush::Brush| match b.texture {
                crate::brush::TEX_IMAGE => "Picture".to_string(),
                k => crate::brush::TEXTURES.get(k as usize).unwrap_or(&"Noise").to_string(),
            };
            egui::ComboBox::from_id_salt("texture").selected_text(tex_name(b)).show_ui(ui, |ui| {
                for (k, n) in crate::brush::TEXTURES.iter().enumerate() {
                    ui.selectable_value(&mut b.texture, k as u32, *n);
                }
                if !b.texture_file.is_empty() {
                    ui.selectable_value(&mut b.texture, crate::brush::TEX_IMAGE, "Picture");
                }
            });
            ui.end_row();
            crate::dual::texture_rows(ui, b);
            ui.label("Texture size");
            ui.add(egui::Slider::new(&mut b.grain_scale, 0.5..=20.0).logarithmic(true).max_decimals(1));
            ui.end_row();
            ui.label("Scatter");
            ui.add(egui::Slider::new(&mut b.scatter, 0.0..=10.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
            ui.end_row();
            ui.label("Size jitter");
            pct_slider(ui, &mut b.size_jitter, "");
            ui.end_row();
            ui.label("Angle jitter");
            pct_slider(ui, &mut b.angle_jitter, "");
            ui.end_row();
            ui.label("Stabilizer");
            pct_slider(ui, &mut b.smoothing, "");
            ui.end_row();
            crate::dual::dual_rows(ui, b);
        });
        ui.horizontal(|ui| {
            if ui.button("Define tip").tip("The selected part of the picture becomes the tip (dark paints)").clicked() {
                self.actions.push(Action::DefineTip);
            }
            if ui.button("Define texture").tip("The selected part of the picture becomes the paper texture").clicked() {
                self.actions.push(Action::DefineTexture);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Reset brush").tip("Back to the stored preset").clicked() {
                if eraser {
                    if let Some(b) = self.erasers.get(self.eraser_idx) {
                        self.eraser = b.clone();
                    }
                } else if let Some(b) = self.brushes.get(self.brush_idx) {
                    self.brush = b.clone();
                }
            }
            if ui.button("Store as preset").tip("Replace the selected preset with these settings (kept after closing)").clicked() {
                if eraser {
                    self.erasers[self.eraser_idx] = self.eraser.clone();
                } else {
                    self.brushes[self.brush_idx] = self.brush.clone();
                }
                self.store_presets();
            }
            if ui.button("New preset").tip("Keep these settings as a new preset").clicked() {
                if eraser {
                    let mut b = self.eraser.clone();
                    b.name = format!("{} copy", b.name);
                    self.erasers.push(b.clone());
                    self.eraser_idx = self.erasers.len() - 1;
                    self.eraser = b;
                } else {
                    let mut b = self.brush.clone();
                    b.name = format!("{} copy", b.name);
                    self.brushes.push(b.clone());
                    self.brush_idx = self.brushes.len() - 1;
                    self.brush = b;
                }
                self.store_presets();
            }
            let many = if eraser { self.erasers.len() } else { self.brushes.len() } > 1;
            if ui.add_enabled(many, egui::Button::new("Delete preset")).clicked() {
                if eraser {
                    self.erasers.remove(self.eraser_idx);
                    self.eraser_idx = self.eraser_idx.min(self.erasers.len() - 1);
                    self.eraser = self.erasers[self.eraser_idx].clone();
                } else {
                    self.brushes.remove(self.brush_idx);
                    self.brush_idx = self.brush_idx.min(self.brushes.len() - 1);
                    self.brush = self.brushes[self.brush_idx].clone();
                }
                self.store_presets();
            }
            if !eraser && ui.button("Import ABR...").tip("Add the picture brushes from a Photoshop .abr file as new presets").clicked() {
                self.actions.push(Action::ImportBrushes);
            }
            if ui.button("Factory presets").tip("Bring back the built-in presets").clicked() {
                self.brushes = crate::brush::presets();
                self.erasers = crate::brush::eraser_presets();
                self.brush_idx = 0;
                self.eraser_idx = 0;
                self.brush = self.brushes[0].clone();
                self.eraser = self.erasers[0].clone();
                self.store_presets();
            }
        });
        let name = if eraser { &mut self.eraser.name } else { &mut self.brush.name };
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(name).desired_width(160.0));
        });
    }

    /// Wintab switch and what the driver reports.
    fn tablet_prefs(&mut self, ui: &mut Ui) {
        let mut on = self.wintab;
        if ui
            .checkbox(&mut on, "Read the pen through Wintab (full pressure range)")
            .tip("Most tablet drivers (Wacom, Huion, XP-Pen, GAOMON and others) report their full pressure range, often 8192 levels, through Wintab. Windows Ink is used when this is off or Wintab is missing.")
            .changed()
        {
            let open = crate::pen::set_wintab(on);
            self.wintab = on;
            if self.persist {
                self.save_settings();
            }
            if on && !open {
                self.say("Wintab is not available, Fude keeps using Windows Ink");
            }
        }
        let info = match crate::pen::wintab_info() {
            Some((name, levels)) => format!("Wintab: {name}, {levels} pressure levels"),
            None if crate::pen::wintab_waiting() => "Wintab: starts when the pen is first used".to_string(),
            None => "Wintab: no driver found (Windows Ink only)".to_string(),
        };
        ui.label(egui::RichText::new(info).color(th().text_dim).size(11.0));
    }

    fn pen_panel(&mut self, ui: &mut Ui) {
        let live = self.last_pen.map(|p| p.pressure);
        ui.horizontal(|ui| {
            if curve_editor(ui, &mut self.curve, live) {
                self.curve.rebuild();
            }
            ui.vertical(|ui| {
                for (name, p1, p2) in [
                    ("Soft", [0.1, 0.45], [0.45, 1.0]),
                    ("Medium", [0.25, 0.35], [0.65, 0.95]),
                    ("Linear", [0.33, 0.33], [0.66, 0.66]),
                    ("Firm", [0.5, 0.1], [0.85, 0.55]),
                ] {
                    if ui.button(name).clicked() {
                        self.curve = PressureCurve::new(p1, p2);
                    }
                }
            });
        });
        ui.label(egui::RichText::new("Drag the two handles. Light touch on the left, full pressure on the right.").color(th().text_dim).size(11.0));
        ui.horizontal(|ui| {
            ui.label("Pen button");
            egui::ComboBox::from_id_salt("barrel")
                .selected_text(match self.barrel {
                    BarrelAction::Pan => "Pan",
                    BarrelAction::Picker => "Eyedropper",
                    BarrelAction::Eraser => "Eraser",
                    BarrelAction::Rotate => "Rotate view",
                    BarrelAction::Palette => "Pop-up palette",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.barrel, BarrelAction::Pan, "Pan");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Picker, "Eyedropper");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Eraser, "Eraser");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Rotate, "Rotate view");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Palette, "Pop-up palette");
                });
        });
        ui.add_space(4.0);
        let mut lefty = self.lefty;
        if ui
            .checkbox(&mut lefty, "Tablet turned 180° (left-handed)")
            .tip("Express keys on the right. Leave this off if the tablet driver already rotates the work area by 180°, otherwise it flips twice.")
            .changed()
        {
            self.set_lefty(lefty);
        }
        if self.lefty {
            ui.label(egui::RichText::new("Fude flips pen position and tilt. Best results with the tablet mapped to the screen Fude runs on. For every other app, rotate the work area in the tablet driver instead.").color(th().text_dim).size(11.0));
        }
ui.add_space(4.0);
        self.tablet_prefs(ui);
                let (txt, col) = if crate::pen::seen() {
            ("Windows Ink pen detected", Color32::from_rgb(120, 200, 140))
        } else {
            ("No pen input yet. Touch the tablet, or enable Windows Ink in the tablet driver.", th().text_dim)
        };
        ui.label(egui::RichText::new(txt).color(col).size(11.0));
    }

    fn layers_panel(&mut self, ui: &mut Ui) {
        // Properties of the active layer
        let active = self.canvas.active;
        if let Some(l) = self.canvas.layers.get(active) {
            let id = l.id;
            let snapshot = l.props();
            let mut blend = l.blend;
            let mut opacity = l.opacity;
            let mut lock = l.lock_alpha;
            let mut clip = l.clip;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("blend").width(112.0).height(640.0).selected_text(BLEND_NAMES[blend as usize]).show_ui(ui, |ui| {
                    for (g, group) in BLEND_MENU.iter().enumerate() {
                        if g > 0 {
                            ui.separator();
                        }
                        for &i in *group {
                            ui.selectable_value(&mut blend, i, BLEND_NAMES[i as usize]);
                        }
                    }
                });
                // Leave room for the value box so the panel does not grow every frame.
                ui.spacing_mut().slider_width = (ui.available_width() - 64.0).max(40.0);
                let r = ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                if r.changed() && self.ui.props_before.is_none() {
                    self.ui.props_before = Some((id, snapshot.clone()));
                }
            });
            let group = l.group;
            let pixels = l.pixels();
            ui.horizontal(|ui| {
                ui.add_enabled(pixels, egui::Checkbox::new(&mut lock, "Lock alpha")).tip("Paint only where the layer already has pixels");
                ui.add_enabled(active > 0 && !group, egui::Checkbox::new(&mut clip, "Clip"))
                    .tip(self.ka("Clipping mask: show this layer only where the layer below has paint", Action::ToggleClip));
            });
            let changed = blend != snapshot.2 || lock != snapshot.4 || clip != snapshot.5;
            // One history step per opacity drag, written once the pointer is released.
            if self.ui.props_before.is_some() && !ui.input(|i| i.pointer.any_down()) {
                if let Some((bid, before)) = self.ui.props_before.take() {
                    if bid == id && before.1 != opacity {
                        self.canvas.record_props(id, before);
                    }
                }
            }
            let l = &mut self.canvas.layers[active];
            if l.opacity != opacity || changed {
                l.opacity = opacity;
                l.blend = blend;
                l.lock_alpha = lock;
                l.clip = clip;
                self.canvas.mark_all_dirty();
            }
            if changed {
                self.canvas.record_props(id, snapshot);
            }
        }

        // Buttons
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::icon_button(ui, Icon::Add, 26.0, false, &self.ka("New layer", Action::NewLayer)).clicked() {
                self.actions.push(Action::NewLayer);
            }
            if theme::icon_button(ui, Icon::Folder, 26.0, false, &self.ka("Put the layer in a new group", Action::GroupLayer)).clicked() {
                self.actions.push(Action::GroupLayer);
            }
            let r = theme::icon_button(ui, Icon::Adjust, 26.0, false, "New fill or adjustment layer: a colour, gradient or pattern, or a change to the colours of everything below without touching their pixels");
            egui::Popup::menu(&r).show(|ui| {
                for (k, name) in crate::fill::KINDS.iter().enumerate() {
                    if ui.button(format!("{name} fill")).clicked() {
                        self.actions.push(Action::NewFill(k as u8));
                    }
                }
                ui.separator();
                for (k, name) in crate::adjust::KINDS.iter().enumerate() {
                    if ui.button(*name).clicked() {
                        self.actions.push(Action::NewAdjust(k as u8));
                    }
                }
            });
            if theme::icon_button(ui, Icon::Duplicate, 26.0, false, &self.ka("Duplicate", Action::DuplicateLayer)).clicked() {
                self.actions.push(Action::DuplicateLayer);
            }
            let merge_tip = self.ka(if self.canvas.active_is_group() { "Flatten the group into one layer" } else { "Merge down" }, Action::MergeDown);
            if theme::icon_button(ui, Icon::Merge, 26.0, false, &merge_tip).clicked() {
                self.actions.push(Action::MergeDown);
            }
            if theme::icon_button(ui, Icon::Up, 26.0, false, &self.ka("Move layer up (into and out of groups)", Action::MoveLayerUp)).clicked() {
                self.actions.push(Action::MoveLayerUp);
            }
            if theme::icon_button(ui, Icon::Down, 26.0, false, &self.ka("Move layer down (into and out of groups)", Action::MoveLayerDown)).clicked() {
                self.actions.push(Action::MoveLayerDown);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(ui, Icon::Delete, 26.0, false, &self.ka("Delete layer", Action::DeleteLayer)).clicked() {
                    self.actions.push(Action::DeleteLayer);
                }
            });
        });
        ui.add_space(4.0);

        let mut rows: Vec<(usize, Rect)> = Vec::new();
        let mut dropped: Option<(usize, Pos2)> = None;
        egui::ScrollArea::vertical().id_salt("layers").auto_shrink([false, false]).show(ui, |ui| {
            let n = self.canvas.layers.len();
            // Nesting depth, and whether a closed group above hides the row (parents
            // always sit above their layers, so one pass from the top settles both).
            let mut depth = vec![0usize; n];
            let mut folded = vec![false; n];
            for i in (0..n).rev() {
                let p = self.canvas.layers[i].parent;
                if let Some(j) = self.canvas.index_of(p).filter(|&j| p != 0 && j > i) {
                    depth[i] = depth[j] + 1;
                    folded[i] = folded[j] || !self.canvas.layers[j].open;
                }
            }
            for i in (0..n).rev() {
                if folded[i] {
                    continue;
                }
                let (id, name, visible, opacity, blend, lock, clipped, group, open) = {
                    let l = &self.canvas.layers[i];
                    (l.id, l.name.clone(), l.visible, l.opacity, l.blend, l.lock_alpha, self.canvas.clip_base(i).is_some(), l.group, l.open)
                };
                let nest = depth[i] as f32 * 14.0;
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(vec2(w, if group { 40.0 } else { 52.0 }), Sense::click_and_drag());
                rows.push((i, rect));
                let selected = i == self.canvas.active;
                let p = ui.painter().clone();
                let bg = if selected {
                    th().select
                } else if resp.hovered() {
                    th().hover
                } else {
                    Color32::TRANSPARENT
                };
                p.rect_filled(rect, CornerRadius::same(theme::RADIUS), bg);
                if !selected {
                    p.hline(rect.x_range().shrink(4.0), rect.bottom() - 0.5, Stroke::new(1.0, th().line.gamma_multiply(0.5)));
                }
                // Guide lines show which group a row belongs to.
                for d in 0..depth[i] {
                    let x = rect.min.x + 40.0 + d as f32 * 14.0;
                    p.line_segment([pos2(x, rect.min.y), pos2(x, rect.max.y)], Stroke::new(1.0, th().line));
                }
                // Eye
                let eye = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(24.0, 24.0));
                let eye_resp = ui.interact(eye, ui.scope_id().with(("eye", id)), Sense::click());
                draw_eye(&p, eye, visible, if eye_resp.hovered() { th().text } else { th().text_dim });
                if eye_resp.clicked() {
                    self.canvas.layers[i].visible = !visible;
                    self.canvas.mark_all_dirty();
                }
                let x0 = rect.min.x + 34.0 + nest;
                let mut arrow_resp = None;
                let text_x = if group {
                    // Open/close arrow and a folder in place of the thumbnail.
                    let ar = Rect::from_center_size(pos2(x0 + 9.0, rect.center().y), vec2(18.0, 22.0));
                    let r = ui.interact(ar, ui.scope_id().with(("fold", id)), Sense::click());
                    let col = if r.hovered() { th().text } else { th().text_dim };
                    let c = ar.center();
                    let tri = if open {
                        vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)]
                    } else {
                        vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)]
                    };
                    p.add(Shape::convex_polygon(tri, col, Stroke::NONE));
                    if r.clicked() {
                        self.canvas.layers[i].open = !open;
                    }
                    arrow_resp = Some(r);
                    theme::folder(&p, pos2(x0 + 34.0, rect.center().y), 18.0, Stroke::new(theme::crisp_width(ui.ctx().pixels_per_point()), th().text_dim));
                    x0 + 54.0
                } else {
                    // Thumbnail, indented with a hook arrow when clipped to the layer below
                    let indent = if clipped { 14.0 } else { 0.0 };
                    if clipped {
                        let x = x0 + 4.0;
                        let (y0, y1) = (rect.min.y + 14.0, rect.max.y - 4.0);
                        let st = Stroke::new(1.5, th().accent);
                        p.line_segment([pos2(x - 3.0, y0), pos2(x + 1.0, y0)], st);
                        p.line_segment([pos2(x + 1.0, y0), pos2(x + 1.0, y1)], st);
                        p.line_segment([pos2(x - 2.5, y1 - 4.0), pos2(x + 1.0, y1)], st);
                        p.line_segment([pos2(x + 4.5, y1 - 4.0), pos2(x + 1.0, y1)], st);
                    }
                    let thumb = Rect::from_min_size(pos2(x0 + indent, rect.min.y + 4.0), vec2(64.0 - indent, 44.0));
                    p.rect_filled(thumb, CornerRadius::same(3), th().chrome);
                    if self.canvas.layers[i].adjust.is_some() {
                        theme::icon(&p, Rect::from_center_size(thumb.center(), vec2(26.0, 26.0)), Icon::Adjust, th().text_dim);
                    } else if self.canvas.layers[i].fill.as_deref().is_some_and(|f| crate::fillui::swatch(&p, thumb, f)) {
                    } else if let Some(t) = self.thumbs.get(&id) {
                        p.image(t.id, thumb, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    let (has_mask, mask_on) = {
                        let l = &self.canvas.layers[i];
                        (l.mask.is_some(), l.mask_on)
                    };
                    let on_mask = selected && has_mask && self.canvas.edit_mask;
                    let frame = |on: bool| if on { Stroke::new(2.0, th().accent) } else { Stroke::new(1.0, th().line) };
                    p.rect_stroke(thumb, CornerRadius::same(3), frame(selected && has_mask && !on_mask), StrokeKind::Outside);
                    if has_mask {
                        // Click the picture to paint pixels, the mask to paint the mask.
                        let tr = ui.interact(thumb, ui.scope_id().with(("pix", id)), Sense::click());
                        if tr.clicked() {
                            self.canvas.active = i;
                            self.actions.push(Action::EditMask(false));
                        }
                        let mr = Rect::from_min_size(pos2(thumb.max.x + 5.0, thumb.min.y), vec2(44.0, 44.0));
                        p.rect_filled(mr, CornerRadius::same(3), Color32::BLACK);
                        if let Some(t) = self.thumbs.get(&(id ^ crate::app::MASK_THUMB)) {
                            p.image(t.id, mr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        p.rect_stroke(mr, CornerRadius::same(3), frame(on_mask), StrokeKind::Outside);
                        if !mask_on {
                            p.line_segment([mr.left_top(), mr.right_bottom()], Stroke::new(2.0, th().danger));
                            p.line_segment([mr.right_top(), mr.left_bottom()], Stroke::new(2.0, th().danger));
                        }
                        let r = ui.interact(mr, ui.scope_id().with(("mask", id)), Sense::click()).tip("Layer mask: click to paint on it, Shift+click switches it off and on");
                        if r.clicked() {
                            self.canvas.active = i;
                            if ui.input(|i| i.modifiers.shift) {
                                self.canvas.toggle_mask_on();
                            } else {
                                self.actions.push(Action::EditMask(true));
                            }
                        }
                        mr.max.x + 10.0
                    } else {
                        thumb.max.x + 10.0
                    }
                };
                let arrow_hovered = arrow_resp.as_ref().is_some_and(|r| r.hovered());
                // Name or rename field
                let ty = if group { rect.min.y + 6.0 } else { rect.min.y + 12.0 };
                let renaming = matches!(&self.ui.rename, Some((rid, _)) if *rid == id);
                if renaming {
                    let tr = Rect::from_min_size(pos2(text_x, ty - 4.0), vec2(rect.max.x - text_x - 6.0, 22.0));
                    let mut done = false;
                    if let Some((_, buf)) = self.ui.rename.as_mut() {
                        let r = ui.put(tr, egui::TextEdit::singleline(buf));
                        r.request_focus();
                        if r.lost_focus() {
                            done = true;
                        }
                    }
                    if done {
                        if let Some((_, buf)) = self.ui.rename.take() {
                            let buf = buf.trim().to_string();
                            if !buf.is_empty() && buf != name {
                                let before = self.canvas.layers[i].props();
                                self.canvas.layers[i].name = buf;
                                self.canvas.record_props(id, before);
                            }
                        }
                    }
                } else {
                    p.text(pos2(text_x, ty), Align2::LEFT_TOP, &name, FontId::proportional(theme::BODY), th().text);
                    let mut info = Vec::new();
                    if blend != 0 {
                        info.push(BLEND_NAMES[blend as usize].to_string());
                    }
                    if opacity < 0.999 {
                        info.push(format!("{:.0}%", opacity * 100.0));
                    }
                    if lock {
                        info.push("locked alpha".into());
                    }
                    if let Some(s) = &self.canvas.layers[i].style {
                        info.push(if s.set.on { "fx" } else { "fx off" }.into());
                    }
                    match self.canvas.layers[i].source.as_deref() {
                        Some(crate::source::Source::File(f)) => info.push(f.name()),
                        Some(crate::source::Source::Vector(_)) => info.push("shape".into()),
                        None => {}
                    }
                    if !info.is_empty() {
                        p.text(pos2(text_x, ty + 18.0), Align2::LEFT_TOP, info.join("  "), FontId::proportional(10.5), th().text_dim);
                    }
                }
                if resp.clicked() && !eye_resp.hovered() && !arrow_hovered {
                    self.canvas.active = i;
                    // Ctrl+click loads the layer's pixels as a selection, as in Photoshop.
                    if ui.input(|inp| inp.modifiers.command) && !group {
                        self.actions.push(Action::SelectLayerPixels);
                    }
                }
                if resp.double_clicked() {
                    // Like Photoshop: an adjustment layer opens its settings, its name renames.
                    let on_name = ui.ctx().pointer_latest_pos().is_some_and(|q| q.x >= text_x);
                    if self.canvas.layers[i].adjust.as_deref().is_some_and(|a| a.editable()) && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::EditAdjust);
                    } else if self.canvas.layers[i].fill.is_some() && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::EditFill);
                    } else if matches!(self.canvas.layers[i].source.as_deref(), Some(crate::source::Source::File(_))) && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::OpenFile);
                    } else if self.canvas.layers[i].source.is_some() && !on_name {
                        self.canvas.active = i;
                        self.tool = Tool::Path;
                    } else if self.canvas.layers[i].pixels() && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::StyleDialog);
                    } else {
                        self.ui.rename = Some((id, name.clone()));
                    }
                }
                if resp.drag_started() {
                    self.ui.layer_drag = Some(i);
                }
                if resp.drag_stopped() {
                    if let (Some(src), Some(pos)) = (self.ui.layer_drag.take(), ui.ctx().pointer_latest_pos()) {
                        dropped = Some((src, pos));
                    }
                }
            }
        });
        if let Some(src) = self.ui.layer_drag {
            if let Some(pos) = ui.ctx().pointer_latest_pos() {
                if let Some((_, r)) = rows.iter().find(|(_, r)| r.contains(pos)) {
                    ui.painter().rect_stroke(*r, CornerRadius::same(6), Stroke::new(1.5, th().accent), StrokeKind::Inside);
                }
                let _ = src;
            }
        }
        if let Some((src, pos)) = dropped {
            if let Some((dst, _)) = rows.iter().find(|(_, r)| r.contains(pos)) {
                self.canvas.drop_layer(src, *dst);
            }
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let t = th();
        let now = std::time::Instant::now();
        if self.ui.mem.is_none_or(|(at, _)| now.duration_since(at) > Duration::from_secs(2)) {
            self.ui.mem = Some((now, private_bytes()));
        }
        ui.horizontal(|ui| {
            ui.set_min_height(22.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().interact_size.y = 18.0;
            ui.spacing_mut().button_padding = vec2(6.0, 1.0);
            let dim = |s: String| egui::RichText::new(s).color(t.text_dim).size(theme::SMALL);
            let sep = |ui: &mut Ui| {
                ui.add(egui::Separator::default().vertical().spacing(12.0));
            };
            let s = self.status_text().to_string();
            // What the rest of the bar took last frame: a long message is cut to the room
            // left over instead of running under the zoom and size on the right.
            let rest_id = ui.scope_id().with("status-rest");
            let rest: f32 = ui.ctx().data(|d| d.get_temp(rest_id)).unwrap_or(420.0);
            let room = (ui.available_width() - rest - 12.0).max(40.0);
            ui.scope(|ui| {
                ui.set_max_width(room);
                if s.is_empty() {
                    ui.label(dim("Ready".into()));
                } else {
                    ui.add(egui::Label::new(egui::RichText::new(s.as_str()).size(theme::SMALL).color(t.text)).truncate()).on_hover_text(s.as_str());
                }
            });
            let msg_end = ui.min_rect().max.x;
            if self.canvas.lapse_on() {
                sep(ui);
                ui.label(dim("Recording".into())).tip("The time lapse is being recorded. File, Time lapse stops or exports it");
            }
            if let Some(h) = self.cursor_px() {
                let d = self.view.screen_to_doc(h, self.doc_size());
                sep(ui);
                ui.label(dim(format!("{:.0}, {:.0} px", d[0], d[1])));
            }
            if let Some(p) = self.last_pen {
                sep(ui);
                let (r, _) = ui.allocate_exact_size(vec2(48.0, 4.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(2), t.line);
                let fill = Rect::from_min_size(r.min, vec2(r.width() * p.pressure, r.height()));
                ui.painter().rect_filled(fill, CornerRadius::same(2), t.accent);
                ui.label(dim(format!("{:.0}%  tilt {:.0}/{:.0}", p.pressure * 100.0, p.tilt[0], p.tilt[1])));
            }
            let mid = ui.min_rect().max.x - msg_end;
            let right_end = ui.max_rect().max.x;
            let r = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hidden = self.ui.dock.hidden;
                let dock_tip = self.ka(if hidden { "Show the dock" } else { "Hide the dock" }, Action::ToggleDock);
                if theme::icon_button(ui, Icon::Panels, 20.0, !hidden, &dock_tip).clicked() {
                    self.actions.push(Action::ToggleDock);
                }
                sep(ui);
                let fit_tip = self.ka("Fit to window", Action::Fit);
                if ui.add(egui::Button::new(dim("Fit".into())).frame_when_inactive(false)).tip(fit_tip).clicked() {
                    self.actions.push(Action::Fit);
                }
                if theme::icon_button(ui, Icon::Add, 20.0, false, &self.ka("Zoom in", Action::ZoomIn)).clicked() {
                    self.actions.push(Action::ZoomIn);
                }
                let mut pct = self.view.zoom * 100.0;
                let r = ui
                    .add(egui::DragValue::new(&mut pct).range(MIN_ZOOM * 100.0..=MAX_ZOOM * 100.0).speed(1.0).max_decimals(0).suffix("%"))
                    .tip("Zoom   (wheel, Ctrl+Space drag, Ctrl+0 fit, Ctrl+1 100%)");
                if r.changed() {
                    self.goal = None;
                    self.set_zoom(pct / 100.0);
                }
                if theme::icon_button(ui, Icon::Minus, 20.0, false, &self.ka("Zoom out", Action::ZoomOut)).clicked() {
                    self.actions.push(Action::ZoomOut);
                }
                sep(ui);
                let mut flip = self.view.flip;
                let mirror_tip = self.ka("Mirror the view to check proportions", Action::FlipView);
                if ui.toggle_value(&mut flip, dim("Mirror".into())).tip(mirror_tip).changed() {
                    self.actions.push(Action::FlipView);
                }
                let mut deg = wrap_pi(self.view.rot).to_degrees();
                if deg.abs() < 0.05 {
                    deg = 0.0;
                }
                let r = ui
                    .add(egui::DragValue::new(&mut deg).range(-180.0..=180.0).speed(0.5).max_decimals(0).suffix("°"))
                    .tip(format!("Rotation   (Shift+Space or R + drag, {} / {}, {} resets)", self.keymap.label_for(&Action::RotateBy(-15.0)).unwrap_or("-"), self.keymap.label_for(&Action::RotateBy(15.0)).unwrap_or("-"), self.keymap.label_for(&Action::ResetRotation).unwrap_or("-")));
                if r.changed() {
                    self.goal = None;
                    self.set_rotation(deg.to_radians());
                }
                if r.double_clicked() || r.secondary_clicked() {
                    self.actions.push(Action::ResetRotation);
                }
                sep(ui);
                let mb = self.ui.mem.map(|m| m.1).unwrap_or(0) as f64 / (1024.0 * 1024.0);
                ui.label(dim(format!("{mb:.0} MB"))).tip(format!("Memory fude holds (private bytes)\nGraphics: {}", self.gpu.adapter_name));
                sep(ui);
                ui.label(dim(format!("{}  {}{}", crate::color::short_name(&self.canvas.profile), self.canvas.depth.name(), if self.display.proof.on { "  proof" } else { "" }))).tip(format!("Colour profile and depth of the layers\n{}\nMonitor: {}", crate::icc::name_of(&self.canvas.profile), self.display.label()));
                sep(ui);
                ui.label(dim(format!("{} × {} px", self.canvas.w, self.canvas.h)));
                ui.min_rect().min.x
            });
            let used = mid + (right_end - r.inner);
            if (used - rest).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(rest_id, used));
                ui.ctx().request_repaint();
            }
        });
    }

    /// Every command in one searchable list (Ctrl+Shift+P): what the keymap knows plus the
    /// menu entries without a key.
    pub(crate) fn palette_entries(&self) -> Vec<(&'static str, String, String, crate::keys::Target)> {
        use crate::keys::Target;
        use Action as A;
        let mut v: Vec<(&'static str, String, String, Target)> = self
            .keymap
            .cmds
            .iter()
            .enumerate()
            .filter(|(_, c)| !matches!(c.target, Target::Act(A::CommandPalette)))
            .map(|(i, c)| (c.group, c.label.to_string(), self.keymap.keys(i).replace("Plus", "+"), c.target.clone()))
            .collect();
        for n in crate::ui::Dock::saved_names(&self.settings) {
            v.push(("View", format!("Workspace: {n}"), String::new(), Target::Act(A::Workspace(n))));
        }
        v
    }

    fn command_palette(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.ui.cmd.take() else { return };
        let t = th();
        let entries = self.palette_entries();
        let q = st.query.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let hits: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let hay = format!("{} {}", e.0, e.1).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .map(|(i, _)| i)
            .collect();
        let (up, down, enter, esc) = ctx.input(|i| {
            (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape))
        });
        let last = hits.len().saturating_sub(1);
        if down {
            st.sel = (st.sel + 1).min(last);
        }
        if up {
            st.sel = st.sel.saturating_sub(1);
        }
        st.sel = st.sel.min(last);
        let mut run = if enter { hits.get(st.sel).copied() } else { None };
        let mut close = esc;
        let screen = ctx.content_rect();
        let w = 560.0f32.min(screen.width() - 40.0);
        let at = pos2(screen.center().x - w * 0.5, screen.top() + 40.0);
        let area = egui::Area::new(egui::Id::unique("command-palette")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(t.panel).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                ui.set_width(w);
                let te = ui.add(egui::TextEdit::singleline(&mut st.query).hint_text("Type a command").desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)));
                te.request_focus();
                if te.changed() {
                    st.sel = 0;
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (row, &i) in hits.iter().enumerate() {
                        let e = &entries[i];
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                        let on = row == st.sel;
                        let p = ui.painter();
                        let bg = if on { t.select } else if resp.hovered() { t.hover } else { Color32::TRANSPARENT };
                        p.rect_filled(r, CornerRadius::same(theme::RADIUS), bg);
                        p.text(pos2(r.min.x + 8.0, r.center().y), Align2::LEFT_CENTER, e.0, FontId::proportional(theme::SMALL), t.text_dim);
                        p.text(pos2(r.min.x + 64.0, r.center().y), Align2::LEFT_CENTER, &e.1, FontId::proportional(theme::BODY), t.text);
                        if !e.2.is_empty() {
                            p.text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, &e.2, FontId::proportional(theme::SMALL), t.text_dim);
                        }
                        if on && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            run = Some(i);
                        }
                    }
                    if hits.is_empty() {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("No command matches").color(t.text_dim));
                    }
                });
            });
        });
        if ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() {
            close = true;
        }
        if let Some(i) = run {
            let target = entries[i].3.clone();
            self.run_command(target);
            close = true;
        }
        if !close {
            self.ui.cmd = Some(st);
        }
    }

    fn canvas_area(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        if self.split.is_some() && !ui.input(|i| i.pointer.any_down()) {
            if let Some(p) = ui.ctx().pointer_hover_pos() {
                self.split_follow(p);
            }
        }
        let rect = self.split_layout(full);
        self.canvas_rect.set(rect);
        let resp = ui.allocate_rect(full, Sense::hover());
        if let Some((_, other)) = self.split_other() {
            // The divider, and a thin line along the top of the active pane.
            let p = ui.painter();
            let mid = (rect.center().x + other.center().x) * 0.5;
            p.vline(mid, full.y_range(), Stroke::new(2.0, th().chrome));
            p.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, th().accent));
        }
        let ppp = self.ppp();
        let hover = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p));
        self.hover = hover.map(|p| [p.x * ppp, p.y * ppp]);
        let painter = ui.painter_at(rect);

        // Symmetry guides
        let doc = self.doc_size();
        let to = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            pos2(s[0] / ppp, s[1] / ppp)
        };
        if !self.home {
            self.symmetry_guides(&painter, &to);
            self.content_fill_guides(&painter, &to);
        }
        let z = self.view.zoom / ppp;

        // Grid: main lines every grid_size px, finer ones between when there is room.
        if self.show_grid && !self.home {
            let main = self.grid_size.max(1.0);
            let sub = main / self.grid_sub.max(1) as f32;
            for (step, col) in [(sub, Color32::from_white_alpha(18)), (main, Color32::from_white_alpha(48))] {
                if step * z < 6.0 || (step == sub && self.grid_sub <= 1) {
                    continue;
                }
                let st = Stroke::new(1.0, col);
                let mut x = step;
                while x < doc[0] {
                    painter.line_segment([to([x, 0.0]), to([x, doc[1]])], st);
                    x += step;
                }
                let mut y = step;
                while y < doc[1] {
                    painter.line_segment([to([0.0, y]), to([doc[0], y])], st);
                    y += step;
                }
            }
        }

        // Guides
        if self.show_guides && !self.home {
            let st = Stroke::new(1.0, Color32::from_rgb(80, 200, 230));
            for &(vertical, at) in &self.guides {
                let (a, b) = if vertical { ([at, -doc[1]], [at, doc[1] * 2.0]) } else { ([-doc[0], at], [doc[0] * 2.0, at]) };
                painter.line_segment([to(a), to(b)], st);
            }
        }

        // Perspective guide: lines fanning out of each vanishing point, and the horizon.
        if self.persp > 0 && !self.home {
            let st = Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 150, 90, 70));
            let reach = (doc[0] + doc[1]) * 3.0;
            let vps = &self.vps[..self.persp as usize];
            if self.persp >= 2 {
                painter.line_segment([to(vps[0]), to(vps[1])], Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 150, 90, 150)));
            } else {
                let y = vps[0][1];
                painter.line_segment([to([-doc[0], y]), to([doc[0] * 2.0, y])], Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 150, 90, 150)));
            }
            for vp in vps {
                for k in 0..24 {
                    let a = k as f32 / 24.0 * std::f32::consts::TAU;
                    painter.line_segment([to(*vp), to([vp[0] + a.cos() * reach, vp[1] + a.sin() * reach])], st);
                }
            }
            for vp in vps {
                let c = to(*vp);
                painter.circle_filled(c, 6.0, Color32::from_rgb(240, 150, 90));
                painter.circle_stroke(c, 6.0, Stroke::new(1.5, Color32::WHITE));
            }
        }

        self.assist_overlay(&painter, &to);

        // Selection outlines and the shape being dragged
        let (outlines, active, closed) = self.overlay_shapes();
        let ants = |pts: &[Pos2], close: bool| {
            let mut v = pts.to_vec();
            if close && !v.is_empty() {
                v.push(v[0]);
            }
            painter.add(Shape::line(v.clone(), Stroke::new(1.0, Color32::WHITE)));
            painter.extend(Shape::dashed_line(&v, Stroke::new(1.0, Color32::BLACK), 4.0, 4.0));
        };
        for o in &outlines {
            ants(o, true);
        }
        if !active.is_empty() {
            ants(&active, closed);
        }

        self.vec_overlay(&painter, &to);

        // Gradient being dragged
        if let Some(g) = &self.canvas.grad {
            let (a, b) = (to(g.a), to(g.b));
            painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(120)));
            painter.line_segment([a, b], Stroke::new(1.2, Color32::WHITE));
            for (p, c) in [(a, g.c0), (b, g.c1)] {
                painter.circle_filled(p, 5.0, Color32::from_rgba_unmultiplied((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8));
                painter.circle_stroke(p, 5.0, Stroke::new(1.5, Color32::WHITE));
            }
            if g.radial {
                painter.circle_stroke(a, a.distance(b), Stroke::new(1.0, Color32::from_white_alpha(140)));
            }
        }

        // Free transform box with its handles
        let mut grab = None;
        if let Some(x) = self.canvas.xform.as_ref().filter(|x| x.mode != crate::canvas::XMode::Free) {
            let dark = Stroke::new(3.0, Color32::from_black_alpha(120));
            let light = Stroke::new(1.0, Color32::WHITE);
            let pts: Vec<Pos2> = x.points().iter().map(|q| to(*q)).collect();
            let mut lines: Vec<Vec<Pos2>> = Vec::new();
            if pts.len() == 4 {
                lines.push(vec![pts[0], pts[1], pts[2], pts[3], pts[0]]);
            } else {
                for j in 0..4 {
                    lines.push((0..4).map(|i| pts[j * 4 + i]).collect());
                    lines.push((0..4).map(|i| pts[i * 4 + j]).collect());
                }
            }
            for l in lines {
                painter.add(Shape::line(l.clone(), dark));
                painter.add(Shape::line(l, light));
            }
            for p in &pts {
                painter.circle_filled(*p, 5.0, Color32::WHITE);
                painter.circle_stroke(*p, 5.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
            }
            if let Some(hv) = hover {
                let g = self.xform_drag_grab().unwrap_or_else(|| self.xform_hit([hv.x * ppp, hv.y * ppp]));
                grab = Some(match g {
                    crate::app::Grab::Point(_) => CursorIcon::Crosshair,
                    _ => CursorIcon::Move,
                });
            }
        } else if let Some(x) = &self.canvas.xform {
            let c = x.corners().map(to);
            let dark = Stroke::new(3.0, Color32::from_black_alpha(120));
            let light = Stroke::new(1.0, Color32::WHITE);
            let ring: Vec<Pos2> = vec![c[0], c[1], c[2], c[3], c[0]];
            painter.add(Shape::line(ring.clone(), dark));
            painter.add(Shape::line(ring, light));
            let [w, h] = x.size();
            for k in 0..8 {
                let g = if k < 4 { crate::app::Grab::Corner(k) } else { crate::app::Grab::Edge(k - 4) };
                let [gx, gy] = g.signs();
                let p = to(x.to_doc([gx * w * 0.5, gy * h * 0.5]));
                let r = Rect::from_center_size(p, vec2(9.0, 9.0));
                painter.rect_filled(r, CornerRadius::same(2), Color32::WHITE);
                painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
            }
            let m = to(x.center);
            painter.circle_stroke(m, 4.0, dark);
            painter.circle_stroke(m, 4.0, light);
            if let Some(hv) = hover {
                let g = self.xform_drag_grab().unwrap_or_else(|| self.xform_hit([hv.x * ppp, hv.y * ppp]));
                // Resize cursors follow the handle's direction on screen, whatever the rotation.
                let [gx, gy] = g.signs();
                let hp = to(x.to_doc([gx * w * 0.5, gy * h * 0.5]));
                let a = (hp.y - m.y).atan2(hp.x - m.x).to_degrees().rem_euclid(180.0);
                grab = Some(match g {
                    crate::app::Grab::Move => CursorIcon::Move,
                    crate::app::Grab::Rotate => CursorIcon::Alias,
                    _ if !(22.5..157.5).contains(&a) => CursorIcon::ResizeHorizontal,
                    _ if a < 67.5 => CursorIcon::ResizeNwSe,
                    _ if a < 112.5 => CursorIcon::ResizeVertical,
                    _ => CursorIcon::ResizeNeSw,
                });
            }
        }

        // Clone source: a cross where the copy comes from.
        if matches!(self.tool, Tool::Clone | Tool::Heal) && !self.home {
            let doc = self.doc_size();
            let at = match (self.clone_src, self.clone_off, self.cursor_px().or(self.hover)) {
                (Some(_), Some(o), Some(c)) => {
                    let d = self.view.screen_to_doc(c, doc);
                    Some([d[0] - o[0], d[1] - o[1]])
                }
                (Some(s), _, _) => Some(s),
                _ => None,
            };
            if let Some(s) = at {
                let c = self.view.doc_to_screen(s, doc);
                let c = pos2(c[0] / ppp, c[1] / ppp);
                for (w, col) in [(3.0, Color32::from_black_alpha(110)), (1.0, Color32::from_white_alpha(230))] {
                    let st = Stroke::new(w, col);
                    painter.line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], st);
                    painter.line_segment([c - vec2(0.0, 7.0), c + vec2(0.0, 7.0)], st);
                }
            }
        }

        // Brush outline
        let over_canvas = hover.is_some() || self.stroking() || self.sizing();
        let liquify = self.liquify.as_ref().map(|l| l.size);
        if over_canvas && (matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Heal | Tool::Tone) || liquify.is_some()) && !self.dragging_view() && self.palette.is_none() && self.canvas.xform.is_none() {
            if let Some(c) = self.cursor_px().or(self.hover) {
                let r = liquify.unwrap_or(self.current_brush().size) * 0.5 * self.view.zoom / ppp;
                let c = pos2(c[0] / ppp, c[1] / ppp);
                if r > 3.0 {
                    painter.circle_stroke(c, r, Stroke::new(2.5, Color32::from_black_alpha(110)));
                    painter.circle_stroke(c, r, Stroke::new(1.0, Color32::from_white_alpha(220)));
                }
            }
        }
        if hover.is_some() {
            let icon = match self.tool {
                _ if self.dragging_view() => CursorIcon::Grabbing,
                Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Picker | Tool::Move | Tool::RectSel | Tool::EllipseSel | Tool::Lasso | Tool::PolyLasso
                    if grab.is_some() =>
                {
                    grab.unwrap_or_default()
                }
                Tool::Hand => CursorIcon::Grab,
                Tool::Zoom => CursorIcon::ZoomIn,
                Tool::Move => CursorIcon::Move,
                Tool::Rotate => CursorIcon::Alias,
                Tool::Text => CursorIcon::Text,
                _ => CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        if !self.home && self.show_rulers {
            self.rulers(&painter, rect);
        }
        if !self.home && self.show_navigator && !self.ui_hidden {
            self.navigator(ui, rect);
        }
        let _ = resp;
        self.osd_pill(ui, rect);
    }

    /// Rulers along the top and left edge of the canvas, in document pixels.
    fn rulers(&self, painter: &egui::Painter, rect: Rect) {
        let ppp = self.ppp();
        let doc = self.doc_size();
        let z = self.view.zoom / ppp;
        let rw = crate::app::RULER;
        let bg = th().chrome;
        let top = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + rw));
        let left = Rect::from_min_max(rect.min, pos2(rect.min.x + rw, rect.max.y));
        painter.rect_filled(top, 0.0, bg);
        painter.rect_filled(left, 0.0, bg);
        // Step between numbered ticks: 1, 2 or 5 times a power of ten, at least 60 points apart.
        let want = 60.0 / z.max(1e-6);
        let mag = 10f32.powf(want.log10().floor());
        let step = [1.0, 2.0, 5.0, 10.0].iter().map(|k| k * mag).find(|v| *v >= want).unwrap_or(mag * 10.0);
        let minor = step / 5.0;
        let to_screen = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            pos2(s[0] / ppp, s[1] / ppp)
        };
        let at = |p: Pos2| self.view.screen_to_doc([p.x * ppp, p.y * ppp], doc);
        let tick = Stroke::new(1.0, Color32::from_gray(110));
        let font = FontId::monospace(9.0);
        // Top: document x under each screen column of the ruler.
        let (a, b) = (at(top.left_center())[0], at(top.right_center())[0]);
        let (x0, x1) = (a.min(b), a.max(b));
        let mut v = (x0 / minor).floor() * minor;
        let y_mid = at(top.center())[1];
        while v <= x1 {
            let sx = to_screen([v, y_mid]).x;
            if sx > top.min.x + rw && sx < top.max.x {
                let major = (v / step).round() * step == v || ((v / step) - (v / step).round()).abs() < 1e-3;
                painter.line_segment([pos2(sx, top.max.y - if major { 10.0 } else { 4.0 }), pos2(sx, top.max.y)], tick);
                if major {
                    painter.text(pos2(sx + 2.0, top.min.y + 1.0), Align2::LEFT_TOP, format!("{}", v.round() as i64), font.clone(), th().text_dim);
                }
            }
            v += minor;
        }
        // Left: document y.
        let (a, b) = (at(left.center_top())[1], at(left.center_bottom())[1]);
        let (y0, y1) = (a.min(b), a.max(b));
        let mut v = (y0 / minor).floor() * minor;
        let x_mid = at(left.center())[0];
        while v <= y1 {
            let sy = to_screen([x_mid, v]).y;
            if sy > left.min.y + rw && sy < left.max.y {
                let major = ((v / step) - (v / step).round()).abs() < 1e-3;
                painter.line_segment([pos2(left.max.x - if major { 10.0 } else { 4.0 }, sy), pos2(left.max.x, sy)], tick);
                if major {
                    painter.text(pos2(left.min.x + 1.0, sy + 2.0), Align2::LEFT_TOP, format!("{}", v.round() as i64), font.clone(), th().text_dim);
                }
            }
            v += minor;
        }
        // Where the pointer is.
        if let Some(h) = self.hover {
            let hp = pos2(h[0] / ppp, h[1] / ppp);
            let mark = Stroke::new(1.0, th().accent);
            painter.line_segment([pos2(hp.x, top.min.y), pos2(hp.x, top.max.y)], mark);
            painter.line_segment([pos2(left.min.x, hp.y), pos2(left.max.x, hp.y)], mark);
        }
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(rw, rw)), 0.0, bg);
        painter.line_segment([pos2(top.min.x, top.max.y), pos2(top.max.x, top.max.y)], Stroke::new(1.0, th().line));
        painter.line_segment([pos2(left.max.x, left.min.y), pos2(left.max.x, left.max.y)], Stroke::new(1.0, th().line));
    }

    /// Small picture of the whole document with the visible part marked. Click or drag
    /// on it to look somewhere else.
    fn navigator(&mut self, ui: &mut Ui, area: Rect) {
        let Some(t) = self.thumbs.get(&crate::app::NAV_THUMB) else {
            // The picture is made with the next frame.
            ui.ctx().request_repaint();
            return;
        };
        let tid = t.id;
        let [nw, nh] = crate::app::NAV_SIZE;
        let size = vec2(nw as f32, nh as f32);
        let at = pos2(area.max.x - size.x - 12.0, area.max.y - size.y - 12.0);
        // Its own layer above the canvas, so the pen there never paints.
        egui::Area::new(egui::Id::unique("navigator"))
            .fixed_pos(at)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
                self.navigator_body(ui, r, resp, tid);
            });
    }

    fn navigator_body(&mut self, ui: &mut Ui, r: Rect, resp: egui::Response, tid: egui::TextureId) {
        let size = r.size();
        let p = ui.painter();
        p.rect_filled(r.expand(3.0), CornerRadius::same(6), Color32::from_rgba_unmultiplied(20, 21, 25, 230));
        p.image(tid, r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let doc = self.doc_size();
        let kn = (doc[0] / size.x).max(doc[1] / size.y);
        let to_nav = |d: [f32; 2]| pos2(r.center().x + (d[0] - doc[0] * 0.5) / kn, r.center().y + (d[1] - doc[1] * 0.5) / kn);
        let ppp = self.ppp();
        let c = self.canvas_rect.get();
        let corners = [c.left_top(), c.right_top(), c.right_bottom(), c.left_bottom()]
            .map(|q| to_nav(self.view.screen_to_doc([q.x * ppp, q.y * ppp], doc)));
        let mut ring = corners.to_vec();
        ring.push(corners[0]);
        p.add(Shape::line(ring, Stroke::new(1.5, th().accent)));
        p.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, th().line), StrokeKind::Outside);
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) {
            let d = [(pos.x - r.center().x) * kn + doc[0] * 0.5, (pos.y - r.center().y) * kn + doc[1] * 0.5];
            let target = self.area_center();
            self.goal = None;
            self.view.pin(d, target, doc);
        }
    }

    /// Zoom, rotation or size notice at the top of the canvas, fading out.
    fn osd_pill(&mut self, ui: &mut Ui, area: Rect) {
        let Some((text, at)) = &self.osd else { return };
        let age = at.elapsed().as_secs_f32();
        const HOLD: f32 = 0.8;
        const FADE: f32 = 0.3;
        if age > HOLD + FADE {
            self.osd = None;
            return;
        }
        let alpha = if age < HOLD { 1.0 } else { 1.0 - (age - HOLD) / FADE };
        let painter = ui.painter_at(area);
        let galley = painter.layout_no_wrap(text.clone(), FontId::proportional(14.0), th().text.gamma_multiply(alpha));
        let size = galley.size() + vec2(28.0, 14.0);
        let r = Rect::from_center_size(pos2(area.center().x, area.top() + 18.0 + size.y * 0.5), size);
        painter.rect_filled(r, CornerRadius::same(theme::RADIUS + 1), th().raised.gamma_multiply(alpha * 0.95));
        painter.rect_stroke(r, CornerRadius::same(255), Stroke::new(1.0, th().line.gamma_multiply(alpha)), StrokeKind::Inside);
        painter.galley(r.center() - galley.size() * 0.5, galley, th().text);
        let next = if age < HOLD { HOLD - age } else { 1.0 / 60.0 };
        ui.ctx().request_repaint_after(Duration::from_secs_f32(next));
    }

    /// Krita-style ring around the pointer: brushes outside, colour wheel inside,
    /// recent colours in between. Right click or a click outside closes it.
    fn popup_palette(&mut self, ctx: &egui::Context) {
        let Some(c0) = self.palette else { return };
        let fresh = std::mem::replace(&mut self.palette_fresh, false);
        const R: f32 = 150.0;
        let screen = ctx.content_rect();
        let c = pos2(c0.x.clamp(screen.left() + R, (screen.right() - R).max(screen.left() + R)), c0.y.clamp(screen.top() + R, (screen.bottom() - R).max(screen.top() + R)));
        let mut close = false;
        let mut pick_brush = None;
        let mut pick_color = None;
        egui::Area::new(egui::Id::unique("popup-palette"))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .fixed_pos(c - vec2(R, R))
            .show(ctx, |ui| {
                let (rect, bg) = ui.allocate_exact_size(vec2(2.0 * R, 2.0 * R), Sense::click());
                let p = ui.painter().clone();
                p.circle_filled(rect.center() + vec2(0.0, 3.0), R - 2.0, Color32::from_black_alpha(70));
                p.circle_filled(rect.center(), R - 4.0, th().panel.gamma_multiply(0.97));
                p.circle_stroke(rect.center(), R - 4.0, Stroke::new(1.0, th().line));
                p.circle_stroke(rect.center(), 101.0, Stroke::new(1.0, th().line));
                // Brushes on the outer ring
                let n = self.brushes.len().max(1);
                let mut hovered_name = None;
                for (i, b) in self.brushes.iter().enumerate() {
                    let a = -std::f32::consts::FRAC_PI_2 + i as f32 / n as f32 * std::f32::consts::TAU;
                    let bc = rect.center() + vec2(a.cos(), a.sin()) * 124.0;
                    let br = Rect::from_center_size(bc, vec2(38.0, 38.0));
                    let resp = ui.interact(br, ui.scope_id().with(("pal-brush", i)), Sense::click());
                    let sel = self.tool == Tool::Brush && i == self.brush_idx;
                    let fill = if sel {
                        th().select
                    } else if resp.hovered() {
                        th().hover
                    } else {
                        th().raised
                    };
                    p.circle_filled(bc, 18.0, fill);
                    p.circle_stroke(bc, 18.0, Stroke::new(if sel { 1.5 } else { 1.0 }, if sel { th().accent } else { th().line }));
                    brush_dab(&p, bc, 12.0, b);
                    if resp.hovered() {
                        hovered_name = Some(b.name.clone());
                    }
                    if resp.clicked() {
                        pick_brush = Some(i);
                    }
                }
                // Recent colours between the rings
                let m = self.recent.len().min(16);
                for (i, col) in self.recent.iter().take(m).enumerate() {
                    let a = -std::f32::consts::FRAC_PI_2 + (i as f32 + 0.5) / m as f32 * std::f32::consts::TAU;
                    let cc = rect.center() + vec2(a.cos(), a.sin()) * 90.0;
                    let resp = ui.interact(Rect::from_center_size(cc, vec2(16.0, 16.0)), ui.scope_id().with(("pal-recent", i)), Sense::click());
                    p.circle_filled(cc, if resp.hovered() { 7.5 } else { 6.0 }, c32(*col));
                    p.circle_stroke(cc, if resp.hovered() { 7.5 } else { 6.0 }, Stroke::new(1.0, Color32::from_black_alpha(140)));
                    if resp.clicked() {
                        pick_color = Some(*col);
                    }
                }
                // Colour wheel in the middle, current colour as a dot in its square's corner
                let wr = Rect::from_center_size(rect.center(), vec2(150.0, 150.0));
                if color_wheel_in(ui, wr, ui.scope_id().with("pal-wheel"), &mut self.hsv, &mut self.ui.palette_zone) {
                    self.color = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
                }
                if let Some(name) = hovered_name {
                    let t = pos2(rect.center().x, rect.bottom() + 10.0);
                    let g = p.layout_no_wrap(name, FontId::proportional(theme::SMALL), th().text);
                    let r = Rect::from_center_size(t + vec2(0.0, g.size().y * 0.5), g.size() + vec2(16.0, 8.0));
                    p.rect_filled(r, CornerRadius::same(theme::RADIUS), th().raised);
                    p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, th().line), StrokeKind::Inside);
                    p.galley(r.center() - g.size() * 0.5, g, th().text);
                }
                // A click on the plate itself, outside every control, closes the palette.
                let d = bg.interact_pointer_pos().map(|q| (q - rect.center()).length()).unwrap_or(0.0);
                if bg.clicked() && d > R - 4.0 {
                    close = true;
                }
            });
        if let Some(i) = pick_brush {
            self.tool = Tool::Brush;
            self.brush_idx = i;
            self.brush = self.brushes[i].clone();
            close = true;
        }
        if let Some(col) = pick_color {
            self.set_color(col);
        }
        if !fresh {
            let outside = ctx.input(|i| {
                let press = i.pointer.any_pressed();
                let pos = i.pointer.interact_pos();
                press && pos.is_some_and(|q| (q - c).length() > R - 4.0)
            });
            let secondary = ctx.input(|i| i.pointer.secondary_pressed());
            if outside || secondary {
                close = true;
            }
        }
        if close {
            self.palette = None;
        }
    }

    /// Start screen: new canvas, open, recent paintings with previews.
    fn home_screen(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let content_w = full.width().min(1180.0) - 80.0;
        let left = full.center().x - content_w * 0.5;
        let top = full.top() + (full.height() * 0.08).clamp(24.0, 90.0);
        let col_w = 300.0;
        let mut open: Option<PathBuf> = None;
        let mut forget: Option<PathBuf> = None;

        // Left column
        let lr = Rect::from_min_size(pos2(left, top), vec2(col_w, full.bottom() - top - 20.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(lr), |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                draw_logo(ui.painter(), r);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Fude").size(28.0).color(th().text));
                    ui.label(egui::RichText::new("Painting for pen tablets").size(12.5).color(th().text_dim));
                });
            });
            ui.add_space(26.0);
            // Tiles like the start window of Visual Studio: icon, title, one line about it.
            let new_tip = self.ka("New canvas", Action::New);
            let open_tip = self.ka("Open", Action::Open);
            let big = |ui: &mut Ui, ic: Icon, title: &str, desc: &str, keys: &str| {
                let t = th();
                let (r, resp) = ui.allocate_exact_size(vec2(col_w, 60.0), Sense::click());
                let p = ui.painter();
                let hov = resp.hovered();
                p.rect_filled(r, CornerRadius::same(theme::RADIUS), if hov { t.hover } else { t.raised });
                p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, if hov { t.accent } else { t.line }), StrokeKind::Inside);
                theme::icon(p, Rect::from_center_size(pos2(r.min.x + 30.0, r.center().y), vec2(22.0, 22.0)), ic, if hov { t.accent } else { t.text });
                p.text(pos2(r.min.x + 58.0, r.center().y - 9.0), Align2::LEFT_CENTER, title, FontId::proportional(14.0), t.text);
                p.text(pos2(r.min.x + 58.0, r.center().y + 10.0), Align2::LEFT_CENTER, desc, FontId::proportional(theme::SMALL), t.text_dim);
                theme::focus_ring(ui, &resp);
                resp.on_hover_cursor(CursorIcon::PointingHand).tip(keys).clicked()
            };
            let want = self.ui.area_req == Some(AREA_CANVAS);
            if want {
                self.ui.area_req = None;
                // The first tile is the next focusable widget after this point.
                let anchor = ui.interact(Rect::from_min_size(ui.cursor().min, vec2(1.0, 1.0)), ui.scope_id().with("home-anchor"), Sense::focusable_noninteractive());
                anchor.request_focus();
                self.ui.inject.push(key_event(egui::Key::Tab));
                ui.ctx().request_repaint();
            }
            if big(ui, Icon::Add, "New canvas", "Start from an empty picture", &new_tip) {
                self.actions.push(Action::New);
            }
            ui.add_space(4.0);
            if big(ui, Icon::Folder, "Open", "Pick a file, or drop one onto the window", &open_tip) {
                self.actions.push(Action::Open);
            }
            if let Some(last) = self.recent_files.first().cloned() {
                if last.exists() {
                    ui.add_space(4.0);
                    let name = crate::io::file_stem(&last);
                    if big(ui, Icon::Tool(Tool::Brush), &format!("Continue \"{name}\""), "Pick up where you left off", &last.display().to_string()) {
                        open = Some(last);
                    }
                }
            }
            ui.add_space(24.0);
            section(ui, "Quick start");
            for (label, w, h) in [("Full HD", 1920u32, 1080u32), ("A4 portrait, 300 dpi", 2480, 3508), ("Square", 2048, 2048), ("Comic page B5", 2508, 3543)] {
                let (r, resp) = ui.allocate_exact_size(vec2(col_w, 34.0), Sense::click());
                let p = ui.painter();
                if resp.hovered() {
                    p.rect_filled(r, CornerRadius::same(theme::RADIUS), th().hover);
                }
                // Page shape to scale
                let k = 20.0 / w.max(h) as f32;
                let page = Rect::from_center_size(pos2(r.min.x + 20.0, r.center().y), vec2(w as f32 * k, h as f32 * k));
                p.rect_stroke(page, CornerRadius::same(1), Stroke::new(theme::crisp_width(p.ctx().pixels_per_point()), th().text_dim), StrokeKind::Inside);
                p.text(pos2(r.min.x + 42.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(theme::BODY), th().text);
                p.text(pos2(r.max.x - 10.0, r.center().y), Align2::RIGHT_CENTER, format!("{w} x {h}"), FontId::proportional(11.5), th().text_dim);
                if resp.clicked() {
                    self.new_document(w, h, Some([1.0, 1.0, 1.0]));
                }
            }
            ui.add_space(24.0);
            section(ui, "Tablet");
            let (txt, col) = if crate::pen::seen() {
                ("Pen detected through Windows Ink", Color32::from_rgb(120, 200, 140))
            } else {
                ("Touch the tablet with the pen to check it", th().text_dim)
            };
            ui.label(egui::RichText::new(txt).color(col).size(12.0));
            if ui.link(egui::RichText::new("Shortcuts and tablet setup").size(12.0)).clicked() {
                self.dialog = Dialog::Shortcuts;
            }
        });

        // Recent paintings
        let rx = left + col_w + 56.0;
        let rr = Rect::from_min_max(pos2(rx, top + 6.0), pos2(left + content_w, full.bottom() - 20.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rr), |ui| {
            section(ui, "Recent");
            if self.recent_files.is_empty() {
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Your paintings show up here once you save or open one.").color(th().text_dim).size(13.0));
                return;
            }
            for p in &self.recent_files {
                if !self.ui.home_cache.contains_key(p) {
                    let entry = load_home_entry(ui.ctx(), p);
                    self.ui.home_cache.insert(p.clone(), entry);
                }
            }
            let card = vec2(204.0, 186.0);
            let cols = ((rr.width() + 14.0) / (card.x + 14.0)).floor().max(1.0) as usize;
            egui::ScrollArea::vertical().id_salt("recent").auto_shrink([false, false]).show(ui, |ui| {
                for row in self.recent_files.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        for p in row {
                            let e = &self.ui.home_cache[p];
                            let (r, resp) = ui.allocate_exact_size(card, Sense::click());
                            let painter = ui.painter();
                            let hov = resp.hovered();
                            painter.rect_filled(r, CornerRadius::same(4), if hov { th().hover } else { th().panel });
                            painter.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, if hov { th().accent } else { th().line }), StrokeKind::Inside);
                            let img = Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(card.x - 20.0, 124.0));
                            painter.rect_filled(img, CornerRadius::same(2), th().editor);
                            match &e.tex {
                                Some(t) => {
                                    let s = t.resolution_vec2();
                                    let k = (img.width() / s.x).min(img.height() / s.y);
                                    let ir = Rect::from_center_size(img.center(), s * k);
                                    painter.image(t.id(), ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), if e.exists { Color32::WHITE } else { Color32::from_gray(90) });
                                }
                                None => {
                                    painter.text(img.center(), Align2::CENTER_CENTER, if e.exists { "No preview yet" } else { "File missing" }, FontId::proportional(11.5), th().text_dim);
                                }
                            }
                            let name = crate::io::file_stem(p);
                            painter.text(pos2(r.min.x + 12.0, img.max.y + 10.0), Align2::LEFT_TOP, &name, FontId::proportional(13.5), if e.exists { th().text } else { th().text_dim });
                            painter.text(pos2(r.min.x + 12.0, img.max.y + 30.0), Align2::LEFT_TOP, &e.age, FontId::proportional(11.0), th().text_dim);
                            // Remove from the list
                            let xr = Rect::from_center_size(pos2(r.max.x - 18.0, r.max.y - 22.0), vec2(22.0, 22.0));
                            let xresp = ui.interact(xr, ui.scope_id().with(("forget", p)), Sense::click());
                            if hov || xresp.hovered() {
                                let col = if xresp.hovered() { th().text } else { th().text_dim };
                                theme::icon(ui.painter(), Rect::from_center_size(xr.center(), vec2(14.0, 14.0)), Icon::Close, col);
                            }
                            if xresp.clicked() {
                                forget = Some(p.clone());
                            } else if resp.clicked() && e.exists {
                                open = Some(p.clone());
                            }
                            resp.tip(p.display().to_string());
                            xresp.tip("Remove from this list (the file stays)");
                        }
                    });
                    ui.add_space(14.0);
                }
            });
        });
        if let Some(p) = forget {
            self.forget_recent(&p);
        }
        if let Some(p) = open {
            self.actions.push(Action::OpenPath(p));
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let mut d = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut keep = true;
        let (ow, oh) = (self.canvas.w, self.canvas.h);
        let max = self.gpu.max_tex.min(16384);
        match &mut d {
            Dialog::None => {}
            Dialog::Liquify => {
                let (closed, b) = tool_dialog(ctx, "liquify", "Liquify", 300.0, Align2::LEFT_TOP, vec2(56.0, 100.0), true, |ui| {
                    if let Some(l) = self.liquify.as_mut() {
                        ui.horizontal_wrapped(|ui| {
                            for m in crate::liquify::Mode::ALL {
                                if ui.selectable_label(l.mode == m, m.name()).tip(m.tip()).clicked() {
                                    l.mode = m;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.spacing_mut().slider_width = 170.0;
                        ui.add(egui::Slider::new(&mut l.size, 4.0..=1500.0).logarithmic(true).text("Size px").max_decimals(0)).tip("[ and ] change it too");
                        ui.add(egui::Slider::new(&mut l.strength, 0.05..=1.0).text("Strength").custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                    }
                    theme::hint(ui, "Drag on the picture. Apply keeps the result as one step");
                    theme::footer(ui, "Apply", Some("Cancel"), &["Restore all"])
                });
                match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
                    Btn::Primary => {
                        self.liquify_done(true);
                        keep = false;
                    }
                    Btn::Cancel => {
                        self.liquify_done(false);
                        keep = false;
                    }
                    Btn::Extra(0) => {
                        if let Some(l) = self.liquify.as_mut() {
                            l.field.reset();
                        }
                        self.liquify_upload(None);
                    }
                    _ => {}
                }
            }
            Dialog::Style { set, sel } => keep = self.style_dialog(ctx, set, sel),
            Dialog::Fill(set) => keep = self.fill_dialog(ctx, set),
            Dialog::ImageSize { w, h, keep: ratio } => {
                let b = modal(ctx, "imagesize", "Image size", 360.0, |ui| {
                    theme::hint(ui, &format!("Now {ow} x {oh} px. Every layer is resampled."));
                    ui.add_space(4.0);
                    egui::Grid::new("imagesize-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        ui.label("Width");
                        let rw = ui.add(egui::DragValue::new(w).range(1..=max).suffix(" px"));
                        ui.end_row();
                        ui.label("Height");
                        let rh = ui.add(egui::DragValue::new(h).range(1..=max).suffix(" px"));
                        ui.end_row();
                        if *ratio && rw.changed() {
                            *h = ((*w as f64 * oh as f64 / ow as f64).round() as u32).clamp(1, max);
                        } else if *ratio && rh.changed() {
                            *w = ((*h as f64 * ow as f64 / oh as f64).round() as u32).clamp(1, max);
                        }
                        ui.label("");
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (label, k) in [("50%", 0.5), ("100%", 1.0), ("200%", 2.0)] {
                                if ui.small_button(label).clicked() {
                                    *w = ((ow as f64 * k).round() as u32).clamp(1, max);
                                    *h = ((oh as f64 * k).round() as u32).clamp(1, max);
                                }
                            }
                        });
                        ui.end_row();
                    });
                    ui.checkbox(ratio, "Keep proportions");
                    theme::footer(ui, "Resize", Some("Cancel"), &[])
                });
                match b {
                    Btn::Primary => {
                        self.actions.push(Action::ResizeImage { w: *w, h: *h });
                        keep = false;
                    }
                    Btn::Cancel => keep = false,
                    _ => {}
                }
            }
            Dialog::ColourRange(s) => keep = self.colour_range_window(ctx, s),
            Dialog::ContentFill(s) => keep = self.content_fill_window(ctx, s),
            Dialog::SelModify { kind, r } => {
                let (title, what) = match kind {
                    0 => ("Grow selection", "Grow by"),
                    1 => ("Shrink selection", "Shrink by"),
                    _ => ("Feather selection", "Soft edge"),
                };
                let b = modal(ctx, "selmodify", title, 300.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(what);
                        ui.add(egui::DragValue::new(r).range(1.0..=500.0).speed(0.2).max_decimals(1).suffix(" px"));
                    });
                    theme::footer(ui, "OK", Some("Cancel"), &[])
                });
                match b {
                    Btn::Primary => {
                        let r = if *kind == 1 { -*r } else { *r };
                        self.actions.push(Action::ModifySel { r, soft: *kind == 2 });
                        keep = false;
                    }
                    Btn::Cancel => keep = false,
                    _ => {}
                }
            }
            Dialog::CanvasSize { w, h, anchor } => {
                let b = modal(ctx, "canvassize", "Canvas size", 360.0, |ui| {
                    theme::hint(ui, &format!("Now {ow} x {oh} px. The picture keeps its scale."));
                    ui.add_space(4.0);
                    egui::Grid::new("canvassize-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        ui.label("Width");
                        ui.add(egui::DragValue::new(w).range(1..=max).suffix(" px"));
                        ui.end_row();
                        ui.label("Height");
                        ui.add(egui::DragValue::new(h).range(1..=max).suffix(" px"));
                        ui.end_row();
                        ui.label("Picture sits");
                        // 3 x 3 anchor grid
                        let (r, _) = ui.allocate_exact_size(vec2(66.0, 66.0), Sense::hover());
                        for k in 0..9 {
                            let cell = Rect::from_min_size(r.min + vec2((k % 3) as f32 * 22.0, (k / 3) as f32 * 22.0), vec2(20.0, 20.0));
                            let resp = ui.interact(cell, ui.scope_id().with(("anchor", k)), Sense::click());
                            let on = *anchor == k;
                            let fill = if on { th().accent } else if resp.hovered() { th().hover } else { th().raised };
                            ui.painter().rect_filled(cell, CornerRadius::same(theme::RADIUS), fill);
                            ui.painter().rect_stroke(cell, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, th().line), StrokeKind::Inside);
                            if resp.clicked() {
                                *anchor = k;
                            }
                        }
                        ui.end_row();
                    });
                    theme::footer(ui, "Resize", Some("Cancel"), &[])
                });
                let (dx, dy) = canvas_offset(ow, oh, *w, *h, *anchor);
                match b {
                    Btn::Primary => {
                        self.actions.push(Action::ResizeCanvas { w: *w, h: *h, dx, dy });
                        keep = false;
                    }
                    Btn::Cancel => keep = false,
                    _ => {}
                }
            }
            Dialog::Profile(p) => keep = self.profile_dialog(ctx, p),
            Dialog::Proof(p) => keep = self.proof_dialog(ctx, p),
            Dialog::Press(p) => keep = self.press_dialog(ctx, p),
            Dialog::NewDoc { w, h, bg, depth, prof } => {
                let b = modal(ctx, "newdoc", "New canvas", 420.0, |ui| {
                    egui::Grid::new("newdoc-grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        ui.label("Preset");
                        egui::ComboBox::from_id_salt("newdoc-preset").selected_text("Choose a size").width(220.0).show_ui(ui, |ui| {
                            for (n, pw, ph) in [
                                ("Full HD 1920 x 1080", 1920, 1080),
                                ("QHD 2560 x 1440", 2560, 1440),
                                ("4K 3840 x 2160", 3840, 2160),
                                ("A4 portrait, 300 dpi", 2480, 3508),
                                ("A5 portrait, 300 dpi", 1748, 2480),
                                ("Comic page B5, 350 dpi", 2508, 3543),
                                ("Square 2048", 2048, 2048),
                                ("Square 4096", 4096, 4096),
                                ("Phone wallpaper", 1290, 2796),
                            ] {
                                if ui.selectable_label(false, n).clicked() {
                                    *w = pw;
                                    *h = ph;
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("Width");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(w).range(16..=16384).suffix(" px"));
                            if ui.small_button("Swap").tip("Swap width and height").clicked() {
                                std::mem::swap(w, h);
                            }
                        });
                        ui.end_row();
                        ui.label("Height");
                        ui.add(egui::DragValue::new(h).range(16..=16384).suffix(" px"));
                        ui.end_row();
                        ui.label("Background");
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (i, n) in ["White", "Warm paper", "Transparent", "Dark"].iter().enumerate() {
                                ui.selectable_value(bg, i, *n);
                            }
                        });
                        ui.end_row();
                        ui.label("Bit depth");
                        self.depth_ui(ui, depth);
                        ui.end_row();
                        ui.label("Colour profile");
                        prof.ui(ui, &mut self.actions);
                        ui.end_row();
                    });
                    prof.error_ui(ui);
                    let mb = crate::color::layer_mb(*w, *h, *depth);
                    theme::hint(ui, &format!("About {mb} MB of video memory per layer"));
                    theme::footer(ui, "Create", Some("Cancel"), &[])
                });
                match b {
                    Btn::Primary => {
                        let col = match *bg {
                            0 => Some([1.0, 1.0, 1.0]),
                            1 => Some([0.97, 0.95, 0.9]),
                            3 => Some([0.12, 0.12, 0.14]),
                            _ => None,
                        };
                        if let Some(p) = prof.chosen() {
                            self.new_document_in(*w, *h, col, *depth);
                            self.canvas.profile = p;
                            keep = false;
                        }
                    }
                    Btn::Cancel => keep = false,
                    _ => {}
                }
            }
            Dialog::ExportFrames { kind, pct, secs } => match modal(ctx, "exportframes", if secs.is_some() { "Export time lapse" } else { "Export animation" }, 340.0, |ui| self.export_body(ui, kind, pct, secs)) {
                Some(true) => {
                    self.export_frames(*kind, *pct, *secs);
                    keep = !self.exporting();
                }
                Some(false) => keep = false,
                None => {}
            },
            Dialog::SaveWorkspace { name } => {
                let saved = crate::ui::Dock::saved_names(&self.settings);
                let b = modal(ctx, "saveworkspace", "Save workspace", 340.0, |ui| {
                    ui.label("Name");
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(vec2(6.0, 4.0)));
                    if !r.has_focus() && name == "My workspace" {
                        r.request_focus();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if !saved.is_empty() {
                        theme::hint(ui, &format!("Saved: {}. The same name replaces it.", saved.join(", ")));
                    }
                    theme::hint(ui, "A workspace keeps which panels sit where, which tab is open and what is folded.");
                    let b = theme::footer(ui, "Save", Some("Cancel"), &[]);
                    if enter { Btn::Primary } else { b }
                });
                match b {
                    Btn::Primary if !name.trim().is_empty() => {
                        let n = name.trim().to_string();
                        self.ui.dock.save_workspace(&mut self.settings, &n);
                        if self.persist {
                            self.save_settings();
                        }
                        self.say(format!("Workspace \"{n}\" saved"));
                        keep = false;
                    }
                    Btn::Cancel => keep = false,
                    _ => {}
                }
            }
            Dialog::Levels { v, hist } => {
                let mut changed = false;
                let (closed, b) = tool_dialog(ctx, "levels", "Levels", 300.0, Align2::CENTER_TOP, vec2(0.0, 70.0), true, |ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 110.0), Sense::hover());
                    draw_histogram(ui.painter(), r, hist);
                    let p = ui.painter();
                    for (x, col) in [(v[0], Color32::BLACK), (v[1], Color32::WHITE)] {
                        let px = r.min.x + x / 255.0 * r.width();
                        p.add(Shape::convex_polygon(vec![pos2(px, r.max.y), pos2(px - 5.0, r.max.y + 8.0), pos2(px + 5.0, r.max.y + 8.0)], col, Stroke::new(1.0, th().text_dim)));
                    }
                    ui.add_space(10.0);
                    ui.spacing_mut().slider_width = 180.0;
                    changed |= ui.add(egui::Slider::new(&mut v[0], 0.0..=253.0).text("Black point").max_decimals(0)).changed();
                    changed |= ui.add(egui::Slider::new(&mut v[2], 0.1..=9.99).logarithmic(true).text("Midtones").max_decimals(2)).changed();
                    changed |= ui.add(egui::Slider::new(&mut v[1], 2.0..=255.0).text("White point").max_decimals(0)).changed();
                    ui.add_space(4.0);
                    changed |= ui.add(egui::Slider::new(&mut v[3], 0.0..=255.0).text("Output black").max_decimals(0)).changed();
                    changed |= ui.add(egui::Slider::new(&mut v[4], 0.0..=255.0).text("Output white").max_decimals(0)).changed();
                    if v[1] <= v[0] + 2.0 {
                        v[1] = v[0] + 2.0;
                    }
                    if self.canvas.sel.is_some() && self.adj_old.is_none() {
                        theme::hint(ui, "Applies inside the selection");
                    }
                    theme::footer(ui, "Apply", Some("Cancel"), &["Auto"])
                });
                let b = if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) };
                if b == Btn::Extra(0) {
                    // Stretch the darkest and lightest 0.1% to black and white.
                    let total: u64 = hist.iter().map(|&c| c as u64).sum();
                    let cut = (total / 1000).max(1);
                    let mut acc = 0;
                    let lo = hist.iter().position(|&c| { acc += c as u64; acc > cut }).unwrap_or(0);
                    acc = 0;
                    let hi = 255 - hist.iter().rev().position(|&c| { acc += c as u64; acc > cut }).unwrap_or(0);
                    *v = [lo as f32, (hi as f32).max(lo as f32 + 2.0), 1.0, 0.0, 255.0];
                    changed = true;
                }
                if b == Btn::Primary {
                    self.filter_done(Some("Levels"));
                    keep = false;
                } else if b == Btn::Cancel {
                    self.filter_done(None);
                    keep = false;
                } else if changed {
                    self.dialog = std::mem::replace(&mut d, Dialog::None);
                    self.update_filter_preview();
                    return;
                }
            }
            Dialog::Tint(a) => {
                let hint = if self.canvas.sel.is_some() && self.adj_old.is_none() { "Applies inside the selection" } else { "" };
                let (b, changed) = crate::tint::window(ctx, a, self.color, hint);
                if b == Btn::Primary || b == Btn::Cancel {
                    self.filter_done((b == Btn::Primary).then_some(a.name()));
                    keep = false;
                } else if changed {
                    self.dialog = std::mem::replace(&mut d, Dialog::None);
                    self.update_filter_preview();
                    return;
                }
            }
            Dialog::Curves { pts, ch, drag, hist } => {
                let mut changed = false;
                let (closed, b) = tool_dialog(ctx, "curves", "Curves", 300.0, Align2::CENTER_TOP, vec2(0.0, 70.0), true, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (k, name) in ["RGB", "Red", "Green", "Blue"].iter().enumerate() {
                            if theme::tab(ui, name, *ch == k).clicked() {
                                *ch = k;
                            }
                        }
                    });
                    ui.add_space(4.0);
                    changed |= curves_editor(ui, &mut pts[*ch], *ch, drag, hist);
                    theme::hint(ui, "Click to add a point, drag it off the side to remove it");
                    theme::footer(ui, "Apply", Some("Cancel"), &["Reset"])
                });
                let b = if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) };
                if b == Btn::Extra(0) {
                    pts[*ch] = vec![[0.0, 0.0], [1.0, 1.0]];
                    changed = true;
                }
                if b == Btn::Primary {
                    self.filter_done(Some("Curves"));
                    keep = false;
                } else if b == Btn::Cancel {
                    self.filter_done(None);
                    keep = false;
                } else if changed {
                    self.dialog = std::mem::replace(&mut d, Dialog::None);
                    self.update_filter_preview();
                    return;
                }
            }
            Dialog::Filter { kind, a, b, c } => {
                let title = match kind {
                    FilterKind::HueSat => "Hue / Saturation",
                    FilterKind::BrightContrast => "Brightness / Contrast",
                    FilterKind::Blur => "Gaussian blur",
                    FilterKind::Posterize => "Posterize",
                    FilterKind::Sharpen => "Sharpen",
                    FilterKind::MotionBlur => "Motion blur",
                    FilterKind::Noise => "Add noise",
                    FilterKind::Unsharp => "Unsharp mask",
                    FilterKind::Pixelate => "Pixelate",
                    FilterKind::GradientMap => "Gradient map",
                };
                let mut changed = false;
                let (closed, btn) = tool_dialog(ctx, "filter", title, 340.0, Align2::CENTER_TOP, vec2(0.0, 70.0), true, |ui| {
                    ui.spacing_mut().slider_width = 200.0;
                    let mut s = |ui: &mut Ui, v: &mut f32, r: std::ops::RangeInclusive<f32>, t: &str| {
                        changed |= ui.add(egui::Slider::new(v, r).text(t).max_decimals(1)).changed();
                    };
                    match kind {
                        FilterKind::HueSat => {
                            s(ui, a, -180.0..=180.0, "Hue");
                            s(ui, b, -100.0..=100.0, "Saturation");
                            s(ui, c, -100.0..=100.0, "Lightness");
                        }
                        FilterKind::BrightContrast => {
                            s(ui, a, -100.0..=100.0, "Brightness");
                            s(ui, b, -100.0..=100.0, "Contrast");
                        }
                        FilterKind::Blur => s(ui, a, 1.0..=100.0, "Radius px"),
                        FilterKind::Posterize => s(ui, a, 2.0..=32.0, "Levels"),
                        FilterKind::Sharpen => s(ui, a, 0.0..=3.0, "Amount"),
                        FilterKind::MotionBlur => {
                            s(ui, a, -180.0..=180.0, "Angle °");
                            s(ui, b, 1.0..=200.0, "Distance px");
                        }
                        FilterKind::Noise => {
                            s(ui, a, 0.0..=100.0, "Amount %");
                            let mut mono = *b > 0.5;
                            if ui.checkbox(&mut mono, "Grey noise").changed() {
                                *b = mono as u8 as f32;
                                changed = true;
                            }
                            if ui.button("New pattern").clicked() {
                                *c = (*c * 7.31 + 13.0) % 997.0 + 1.0;
                                changed = true;
                            }
                        }
                        FilterKind::Unsharp => {
                            s(ui, a, 1.0..=100.0, "Radius px");
                            s(ui, b, 0.0..=500.0, "Amount %");
                            s(ui, c, 0.0..=255.0, "Threshold");
                        }
                        FilterKind::Pixelate => s(ui, a, 2.0..=200.0, "Cell size px"),
                        FilterKind::GradientMap => {
                            let k = (a.round().max(0.0) as usize).min(crate::app::GRADIENT_MAPS.len() - 1);
                            egui::ComboBox::from_id_salt("gradient map").selected_text(crate::app::GRADIENT_MAPS[k].0).width(220.0).show_ui(ui, |ui| {
                                for (i, (n, _)) in crate::app::GRADIENT_MAPS.iter().enumerate() {
                                    if ui.selectable_label(i == k, *n).clicked() {
                                        *a = i as f32;
                                        changed = true;
                                    }
                                }
                            });
                            let mut rev = *b > 0.5;
                            if ui.checkbox(&mut rev, "Reverse").changed() {
                                *b = rev as u8 as f32;
                                changed = true;
                            }
                            theme::hint(ui, "Dark parts take the left colour, light parts the right");
                        }
                    }
                    if self.canvas.sel.is_some() && self.adj_old.is_none() {
                        theme::hint(ui, "Applies inside the selection");
                    }
                    theme::footer(ui, "Apply", Some("Cancel"), &[])
                });
                let btn = if closed { Btn::Cancel } else { btn.unwrap_or(Btn::None) };
                if btn == Btn::Primary {
                    self.filter_done(Some(title));
                    keep = false;
                } else if btn == Btn::Cancel {
                    self.filter_done(None);
                    keep = false;
                } else if changed {
                    self.dialog = std::mem::replace(&mut d, Dialog::None);
                    self.update_filter_preview();
                    return;
                }
            }
            Dialog::Confirm { after } => {
                let after = *after;
                let name = self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into());
                let b = modal(ctx, "confirm", "Unsaved changes", 380.0, |ui| {
                    ui.label(format!("Save the changes to \"{name}\"?"));
                    theme::hint(ui, "Your changes will be lost if you do not save them.");
                    theme::footer(ui, "Save", Some("Cancel"), &["Don't save"])
                });
                match b {
                    Btn::Primary => {
                        keep = false;
                        if self.save_blocking() {
                            self.after_confirm(after);
                        }
                    }
                    Btn::Extra(_) => {
                        keep = false;
                        self.saved_revision = self.canvas.revision;
                        self.after_confirm(after);
                    }
                    Btn::Cancel => keep = false,
                    Btn::None => {}
                }
            }
            Dialog::Recovery => {
                let b = modal(ctx, "recovery", "Unsaved work found", 360.0, |ui| {
                    ui.label("Fude closed with unsaved changes last time. Restore them?");
                    theme::footer(ui, "Restore", None, &["Discard"])
                });
                match b {
                    Btn::Primary => self.actions.push(Action::RestoreRecovery),
                    Btn::Extra(_) => self.actions.push(Action::DiscardRecovery),
                    _ => {}
                }
            }
            Dialog::Preferences { tab } => {
                let mut save = false;
                let mut done = false;
                let (closed, _) = tool_dialog(ctx, "preferences", "Preferences", 520.0, Align2::CENTER_TOP, vec2(0.0, 60.0), true, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (i, n) in ["General", "Canvas", "Shortcuts", "Tablet"].iter().enumerate() {
                            if theme::tab(ui, n, *tab == i).clicked() {
                                *tab = i;
                            }
                        }
                    });
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range(), r.top() - 3.5, Stroke::new(1.0, th().line));
                    ui.add_space(6.0);
                    match *tab {
                        0 => {
                            egui::Grid::new("prefs-general").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                                ui.label("Interface size");
                                ui.vertical(|ui| {
                                    let native = ctx.native_pixels_per_point().unwrap_or(1.0);
                                    let mut follow = self.ui_scale <= 0.0;
                                    let mut v = self.ui.scale_edit.unwrap_or(if follow { native } else { self.ui_scale });
                                    ui.spacing_mut().slider_width = 200.0;
                                    let r = ui.add_enabled(!follow, egui::Slider::new(&mut v, 1.0..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                                    if r.changed() {
                                        self.ui.scale_edit = Some(v);
                                    }
                                    // The size changes once the slider is let go, so it does not run away under the pointer.
                                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                                        self.ui_scale = v;
                                        self.ui.scale_edit = None;
                                        save = true;
                                    }
                                    if ui.checkbox(&mut follow, format!("Same as Windows ({:.0}%)", native * 100.0)).changed() {
                                        self.ui_scale = if follow { 0.0 } else { native.clamp(1.0, 2.0) };
                                        self.ui.scale_edit = None;
                                        save = true;
                                    }
                                });
                                ui.end_row();
                                ui.label("Recovery copy every");
                                save |= ui.add(egui::DragValue::new(&mut self.autosave_min).range(0.5..=60.0).speed(0.1).suffix(" min")).changed();
                                ui.end_row();
                                ui.label("Undo memory");
                                if ui.add(egui::DragValue::new(&mut self.undo_mb).range(64..=4096).speed(4).suffix(" MB")).changed() {
                                    self.canvas.undo_budget = self.undo_mb as u64 * 1024 * 1024;
                                    save = true;
                                }
                                ui.end_row();
                                ui.label("Theme");
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    let light = theme::is_light();
                                    let auto = !self.settings.has("theme");
                                    if ui.selectable_label(auto, "Windows").tip("Follow the light or dark setting of Windows").clicked() && !auto {
                                        self.actions.push(Action::Theme(None));
                                    }
                                    if ui.selectable_label(!auto && !light, "Dark").clicked() {
                                        self.actions.push(Action::Theme(Some(false)));
                                    }
                                    if ui.selectable_label(!auto && light, "Light").clicked() {
                                        self.actions.push(Action::Theme(Some(true)));
                                    }
                                });
                                ui.end_row();
                            });
                            theme::hint(ui, "Undo memory is the most the history may keep in RAM. Older steps are dropped first.");
                        }
                        1 => {
                            egui::Grid::new("prefs-canvas").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                                ui.label("Grid spacing");
                                save |= ui.add(egui::DragValue::new(&mut self.grid_size).range(4.0..=2000.0).speed(1.0).suffix(" px")).changed();
                                ui.end_row();
                                ui.label("Grid subdivisions");
                                save |= ui.add(egui::DragValue::new(&mut self.grid_sub).range(1..=16)).changed();
                                ui.end_row();
                                ui.label("Show");
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut self.show_grid, "Grid");
                                    ui.checkbox(&mut self.show_guides, "Guides");
                                    save |= ui.checkbox(&mut self.show_rulers, "Rulers").changed();
                                    save |= ui.checkbox(&mut self.show_navigator, "Navigator").changed();
                                });
                                ui.end_row();
                                ui.label("Snapping");
                                save |= ui.checkbox(&mut self.snap, "Selections, shapes and moves snap to guides and grid").changed();
                                ui.end_row();
                                ui.label("Perspective");
                                ui.checkbox(&mut self.persp_snap, "Strokes follow the perspective lines");
                                ui.end_row();
                            });
                            theme::hint(ui, "Drag from a ruler onto the canvas to make a guide, drag it back to remove it.");
                        }
                        2 => {
                            ui.horizontal(|ui| {
                                ui.label("Keys like");
                                for (p, name, tip) in [
                                    (crate::keys::Profile::Photoshop, "Photoshop", "Photoshop's default keys; where Photoshop has none, Krita's"),
                                    (crate::keys::Profile::Krita, "Krita", "Krita's default keys (M mirrors, P picks colours, I and O change opacity)"),
                                ] {
                                    if ui.selectable_label(self.keymap.profile == p, name).tip(tip).clicked() && self.keymap.profile != p {
                                        self.keymap.set_profile(p, &mut self.settings);
                                        self.key_capture = None;
                                        save = true;
                                    }
                                }
                            });
                            theme::hint(ui, "Click a key to change it, then press the new combination (Esc cancels). Switching the set above drops your own changes.");
                            ui.add_space(4.0);
                            egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                                let mut group = "";
                                egui::Grid::new("prefs-keys").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                                    for i in 0..self.keymap.cmds.len() {
                                        let (g, label) = (self.keymap.cmds[i].group, self.keymap.cmds[i].label);
                                        if g != group {
                                            group = g;
                                            ui.label(egui::RichText::new(g).size(theme::SMALL).color(th().text_dim));
                                            ui.label("");
                                            ui.label("");
                                            ui.end_row();
                                        }
                                        ui.label(label);
                                        let waiting = self.key_capture == Some(i);
                                        let keys = self.keymap.keys(i);
                                        let text = if waiting { "Press keys...".to_string() } else if keys.is_empty() { "-".to_string() } else { keys.replace("Plus", "+") };
                                        if ui.add(egui::Button::new(egui::RichText::new(text).size(theme::SMALL)).selected(waiting).min_size(vec2(160.0, 22.0))).clicked() {
                                            self.key_capture = if waiting { None } else { Some(i) };
                                        }
                                        if theme::icon_button(ui, Icon::Close, 22.0, false, "Remove the keys").clicked() {
                                            self.keymap.clear(i, &mut self.settings);
                                            save = true;
                                        }
                                        ui.end_row();
                                    }
                                });
                            });
                            ui.add_space(4.0);
                            if ui.button("Reset all shortcuts").clicked() {
                                self.keymap.reset_all(&mut self.settings);
                                self.key_capture = None;
                                save = true;
                            }
                        }
                        _ => {
                            self.tablet_prefs(ui);
                        }
                    }
                    done = theme::footer(ui, "Done", None, &[]) == Btn::Primary;
                    // Esc closes, unless it is meant for a key being captured.
                    if self.key_capture.is_none() && ui.memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = true;
                    }
                });
                if save && self.persist {
                    self.save_settings();
                }
                if closed || done {
                    self.key_capture = None;
                    self.ui.scale_edit = None;
                    keep = false;
                }
            }
            Dialog::Text { at, text, layer } => {
                let fonts = crate::text::fonts();
                let (closed, b) = tool_dialog(ctx, "text", "Text", 320.0, Align2::RIGHT_TOP, vec2(-24.0, 70.0), true, |ui| {
                    let r = ui.add(egui::TextEdit::multiline(text).desired_rows(4).desired_width(f32::INFINITY).hint_text("Type here"));
                    if layer.is_none() && text.is_empty() && !r.has_focus() {
                        r.request_focus();
                    }
                    ui.horizontal(|ui| {
                        let cur = fonts.get(self.text_font).map(|f| f.0).unwrap_or("-");
                        egui::ComboBox::from_id_salt("text-font-dlg").selected_text(cur).width(170.0).show_ui(ui, |ui| {
                            for (k, (n, _)) in fonts.iter().enumerate() {
                                ui.selectable_value(&mut self.text_font, k, *n);
                            }
                        });
                        ui.add(egui::DragValue::new(&mut self.text_size).range(4.0..=1000.0).speed(0.5).suffix(" px"));
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.selectable_value(&mut self.text_align, 0, "Left");
                        ui.selectable_value(&mut self.text_align, 1, "Centre");
                        ui.selectable_value(&mut self.text_align, 2, "Right");
                        ui.add_space(8.0);
                        let (sw, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        ui.painter().rect_filled(sw, CornerRadius::same(2), c32(self.color));
                        theme::hint(ui, "foreground colour");
                    });
                    let b = theme::footer(ui, "Place", Some("Cancel"), &[]);
                    if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) { Btn::Primary } else { b }
                });
                let b = b.unwrap_or(Btn::None);
                let (place, cancel) = (b == Btn::Primary, closed || b == Btn::Cancel);
                // Draw again only when something that changes the picture changed.
                let font = fonts.get(self.text_font).map(|f| f.1.clone());
                let sig = format!("{text}\u{1}{:?}\u{1}{}\u{1}{:?}\u{1}{}", font, self.text_size, self.color, self.text_align);
                if !cancel && sig != self.ui.text_sig {
                    self.ui.text_sig = sig;
                    let r = font.as_ref().and_then(|f| crate::text::render(f, text, self.text_size, self.color, self.text_align));
                    match r {
                        Some(r) => {
                            let id = *layer.get_or_insert_with(|| self.canvas.add_temp_layer(&self.gpu, "Text"));
                            let (x, y) = (at[0] - r.origin[0], at[1] - r.origin[1]);
                            self.canvas.put_pixels(&self.gpu, id, [x.round() as i32, y.round() as i32], r.w, r.h, &r.rgba);
                        }
                        None => {
                            if let Some(id) = layer.take() {
                                self.canvas.drop_temp_layer(id);
                            }
                        }
                    }
                }
                // Japanese in the text box: load the font that can show it, for this dialog only.
                if !self.ui.cjk_font && wants_cjk(text) {
                    self.ui.cjk_font = true;
                    setup_fonts(ctx, true);
                    ctx.request_repaint();
                }
                if place || cancel {
                    self.finish_text(place, layer.take());
                    keep = false;
                }
            }
            Dialog::About => {
                let (closed, b) = tool_dialog(ctx, "about", "About Fude", 380.0, Align2::CENTER_CENTER, vec2(0.0, 0.0), true, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                        draw_logo(ui.painter(), r);
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(format!("Fude {}", env!("CARGO_PKG_VERSION"))).size(16.0).color(th().text));
                            theme::hint(ui, "A fast, lean painting app for pen tablets.");
                        });
                    });
                    ui.add_space(6.0);
                    ui.label("Free and open source under the MIT licence. Made by SenseiIssei.");
                    let tablet = match crate::pen::wintab_info() {
                        Some((name, levels)) => format!("Wintab: {name}, {levels} pressure levels"),
                        None if crate::pen::wintab_waiting() => "Wintab: starts when the pen is first used".to_string(),
                        None => "Wintab: none, Windows Ink only".to_string(),
                    };
                    theme::hint(ui, &format!("Graphics: {}", self.gpu.adapter_name));
                    theme::hint(ui, &tablet);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        if ui.link("Source code").clicked() {
                            open_url(REPO_URL);
                        }
                        if ui.link("Report a problem").clicked() {
                            open_url(ISSUES_URL);
                        }
                        if ui.link("Support on Ko-fi").clicked() {
                            open_url(KOFI_URL);
                        }
                    });
                    theme::footer(ui, "OK", None, &[])
                });
                let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                if closed || esc || b.is_some_and(|b| b != Btn::None) {
                    keep = false;
                }
            }
            Dialog::Shortcuts => {
                let (closed, b) = tool_dialog(ctx, "shortcuts", "Shortcuts and tablet setup", 500.0, Align2::CENTER_TOP, vec2(0.0, 60.0), true, |ui| {
                    egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                        egui::Grid::new("keys").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                            // Pointer gestures are fixed; everything with a key comes from the keymap.
                            for (k, v) in [
                                ("Right click", "Pop-up palette: brushes and colours"),
                                ("Ctrl+Alt + drag", "Brush size, right is bigger"),
                                ("Alt + click", "Pick colour"),
                                ("Shift + click", "Straight line from the last stroke"),
                                ("Wheel", "Smooth zoom toward the pointer"),
                                ("Space + drag, middle mouse", "Pan"),
                                ("Ctrl+Space + drag", "Zoom, right or up zooms in"),
                                ("Shift+Space + drag, R + drag", "Rotate view"),
                                ("Ctrl + click layer", "Select the layer's pixels"),
                                ("Shift / Alt with a selection tool", "Add to / subtract from the selection"),
                                ("Enter / Esc", "Apply / cancel a transform"),
                            ] {
                                ui.label(egui::RichText::new(k).size(theme::SMALL).color(th().text_dim));
                                ui.label(v);
                                ui.end_row();
                            }
                            let mut group = "";
                            for i in 0..self.keymap.cmds.len() {
                                let keys = self.keymap.keys(i);
                                if keys.is_empty() {
                                    continue;
                                }
                                let c = &self.keymap.cmds[i];
                                if c.group != group {
                                    group = c.group;
                                    ui.label(egui::RichText::new(group).size(theme::SMALL).color(th().text));
                                    ui.label("");
                                    ui.end_row();
                                }
                                ui.label(egui::RichText::new(keys.replace("Plus", "+")).size(theme::SMALL).color(th().text_dim));
                                ui.label(c.label);
                                ui.end_row();
                            }
                        });
                        theme::hint(ui, "Every key can be changed under Preferences, Shortcuts, where you can also switch to Krita's keys. Commands without a key are in the command palette.");
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Tablet setup").color(th().text));
                        theme::hint(ui, "Fude reads the pen through Wintab when the tablet driver offers it (full pressure range) and through Windows Ink otherwise. In the driver, keep \"Windows Ink\" switched on so both work. Map the express keys to keystrokes, for example Ctrl+Z, [, ], B, E, Space, Alt and Tab. Choose what the pen button does under Pen and pressure.");
                        ui.add_space(4.0);
                        theme::hint(ui, "Left-handed with the keys on the right: the system-wide way is the driver's work area setting, rotated by 180°. If you do that, leave Fude's \"Tablet turned 180°\" switch off. The switch is for when the driver stays unrotated: then Fude flips the pen by itself, inside Fude only.");
                    });
                    theme::footer(ui, "OK", None, &[])
                });
                let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                if closed || esc || b.is_some_and(|b| b != Btn::None) {
                    keep = false;
                }
            }
        }
        if keep && matches!(self.dialog, Dialog::None) {
            self.dialog = d;
        }
        // The text dialog is gone: the Japanese font goes with it (14 MB plus its glyphs).
        if self.ui.cjk_font && !matches!(self.dialog, Dialog::Text { .. }) {
            self.ui.cjk_font = false;
            setup_fonts(ctx, false);
        }
    }

    /// Ends the text tool: keeps its layer as one undo step, or throws it away.
    pub(crate) fn finish_text(&mut self, place: bool, layer: Option<u64>) {
        self.ui.text_sig.clear();
        let Some(id) = layer else { return };
        if place {
            self.canvas.commit_temp_layer(id, "Text");
            self.say("Text placed on its own layer");
            if self.persist {
                self.save_settings();
            }
        } else {
            self.canvas.drop_temp_layer(id);
        }
    }

    fn after_confirm(&mut self, after: After) {
        match after {
            After::Quit => self.exit = true,
            After::Close => self.go_home(),
            After::New => self.actions.push(Action::NewConfirmed),
            After::Open => self.actions.push(Action::OpenConfirmed),
            After::OpenPath => {
                if let Some(p) = self.pending_open.take() {
                    self.actions.push(Action::OpenPath(p));
                }
            }
        }
    }

    /// Saves on this thread (used before quitting or replacing the document).
    pub fn save_blocking(&mut self) -> bool {
        let path = match self.path.clone() {
            Some(p) => p,
            None => match rfd::FileDialog::new().add_filter("Fude", &["fude"]).set_file_name("Untitled.fude").save_file() {
                Some(p) => crate::io::ensure_ext(p, "fude"),
                None => return false,
            },
        };
        let doc = self.collect_doc();
        match crate::io::save_fude_ext(&path, &doc, &self.guides_chunk()) {
            Ok(()) => {
                self.saved_revision = self.canvas.revision;
                self.add_recent(&path);
                if self.persist {
                    self.write_thumb(crate::settings::thumb_path(&path));
                }
                self.path = Some(path);
                let _ = std::fs::remove_file(crate::settings::recovery_path());
                true
            }
            Err(e) => {
                self.say(format!("Save failed: {e}"));
                false
            }
        }
    }
}

pub(crate) fn pct_slider(ui: &mut Ui, v: &mut f32, text: &str) -> egui::Response {
    ui.add(egui::Slider::new(v, 0.0..=1.0).text(text).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| {
        s.trim().trim_end_matches('%').parse::<f64>().ok().map(|v| v / 100.0)
    }))
}

fn brush_preview(p: &egui::Painter, r: Rect, b: &crate::brush::Brush) {
    if b.smudge {
        // Two colour bars pulled into each other along a wave.
        let n = 40;
        for i in 0..n {
            let t = i as f32 / (n - 1) as f32;
            let x = r.min.x + t * r.width();
            let pull = (t * 2.0 - 0.6).clamp(0.0, 1.0) * b.opacity;
            let wave = (t * std::f32::consts::TAU).sin() * r.height() * 0.15 * pull;
            let top = Color32::from_rgb(214, 120, 96).lerp_to_gamma(Color32::from_rgb(110, 150, 210), pull * 0.5);
            let bot = Color32::from_rgb(110, 150, 210).lerp_to_gamma(Color32::from_rgb(214, 120, 96), pull * 0.5);
            let mid = r.center().y + wave;
            let wdt = r.width() / (n - 1) as f32 + 0.5;
            p.rect_filled(Rect::from_min_max(pos2(x, r.min.y + 2.0), pos2(x + wdt, mid)), 0.0, top);
            p.rect_filled(Rect::from_min_max(pos2(x, mid), pos2(x + wdt, r.max.y - 2.0)), 0.0, bot);
        }
        return;
    }
    let n = 48;
    let max_r = (r.height() * 0.45).min(2.0 + b.size.sqrt() * 1.2);
    let soft = 1.0 - b.hardness;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let pr = (t * std::f32::consts::PI).sin();
        let x = r.min.x + t * r.width();
        let y = r.center().y + (t * std::f32::consts::TAU).sin() * r.height() * 0.22;
        let rad = (max_r * (1.0 - b.size_pressure * (1.0 - pr)) * b.roundness.max(0.3)).max(0.6);
        let op = b.opacity * (1.0 - b.opacity_pressure * (1.0 - pr));
        let a = (op * (b.flow * (1.0 - b.flow_pressure * (1.0 - pr))).max(0.15) * (1.0 - soft * 0.5)).clamp(0.08, 1.0);
        let ink = th().text;
        let c = Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), (a * 200.0) as u8);
        p.circle_filled(pos2(x, y), rad, c);
    }
}

/// A round brush tip as it would stamp: hard edge or soft falloff, roughly to scale.
fn brush_dab(p: &egui::Painter, c: Pos2, max_r: f32, b: &crate::brush::Brush) {
    let r = (2.0 + b.size.sqrt() * 1.1).min(max_r);
    let soft = 1.0 - b.hardness;
    let steps = 6;
    for i in 0..steps {
        let t = i as f32 / steps as f32;
        let rr = r * (1.0 - t * soft * 0.85);
        let a = (b.opacity.max(0.35) * (0.35 + 0.65 * (1.0 - soft)) * 255.0 / steps as f32 * 1.6).min(255.0);
        let squash = vec2(1.0, b.roundness.max(0.25));
        if (squash.y - 1.0).abs() < 0.01 {
            let ink = th().text;
            p.circle_filled(c, rr, Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), a as u8));
        } else {
            let pts: Vec<Pos2> = (0..24).map(|k| {
                let t = k as f32 / 24.0 * std::f32::consts::TAU;
                let (s, co) = (b.angle.to_radians()).sin_cos();
                let v = vec2(t.cos() * rr, t.sin() * rr * squash.y);
                c + vec2(v.x * co - v.y * s, v.x * s + v.y * co)
            }).collect();
            let ink = th().text;
            p.add(Shape::convex_polygon(pts, Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), a as u8), Stroke::NONE));
        }
    }
}

/// The app mark: a tapered ink stroke on a dark tile (same shape as the window icon).
pub fn draw_logo(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, CornerRadius::same((r.width() * 0.24) as u8), Color32::from_rgb(34, 35, 40));
    let at = |x: f32, y: f32| pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    let n = 40;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let (x, y) = logo_curve(t);
        let w = logo_width(t) * r.width();
        let col = lerp_col(Color32::from_rgb(240, 110, 80), Color32::from_rgb(250, 190, 110), t);
        p.circle_filled(at(x, y), w, col);
    }
}

/// Shared with build.rs in spirit: an S-shaped brush stroke in a unit square.
pub fn logo_curve(t: f32) -> (f32, f32) {
    let (p0, p1, p2, p3) = ((0.24, 0.74), (0.30, 0.22), (0.70, 0.80), (0.76, 0.26));
    let u = 1.0 - t;
    let x = u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
    let y = u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
    (x, y)
}

pub fn logo_width(t: f32) -> f32 {
    0.015 + 0.075 * (t * std::f32::consts::PI).sin().powf(0.8) * (1.0 - 0.35 * t)
}

fn lerp_col(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn load_home_entry(ctx: &egui::Context, p: &std::path::Path) -> HomeEntry {
    let meta = std::fs::metadata(p).ok();
    let exists = meta.is_some();
    let age = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .map(|d| {
            let h = d.as_secs() / 3600;
            match h {
                0 => "Edited just now".to_string(),
                1..=23 => format!("Edited {h} h ago"),
                24..=47 => "Edited yesterday".to_string(),
                _ if h < 24 * 14 => format!("Edited {} days ago", h / 24),
                _ if h < 24 * 60 => format!("Edited {} weeks ago", h / (24 * 7)),
                _ => format!("Edited {} months ago", h / (24 * 30)),
            }
        })
        .unwrap_or_else(|| "Not found".into());
    let tex = image::open(crate::settings::thumb_path(p)).ok().map(|img| {
        let img = img.to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        let ci = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
        ctx.load_texture(format!("home-{}", p.display()), ci, egui::TextureOptions::LINEAR)
    });
    HomeEntry { tex, age, exists }
}

fn draw_eye(p: &egui::Painter, r: Rect, open: bool, col: Color32) {
    let c = r.center();
    let s = Stroke::new(1.4, col);
    let pts: Vec<Pos2> = (0..=16).map(|i| {
        let t = i as f32 / 16.0 * std::f32::consts::PI;
        pos2(c.x - 7.0 * t.cos(), c.y - 4.5 * t.sin())
    }).collect();
    let pts2: Vec<Pos2> = pts.iter().map(|q| pos2(q.x, 2.0 * c.y - q.y)).collect();
    p.add(Shape::line(pts, s));
    p.add(Shape::line(pts2, s));
    if open {
        p.circle_filled(c, 2.4, col);
    } else {
        p.line_segment([pos2(c.x - 7.0, c.y + 6.0), pos2(c.x + 7.0, c.y - 6.0)], s);
    }
}

/// Where the old picture's top left corner lands on a resized canvas with the given anchor
/// (0..9, row major: 0 top left, 4 centre, 8 bottom right).
pub fn canvas_offset(ow: u32, oh: u32, w: u32, h: u32, anchor: usize) -> (i32, i32) {
    let (ax, ay) = ((anchor % 3) as i32, (anchor / 3) as i32);
    ((w as i32 - ow as i32) * ax / 2, (h as i32 - oh as i32) * ay / 2)
}

/// HSV wheel: hue ring around a saturation / value square.
fn color_wheel(ui: &mut Ui, hsv: &mut [f32; 3], size: f32, zone: &mut u8) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let id = ui.scope_id().with("wheel");
    color_wheel_in(ui, rect, id, hsv, zone)
}

fn color_wheel_in(ui: &mut Ui, rect: Rect, id: egui::Id, hsv: &mut [f32; 3], zone: &mut u8) -> bool {
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let size = rect.width();
    let c = rect.center();
    let r_out = size * 0.5 - 2.0;
    let r_in = r_out * 0.82;
    let half = r_in * 0.68;
    let sq = Rect::from_center_size(c, vec2(half * 2.0, half * 2.0));
    let p = ui.painter_at(rect);
    // Meshes get no anti-aliasing from egui, so the ring fades out over one screen pixel
    // on both edges itself.
    let feather = 0.5 / ui.ctx().pixels_per_point();
    let mut mesh = egui::Mesh::default();
    let n = 180;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let a = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let col = c32(hsv_to_rgb(t, 1.0, 1.0));
        let (s, co) = a.sin_cos();
        for (r, k) in [(r_in - feather, Color32::TRANSPARENT), (r_in + feather, col), (r_out - feather, col), (r_out + feather, Color32::TRANSPARENT)] {
            mesh.colored_vertex(pos2(c.x + co * r, c.y + s * r), k);
        }
        if i > 0 {
            let b = (i * 4) as u32;
            for k in 0..3 {
                let (a0, a1, b0, b1) = (b - 4 + k, b - 3 + k, b + k, b + 1 + k);
                mesh.add_triangle(a0, a1, b0);
                mesh.add_triangle(a1, b1, b0);
            }
        }
    }
    p.add(Shape::mesh(mesh));

    let mut mesh = egui::Mesh::default();
    let g = 16;
    for j in 0..=g {
        for i in 0..=g {
            let (sx, vy) = (i as f32 / g as f32, j as f32 / g as f32);
            let col = c32(hsv_to_rgb(hsv[0], sx, 1.0 - vy));
            mesh.colored_vertex(pos2(sq.min.x + sx * sq.width(), sq.min.y + vy * sq.height()), col);
        }
    }
    for j in 0..g {
        for i in 0..g {
            let a = (j * (g + 1) + i) as u32;
            let b = a + 1;
            let cc = a + (g + 1) as u32;
            let d = cc + 1;
            mesh.add_triangle(a, b, cc);
            mesh.add_triangle(b, d, cc);
        }
    }
    p.add(Shape::mesh(mesh));
    p.rect_stroke(sq, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_black_alpha(90)), StrokeKind::Outside);

    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        if resp.drag_started() || resp.clicked() || *zone == 0 {
            let d = (pos - c).length();
            *zone = if d >= r_in - 3.0 && d <= r_out + 6.0 {
                1
            } else if sq.expand(6.0).contains(pos) {
                2
            } else {
                3
            };
        }
        match *zone {
            1 => {
                let v = pos - c;
                let a = v.y.atan2(v.x) + std::f32::consts::FRAC_PI_2;
                hsv[0] = (a / std::f32::consts::TAU).rem_euclid(1.0);
                changed = true;
            }
            2 => {
                hsv[1] = ((pos.x - sq.min.x) / sq.width()).clamp(0.0, 1.0);
                hsv[2] = 1.0 - ((pos.y - sq.min.y) / sq.height()).clamp(0.0, 1.0);
                changed = true;
            }
            _ => {}
        }
    }
    if !resp.dragged() && !resp.is_pointer_button_down_on() {
        *zone = 0;
    }

    let a = hsv[0] * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    let hm = pos2(c.x + a.cos() * (r_in + r_out) * 0.5, c.y + a.sin() * (r_in + r_out) * 0.5);
    let hr = (r_out - r_in) * 0.5;
    p.circle_filled(hm, hr, c32(hsv_to_rgb(hsv[0], 1.0, 1.0)));
    p.circle_stroke(hm, hr, Stroke::new(2.0, Color32::WHITE));
    p.circle_stroke(hm, hr + 1.5, Stroke::new(1.0, Color32::from_black_alpha(160)));
    let sm = pos2(sq.min.x + hsv[1] * sq.width(), sq.min.y + (1.0 - hsv[2]) * sq.height());
    p.circle_filled(sm, 6.5, c32(hsv_to_rgb(hsv[0], hsv[1], hsv[2])));
    p.circle_stroke(sm, 6.5, Stroke::new(2.0, Color32::WHITE));
    p.circle_stroke(sm, 8.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
    changed
}

fn draw_histogram(p: &egui::Painter, r: Rect, hist: &[u32]) {
    p.rect_filled(r, CornerRadius::same(4), th().chrome);
    let peak = hist.iter().copied().max().unwrap_or(0).max(1) as f32;
    let bw = r.width() / 256.0;
    for (i, &c) in hist.iter().enumerate() {
        if c == 0 {
            continue;
        }
        // Square root keeps small counts visible next to a tall peak.
        let h = (c as f32 / peak).sqrt() * (r.height() - 4.0);
        let x = r.min.x + i as f32 * bw;
        p.rect_filled(Rect::from_min_max(pos2(x, r.max.y - h), pos2(x + bw.max(1.0), r.max.y)), CornerRadius::ZERO, Color32::from_gray(92));
    }
}

/// Curve editor: points in 0..1, endpoints stay at the left and right edges.
fn curves_editor(ui: &mut Ui, pts: &mut Vec<[f32; 2]>, ch: usize, drag: &mut Option<usize>, hist: &[u32]) -> bool {
    let size = 260.0;
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
    let p = ui.painter_at(r.expand(8.0));
    draw_histogram(&p, r, hist);
    for k in 1..4 {
        let t = k as f32 / 4.0;
        p.line_segment([pos2(r.min.x + t * size, r.min.y), pos2(r.min.x + t * size, r.max.y)], Stroke::new(1.0, th().line));
        p.line_segment([pos2(r.min.x, r.min.y + t * size), pos2(r.max.x, r.min.y + t * size)], Stroke::new(1.0, th().line));
    }
    p.line_segment([r.left_bottom(), r.right_top()], Stroke::new(1.0, Color32::from_gray(70)));
    let to_s = |q: [f32; 2]| pos2(r.min.x + q[0] * size, r.max.y - q[1] * size);
    let to_q = |s: Pos2| [((s.x - r.min.x) / size).clamp(0.0, 1.0), ((r.max.y - s.y) / size).clamp(0.0, 1.0)];
    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        if resp.drag_started() || resp.clicked() {
            *drag = pts.iter().position(|q| to_s(*q).distance(pos) < 9.0);
            if drag.is_none() {
                pts.push(to_q(pos));
                pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
                *drag = pts.iter().position(|q| to_s(*q).distance(pos) < 1.0);
                changed = true;
            }
        }
        if let Some(i) = *drag {
            if resp.dragged() && i < pts.len() {
                let q = to_q(pos);
                let last = pts.len() - 1;
                let off = pos.x < r.min.x - 16.0 || pos.x > r.max.x + 16.0 || pos.y < r.min.y - 16.0 || pos.y > r.max.y + 16.0;
                if off && i != 0 && i != last {
                    pts.remove(i);
                    *drag = None;
                } else {
                    // Keep the order: a point stays between its neighbours.
                    let lo = if i == 0 { 0.0 } else { pts[i - 1][0] + 0.01 };
                    let hi = if i == last { 1.0 } else { pts[i + 1][0] - 0.01 };
                    pts[i] = [q[0].clamp(lo, hi.max(lo)), q[1]];
                }
                changed = true;
            }
        }
    }
    if !resp.dragged() && !resp.is_pointer_button_down_on() {
        *drag = None;
    }
    let col = [Color32::from_gray(235), Color32::from_rgb(235, 90, 80), Color32::from_rgb(110, 210, 120), Color32::from_rgb(100, 150, 245)][ch];
    let table = crate::raster::curve_table(pts);
    let line: Vec<Pos2> = table.iter().enumerate().map(|(i, &y)| to_s([i as f32 / 255.0, y])).collect();
    p.add(Shape::line(line, Stroke::new(2.0, col)));
    for q in pts.iter() {
        let s = to_s(*q);
        p.circle_filled(s, 4.5, th().chrome);
        p.circle_stroke(s, 4.5, Stroke::new(1.5, col));
    }
    changed
}

/// A labelled colour rail:`value` is 0..1, shown as 0..`scale`; `col(t)` paints the rail.
fn gradient_slider(ui: &mut Ui, label: &str, value: &mut f32, scale: f32, col: impl Fn(f32) -> [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized(vec2(12.0, 18.0), egui::Label::new(egui::RichText::new(label).color(th().text_dim).size(11.5)));
        let w = (ui.available_width() - 52.0).max(60.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 18.0), Sense::click_and_drag());
        let rail = rect.shrink2(vec2(0.0, 4.0));
        let p = ui.painter();
        let mut mesh = egui::Mesh::default();
        let n = 32;
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let c = c32(col(t));
            let x = rail.min.x + t * rail.width();
            mesh.colored_vertex(pos2(x, rail.min.y), c);
            mesh.colored_vertex(pos2(x, rail.max.y), c);
            if i > 0 {
                let b = (i * 2) as u32;
                mesh.add_triangle(b - 2, b - 1, b);
                mesh.add_triangle(b - 1, b + 1, b);
            }
        }
        p.add(Shape::mesh(mesh));
        p.rect_stroke(rail, CornerRadius::same(2), Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Outside);
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - rail.min.x) / rail.width()).clamp(0.0, 1.0);
            if (t - *value).abs() > 1e-5 {
                *value = t;
                changed = true;
            }
        }
        let kx = rail.min.x + value.clamp(0.0, 1.0) * rail.width();
        let knob = Rect::from_center_size(pos2(kx, rect.center().y), vec2(6.0, 16.0));
        p.rect_filled(knob, CornerRadius::same(2), c32(col(*value)));
        p.rect_stroke(knob, CornerRadius::same(2), Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
        let mut shown = (*value * scale).round();
        let r = ui.add(egui::DragValue::new(&mut shown).range(0.0..=scale).speed(1.0).max_decimals(0));
        if r.changed() {
            *value = (shown / scale).clamp(0.0, 1.0);
            changed = true;
        }
    });
    changed
}

fn curve_editor(ui: &mut Ui, curve: &mut PressureCurve, live: Option<f32>) -> bool {
    let size = 140.0;
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter_at(rect.expand(6.0));
    p.rect_filled(rect, CornerRadius::same(6), th().chrome);
    for i in 1..4 {
        let f = i as f32 / 4.0;
        p.vline(rect.min.x + f * size, rect.y_range(), Stroke::new(1.0, th().line));
        p.hline(rect.x_range(), rect.min.y + f * size, Stroke::new(1.0, th().line));
    }
    let to = |q: [f32; 2]| pos2(rect.min.x + q[0] * size, rect.max.y - q[1] * size);
    let from = |q: Pos2| [((q.x - rect.min.x) / size).clamp(0.0, 1.0), ((rect.max.y - q.y) / size).clamp(0.0, 1.0)];
    let pts: Vec<Pos2> = (0..=48).map(|i| to(curve.point(i as f32 / 48.0))).collect();
    p.line_segment([to([0.0, 0.0]), to(curve.p1)], Stroke::new(1.0, th().text_dim));
    p.line_segment([to([1.0, 1.0]), to(curve.p2)], Stroke::new(1.0, th().text_dim));
    p.add(Shape::line(pts, Stroke::new(2.0, th().accent)));
    if let Some(x) = live {
        let y = curve.eval(x);
        p.vline(to([x, 0.0]).x, rect.y_range(), Stroke::new(1.0, Color32::from_white_alpha(60)));
        p.circle_filled(to([x, y]), 3.5, Color32::WHITE);
    }
    let mut changed = false;
    for (i, h) in [curve.p1, curve.p2].into_iter().enumerate() {
        let hr = Rect::from_center_size(to(h), vec2(16.0, 16.0));
        let resp = ui.interact(hr, ui.scope_id().with(("curve", i)), Sense::drag());
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let v = from(pos);
                if i == 0 {
                    curve.p1 = v;
                } else {
                    curve.p2 = v;
                }
                changed = true;
            }
        }
        let col = if resp.hovered() || resp.dragged() { Color32::WHITE } else { Color32::from_rgb(220, 220, 225) };
        p.circle_filled(to(h), 5.0, col);
        p.circle_stroke(to(h), 5.0, Stroke::new(1.0, Color32::BLACK));
    }
    changed
}
