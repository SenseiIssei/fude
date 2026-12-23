//! The start screen and the logo.

use std::path::PathBuf;

use egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, pos2, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App, Dialog, Tool};
use crate::theme::{self, Icon, th, Tip};
use super::{AREA_CANVAS, key_event, section};

pub struct HomeEntry {
    pub tex: Option<egui::TextureHandle>,
    pub age: String,
    pub exists: bool,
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

impl App {
    /// Start screen: new canvas, open, recent paintings with previews.
    pub(super) fn home_screen(&mut self, ui: &mut Ui) {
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
}
