//! The dialogs: new, sizes, text, confirm, about and more.

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, vec2};

use crate::app::{Action, After, App, Dialog};
use crate::depth::Depth;
use crate::theme::{self, Btn, th, Tip};
use super::{c32, draw_logo, ISSUES_URL, KOFI_URL, modal, open_url, REPO_URL, setup_fonts, tool_dialog, wants_cjk};

/// Where the old picture's top left corner lands on a resized canvas with the given anchor
/// (0..9, row major: 0 top left, 4 centre, 8 bottom right).
pub fn canvas_offset(ow: u32, oh: u32, w: u32, h: u32, anchor: usize) -> (i32, i32) {
    let (ax, ay) = ((anchor % 3) as i32, (anchor / 3) as i32);
    ((w as i32 - ow as i32) * ax / 2, (h as i32 - oh as i32) * ay / 2)
}

impl App {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        let mut d = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut keep = true;
        // Set by a dialog whose picture has to be worked out again.
        let mut preview = false;
        match &mut d {
            Dialog::None => {}
            Dialog::Liquify => keep = self.liquify_dialog(ctx),
            Dialog::Style { set, sel } => keep = self.style_dialog(ctx, set, sel),
            Dialog::Fill(set) => keep = self.fill_dialog(ctx, set),
            Dialog::ImageSize { w, h, keep: ratio } => keep = self.image_size_dialog(ctx, w, h, ratio),
            Dialog::ColourRange(s) => keep = self.colour_range_window(ctx, s),
            Dialog::ContentFill(s) => keep = self.content_fill_window(ctx, s),
            Dialog::SelModify { kind, r } => keep = self.sel_modify_dialog(ctx, kind, r),
            Dialog::CanvasSize { w, h, anchor } => keep = self.canvas_size_dialog(ctx, w, h, anchor),
            Dialog::Profile(p) => keep = self.profile_dialog(ctx, p),
            Dialog::Proof(p) => keep = self.proof_dialog(ctx, p),
            Dialog::Press(p) => keep = self.press_dialog(ctx, p),
            Dialog::NewDoc { w, h, bg, depth, prof } => keep = self.new_doc_dialog(ctx, w, h, bg, depth, prof),
            Dialog::ExportFrames(c) => match modal(ctx, "exportframes", if c.secs.is_some() { "Export time lapse" } else { "Export animation" }, 340.0, |ui| self.export_body(ui, c)) {
                Some(true) => {
                    self.export_frames((**c).clone());
                    keep = !self.exporting();
                }
                Some(false) => keep = false,
                None => {}
            },
            Dialog::ImportFrames => keep = modal(ctx, "importframes", "Import animation", 300.0, |ui| self.import_body(ui)),
            Dialog::FrameName { name } => keep = self.frame_name_dialog(ctx, name),
            Dialog::SaveWorkspace { name } => keep = self.save_workspace_dialog(ctx, name),
            Dialog::Levels { v, hist } => keep = self.levels_dialog(ctx, v, hist, &mut preview),
            Dialog::Tint(a) => keep = self.tint_dialog(ctx, a, &mut preview),
            Dialog::Curves { pts, ch, drag, hist } => keep = self.curves_dialog(ctx, pts, ch, drag, hist, &mut preview),
            Dialog::Filter { kind, a, b, c } => keep = self.filter_dialog(ctx, kind, [a, b, c], &mut preview),
            Dialog::Confirm { after } => keep = self.confirm_dialog(ctx, *after),
            Dialog::Recovery => self.recovery_dialog(ctx),
            Dialog::Preferences { tab } => keep = self.preferences_dialog(ctx, tab),
            Dialog::Text { at, text, layer } => keep = self.text_dialog(ctx, at, text, layer),
            Dialog::About => keep = self.about_dialog(ctx),
            Dialog::Shortcuts => keep = self.shortcuts_dialog(ctx),
        }
        if preview {
            self.dialog = d;
            self.update_filter_preview();
            return;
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

    /// Image size: resamples every layer. False closes the dialog, as for all of them.
    fn image_size_dialog(&mut self, ctx: &egui::Context, w: &mut u32, h: &mut u32, ratio: &mut bool) -> bool {
        let (ow, oh) = (self.canvas.w, self.canvas.h);
        let max = self.gpu.max_tex.min(16384);
        let mut keep = true;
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
        keep
    }

    /// Grow, shrink or feather the selection.
    fn sel_modify_dialog(&mut self, ctx: &egui::Context, kind: &mut u8, r: &mut f32) -> bool {
        let mut keep = true;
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
        keep
    }

    /// Canvas size: the picture keeps its scale.
    fn canvas_size_dialog(&mut self, ctx: &egui::Context, w: &mut u32, h: &mut u32, anchor: &mut usize) -> bool {
        let (ow, oh) = (self.canvas.w, self.canvas.h);
        let max = self.gpu.max_tex.min(16384);
        let mut keep = true;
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
        keep
    }

    /// New canvas.
    fn new_doc_dialog(&mut self, ctx: &egui::Context, w: &mut u32, h: &mut u32, bg: &mut usize, depth: &mut Depth, prof: &mut crate::color::Picker) -> bool {
        let mut keep = true;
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
        keep
    }

    /// Name for the current dock layout.
    fn frame_name_dialog(&mut self, ctx: &egui::Context, name: &mut String) -> bool {
        let many = self.timeline.picks.len() > 1;
        let b = modal(ctx, "framename", if many { "Name frames" } else { "Name frame" }, 300.0, |ui| {
            let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).margin(vec2(6.0, 4.0)));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if !r.has_focus() && !enter {
                r.request_focus();
            }
            theme::hint(ui, if many { "Each one gets a number behind the name. Empty takes the names away." } else { "Empty takes the name away." });
            let b = theme::footer(ui, "Name", Some("Cancel"), &[]);
            if enter { Btn::Primary } else { b }
        });
        if b == Btn::Primary {
            self.canvas.anim_name(&self.gpu, name, &self.timeline.picks);
        }
        !matches!(b, Btn::Primary | Btn::Cancel)
    }

    fn save_workspace_dialog(&mut self, ctx: &egui::Context, name: &mut String) -> bool {
        let mut keep = true;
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
        keep
    }

    /// Save, throw away or cancel before something replaces the document.
    fn confirm_dialog(&mut self, ctx: &egui::Context, after: After) -> bool {
        let mut keep = true;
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
        keep
    }

    /// Offers the recovery copy after a crash.
    fn recovery_dialog(&mut self, ctx: &egui::Context) {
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

    /// Text being typed, shown live on its own new layer.
    fn text_dialog(&mut self, ctx: &egui::Context, at: &mut [f32; 2], text: &mut String, layer: &mut Option<u64>) -> bool {
        let mut keep = true;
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
        keep
    }

    /// About fude.
    fn about_dialog(&mut self, ctx: &egui::Context) -> bool {
        let mut keep = true;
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
        keep
    }

    /// Every key and the tablet setup.
    fn shortcuts_dialog(&mut self, ctx: &egui::Context) -> bool {
        let mut keep = true;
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
        keep
    }
}
