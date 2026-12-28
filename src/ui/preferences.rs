//! The preferences window.

use egui::{Align2, Stroke, Ui, vec2};

use crate::app::{Action, App};
use crate::theme::{self, Btn, Icon, th, Tip};
use super::tool_dialog;

impl App {
    /// The preferences window. False closes it.
    pub(super) fn preferences_dialog(&mut self, ctx: &egui::Context, tab: &mut usize) -> bool {
        let mut keep = true;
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
                0 => save |= self.prefs_general(ctx, ui),
                1 => save |= self.prefs_canvas(ui),
                2 => save |= self.prefs_keys(ui),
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
        keep
    }

    /// The General tab. True when something is to be saved, as for the others.
    fn prefs_general(&mut self, ctx: &egui::Context, ui: &mut Ui) -> bool {
        let mut save = false;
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
        save
    }

    /// The Canvas tab.
    fn prefs_canvas(&mut self, ui: &mut Ui) -> bool {
        let mut save = false;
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
            ui.label("Quick shapes");
            save |= ui.checkbox(&mut self.quick_on, "Holding a stroke still at its end straightens it").tip("Into a line, arc, ellipse or rectangle that follows the pen until it lifts").changed();
            ui.end_row();
            ui.label("Touch");
            save |= ui.checkbox(&mut self.touch_on, "Fingers move, zoom and turn the view").tip("A tap with two fingers undoes, with three it redoes. Fingers do nothing while the pen is near").changed();
            ui.end_row();
        });
        theme::hint(ui, "Drag from a ruler onto the canvas to make a guide, drag it back to remove it.");
        save
    }

    /// The Shortcuts tab.
    fn prefs_keys(&mut self, ui: &mut Ui) -> bool {
        let mut save = false;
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
        save
    }
}
