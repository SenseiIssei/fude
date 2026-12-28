//! The layer style window and its commands: open, copy, paste, clear, show or hide, and
//! turn into pixels.

use egui::{Align2, Ui, vec2};

use crate::app::{Action, App, Dialog};
use crate::canvas::{BLEND_MENU, BLEND_NAMES};
use crate::style::{self, Fx, Style};
use crate::theme::{self, Btn, Tip};
use crate::ui::{c32, tool_dialog};

pub(crate) fn percent(ui: &mut Ui, v: &mut f32, text: &str) {
    ui.add(egui::Slider::new(v, 0.0..=1.0).text(text).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
}

/// Settings of one effect.
fn fx_settings(ui: &mut Ui, k: usize, f: &mut Fx, fg: [f32; 3]) {
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("style blend").width(120.0).height(640.0).selected_text(BLEND_NAMES[f.blend as usize]).show_ui(ui, |ui| {
            for (g, group) in BLEND_MENU.iter().enumerate() {
                if g > 0 {
                    ui.separator();
                }
                for &i in *group {
                    ui.selectable_value(&mut f.blend, i, BLEND_NAMES[i as usize]);
                }
            }
        });
        let c = c32(f.color);
        let mut rgb = [c.r(), c.g(), c.b()];
        if crate::theme::swatch_rim(ui.color_edit_button_srgb(&mut rgb)).tip("Colour of the effect").changed() {
            f.color = rgb.map(|v| v as f32 / 255.0);
        }
        if ui.small_button("Foreground").tip("Use the foreground colour").clicked() {
            f.color = fg;
        }
    });
    ui.spacing_mut().slider_width = 140.0;
    percent(ui, &mut f.opacity, "Opacity");
    if k == style::OVERLAY {
        return;
    }
    ui.add(egui::Slider::new(&mut f.size, 0.0..=style::MAX_SIZE).logarithmic(true).smallest_positive(1.0).text("Size px").max_decimals(0));
    if k == style::STROKE {
        ui.horizontal(|ui| {
            for (i, n) in style::POSITIONS.iter().enumerate() {
                ui.selectable_value(&mut f.pos, i as u8, *n);
            }
        });
        return;
    }
    percent(ui, &mut f.spread, if k == style::SHADOW || k == style::GLOW { "Spread" } else { "Choke" });
    if k == style::SHADOW || k == style::INNER_SHADOW {
        ui.add(egui::Slider::new(&mut f.angle, -180.0..=180.0).text("Light angle °").max_decimals(0)).tip("Where the light comes from: 90 is above, 180 left");
        ui.add(egui::Slider::new(&mut f.dist, 0.0..=style::MAX_DIST).logarithmic(true).smallest_positive(1.0).text("Distance px").max_decimals(0));
    }
}

/// The window's body: the effects on the left, the chosen one's settings on the right.
fn style_body(ui: &mut Ui, set: &mut Style, sel: &mut usize, fg: [f32; 3]) -> Btn {
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(130.0);
            // The boxes of the effects that are off: a rim that shows on the dialog's ground.
            let rim = if theme::th().light { theme::th().text_dim.gamma_multiply(0.6) } else { egui::Color32::from_rgb(100, 100, 108) };
            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, rim);
            // Top to bottom as they lie on the layer.
            for k in (0..style::COUNT).rev() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if ui.checkbox(&mut set.fx[k].on, "").changed() {
                        *sel = k;
                    }
                    if ui.selectable_label(*sel == k, style::NAMES[k]).clicked() {
                        // Picking an effect that is off switches it on, as in Photoshop.
                        *sel = k;
                        set.fx[k].on = true;
                    }
                });
            }
        });
        ui.add_space(10.0);
        ui.vertical(|ui| {
            // One height for every effect, so the window does not jump.
            ui.set_min_size(vec2(270.0, 190.0));
            // Which effect these settings belong to.
            ui.label(egui::RichText::new(style::NAMES[*sel]).strong());
            ui.add_enabled_ui(set.fx[*sel].on, |ui| fx_settings(ui, *sel, &mut set.fx[*sel], fg));
        });
    });
    theme::footer(ui, "Apply", Some("Cancel"), &["Reset"])
}

