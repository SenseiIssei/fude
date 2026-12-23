//! The dialogs with a live preview on the picture: levels, curves, filters and liquify.

use egui::{Align2, Color32, CornerRadius, Pos2, pos2, Rect, Sense, Shape, Stroke, Ui, vec2};

use crate::app::{App, FilterKind};
use crate::theme::{self, Btn, th, Tip};
use super::tool_dialog;

pub(super) fn draw_histogram(p: &egui::Painter, r: Rect, hist: &[u32]) {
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
pub(super) fn curves_editor(ui: &mut Ui, pts: &mut Vec<[f32; 2]>, ch: usize, drag: &mut Option<usize>, hist: &[u32]) -> bool {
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

impl App {
    /// The liquify window; its state lives in `App::liquify`.
    pub(super) fn liquify_dialog(&mut self, ctx: &egui::Context) -> bool {
        let mut keep = true;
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
        keep
    }

    /// Levels. `preview` asks for the picture to be worked out again.
    pub(super) fn levels_dialog(&mut self, ctx: &egui::Context, v: &mut [f32; 5], hist: &[u32], preview: &mut bool) -> bool {
        let mut keep = true;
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
            *preview = true;
        }
        keep
    }

    /// Colour balance or photo filter.
    pub(super) fn tint_dialog(&mut self, ctx: &egui::Context, a: &mut crate::adjust::Adjust, preview: &mut bool) -> bool {
        let mut keep = true;
        let hint = if self.canvas.sel.is_some() && self.adj_old.is_none() { "Applies inside the selection" } else { "" };
        let (b, changed) = crate::tint::window(ctx, a, self.color, hint);
        if b == Btn::Primary || b == Btn::Cancel {
            self.filter_done((b == Btn::Primary).then_some(a.name()));
            keep = false;
        } else if changed {
            *preview = true;
        }
        keep
    }

    /// Curves.
    pub(super) fn curves_dialog(&mut self, ctx: &egui::Context, pts: &mut [Vec<[f32; 2]>; 4], ch: &mut usize, drag: &mut Option<usize>, hist: &[u32], preview: &mut bool) -> bool {
        let mut keep = true;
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
            *preview = true;
        }
        keep
    }

    /// The filters with up to three sliders.
    pub(super) fn filter_dialog(&mut self, ctx: &egui::Context, kind: &mut FilterKind, [a, b, c]: [&mut f32; 3], preview: &mut bool) -> bool {
        let mut keep = true;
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
            *preview = true;
        }
        keep
    }
}
