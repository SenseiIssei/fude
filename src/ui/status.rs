//! The status bar.

use std::time::Duration;

use egui::{CornerRadius, Rect, Sense, Ui, vec2};

use crate::app::{Action, App, MAX_ZOOM, MIN_ZOOM, wrap_pi};
use crate::theme::{self, Icon, th, Tip};
use super::private_bytes;

impl App {
    pub(super) fn status_bar(&mut self, ui: &mut Ui) {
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
}
