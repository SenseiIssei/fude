//! The menu bar and its keyboard control.

use egui::{Stroke, Ui, vec2};

use crate::app::{Action, App, FilterKind};
use crate::theme::{self, th};
use super::{AREA_MENU, ISSUES_URL, key_event, KOFI_URL, open_url, Pane, PAYPAL_URL, TITLE_H};

/// A menu taller than the window scrolls instead of being cut off at the bottom.
fn tall_menu<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    let h = (ui.ctx().content_rect().height() - TITLE_H - 24.0).max(120.0);
    egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).show(ui, f).inner
}

/// Marks a menu label as ticked; `item` draws the check mark.
pub(super) const TICK: &str = "\u{1}";

impl App {
    /// A tooltip with the command's current key, so it follows any change in the
    /// preferences; `fallback` only for commands the keymap does not have.
    pub(crate) fn kt(&self, name: &str, t: crate::keys::Target, fallback: &str) -> String {
        let keys = match self.keymap.label_target(&t) {
            Some(k) => k.unwrap_or("").replace("Plus", "+"),
            None => fallback.to_string(),
        };
        if keys.is_empty() { name.to_string() } else { format!("{name}   {keys}") }
    }

    pub(crate) fn ka(&self, name: &str, a: Action) -> String {
        self.kt(name, crate::keys::Target::Act(a), "")
    }

    /// Keyboard access to a menu of the title bar: Alt or F10 puts the focus on File,
    /// Alt+letter opens that menu, Down opens the focused one. Inside, egui moves with
    /// the arrow keys, Enter runs the entry and Esc closes.
    fn menu_key(&mut self, ui: &mut Ui, name: &str, resp: &egui::Response) {
        let i = self.menu_names().iter().position(|n| *n == name).unwrap_or(usize::MAX);
        let popup = egui::Popup::default_response_id(resp);
        let mut open = false;
        if let Some((k, o)) = self.ui.menu_req {
            if k == i {
                self.ui.menu_req = None;
                resp.request_focus();
                open = o;
            }
        }
        if resp.has_focus() && !egui::Popup::is_id_open(ui.ctx(), popup) && ui.input(|inp| inp.key_pressed(egui::Key::ArrowDown)) {
            open = true;
        }
        if open {
            egui::Popup::open_id(ui.ctx(), popup);
            // This Down must not also move the focus somewhere below the bar.
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.ui.menu_enter = Some((popup, 2));
        }
        // A new menu first lays itself out unseen; once it is shown, Down on its button
        // moves into it and focuses the first entry.
        if let Some((id, n)) = self.ui.menu_enter {
            if id == popup {
                if !egui::Popup::is_id_open(ui.ctx(), popup) {
                    self.ui.menu_enter = None;
                } else if n == 0 {
                    self.ui.menu_enter = None;
                    self.ui.inject.push(key_event(egui::Key::ArrowDown));
                } else {
                    self.ui.menu_enter = Some((id, n - 1));
                }
            }
        }
        if open || self.ui.menu_req.is_some() || self.ui.menu_enter.is_some() || !self.ui.inject.is_empty() {
            ui.ctx().request_repaint();
        }
    }

