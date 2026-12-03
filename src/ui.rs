//! The interface: menus, tool options, toolbar, colour, brushes, pen and layers panels.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

use crate::app::{hsv_to_rgb, rgb_to_hsv, Action, After, App, BarrelAction, Dialog, FilterKind, Tool, TOOLS};
use crate::brush::{AngleMode, PressureCurve};
use crate::canvas::BLEND_NAMES;
use crate::raster::SelMode;

pub const ACCENT: Color32 = Color32::from_rgb(232, 86, 64);
const PANEL: Color32 = Color32::from_rgb(30, 31, 35);
const PANEL_DARK: Color32 = Color32::from_rgb(24, 25, 28);
const LINE: Color32 = Color32::from_rgb(48, 50, 56);
const TEXT_DIM: Color32 = Color32::from_rgb(140, 143, 152);

#[derive(Default)]
pub struct UiState {
    pub rename: Option<(u64, String)>,
    pub props_before: Option<(u64, (String, f32, u32, bool, bool))>,
    pub layer_drag: Option<usize>,
    pub hex: String,
    pub hex_for: [u8; 3],
    pub wheel_zone: u8,
}

pub fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_rgb(36, 37, 42);
    v.extreme_bg_color = PANEL_DARK;
    v.faint_bg_color = Color32::from_rgb(34, 35, 40);
    v.window_stroke = Stroke::new(1.0, LINE);
    v.selection.bg_fill = ACCENT.linear_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = ACCENT;
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(6);
    }
    v.widgets.inactive.bg_fill = Color32::from_rgb(44, 46, 52);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(40, 42, 47);
    v.widgets.hovered.bg_fill = Color32::from_rgb(56, 58, 66);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(52, 54, 61);
    v.widgets.active.bg_fill = ACCENT.linear_multiply(0.8);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    v.slider_trailing_fill = true;
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(8.0, 4.0);
        s.spacing.slider_width = 120.0;
        s.spacing.interact_size.y = 22.0;
    });
}

fn c32(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8)
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(title.to_uppercase()).size(10.5).color(TEXT_DIM).strong());
    ui.add_space(2.0);
}

