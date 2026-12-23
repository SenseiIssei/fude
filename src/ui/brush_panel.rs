//! The brush list, the brush settings and the pen settings.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App, BarrelAction, Tool};
use crate::brush::{AngleMode, PressureCurve};
use crate::theme::{self, th, Tip};
use super::pct_slider;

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
pub(super) fn brush_dab(p: &egui::Painter, c: Pos2, max_r: f32, b: &crate::brush::Brush) {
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

impl App {
    pub(super) fn brush_panel(&mut self, ui: &mut Ui) {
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

    pub(super) fn brush_settings(&mut self, ui: &mut Ui) {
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
    pub(super) fn tablet_prefs(&mut self, ui: &mut Ui) {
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

    pub(super) fn pen_panel(&mut self, ui: &mut Ui) {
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
}
