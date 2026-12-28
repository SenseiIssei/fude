//! The interface: menu bar with command search, tool options, tool strip, the dock (colour,
//! navigator, brushes, brush, pen, layers, history), status bar and command palette.

mod brush_panel;
mod canvas_area;
mod color_panel;
mod command_palette;
mod dialogs;
mod dock;
mod filter_dialogs;
mod history_panel;
mod home;
mod layers_panel;
mod layerui;
mod links;
mod look;
mod menus;
mod navigator;
mod preferences;
mod status;
mod titlebar;
mod tools;

use std::collections::HashMap;
use std::path::PathBuf;

use egui::{Align2, Color32, Rect, Ui, vec2};

use crate::app::App;
use crate::theme::{self, th};

use brush_panel::brush_dab;
use color_panel::color_wheel_in;
pub(crate) use links::*;
pub use command_palette::*;
pub use dock::*;
pub use home::*;
pub use look::*;
pub use tools::*;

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
    /// The settings of the picked layers before the opacity slider was moved.
    pub props_before: Option<Vec<(u64, crate::canvas::LayerProps)>>,
    /// The rows of the layer list in the last frame: layer and place.
    pub layer_rows: Vec<(usize, Rect)>,
    /// Where Shift+click counts from in the layer list.
    pub pick_from: Option<u64>,
    pub layer_drag: Option<usize>,
    /// Filter, preview size and comps of the layers panel.
    pub layers: layerui::LayerUi,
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

/// A key press for egui, as if typed.
pub fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// Width of a tool bar button.
const TOOL_W: f32 = 34.0;

/// Height of the title bar, as in Visual Studio.
pub const TITLE_H: f32 = 32.0;

impl UiState {
    pub fn new(s: &crate::settings::Settings) -> Self {
        Self { dock: Dock::load(s), layers: layerui::LayerUi::load(s), ..Default::default() }
    }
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
        self.object_bar(&ctx);
        self.string_overlay(&ctx);
        self.popup_palette(&ctx);
        self.command_palette(&ctx);
        self.dialogs(&ctx);
        self.pen_cursor(&ctx);
        self.publish_caption(&ctx);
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
}
