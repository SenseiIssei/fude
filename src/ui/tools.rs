//! The tool bar and the options of the current tool.

use egui::{Color32, CornerRadius, pos2, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App, Tool, TOOLS};
use crate::raster::SelMode;
use crate::theme::{self, Icon, th, Tip};
use super::{AREA_OPTIONS, AREA_TOOLS, c32, key_event, TOOL_W};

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

pub(crate) fn pct_slider(ui: &mut Ui, v: &mut f32, text: &str) -> egui::Response {
    ui.add(egui::Slider::new(v, 0.0..=1.0).text(text).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| {
        s.trim().trim_end_matches('%').parse::<f64>().ok().map(|v| v / 100.0)
    }))
}

/// The name of a slider. In a wrapped row both go to the next line when they do not fit,
/// a slider alone would run off the edge.
fn slider_name(ui: &mut Ui, text: &str) {
    if ui.layout().main_wrap() && ui.available_size_before_wrap().x < ui.spacing().slider_width + 130.0 {
        ui.end_row();
    }
    ui.label(text);
}

impl App {
    /// The tool's options in one row. When the row does not fit (a narrow window or a
    /// large interface size) the sliders get shorter, down to 40 pt; only if that is still
    /// not enough does the row wrap. It settles within a few frames and then stays put.
    pub(super) fn options_bar(&mut self, ui: &mut Ui) {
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
                slider_name(ui, "Size");
                ui.add(egui::Slider::new(&mut b.size, 1.0..=1000.0).logarithmic(true).max_decimals(0).suffix(" px"));
                slider_name(ui, if b.smudge { "Strength" } else { "Opacity" });
                pct_slider(ui, &mut b.opacity, "");
                slider_name(ui, "Flow");
                pct_slider(ui, &mut b.flow, "");
                slider_name(ui, "Hardness");
                pct_slider(ui, &mut b.hardness, "");
                slider_name(ui, "Stabilizer");
                pct_slider(ui, &mut b.smoothing, "");
                slider_name(ui, "String");
                ui.add(egui::Slider::new(&mut self.string_len, 0.0..=crate::stabilizer::MAX_STRING).max_decimals(0).suffix(" pt"))
                    .tip("Pulled string: the brush only moves once the pen is this far away, so small wobbles never reach the paper. 0 turns it off");
                slider_name(ui, "Average");
                ui.add(egui::Slider::new(&mut self.average, 0..=crate::brush::MAX_AVERAGE).logarithmic(true).suffix(" pts"))
                    .tip("The brush goes to the average of this many pen points. It trails behind the pen and catches up when the pen rests. 0 turns it off");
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

    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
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
}