impl App {
    /// Opens the style window for the active layer.
    fn open_style(&mut self) {
        let Some(i) = self.canvas.style_index() else {
            self.say("An adjustment layer has nothing to put a style on");
            return;
        };
        let l = &self.canvas.layers[i];
        let old = l.style.as_ref().map(|s| s.set.clone());
        let set = old.clone().unwrap_or_default();
        let sel = (0..style::COUNT).rev().find(|&k| set.fx[k].on).unwrap_or(style::SHADOW);
        self.style_old = Some((l.id, old));
        self.dialog = Dialog::Style { set: Box::new(set), sel };
    }

    /// Draws the style window. Returns whether it stays open.
    pub(crate) fn style_dialog(&mut self, ctx: &egui::Context, set: &mut Style, sel: &mut usize) -> bool {
        let before = set.clone();
        let fg = self.color;
        let (closed, b) = tool_dialog(ctx, "layerstyle", "Layer style", 470.0, Align2::LEFT_TOP, vec2(56.0, 100.0), true, |ui| style_body(ui, set, sel, fg));
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary => {
                self.style_done(true);
                return false;
            }
            Btn::Cancel => {
                self.style_done(false);
                return false;
            }
            Btn::Extra(_) => *set = Style::default(),
            Btn::None => {}
        }
        if *set != before {
            if let Some((id, _)) = &self.style_old {
                self.canvas.preview_style(*id, set.any().then(|| set.clone()));
                self.window.request_redraw();
            }
        }
        true
    }

    /// Closes the style window: keeps the change as one step, or puts the old style back.
    pub fn style_done(&mut self, keep: bool) {
        let Some((id, old)) = self.style_old.take() else { return };
        if keep {
            self.canvas.commit_style(id, old, "Layer style");
        } else {
            self.canvas.preview_style(id, old);
        }
        self.dialog = Dialog::None;
        self.window.request_redraw();
    }

    /// Runs one of the layer style commands.
    pub(crate) fn style_action(&mut self, a: &Action) {
        const NO_STYLE: &str = "This layer has no style";
        match a {
            Action::StyleDialog => self.open_style(),
            Action::CopyStyle => match self.canvas.active_style().cloned() {
                Some(s) => {
                    self.say(format!("Copied the layer style: {}", s.names()));
                    self.style_clip = Some(Box::new(s));
                }
                None => self.say(NO_STYLE),
            },
            Action::PasteStyle => match self.style_clip.as_deref().cloned() {
                Some(s) => {
                    if !self.canvas.apply_style(Some(s), "Paste layer style") {
                        self.say("An adjustment layer has nothing to put a style on");
                    }
                }
                None => self.say("Copy a layer style first"),
            },
            Action::ClearStyle => {
                if self.canvas.active_style().is_none() || !self.canvas.apply_style(None, "Clear layer style") {
                    self.say(NO_STYLE);
                }
            }
            Action::ToggleStyle => match self.canvas.active_style().cloned() {
                Some(mut s) => {
                    s.on = !s.on;
                    self.canvas.apply_style(Some(s), "Show or hide layer style");
                }
                None => self.say(NO_STYLE),
            },
            Action::RasterizeStyle => {
                if self.canvas.active_layer().is_some_and(|l| l.track.is_some()) {
                    self.say("Only the frame shown would keep its effects. Stop animating the layer first (timeline)");
                } else if !self.canvas.rasterize_style(&mut self.gpu) {
                    self.say(NO_STYLE);
                }
            }
            _ => {}
        }
    }

    /// The Layer style submenu.
    pub(crate) fn style_menu(&mut self, ui: &mut Ui) {
        let has = self.canvas.active_style().map(|s| s.on);
        ui.menu_button("Layer style", |ui| {
            self.item(ui, "Edit...", "", Action::StyleDialog);
            ui.separator();
            if has.is_some() {
                self.item(ui, "Copy", "", Action::CopyStyle);
            }
            self.item(ui, "Paste", "", Action::PasteStyle);
            if let Some(on) = has {
                self.item(ui, "Clear", "", Action::ClearStyle);
                self.item(ui, if on { "Hide effects" } else { "Show effects" }, "", Action::ToggleStyle);
                ui.separator();
                self.item(ui, "Rasterize", "", Action::RasterizeStyle);
            }
        });
    }
}