impl App {
    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if !self.ui_hidden {
            egui::Panel::top("menu")
                .frame(egui::Frame::new().fill(PANEL_DARK).inner_margin(egui::Margin::symmetric(8, 4)))
                .show(ui, |ui| self.top_bar(ui));
            egui::Panel::top("options")
                .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(12, 5)).stroke(Stroke::new(1.0, LINE)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| self.tool_options(ui));
                });
            egui::Panel::bottom("status")
                .frame(egui::Frame::new().fill(PANEL_DARK).inner_margin(egui::Margin::symmetric(10, 3)))
                .show(ui, |ui| self.status_bar(ui));
            egui::Panel::left("tools")
                .resizable(false)
                .exact_size(54.0)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(6, 8)))
                .show(ui, |ui| self.toolbar(ui));
            egui::Panel::right("side")
                .default_size(292.0)
                .size_range(250.0..=480.0)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(10, 8)))
                .show(ui, |ui| self.side_panel(ui));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas_area(ui));
        self.dialogs(&ctx);
        self.pen_cursor(&ctx);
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
        let on_canvas = self.canvas_rect.get().contains(c);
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
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 6.0, ACCENT);
            ui.label(egui::RichText::new("Fude").strong().size(14.0));
            ui.add_space(6.0);
            egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
        });
    }

    fn item(&mut self, ui: &mut Ui, label: &str, keys: &str, a: Action) {
        if ui.add(egui::Button::new(label).shortcut_text(keys)).clicked() {
            self.actions.push(a);
            ui.close();
        }
    }

    fn menus(&mut self, ui: &mut Ui) {
        ui.menu_button("File", |ui| {
            self.item(ui, "New...", "Ctrl+N", Action::New);
            self.item(ui, "Open...", "Ctrl+O", Action::Open);
            self.item(ui, "Save", "Ctrl+S", Action::Save);
            self.item(ui, "Save as...", "Ctrl+Shift+S", Action::SaveAs);
            ui.separator();
            self.item(ui, "Place image as layer...", "", Action::PlaceImage);
            ui.separator();
            self.item(ui, "Export PNG...", "Ctrl+Shift+E", Action::ExportPng);
            self.item(ui, "Export JPEG...", "", Action::ExportJpeg);
            self.item(ui, "Export Photoshop PSD...", "", Action::ExportPsd);
            ui.separator();
            self.item(ui, "Quit", "Alt+F4", Action::Quit);
        });
        ui.menu_button("Edit", |ui| {
            let u = self.canvas.undo.last().map(|e| format!("Undo {}", e.label)).unwrap_or_else(|| "Undo".into());
            let r = self.canvas.redo.last().map(|e| format!("Redo {}", e.label)).unwrap_or_else(|| "Redo".into());
            self.item(ui, &u, "Ctrl+Z", Action::Undo);
            self.item(ui, &r, "Ctrl+Shift+Z", Action::Redo);
            ui.separator();
            self.item(ui, "Fill with colour", "Alt+Del", Action::FillFg);
            self.item(ui, "Clear", "Del", Action::ClearLayer);
        });
        ui.menu_button("Image", |ui| {
            self.item(ui, "Hue / Saturation...", "Ctrl+U", Action::Filter(FilterKind::HueSat));
            self.item(ui, "Brightness / Contrast...", "", Action::Filter(FilterKind::BrightContrast));
            self.item(ui, "Posterize...", "", Action::Filter(FilterKind::Posterize));
            self.item(ui, "Invert", "Ctrl+I", Action::Invert);
            self.item(ui, "Desaturate", "", Action::Desaturate);
            ui.separator();
            self.item(ui, "Gaussian blur...", "", Action::Filter(FilterKind::Blur));
            self.item(ui, "Sharpen...", "", Action::Filter(FilterKind::Sharpen));
            ui.separator();
            self.item(ui, "Flip layer horizontally", "", Action::FlipLayerH);
            self.item(ui, "Flip layer vertically", "", Action::FlipLayerV);
        });
        ui.menu_button("Layer", |ui| {
            self.item(ui, "New layer", "Ctrl+Shift+N", Action::NewLayer);
            self.item(ui, "Duplicate", "Ctrl+J", Action::DuplicateLayer);
            self.item(ui, "Delete", "", Action::DeleteLayer);
            self.item(ui, "Merge down", "Ctrl+E", Action::MergeDown);
        });
        ui.menu_button("Select", |ui| {
            self.item(ui, "All", "Ctrl+A", Action::SelectAll);
            self.item(ui, "Deselect", "Ctrl+D", Action::Deselect);
            self.item(ui, "Invert selection", "Ctrl+Shift+I", Action::InvertSel);
        });
        ui.menu_button("View", |ui| {
            self.item(ui, "Fit to window", "Ctrl+0", Action::Fit);
            self.item(ui, "Actual pixels", "Ctrl+1", Action::ActualSize);
            self.item(ui, "Zoom in", "Ctrl++", Action::ZoomIn);
            self.item(ui, "Zoom out", "Ctrl+-", Action::ZoomOut);
            ui.separator();
            self.item(ui, "Reset rotation", "Shift+R", Action::ResetRotation);
            self.item(ui, "Mirror view", "F", Action::FlipView);
            ui.separator();
            ui.checkbox(&mut self.sym_x, "Symmetry: left / right");
            ui.checkbox(&mut self.sym_y, "Symmetry: top / bottom");
            ui.separator();
            self.item(ui, "Hide panels", "Tab", Action::ToggleUi);
        });
        ui.menu_button("Help", |ui| {
            if ui.button("Shortcuts and tablet setup").clicked() {
                self.dialog = Dialog::Shortcuts;
                ui.close();
            }
        });
    }

    fn tool_options(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = 96.0;
        match self.tool {
            Tool::Brush | Tool::Eraser => {
                let name = self.current_brush().name.clone();
                ui.label(egui::RichText::new(name).color(TEXT_DIM));
                let b = self.current_brush_mut();
                ui.add_space(6.0);
                ui.label("Size");
                ui.add(egui::Slider::new(&mut b.size, 1.0..=1000.0).logarithmic(true).max_decimals(0).suffix(" px"));
                ui.label("Opacity");
                pct_slider(ui, &mut b.opacity, "");
                ui.label("Flow");
                pct_slider(ui, &mut b.flow, "");
                ui.label("Hardness");
                pct_slider(ui, &mut b.hardness, "");
                ui.label("Stabilizer");
                pct_slider(ui, &mut b.smoothing, "");
                ui.toggle_value(&mut self.sym_x, "Mirror X").on_hover_text("Symmetry around the vertical centre line");
            }
            Tool::Fill => {
                let mut t = self.fill_tolerance as f32;
                ui.label("Tolerance");
                ui.add(egui::Slider::new(&mut t, 0.0..=255.0).max_decimals(0));
                self.fill_tolerance = t as u8;
                ui.label("Grow");
                ui.add(egui::Slider::new(&mut self.fill_expand, 0..=8).suffix(" px"));
                ui.checkbox(&mut self.fill_merged, "Sample all layers");
            }
            Tool::Picker => {
                ui.checkbox(&mut self.pick_merged, "Sample all layers");
            }
            Tool::RectSel | Tool::EllipseSel | Tool::Lasso => {
                for (m, l) in [(SelMode::Replace, "New"), (SelMode::Add, "Add"), (SelMode::Subtract, "Subtract"), (SelMode::Intersect, "Intersect")] {
                    ui.selectable_value(&mut self.sel_mode, m, l);
                }
                ui.label(egui::RichText::new("Shift adds, Alt subtracts").color(TEXT_DIM));
            }
            Tool::Move => {
                ui.label(egui::RichText::new("Drag to move the active layer").color(TEXT_DIM));
            }
            Tool::Hand | Tool::Zoom | Tool::Rotate => {
                ui.label(egui::RichText::new("Wheel zooms, Space pans, R + drag rotates").color(TEXT_DIM));
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            for (i, (tool, name, keys)) in TOOLS.iter().enumerate() {
                if i == 4 || i == 5 || i == 8 {
                    ui.add_space(4.0);
                    let r = ui.available_rect_before_wrap();
                    ui.painter().hline(r.x_range().shrink(6.0), r.top(), Stroke::new(1.0, LINE));
                    ui.add_space(5.0);
                }
                let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 38.0), Sense::click());
                let selected = self.tool == *tool;
                let bg = if selected {
                    ACCENT.linear_multiply(0.85)
                } else if resp.hovered() {
                    Color32::from_rgb(52, 54, 61)
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                let fg = if selected { Color32::WHITE } else { Color32::from_rgb(200, 202, 210) };
                draw_icon(ui.painter(), rect.shrink(9.0), *tool, fg);
                if resp.clicked() {
                    self.tool = *tool;
                }
                resp.on_hover_text(format!("{name}   {keys}"));
            }
            ui.add_space(12.0);
            // Foreground / background colours.
            let (rect, resp) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::click());
            let bg_r = Rect::from_min_size(rect.min + vec2(16.0, 16.0), vec2(24.0, 24.0));
            let fg_r = Rect::from_min_size(rect.min + vec2(2.0, 2.0), vec2(24.0, 24.0));
            let p = ui.painter();
            p.rect_filled(bg_r, CornerRadius::same(5), c32(self.bg));
            p.rect_stroke(bg_r, CornerRadius::same(5), Stroke::new(1.5, PANEL_DARK), StrokeKind::Outside);
            p.rect_filled(fg_r, CornerRadius::same(5), c32(self.color));
            p.rect_stroke(fg_r, CornerRadius::same(5), Stroke::new(1.5, PANEL_DARK), StrokeKind::Outside);
            if resp.clicked() {
                std::mem::swap(&mut self.color, &mut self.bg);
                let c = self.color;
                self.set_color(c);
            }
            resp.on_hover_text("Swap colours   X\nReset   D");
        });
    }

    fn side_panel(&mut self, ui: &mut Ui) {
        let total = ui.available_height();
        let top_h = (total * 0.6).max(260.0);
        egui::ScrollArea::vertical().id_salt("side-top").max_height(top_h).auto_shrink([false, true]).show(ui, |ui| {
            section(ui, "Colour");
            self.color_panel(ui);
            ui.add_space(6.0);
            section(ui, if self.tool == Tool::Eraser { "Erasers" } else { "Brushes" });
            self.brush_panel(ui);
            ui.add_space(4.0);
            egui::CollapsingHeader::new("Brush settings").default_open(false).show(ui, |ui| self.brush_settings(ui));
            egui::CollapsingHeader::new("Pen and pressure").default_open(false).show(ui, |ui| self.pen_panel(ui));
        });
        ui.add_space(4.0);
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, LINE));
        ui.add_space(6.0);
        section(ui, "Layers");
        self.layers_panel(ui);
    }

    fn color_panel(&mut self, ui: &mut Ui) {
        let size = ui.available_width().min(212.0);
        ui.vertical_centered(|ui| {
            if color_wheel(ui, &mut self.hsv, size, &mut self.ui.wheel_zone) {
                self.color = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
            }
        });
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(36.0, 22.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(5), c32(self.color));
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
            ui.label(egui::RichText::new(format!("H{:.0} S{:.0} V{:.0}", self.hsv[0] * 360.0, hsv[1] * 100.0, hsv[2] * 100.0)).color(TEXT_DIM).size(11.0));
        });
        ui.add_space(2.0);
        // Recent colours
        let cell = 18.0;
        let cols = ((ui.available_width() + 3.0) / (cell + 3.0)).floor().max(1.0) as usize;
        let mut pick = None;
        for row in self.recent.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for c in row {
                    let (r, resp) = ui.allocate_exact_size(vec2(cell, cell), Sense::click());
                    ui.painter().rect_filled(r, CornerRadius::same(4), c32(*c));
                    if resp.hovered() {
                        ui.painter().rect_stroke(r, CornerRadius::same(4), Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
                    }
                    if resp.clicked() {
                        pick = Some(*c);
                    }
                }
            });
        }
        if let Some(c) = pick {
            self.set_color(c);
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
                    let bg = if i == sel {
                        Color32::from_rgb(58, 46, 44)
                    } else if resp.hovered() {
                        Color32::from_rgb(46, 48, 54)
                    } else {
                        Color32::from_rgb(38, 39, 44)
                    };
                    let p = ui.painter();
                    p.rect_filled(r, CornerRadius::same(7), bg);
                    if i == sel {
                        p.rect_stroke(r, CornerRadius::same(7), Stroke::new(1.0, ACCENT), StrokeKind::Inside);
                    }
                    brush_preview(p, Rect::from_min_max(r.min + vec2(8.0, 5.0), pos2(r.max.x - 8.0, r.min.y + 26.0)), b);
                    p.text(pos2(r.min.x + 8.0, r.max.y - 5.0), Align2::LEFT_BOTTOM, &b.name, FontId::proportional(11.0), Color32::from_rgb(210, 212, 220));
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
            ui.label("Opacity");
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
            ui.label("Paper grain");
            pct_slider(ui, &mut b.grain, "");
            ui.end_row();
            ui.label("Grain scale");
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
        });
        ui.horizontal(|ui| {
            if ui.button("Reset brush").clicked() {
                if eraser {
                    self.eraser = crate::brush::eraser_presets()[self.eraser_idx].clone();
                } else {
                    self.brush = crate::brush::presets()[self.brush_idx].clone();
                }
            }
            if ui.button("Store as preset").on_hover_text("Replace the selected preset with these settings for this session").clicked() {
                if eraser {
                    self.erasers[self.eraser_idx] = self.eraser.clone();
                } else {
                    self.brushes[self.brush_idx] = self.brush.clone();
                }
            }
        });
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
        ui.label(egui::RichText::new("Drag the two handles. Light touch on the left, full pressure on the right.").color(TEXT_DIM).size(11.0));
        ui.horizontal(|ui| {
            ui.label("Pen button");
            egui::ComboBox::from_id_salt("barrel")
                .selected_text(match self.barrel {
                    BarrelAction::Pan => "Pan",
                    BarrelAction::Picker => "Eyedropper",
                    BarrelAction::Eraser => "Eraser",
                    BarrelAction::Rotate => "Rotate view",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.barrel, BarrelAction::Pan, "Pan");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Picker, "Eyedropper");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Eraser, "Eraser");
                    ui.selectable_value(&mut self.barrel, BarrelAction::Rotate, "Rotate view");
                });
        });
        ui.add_space(4.0);
        let mut lefty = self.lefty;
        if ui
            .checkbox(&mut lefty, "Tablet turned 180° (left-handed)")
            .on_hover_text("Express keys on the right. Leave this off if the GAOMON driver already rotates the work area by 180°, otherwise it flips twice.")
            .changed()
        {
            self.set_lefty(lefty);
        }
        if self.lefty {
            ui.label(egui::RichText::new("Fude flips pen position and tilt. Best results with the tablet mapped to the screen Fude runs on. For every other app, set Rotate 180° in the GAOMON driver instead.").color(TEXT_DIM).size(11.0));
        }
        let (txt, col) = if crate::pen::seen() {
            ("Windows Ink pen detected", Color32::from_rgb(120, 200, 140))
        } else {
            ("No pen input yet. Enable Windows Ink in the GAOMON driver.", TEXT_DIM)
        };
        ui.label(egui::RichText::new(txt).color(col).size(11.0));
    }

    fn layers_panel(&mut self, ui: &mut Ui) {
        // Properties of the active layer
        let active = self.canvas.active;
        if let Some(l) = self.canvas.layers.get(active) {
            let id = l.id;
            let snapshot = (l.name.clone(), l.opacity, l.blend, l.visible, l.lock_alpha);
            let mut blend = l.blend;
            let mut opacity = l.opacity;
            let mut lock = l.lock_alpha;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("blend").width(112.0).selected_text(BLEND_NAMES[blend as usize]).show_ui(ui, |ui| {
                    for (i, n) in BLEND_NAMES.iter().enumerate() {
                        ui.selectable_value(&mut blend, i as u32, *n);
                    }
                });
                // Leave room for the value box so the panel does not grow every frame.
                ui.spacing_mut().slider_width = (ui.available_width() - 64.0).max(40.0);
                let r = ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                if r.changed() && self.ui.props_before.is_none() {
                    self.ui.props_before = Some((id, snapshot.clone()));
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut lock, "Lock transparency").on_hover_text("Paint only where the layer already has pixels");
            });
            if blend != snapshot.2 || lock != snapshot.4 {
                self.canvas.record_props(id, snapshot.clone());
            }
            // One history step per opacity drag, written once the pointer is released.
            if self.ui.props_before.is_some() && !ui.input(|i| i.pointer.any_down()) {
                if let Some((bid, before)) = self.ui.props_before.take() {
                    if bid == id && before.1 != opacity {
                        self.canvas.record_props(id, before);
                    }
                }
            }
            let l = &mut self.canvas.layers[active];
            if l.opacity != opacity || l.blend != blend || l.lock_alpha != lock {
                l.opacity = opacity;
                l.blend = blend;
                l.lock_alpha = lock;
                self.canvas.mark_all_dirty();
            }
        }

        // Buttons
        ui.horizontal(|ui| {
            let b = |ui: &mut Ui, t: &str, tip: &str| ui.add(egui::Button::new(t).min_size(vec2(28.0, 24.0))).on_hover_text(tip).clicked();
            if b(ui, "+", "New layer  Ctrl+Shift+N") {
                self.actions.push(Action::NewLayer);
            }
            if b(ui, "Dup", "Duplicate  Ctrl+J") {
                self.actions.push(Action::DuplicateLayer);
            }
            if b(ui, "Merge", "Merge down  Ctrl+E") {
                self.actions.push(Action::MergeDown);
            }
            if b(ui, "Up", "Move layer up") {
                let i = self.canvas.active;
                self.canvas.move_layer(i, (i + 1).min(self.canvas.layers.len() - 1));
            }
            if b(ui, "Down", "Move layer down") {
                let i = self.canvas.active;
                self.canvas.move_layer(i, i.saturating_sub(1));
            }
            if b(ui, "Del", "Delete layer") {
                self.actions.push(Action::DeleteLayer);
            }
        });
        ui.add_space(4.0);

        let mut rows: Vec<(usize, Rect)> = Vec::new();
        let mut dropped: Option<(usize, Pos2)> = None;
        egui::ScrollArea::vertical().id_salt("layers").auto_shrink([false, false]).show(ui, |ui| {
            let n = self.canvas.layers.len();
            for i in (0..n).rev() {
                let (id, name, visible, opacity, blend, lock) = {
                    let l = &self.canvas.layers[i];
                    (l.id, l.name.clone(), l.visible, l.opacity, l.blend, l.lock_alpha)
                };
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 52.0), Sense::click_and_drag());
                rows.push((i, rect));
                let selected = i == self.canvas.active;
                let p = ui.painter().clone();
                let bg = if selected {
                    Color32::from_rgb(60, 47, 45)
                } else if resp.hovered() {
                    Color32::from_rgb(42, 44, 50)
                } else {
                    Color32::from_rgb(35, 36, 41)
                };
                p.rect_filled(rect.shrink2(vec2(0.0, 1.0)), CornerRadius::same(6), bg);
                if selected {
                    p.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(3.0, 40.0)), CornerRadius::same(2), ACCENT);
                }
                // Eye
                let eye = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(24.0, 24.0));
                let eye_resp = ui.interact(eye, ui.scope_id().with(("eye", id)), Sense::click());
                draw_eye(&p, eye, visible, if eye_resp.hovered() { Color32::WHITE } else { TEXT_DIM });
                if eye_resp.clicked() {
                    self.canvas.layers[i].visible = !visible;
                    self.canvas.mark_all_dirty();
                }
                // Thumbnail
                let th = Rect::from_min_size(pos2(rect.min.x + 34.0, rect.min.y + 4.0), vec2(64.0, 44.0));
                p.rect_filled(th, CornerRadius::same(3), PANEL_DARK);
                if let Some(t) = self.thumbs.get(&id) {
                    p.image(t.id, th, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                p.rect_stroke(th, CornerRadius::same(3), Stroke::new(1.0, LINE), StrokeKind::Outside);
                // Name or rename field
                let text_x = th.max.x + 10.0;
                let renaming = matches!(&self.ui.rename, Some((rid, _)) if *rid == id);
                if renaming {
                    let tr = Rect::from_min_size(pos2(text_x, rect.min.y + 8.0), vec2(rect.max.x - text_x - 6.0, 22.0));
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
                                let before = (name.clone(), opacity, blend, visible, lock);
                                self.canvas.layers[i].name = buf;
                                self.canvas.record_props(id, before);
                            }
                        }
                    }
                } else {
                    p.text(pos2(text_x, rect.min.y + 12.0), Align2::LEFT_TOP, &name, FontId::proportional(13.0), Color32::from_rgb(225, 227, 233));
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
                    if !info.is_empty() {
                        p.text(pos2(text_x, rect.min.y + 30.0), Align2::LEFT_TOP, info.join("  "), FontId::proportional(10.5), TEXT_DIM);
                    }
                }
                if resp.clicked() && !eye_resp.hovered() {
                    self.canvas.active = i;
                }
                if resp.double_clicked() {
                    self.ui.rename = Some((id, name.clone()));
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
                    ui.painter().rect_stroke(*r, CornerRadius::same(6), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
                }
                let _ = src;
            }
        }
        if let Some((src, pos)) = dropped {
            if let Some((dst, _)) = rows.iter().find(|(_, r)| r.contains(pos)) {
                self.canvas.move_layer(src, *dst);
            }
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let dim = |s: String| egui::RichText::new(s).color(TEXT_DIM).size(11.5);
            ui.label(dim(format!("{} x {}", self.canvas.w, self.canvas.h)));
            ui.separator();
            if ui.small_button("-").clicked() {
                self.actions.push(Action::ZoomOut);
            }
            ui.label(dim(format!("{:.0}%", self.view.zoom * 100.0)));
            if ui.small_button("+").clicked() {
                self.actions.push(Action::ZoomIn);
            }
            if ui.small_button("Fit").clicked() {
                self.actions.push(Action::Fit);
            }
            let deg = self.view.rot.to_degrees().rem_euclid(360.0);
            if deg > 0.05 && deg < 359.95 {
                ui.separator();
                ui.label(dim(format!("Rotated {deg:.0}°")));
                if ui.small_button("Reset").clicked() {
                    self.actions.push(Action::ResetRotation);
                }
            }
            if self.view.flip {
                ui.separator();
                ui.label(egui::RichText::new("Mirrored view").color(ACCENT).size(11.5));
            }
            if let Some(h) = self.cursor_px() {
                let d = self.view.screen_to_doc(h, self.doc_size());
                ui.separator();
                ui.label(dim(format!("{:.0}, {:.0}", d[0], d[1])));
            }
            if let Some(p) = self.last_pen {
                ui.separator();
                let (r, _) = ui.allocate_exact_size(vec2(60.0, 8.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(3), LINE);
                let fill = Rect::from_min_size(r.min, vec2(r.width() * p.pressure, r.height()));
                ui.painter().rect_filled(fill, CornerRadius::same(3), ACCENT);
                ui.label(dim(format!("{:.0}%  tilt {:.0}/{:.0}", p.pressure * 100.0, p.tilt[0], p.tilt[1])));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(dim(self.gpu.adapter_name.clone()));
                let s = self.status_text().to_string();
                if !s.is_empty() {
                    ui.separator();
                    ui.label(egui::RichText::new(s).size(11.5));
                }
            });
        });
    }

    fn canvas_area(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        self.canvas_rect.set(rect);
        let resp = ui.allocate_rect(rect, Sense::hover());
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
        let guide = Stroke::new(1.0, ACCENT.linear_multiply(0.6));
        if self.sym_x {
            painter.extend(Shape::dashed_line(&[to([doc[0] * 0.5, 0.0]), to([doc[0] * 0.5, doc[1]])], guide, 6.0, 5.0));
        }
        if self.sym_y {
            painter.extend(Shape::dashed_line(&[to([0.0, doc[1] * 0.5]), to([doc[0], doc[1] * 0.5])], guide, 6.0, 5.0));
        }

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

        // Brush outline
        let over_canvas = hover.is_some() || self.stroking();
        if over_canvas && matches!(self.tool, Tool::Brush | Tool::Eraser) && !self.dragging_view() {
            if let Some(c) = self.cursor_px() {
                let r = self.current_brush().size * 0.5 * self.view.zoom / ppp;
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
                Tool::Hand => CursorIcon::Grab,
                Tool::Zoom => CursorIcon::ZoomIn,
                Tool::Move => CursorIcon::Move,
                Tool::Rotate => CursorIcon::Alias,
                _ => CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        let _ = resp;
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let mut d = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut keep = true;
        match &mut d {
            Dialog::None => {}
            Dialog::NewDoc { w, h, bg } => {
                egui::Modal::new(egui::Id::unique("newdoc")).show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.heading("New canvas");
                    ui.add_space(6.0);
                    egui::ComboBox::from_label("Preset").selected_text("Choose a size").width(200.0).show_ui(ui, |ui| {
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
                    ui.horizontal(|ui| {
                        ui.label("Width");
                        ui.add(egui::DragValue::new(w).range(16..=16384).suffix(" px"));
                        ui.label("Height");
                        ui.add(egui::DragValue::new(h).range(16..=16384).suffix(" px"));
                        if ui.small_button("Swap").clicked() {
                            std::mem::swap(w, h);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Background");
                        for (i, n) in ["White", "Warm paper", "Transparent", "Dark"].iter().enumerate() {
                            ui.selectable_value(bg, i, *n);
                        }
                    });
                    let mb = (*w as u64 * *h as u64 * 4) / (1024 * 1024);
                    ui.label(egui::RichText::new(format!("About {mb} MB of video memory per layer")).color(TEXT_DIM).size(11.0));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Create").clicked() {
                            let col = match *bg {
                                0 => Some([1.0, 1.0, 1.0]),
                                1 => Some([0.97, 0.95, 0.9]),
                                3 => Some([0.12, 0.12, 0.14]),
                                _ => None,
                            };
                            self.new_document(*w, *h, col);
                            keep = false;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Filter { kind, a, b, c } => {
                let title = match kind {
                    FilterKind::HueSat => "Hue / Saturation",
                    FilterKind::BrightContrast => "Brightness / Contrast",
                    FilterKind::Blur => "Gaussian blur",
                    FilterKind::Posterize => "Posterize",
                    FilterKind::Sharpen => "Sharpen",
                };
                let mut changed = false;
                let mut apply = false;
                let mut cancel = false;
                egui::Window::new(title)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_TOP, [0.0, 70.0])
                    .show(ctx, |ui| {
                        ui.spacing_mut().slider_width = 220.0;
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
                        }
                        if self.canvas.sel.is_some() {
                            ui.label(egui::RichText::new("Applies inside the selection").color(TEXT_DIM).size(11.0));
                        }
                        ui.horizontal(|ui| {
                            apply = ui.button("Apply").clicked();
                            cancel = ui.button("Cancel").clicked();
                        });
                    });
                let label = title;
                if apply {
                    self.canvas.apply_preview(&mut self.gpu, match label {
                        "Hue / Saturation" => "Hue / Saturation",
                        "Brightness / Contrast" => "Brightness / Contrast",
                        "Gaussian blur" => "Gaussian blur",
                        "Posterize" => "Posterize",
                        _ => "Sharpen",
                    });
                    keep = false;
                } else if cancel {
                    self.canvas.cancel_preview();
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
                egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.heading(format!("Save changes to \"{name}\"?"));
                    ui.label("Your changes will be lost if you do not save them.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            keep = false;
                            if self.save_blocking() {
                                self.after_confirm(after);
                            }
                        }
                        if ui.button("Don't save").clicked() {
                            keep = false;
                            self.saved_revision = self.canvas.revision;
                            self.after_confirm(after);
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                });
            }
            Dialog::Recovery => {
                egui::Modal::new(egui::Id::unique("recovery")).show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.heading("Unsaved work found");
                    ui.label("Fude closed with unsaved changes last time. Restore them?");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Restore").clicked() {
                            self.actions.push(Action::RestoreRecovery);
                        }
                        if ui.button("Discard").clicked() {
                            self.actions.push(Action::DiscardRecovery);
                        }
                    });
                });
            }
            Dialog::Shortcuts => {
                let mut open = true;
                egui::Window::new("Shortcuts and tablet setup").open(&mut open).collapsible(false).default_width(460.0).show(ctx, |ui| {
                    egui::Grid::new("keys").num_columns(2).spacing([24.0, 3.0]).striped(true).show(ui, |ui| {
                        for (k, v) in [
                            ("B / E / G / I", "Brush, eraser, fill, eyedropper"),
                            ("V / M / L / H / Z", "Move, select, lasso, hand, zoom"),
                            ("[  ]", "Brush size"),
                            ("Shift + [  ]", "Hardness"),
                            ("1 ... 9, 0", "Opacity 10% ... 90%, 100%"),
                            ("Space + drag", "Pan"),
                            ("R + drag / Shift+R", "Rotate view / reset"),
                            ("F", "Mirror the view to check proportions"),
                            ("Alt + click", "Pick colour"),
                            ("Shift + click", "Straight line from the last stroke"),
                            ("X / D", "Swap / reset colours"),
                            ("Ctrl+Z / Ctrl+Shift+Z", "Undo / redo"),
                            ("Ctrl+Shift+N, Ctrl+J, Ctrl+E", "New, duplicate, merge layer"),
                            ("Ctrl+A / D / Shift+I", "Select all / none / invert"),
                            ("Del / Alt+Del", "Clear / fill selection"),
                            ("Ctrl+0 / Ctrl+1", "Fit / 100%"),
                            ("Tab", "Hide panels"),
                            ("Right mouse / middle", "Eyedropper / pan"),
                        ] {
                            ui.label(egui::RichText::new(k).strong());
                            ui.label(v);
                            ui.end_row();
                        }
                    });
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("GAOMON M10K").strong());
                    ui.label("In the GAOMON driver, keep \"Windows Ink\" switched on: Fude reads pressure and tilt through it. Map the 8 express keys to keystrokes, for example Ctrl+Z, [, ], B, E, Space, Alt and Tab. The lower pen button can stay on its default; choose what it does under Pen and pressure.");
                    ui.add_space(4.0);
                    ui.label("Left-handed with the keys on the right: the system-wide way is the GAOMON driver, Work Area, Rotate 180°. If you do that, leave Fude's \"Tablet turned 180°\" switch off. The switch is for when the driver stays unrotated: then Fude flips the pen by itself, inside Fude only.");
                });
                if !open {
                    keep = false;
                }
            }
        }
        if keep && matches!(self.dialog, Dialog::None) {
            self.dialog = d;
        }
    }

    fn after_confirm(&mut self, after: After) {
        match after {
            After::Quit => self.exit = true,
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
        match crate::io::save_fude(&path, &doc) {
            Ok(()) => {
                self.saved_revision = self.canvas.revision;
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

fn pct_slider(ui: &mut Ui, v: &mut f32, text: &str) -> egui::Response {
    ui.add(egui::Slider::new(v, 0.0..=1.0).text(text).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| {
        s.trim().trim_end_matches('%').parse::<f64>().ok().map(|v| v / 100.0)
    }))
}

fn brush_preview(p: &egui::Painter, r: Rect, b: &crate::brush::Brush) {
    let n = 48;
    let max_r = (r.height() * 0.45).min(2.0 + b.size.sqrt() * 1.2);
    let soft = 1.0 - b.hardness;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let pr = (t * std::f32::consts::PI).sin();
        let x = r.min.x + t * r.width();
        let y = r.center().y + (t * std::f32::consts::TAU).sin() * r.height() * 0.22;
        let rad = (max_r * (1.0 - b.size_pressure * (1.0 - pr)) * b.roundness.max(0.3)).max(0.6);
        let a = (b.opacity * (b.flow * (1.0 - b.flow_pressure * (1.0 - pr))).max(0.15) * (1.0 - soft * 0.5)).clamp(0.08, 1.0);
        let c = Color32::from_rgba_unmultiplied(232, 228, 220, (a * 200.0) as u8);
        p.circle_filled(pos2(x, y), rad, c);
    }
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

/// Simple line icons for the toolbar, drawn in a 22x22 box.
fn draw_icon(p: &egui::Painter, r: Rect, tool: Tool, col: Color32) {
    let s = Stroke::new(1.6, col);
    let at = |x: f32, y: f32| pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    match tool {
        Tool::Brush => {
            p.line_segment([at(0.95, 0.05), at(0.42, 0.58)], Stroke::new(2.2, col));
            let tip = vec![at(0.42, 0.5), at(0.5, 0.58), at(0.32, 0.86), at(0.05, 0.95), at(0.16, 0.68)];
            p.add(Shape::convex_polygon(tip, col, Stroke::NONE));
        }
        Tool::Eraser => {
            let body = vec![at(0.55, 0.1), at(0.92, 0.47), at(0.48, 0.91), at(0.11, 0.54)];
            p.add(Shape::closed_line(body, s));
            let half = vec![at(0.3, 0.35), at(0.67, 0.72), at(0.48, 0.91), at(0.11, 0.54)];
            p.add(Shape::convex_polygon(half, col, Stroke::NONE));
            p.line_segment([at(0.45, 0.95), at(0.95, 0.95)], s);
        }
        Tool::Fill => {
            let b = vec![at(0.45, 0.08), at(0.85, 0.48), at(0.5, 0.83), at(0.1, 0.43)];
            p.add(Shape::closed_line(b, s));
            p.line_segment([at(0.1, 0.43), at(0.85, 0.48)], s);
            p.circle_filled(at(0.88, 0.82), r.width() * 0.09, col);
        }
        Tool::Picker => {
            p.line_segment([at(0.12, 0.88), at(0.62, 0.38)], Stroke::new(2.0, col));
            p.circle_filled(at(0.74, 0.26), r.width() * 0.18, col);
            p.line_segment([at(0.52, 0.28), at(0.72, 0.48)], Stroke::new(2.4, col));
        }
        Tool::Move => {
            p.line_segment([at(0.5, 0.05), at(0.5, 0.95)], s);
            p.line_segment([at(0.05, 0.5), at(0.95, 0.5)], s);
            for (a, b1, b2) in [
                ((0.5, 0.05), (0.38, 0.18), (0.62, 0.18)),
                ((0.5, 0.95), (0.38, 0.82), (0.62, 0.82)),
                ((0.05, 0.5), (0.18, 0.38), (0.18, 0.62)),
                ((0.95, 0.5), (0.82, 0.38), (0.82, 0.62)),
            ] {
                p.line_segment([at(a.0, a.1), at(b1.0, b1.1)], s);
                p.line_segment([at(a.0, a.1), at(b2.0, b2.1)], s);
            }
        }
        Tool::RectSel => {
            let pts = vec![at(0.08, 0.15), at(0.92, 0.15), at(0.92, 0.85), at(0.08, 0.85), at(0.08, 0.15)];
            p.extend(Shape::dashed_line(&pts, s, 3.0, 2.5));
        }
        Tool::EllipseSel => {
            let pts: Vec<Pos2> = (0..=32).map(|i| {
                let t = i as f32 / 32.0 * std::f32::consts::TAU;
                at(0.5 + 0.45 * t.cos(), 0.5 + 0.36 * t.sin())
            }).collect();
            p.extend(Shape::dashed_line(&pts, s, 3.0, 2.5));
        }
        Tool::Lasso => {
            let pts: Vec<Pos2> = (0..=28).map(|i| {
                let t = i as f32 / 28.0 * std::f32::consts::TAU;
                at(0.52 + 0.4 * t.cos(), 0.4 + 0.28 * t.sin() + 0.04 * (3.0 * t).sin())
            }).collect();
            p.add(Shape::line(pts, s));
            p.add(Shape::line(vec![at(0.2, 0.6), at(0.18, 0.8), at(0.3, 0.95)], s));
        }
        Tool::Hand => {
            let palm = Rect::from_min_max(at(0.2, 0.45), at(0.8, 0.95));
            p.rect_stroke(palm, CornerRadius::same(4), s, StrokeKind::Middle);
            for (i, h) in [0.2, 0.08, 0.12, 0.25].iter().enumerate() {
                let x = 0.27 + i as f32 * 0.155;
                p.line_segment([at(x, 0.48), at(x, *h)], s);
            }
            p.line_segment([at(0.2, 0.62), at(0.04, 0.42)], s);
        }
        Tool::Zoom | Tool::Rotate => {
            p.circle_stroke(at(0.42, 0.42), r.width() * 0.32, s);
            p.line_segment([at(0.66, 0.66), at(0.95, 0.95)], Stroke::new(2.4, col));
            p.line_segment([at(0.28, 0.42), at(0.56, 0.42)], s);
            p.line_segment([at(0.42, 0.28), at(0.42, 0.56)], s);
        }
    }
}

/// HSV wheel: hue ring around a saturation / value square.
fn color_wheel(ui: &mut Ui, hsv: &mut [f32; 3], size: f32, zone: &mut u8) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
    let c = rect.center();
    let r_out = size * 0.5 - 2.0;
    let r_in = r_out * 0.82;
    let half = r_in * 0.68;
    let sq = Rect::from_center_size(c, vec2(half * 2.0, half * 2.0));
    let p = ui.painter_at(rect);

    let mut mesh = egui::Mesh::default();
    let n = 120;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let a = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let col = c32(hsv_to_rgb(t, 1.0, 1.0));
        let (s, co) = a.sin_cos();
        mesh.colored_vertex(pos2(c.x + co * r_in, c.y + s * r_in), col);
        mesh.colored_vertex(pos2(c.x + co * r_out, c.y + s * r_out), col);
        if i > 0 {
            let b = (i * 2) as u32;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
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
    p.circle_stroke(hm, (r_out - r_in) * 0.42, Stroke::new(2.0, Color32::WHITE));
    p.circle_stroke(hm, (r_out - r_in) * 0.42 + 1.5, Stroke::new(1.0, Color32::BLACK));
    let sm = pos2(sq.min.x + hsv[1] * sq.width(), sq.min.y + (1.0 - hsv[2]) * sq.height());
    p.circle_stroke(sm, 6.0, Stroke::new(2.0, Color32::WHITE));
    p.circle_stroke(sm, 7.5, Stroke::new(1.0, Color32::BLACK));
    changed
}

fn curve_editor(ui: &mut Ui, curve: &mut PressureCurve, live: Option<f32>) -> bool {
    let size = 140.0;
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter_at(rect.expand(6.0));
    p.rect_filled(rect, CornerRadius::same(6), PANEL_DARK);
    for i in 1..4 {
        let f = i as f32 / 4.0;
        p.vline(rect.min.x + f * size, rect.y_range(), Stroke::new(1.0, LINE));
        p.hline(rect.x_range(), rect.min.y + f * size, Stroke::new(1.0, LINE));
    }
    let to = |q: [f32; 2]| pos2(rect.min.x + q[0] * size, rect.max.y - q[1] * size);
    let from = |q: Pos2| [((q.x - rect.min.x) / size).clamp(0.0, 1.0), ((rect.max.y - q.y) / size).clamp(0.0, 1.0)];
    let pts: Vec<Pos2> = (0..=48).map(|i| to(curve.point(i as f32 / 48.0))).collect();
    p.line_segment([to([0.0, 0.0]), to(curve.p1)], Stroke::new(1.0, TEXT_DIM));
    p.line_segment([to([1.0, 1.0]), to(curve.p2)], Stroke::new(1.0, TEXT_DIM));
    p.add(Shape::line(pts, Stroke::new(2.0, ACCENT)));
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