    pub fn menu_names(&self) -> &'static [&'static str] {
        if self.home { &["File", "Help"] } else { &["File", "Edit", "Image", "Layer", "Select", "View", "Help"] }
    }

    /// Alt or F10 (None) or Alt+letter: the first letter of a menu opens it.
    pub fn keyboard_menu(&mut self, letter: Option<char>) -> bool {
        // With the interface hidden (Tab, focus mode) there is no menu bar to go to.
        if self.ui_hidden && !self.home {
            return false;
        }
        match letter {
            None => {
                // A second tap leaves the menu bar again, as in Windows.
                let in_bar = self.focused_area() == Some(AREA_MENU);
                if in_bar {
                    self.ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                } else {
                    self.ui.menu_req = Some((0, false));
                }
            }
            Some(c) => {
                let Some(i) = self.menu_names().iter().position(|n| n.starts_with(c.to_ascii_uppercase())) else { return false };
                self.ui.menu_req = Some((i, true));
            }
        }
        self.window.request_redraw();
        true
    }

    /// A menu entry. Its shortcut comes from the keymap when the action has a command
    /// there (so changed keys show up), otherwise `keys` describes a fixed gesture.
    pub(crate) fn item(&mut self, ui: &mut Ui, label: &str, keys: &str, a: Action) {
        let keys = if self.keymap.knows(&a) { self.keymap.label_for(&a).unwrap_or("").replace("Plus", "+") } else { keys.to_string() };
        // Segoe UI has no check mark glyph: a ticked entry gets one drawn in its margin.
        let (ticked, text) = match label.strip_prefix(TICK) {
            Some(t) => (true, format!("    {t}")),
            None => (false, label.to_string()),
        };
        let resp = ui.add(egui::Button::new(text).shortcut_text(keys));
        if ticked {
            let ppp = ui.ctx().pixels_per_point();
            let w = theme::crisp_width(ppp);
            let c = theme::crisp_pos(ppp, resp.rect.left_center() + vec2(ui.spacing().button_padding.x + 5.0, 0.0), w);
            let pts = vec![c + vec2(-4.0, 0.0), c + vec2(-1.5, 2.5), c + vec2(4.0, -3.0)];
            ui.painter().add(egui::Shape::line(pts, Stroke::new(w, th().text)));
        }
        if resp.clicked() {
            self.actions.push(a);
            ui.close();
        }
    }

    pub(super) fn menus(&mut self, ui: &mut Ui) {
        let r = ui.menu_button("File", |ui| tall_menu(ui, |ui| {
            self.item(ui, "New...", "Ctrl+N", Action::New);
            self.item(ui, "Open...", "Ctrl+O", Action::Open);
            if self.home {
                ui.separator();
                self.item(ui, "Preferences...", "Ctrl+K", Action::Preferences);
                ui.separator();
                self.item(ui, "Quit", "Alt+F4", Action::Quit);
                return;
            }
            self.item(ui, "Save", "Ctrl+S", Action::Save);
            self.item(ui, "Save as...", "Ctrl+Shift+S", Action::SaveAs);
            ui.separator();
            self.item(ui, "Place image as layer...", "", Action::PlaceImage);
            self.item(ui, "Place image as file layer...", "", Action::PlaceFile);
            self.item(ui, "Place as object...", "", Action::Object(crate::object::Cmd::Place));
            self.item(ui, "Place SVG as shapes...", "", Action::Path(crate::pathui::Cmd::SvgOpen));
            self.item(ui, "Import animation...", "", Action::ImportFrames);
            self.item(ui, "Import brushes...", "", Action::ImportBrushes);
            self.item(ui, "Export brushes...", "", Action::ExportBrushes);
            ui.separator();
            ui.menu_button("Export", |ui| {
                for (a, entry, ..) in crate::app::EXPORTS {
                    self.item(ui, entry, "", a);
                }
                self.item(ui, "SVG, shapes and text only...", "", Action::Path(crate::pathui::Cmd::SvgSave));
                self.item(ui, "For print (CMYK)...", "", Action::Color(crate::color::Cmd::Press));
                ui.separator();
                self.item(ui, "Animation...", "", Action::ExportFrames);
            });
            ui.menu_button("Time lapse", |ui| self.lapse_menu(ui));
            ui.separator();
            self.item(ui, "Preferences...", "Ctrl+K", Action::Preferences);
            ui.separator();
            self.item(ui, "Close", "Ctrl+W", Action::Close);
            self.item(ui, "Quit", "Alt+F4", Action::Quit);
        }));
        self.menu_key(ui, "File", &r.response);
        if self.home {
            // Nothing to edit yet: only File and Help on the start screen.
            ui.menu_button("Help", |ui| self.help_menu(ui));
            return;
        }
        let r = ui.menu_button("Edit", |ui| tall_menu(ui, |ui| {
            let u = self.canvas.undo.last().map(|e| format!("Undo {}", e.label)).unwrap_or_else(|| "Undo".into());
            let r = self.canvas.redo.last().map(|e| format!("Redo {}", e.label)).unwrap_or_else(|| "Redo".into());
            self.item(ui, &u, "Ctrl+Z", Action::Undo);
            self.item(ui, &r, "Ctrl+Shift+Z", Action::Redo);
            ui.separator();
            self.item(ui, "Cut", "Ctrl+X", Action::Cut);
            self.item(ui, "Copy", "Ctrl+C", Action::Copy);
            self.item(ui, "Copy merged", "Ctrl+Shift+C", Action::CopyMerged);
            self.item(ui, "Paste as new layer", "Ctrl+V", Action::Paste);
            ui.separator();
            self.item(ui, "Fill with colour", "Alt+Del", Action::FillFg);
            self.item(ui, "Fill with background colour", "", Action::FillBg);
            self.item(ui, "Clear", "Del", Action::ClearLayer);
            self.item(ui, "Content-aware fill...", "Shift+F5", Action::ContentFill);
            self.item(ui, "Define pattern", "", Action::DefinePattern);
            self.item(ui, "Gradients...", "", Action::EditGradient);
            ui.menu_button("Palette", |ui| {
                self.item(ui, "Import...", "", Action::ImportPalette);
                self.item(ui, "Export...", "", Action::ExportPalette);
                self.item(ui, "Save recent colours", "", Action::SavePalette);
                self.item(ui, "From this picture", "", Action::PaletteFromPicture);
            });
            ui.separator();
            self.item(ui, "Free transform", "Ctrl+T", Action::Transform);
            ui.menu_button("Transform", |ui| {
                use crate::{canvas::XMode, xformui::Act};
                self.item(ui, "Again", "Ctrl+Shift+T", Action::Xf(Act::Again));
                self.item(ui, "Again on a copy", "Ctrl+Alt+Shift+T", Action::Xf(Act::AgainCopy));
                ui.separator();
                for (m, name) in [(XMode::Perspective, "Perspective"), (XMode::Warp, "Warp"), (XMode::Mesh, "Mesh"), (XMode::Cage, "Cage"), (XMode::Puppet, "Puppet")] {
                    self.item(ui, name, "", Action::Xf(Act::Begin(m)));
                }
            });
            ui.separator();
            self.item(ui, "Assign colour profile...", "", Action::Color(crate::color::Cmd::Assign));
            self.item(ui, "Convert to colour profile...", "", Action::Color(crate::color::Cmd::Convert));
        }));
        self.menu_key(ui, "Edit", &r.response);
        let r = ui.menu_button("Image", |ui| tall_menu(ui, |ui| {
            self.item(ui, "Image size...", "Ctrl+Alt+I", Action::ImageSizeDialog);
            self.item(ui, "Canvas size...", "Ctrl+Alt+C", Action::CanvasSizeDialog);
            self.item(ui, "Content-aware scale...", "", Action::SeamScale);
            self.item(ui, "Crop to selection", "", Action::CropToSelection);
            self.item(ui, "Crop to content", "", Action::CropToContent);
            ui.menu_button("Rotate image", |ui| {
                self.item(ui, "90° clockwise", "", Action::Reorient(1));
                self.item(ui, "90° counter-clockwise", "", Action::Reorient(3));
                self.item(ui, "180°", "", Action::Reorient(2));
                ui.separator();
                self.item(ui, "Flip image horizontally", "", Action::Reorient(4));
                self.item(ui, "Flip image vertically", "", Action::Reorient(5));
            });
            ui.menu_button("Bit depth", |ui| {
                for d in crate::depth::Depth::ALL {
                    let tick = if d == self.canvas.depth { TICK } else { "    " };
                    ui.add_enabled_ui(self.gpu.offers(d), |ui| self.item(ui, &format!("{tick}{}", d.name()), "", Action::Color(crate::color::Cmd::Depth(d))));
                }
            });
            ui.separator();
            self.item(ui, "Auto tone", "", Action::AutoLevels(0));
            self.item(ui, "Auto contrast", "", Action::AutoLevels(1));
            self.item(ui, "Auto colour", "", Action::AutoLevels(2));
            ui.menu_button("Adjustments", |ui| {
                self.item(ui, "Levels...", "Ctrl+L", Action::LevelsDialog);
                self.item(ui, "Curves...", "Ctrl+M", Action::CurvesDialog);
                self.item(ui, "Brightness / Contrast...", "", Action::Filter(FilterKind::BrightContrast));
                self.item(ui, "Exposure...", "", Action::Tint(11));
                ui.separator();
                self.item(ui, "Vibrance...", "", Action::Tint(12));
                self.item(ui, "Hue / Saturation...", "Ctrl+U", Action::Tint(2));
                self.item(ui, "Colour balance...", "Ctrl+B", Action::Tint(8));
                self.item(ui, "Black and white...", "", Action::Tint(7));
                self.item(ui, "Photo filter...", "", Action::Tint(9));
                self.item(ui, "Channel mixer...", "", Action::Tint(13));
                self.item(ui, "Selective colour...", "", Action::Tint(14));
                self.item(ui, "Colour lookup...", "", Action::Tint(15));
                ui.separator();
                self.item(ui, "Posterize...", "", Action::Filter(FilterKind::Posterize));
                self.item(ui, "Threshold...", "", Action::Tint(10));
                self.item(ui, "Gradient map...", "", Action::Filter(FilterKind::GradientMap));
                self.item(ui, "Shadows / Highlights...", "", Action::Filter(FilterKind::Fx(crate::fx::Kind::Tones)));
                ui.separator();
                self.item(ui, "Invert", "Ctrl+I", Action::Invert);
                self.item(ui, "Desaturate", "", Action::Desaturate);
            });
            ui.menu_button("Filters", |ui| {
                let last = self.fx.last.map_or("Last filter".into(), |f| format!("Last filter: {}", f.kind.def().name));
                ui.add_enabled_ui(self.fx.last.is_some(), |ui| self.item(ui, &last, "", Action::LastFilter));
                ui.add_enabled_ui(self.can_fade(), |ui| self.item(ui, "Fade...", "", Action::Fade));
                ui.separator();
                for g in crate::fx::GROUPS {
                    ui.menu_button(g, |ui| {
                        for d in crate::fx::DEFS.iter().filter(|d| d.group == g) {
                            self.item(ui, &format!("{}...", d.name), "", Action::Filter(FilterKind::Fx(d.kind)));
                        }
                    });
                }
            });
            self.item(ui, "Liquify...", "Ctrl+Shift+X", Action::Liquify);
            ui.separator();
            self.item(ui, "Flip layer horizontally", "", Action::FlipLayerH);
            self.item(ui, "Flip layer vertically", "", Action::FlipLayerV);
        }));
        self.menu_key(ui, "Image", &r.response);
        let r = ui.menu_button("Layer", |ui| tall_menu(ui, |ui| {
            self.item(ui, "New layer", "Ctrl+Shift+N", Action::NewLayer);
            ui.menu_button("New adjustment layer", |ui| {
                for (k, name) in crate::adjust::KINDS.iter().enumerate() {
                    self.item(ui, name, "", Action::NewAdjust(k as u8));
                }
            });
            if self.canvas.active_adjust().is_some_and(|a| a.editable()) {
                self.item(ui, "Adjustment settings...", "", Action::EditAdjust);
            }
            self.fill_menu(ui);
            self.style_menu(ui);
            self.arrange_menu(ui);
            self.item(ui, "Duplicate", "Ctrl+J", Action::DuplicateLayer);
            self.item(ui, "Delete", "", Action::DeleteLayer);
            let group = self.canvas.active_is_group();
            self.item(ui, if group { "Flatten group" } else { "Merge down" }, "Ctrl+E", Action::MergeDown);
            self.item(ui, "Merge visible", "", Action::MergeVisible);
            self.item(ui, "Flatten image", "", Action::FlattenImage);
            ui.separator();
            self.item(ui, "Select all layers", "Ctrl+Alt+A", Action::PickLayers);
            self.item(ui, "Group", "Ctrl+G", Action::GroupLayer);
            if group {
                self.item(ui, "Ungroup", "Ctrl+Shift+G", Action::Ungroup);
            }
            ui.separator();
            let clip = self.canvas.layers.get(self.canvas.active).is_some_and(|l| l.clip);
            self.item(ui, if clip { "Release clipping mask" } else { "Clip to layer below" }, "Ctrl+Alt+G", Action::ToggleClip);
            ui.separator();
            let has_mask = self.canvas.mask_index().is_some_and(|i| self.canvas.layers[i].mask.is_some());
            if has_mask {
                let editing = self.canvas.edit_mask;
                self.item(ui, if editing { "Paint on layer pixels" } else { "Paint on layer mask" }, "", Action::EditMask(!editing));
                self.item(ui, "Invert mask", "", Action::InvertMask);
                self.item(ui, "Apply mask", "", Action::ApplyMask);
                self.item(ui, "Delete mask", "", Action::DeleteMask);
            } else {
                self.item(ui, if self.canvas.sel.is_some() { "Add mask from selection" } else { "Add layer mask" }, "", Action::AddMask);
            }
            ui.separator();
            ui.menu_button("Animation", |ui| self.animation_menu(ui));
        }));
        self.menu_key(ui, "Layer", &r.response);
        let r = ui.menu_button("Select", |ui| tall_menu(ui, |ui| {
            self.item(ui, "All", "Ctrl+A", Action::SelectAll);
            self.item(ui, "Deselect", "Ctrl+D", Action::Deselect);
            self.item(ui, "Invert selection", "Ctrl+Shift+I", Action::InvertSel);
            let qm = if self.canvas.qm_on { format!("{TICK}Quick mask") } else { "    Quick mask".to_string() };
            self.item(ui, &qm, "Q", Action::QuickMask);
            self.item(ui, "Layer pixels", "Ctrl+click thumbnail", Action::SelectLayerPixels);
            self.item(ui, "Colour range...", "", Action::ColourRange);
            ui.separator();
            self.item(ui, "Grow...", "", Action::SelModifyDialog(0));
            self.item(ui, "Shrink...", "", Action::SelModifyDialog(1));
            self.item(ui, "Feather...", "", Action::SelModifyDialog(2));
            self.select_menu(ui);
        }));
        self.menu_key(ui, "Select", &r.response);
        let r = ui.menu_button("View", |ui| tall_menu(ui, |ui| {
            self.item(ui, "Fit to window", "Ctrl+0", Action::Fit);
            self.item(ui, "Actual pixels", "Ctrl+1", Action::ActualSize);
            self.item(ui, "Zoom in", "Ctrl++", Action::ZoomIn);
            self.item(ui, "Zoom out", "Ctrl+-", Action::ZoomOut);
            ui.separator();
            self.item(ui, "Rotate left", "", Action::RotateBy(-15.0));
            self.item(ui, "Rotate right", "", Action::RotateBy(15.0));
            self.item(ui, "Reset rotation", "", Action::ResetRotation);
            self.item(ui, "Mirror view", "F", Action::FlipView);
            let split = if self.split.is_some() { format!("{TICK}Second view") } else { "    Second view".to_string() };
            self.item(ui, &split, "", Action::SplitView);
            let tick = |on: bool, s: &str| if on { format!("{TICK}{s}") } else { format!("    {s}") };
            self.item(ui, &tick(self.pixel.grid, "Pixel grid"), "", Action::PixelGrid);
            self.item(ui, &tick(self.pixel.on, "Pixel art mode"), "", Action::PixelMode);
            self.item(ui, &tick(self.canvas.wrap, "Tile mode"), "", Action::TileMode);
            ui.menu_button("Symmetry", |ui| {
                ui.checkbox(&mut self.sym_x, "Left / right");
                ui.checkbox(&mut self.sym_y, "Top / bottom");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.sym_radial, "Radial");
                    ui.add_enabled(self.sym_radial, egui::DragValue::new(&mut self.sym_axes).range(2..=16).suffix(" axes"));
                });
                self.item(ui, "Move the centre", "", Action::SymCenter);
            });
            ui.separator();
            use crate::color::Cmd;
            ui.menu_button("Soft proof", |ui| {
                self.item(ui, "    Proof setup...", "", Action::Color(Cmd::ProofSetup));
                self.item(ui, &tick(self.display.proof.on, "Proof colours"), "", Action::Color(Cmd::Proof));
                self.item(ui, &tick(self.display.proof.warn, "Gamut warning"), "", Action::Color(Cmd::Gamut));
            });
            self.item(ui, &tick(self.display.on, "Monitor colours"), "", Action::Color(Cmd::Monitor));
            self.item(ui, &tick(self.show_grid, "Grid"), "", Action::ToggleGrid);
            self.item(ui, &tick(self.show_guides, "Guides"), "", Action::ToggleGuides);
            self.item(ui, &tick(self.show_rulers, "Rulers"), "", Action::ToggleRulers);
            self.item(ui, &tick(self.show_navigator, "Navigator"), "", Action::ToggleNavigator);
            self.item(ui, "Reference image...", "", Action::OpenReference);
            ui.menu_button("Guides and assistants", |ui| {
                ui.checkbox(&mut self.snap, "Snap to guides and grid");
                if !self.canvas.aids.guides.is_empty() {
                    self.item(ui, "Clear guides", "", Action::ClearGuides);
                }
                ui.separator();
                for (n, l) in [(0u8, "No perspective"), (1, "Perspective, one point"), (2, "Perspective, two point"), (3, "Perspective, three point")] {
                    self.item(ui, &tick(self.canvas.aids.persp == n, l), "", Action::Perspective(n));
                }
                ui.separator();
                for k in crate::assist::Kind::ALL {
                    self.item(ui, &format!("    {}", k.label()), "", Action::AddAssist(k));
                }
                if !self.canvas.assists.is_empty() {
                    self.item(ui, "    Remove assistants", "", Action::ClearAssists);
                }
                ui.separator();
                ui.checkbox(&mut self.persp_snap, "Strokes follow perspective and assistants");
            });
            ui.separator();
            ui.menu_button("Panels", |ui| {
                ui.menu_button("Workspace", |ui| {
                    let cur = self.settings.text("workspace").to_string();
                    let saved = crate::ui::Dock::saved_names(&self.settings);
                    for n in crate::ui::Dock::BUILTIN.iter().map(|s| s.to_string()).chain(saved.iter().cloned()) {
                        let label = tick(cur == n, &n);
                        self.item(ui, &label, "", Action::Workspace(n));
                    }
                    ui.separator();
                    self.item(ui, "Save workspace as...", "", Action::SaveWorkspaceDialog);
                    if !saved.is_empty() {
                        ui.menu_button("Delete workspace", |ui| {
                            for n in &saved {
                                self.item(ui, n, "", Action::DeleteWorkspace(n.clone()));
                            }
                        });
                    }
                    ui.separator();
                    self.item(ui, &tick(self.focus_mode, "Focus mode"), "F11", Action::FocusMode);
                });
                ui.menu_button("Tool windows", |ui| {
                    for pane in Pane::ALL {
                        if ui.button(pane.name()).clicked() {
                            self.ui.dock.show(pane);
                            ui.close();
                        }
                    }
                });
                self.item(ui, &tick(!self.ui.dock.hidden, "Dock"), "", Action::ToggleDock);
                self.item(ui, &tick(self.timeline.open, "Timeline"), "", Action::Time(crate::timeline::Act::Show));
                self.item(ui, "Hide all panels", "Tab", Action::ToggleUi);
            });
            ui.menu_button("Theme", |ui| {
                let light = theme::is_light();
                let auto = !self.settings.has("theme");
                self.item(ui, &tick(auto, "Like Windows"), "", Action::Theme(None));
                self.item(ui, &tick(!auto && !light, "Dark"), "", Action::Theme(Some(false)));
                self.item(ui, &tick(!auto && light, "Light"), "", Action::Theme(Some(true)));
            });
        }));
        self.menu_key(ui, "View", &r.response);
        let r = ui.menu_button("Help", |ui| self.help_menu(ui));
        self.menu_key(ui, "Help", &r.response);
    }

    fn help_menu(&mut self, ui: &mut Ui) {
        self.item(ui, "Command palette...", "", Action::CommandPalette);
        self.item(ui, "Shortcuts and tablet setup", "", Action::Shortcuts);
        ui.separator();
        if ui.button("Report a problem...").clicked() {
            open_url(ISSUES_URL);
            ui.close();
        }
        if ui.button("Support Fude with PayPal...").clicked() {
            open_url(PAYPAL_URL);
            ui.close();
        }
        if ui.button("Support Fude on Ko-fi...").clicked() {
            open_url(KOFI_URL);
            ui.close();
        }
        self.item(ui, "About Fude", "", Action::About);
    }
}
