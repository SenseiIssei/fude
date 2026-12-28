//! Shortcuts and what every command does.

use std::time::Instant;

use winit::keyboard::{Key, NamedKey};

use crate::brush;
use crate::canvas::{Filter, StrokeStyle};
use crate::depth::Depth;
use crate::io;
use crate::settings;
use super::{Action, After, App, Dialog, Drag, GROUP_NO_PIXELS, next_zoom, Tool, TRANSFORM_HELP, wrap_pi};

impl App {
    fn set_opacity(&mut self, v: f32) {
        if self.tone_exposure(v) {
            return;
        }
        self.current_brush_mut().opacity = v;
        self.say(format!("Opacity {}%", (v * 100.0).round() as i32));
    }

    /// The next layer up or down the layer list, as shown: rows inside folded groups are skipped.
    fn step_layer(&mut self, up: bool) {
        let (rows, a) = (self.canvas.open_rows(), self.canvas.active);
        let next = if up { rows.iter().find(|&&i| i > a) } else { rows.iter().rev().find(|&&i| i < a) }.copied();
        if let Some(i) = next {
            self.canvas.pick_only(i);
            self.canvas.edit_mask = false;
        }
    }

    /// Runs a keymap command.
    pub fn run_command(&mut self, t: crate::keys::Target) {
        use crate::keys::Target;
        match t {
            Target::Act(a) => self.actions.push(a),
            Target::Tool(tool) => {
                // The key again picks the next of dodge, burn and sponge.
                if tool == Tool::Tone && self.tool == Tool::Tone {
                    self.tone.next();
                    self.say(self.tone.label());
                }
                // The lasso key again switches between freehand and polygon.
                self.tool = match (tool, self.tool) {
                    (Tool::Lasso, Tool::Lasso) => Tool::PolyLasso,
                    (Tool::Lasso, Tool::PolyLasso) => Tool::MagLasso,
                    (Tool::Lasso, Tool::MagLasso) => Tool::Lasso,
                    (Tool::Wand, Tool::Wand) => Tool::SelBrush,
                    _ => tool,
                };
                if !matches!(self.tool, Tool::Lasso | Tool::PolyLasso) {
                    self.poly = None;
                }
            }
            Target::SwapColors => {
                std::mem::swap(&mut self.color, &mut self.bg);
                let c = self.color;
                self.set_color(c);
            }
            Target::ResetColors => {
                self.set_color([0.0, 0.0, 0.0]);
                self.bg = [1.0, 1.0, 1.0];
            }
        }
    }

    /// The key a shortcut is named after, and whether it came through AltGr. Keys are
    /// named without Shift (Shift+[ is "Shift+[", not "{"), except for characters typed
    /// with AltGr (Ctrl+Alt on Windows), which count as the character alone: on a German
    /// keyboard AltGr+8 is "[" and resizes the brush.
    pub(super) fn shortcut_key(event: &winit::event::KeyEvent, mods: winit::keyboard::ModifiersState) -> (Key, bool) {
        use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
        let bare = event.key_without_modifiers();
        match (&event.logical_key, &bare) {
            (Key::Character(typed), Key::Character(plain)) if mods.control_key() && mods.alt_key() && typed.to_lowercase() != plain.to_lowercase() => (event.logical_key.clone(), true),
            (Key::Character(_), Key::Character(_)) => (bare, false),
            _ => (event.logical_key.clone(), false),
        }
    }

    pub(super) fn shortcut(&mut self, key: &Key, repeat: bool) {
        self.shortcut_with(key, repeat, false);
    }

    pub(super) fn shortcut_with(&mut self, key: &Key, repeat: bool, altgr: bool) {
        let ctrl = self.mods.control_key() && !altgr;
        let shift = self.mods.shift_key();
        let alt = self.mods.alt_key() && !altgr;
        // Waiting for a key in the preferences: this press becomes the binding.
        if let Some(i) = self.key_capture {
            if let Key::Named(NamedKey::Escape) = key {
                self.key_capture = None;
            } else if let Some(k) = Self::key_name(key) {
                let combo = crate::keys::combo(ctrl, shift, alt, &k);
                if crate::keys::RESERVED.contains(&combo.as_str()) {
                    self.say(format!("{combo} is kept for panning, turning the view and moving between areas"));
                } else if let Some(lost) = self.keymap.assign(i, combo.clone(), &mut self.settings) {
                    self.say(format!("{combo} was taken from \"{lost}\""));
                }
                self.key_capture = None;
                if self.persist {
                    self.settings.save();
                }
            }
            self.window.request_redraw();
            return;
        }
        let crop_key = match key {
            Key::Named(NamedKey::Enter) => Some(true),
            Key::Named(NamedKey::Escape) => Some(false),
            _ => None,
        };
        if matches!(self.dialog, Dialog::None) && !repeat && !egui::Popup::is_any_open(&self.ctx) && crop_key.is_some_and(|k| self.crop_key(k)) {
            self.window.request_redraw();
            return;
        }
        if matches!(self.dialog, Dialog::None) && !repeat && (self.poly_key(key) || self.mag_key(key) || self.vec_key(key)) {
            return;
        }
        if let Some(k) = Self::key_name(key) {
            let combo = crate::keys::combo(ctrl, shift, alt, &k);
            if let Some(t) = self.keymap.find(&combo).map(|c| c.target.clone()) {
                let is_tool = matches!(t, crate::keys::Target::Tool(_) | crate::keys::Target::SwapColors | crate::keys::Target::ResetColors);
                if !(repeat && (is_tool || matches!(t, crate::keys::Target::Act(Action::ToggleUi | Action::FlipView)))) {
                    self.run_command(t);
                }
                self.window.request_redraw();
                return;
            }
        }
        let a = match key {
            Key::Named(NamedKey::Enter) if self.canvas.xform.is_some() && !repeat => Some(Action::TransformApply),
            Key::Named(NamedKey::Escape) => {
                let ui_focus = self.ctx.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(&self.ctx);
                if !matches!(self.dialog, Dialog::None) {
                    // The dialog's own Cancel takes Esc.
                } else if ui_focus {
                    // Esc closes the open menu or leaves the focused control, nothing else.
                    self.ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                } else if self.focus_mode {
                    self.actions.push(Action::FocusMode);
                } else if self.palette.is_some() {
                    self.palette = None;
                } else if self.canvas.xform.is_some() && matches!(self.drag, Drag::None | Drag::Xform { .. }) {
                    self.drag = Drag::None;
                    self.drag_src = None;
                    self.actions.push(Action::TransformCancel);
                } else if self.canvas.smudging() {
                    // A smudge has already changed the layer: finish it so it can be undone.
                    let label = self.canvas.smudge_label();
                    self.canvas.end_stroke(&mut self.gpu, label);
                    self.drag = Drag::None;
                    self.drag_src = None;
                } else if !matches!(self.drag, Drag::None) {
                    if matches!(self.drag, Drag::Guide { .. } | Drag::Vp { .. }) {
                        self.canvas.touch();
                    }
                    self.vec_cancel();
                    self.rays_cancel();
                    self.canvas.cancel_gradient();
                    self.canvas.cancel_stroke();
                    self.canvas.move_offset = None;
                    self.canvas.mark_all_dirty();
                    self.drag = Drag::None;
                    self.drag_src = None;
                } else if self.canvas.sel.is_some() {
                    self.canvas.deselect(&self.gpu);
                }
                None
            }
            _ => None,
        };
        if let Some(a) = a {
            self.actions.push(a);
        }
        self.window.request_redraw();
    }

    pub fn run_actions(&mut self) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            self.run_action(a);
            self.lapse_poll();
        }
    }

    /// Whether a command can run now. Settles what is still open first: a running transform,
    /// liquify, a shape or adjustment being edited.
    fn may_run(&mut self, a: &Action) -> bool {
        if self.canvas.stroke_active() && !matches!(a, Action::ToggleUi | Action::FlipView) {
            return false;
        }
        self.play_yields_to(a);
        // The start screen has no document: only what leads to one, or out.
        if self.home
            && !matches!(
                a,
                Action::New | Action::NewConfirmed | Action::Open | Action::OpenConfirmed | Action::OpenPath(_) | Action::Quit | Action::RestoreRecovery | Action::DiscardRecovery | Action::Preferences
                    | Action::CommandPalette | Action::Theme(_) | Action::Shortcuts | Action::About | Action::FocusMode
                    | Action::Color(crate::color::Cmd::PickFile)
            )
        {
            return false;
        }
        // A shape being changed is one step of its own before anything else happens.
        if matches!(self.drag, Drag::Vector(_)) {
            return false;
        }
        self.vec_settle("Shape settings");
        self.rays_settle();
        if self.text.on() {
            match a {
                Action::Undo => {
                    self.text_undo();
                    return false;
                }
                Action::Redo => {
                    self.text_redo();
                    return false;
                }
                Action::Paste => {
                    self.text_paste();
                    return false;
                }
                // Looking around does not end the writing.
                Action::Fit | Action::ActualSize | Action::ZoomIn | Action::ZoomOut | Action::ResetRotation | Action::RotateBy(_) | Action::FlipView | Action::SplitView | Action::ToggleUi | Action::ToggleGrid | Action::ToggleGuides
                | Action::ToggleRulers | Action::ToggleNavigator | Action::OpenReference | Action::Theme(_) | Action::ToggleDock | Action::FocusMode | Action::Workspace(_) | Action::CommandPalette => {}
                _ => self.text_done(),
            }
        } else {
            self.text_done();
        }
        // A running transform: undo throws it away, view changes leave it alone,
        // everything else commits it first.
        if self.canvas.xform.is_some() {
            match a {
                Action::Undo | Action::TransformCancel => {
                    self.canvas.cancel_transform();
                    self.say("Transform cancelled");
                    return false;
                }
                Action::Transform | Action::TransformApply => {
                    self.canvas.apply_transform(&mut self.gpu);
                    self.say("Transformed");
                    return false;
                }
                Action::Xf(crate::xformui::Act::Begin(_))
                | Action::Fit
                | Action::ActualSize
                | Action::ZoomIn
                | Action::ZoomOut
                | Action::ResetRotation
                | Action::RotateBy(_)
                | Action::FlipView
                | Action::SplitView
                | Action::PixelGrid
                | Action::ToggleUi
                | Action::ToggleGrid
                | Action::ToggleGuides
                | Action::ToggleRulers
                | Action::ToggleNavigator
                | Action::OpenReference
                | Action::Perspective(_)
                | Action::AddAssist(_)
                | Action::ClearAssists
                | Action::TileMode
                | Action::CommandPalette
                | Action::Theme(_)
                | Action::ToggleDock
                | Action::Shortcuts
                | Action::About
                | Action::FocusMode
                | Action::Workspace(_)
                | Action::SaveWorkspaceDialog
                | Action::DeleteWorkspace(_)
                | Action::Preferences => {}
                _ => self.canvas.apply_transform(&mut self.gpu),
            }
        }
        // Another action while liquify is open keeps the warp so far.
        if self.liquify.is_some()
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView | Action::BrushSize(_) | Action::Liquify)
        {
            self.liquify_done(true);
        }
        // The picture changes under a fill that is being worked out: drop it.
        if matches!(self.dialog, Dialog::ContentFill(_) | Dialog::Seam(_) | Dialog::Refine(_))
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView | Action::ToggleUi)
        {
            self.dialog = Dialog::None;
        }
        // Another dialog or layer action takes over: keep the adjustment edited so far.
        if self.adj_old.is_some()
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView)
        {
            self.filter_done(Some("Adjustment settings"));
            self.dialog = Dialog::None;
        }
        if (self.style_old.is_some() || self.fill_old.is_some())
            && !matches!(a, Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::ActualSize | Action::RotateBy(_) | Action::ResetRotation | Action::FlipView | Action::SplitView)
        {
            self.style_done(true);
            self.fill_done(true);
        }
        // Quick mask: the film is the only thing being edited; filters would change the
        // layer behind it, limited by a selection that is half visible.
        if self.canvas.qm_on
            && matches!(
                a,
                Action::Filter(_)
                    | Action::LastFilter
                    | Action::AutoLevels(_)
                    | Action::Fade
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Cut
                    | Action::Transform
                    | Action::FlipLayerH
                    | Action::FlipLayerV
            )
        {
            self.say("Quick mask only paints the selection. Q goes back to the layer");
            return false;
        }
        // A group has no pixels of its own to change.
        if self.canvas.active_is_group()
            && matches!(
                a,
                Action::Copy
                    | Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::LastFilter
                    | Action::AutoLevels(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::FlipLayerH
                    | Action::FlipLayerV
                    | Action::ToggleClip
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ApplyMask
            )
        {
            self.say(GROUP_NO_PIXELS);
            return false;
        }
        if let Some(why) = self.lock_refuses(a) {
            self.say(why);
            return false;
        }
        if self.canvas.active_computed()
            && matches!(
                a,
                Action::Copy
                    | Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::LastFilter
                    | Action::AutoLevels(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::FlipLayerH
                    | Action::FlipLayerV
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ApplyMask
            )
        {
            self.say(self.no_pixels_msg());
            return false;
        }
        if self.canvas.active_source().is_some()
            && (!self.canvas.painting_mask() || matches!(a, Action::ApplyMask | Action::Cut))
            && matches!(
                a,
                Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::LastFilter
                    | Action::AutoLevels(_)
                    | Action::Liquify
                    | Action::Invert
                    | Action::Desaturate
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
                    | Action::ApplyMask
            )
        {
            self.say(crate::source::LOCKED);
            return false;
        }
        // A selection is where the layer shows, its pixels are somewhere else.
        let part = self.canvas.sel.is_some()
            && matches!(
                a,
                Action::Copy
                    | Action::Cut
                    | Action::ClearLayer
                    | Action::FillFg
                    | Action::FillBg
                    | Action::Filter(_)
                    | Action::LastFilter
                    | Action::AutoLevels(_)
                    | Action::Invert
                    | Action::Desaturate
                    | Action::LevelsDialog
                    | Action::CurvesDialog
                    | Action::Tint(_)
            );
        let xform = matches!(a, Action::Transform | Action::Xf(crate::xformui::Act::Begin(_) | crate::xformui::Act::Again | crate::xformui::Act::AgainCopy));
        if self.canvas.active_moved() && (part || xform || matches!(a, Action::Liquify | Action::ContentFill)) || xform && self.canvas.any_moved(&self.canvas.movers()) {
            self.say(crate::posed::MOVED);
            return false;
        }
        // Filters and colour changes work on pixels, not on a mask being painted.
        if self.canvas.painting_mask()
            && matches!(a, Action::Filter(_) | Action::LastFilter | Action::AutoLevels(_) | Action::Fade | Action::Liquify | Action::Invert | Action::Desaturate | Action::LevelsDialog | Action::CurvesDialog | Action::Tint(_) | Action::FillFg | Action::FillBg)
        {
            self.say("Switch from the mask to the layer pixels first (click the layer thumbnail)");
            return false;
        }
        true
    }

    fn run_action(&mut self, a: Action) {
        self.last_busy = Instant::now();
        if !self.may_run(&a) {
            return;
        }
        match a {
            Action::Transform if self.canvas.transforms_several() => {
                if self.canvas.begin_transform_all(&mut self.gpu) {
                    self.say(TRANSFORM_HELP);
                    self.xform_began();
                } else {
                    self.say("Nothing to transform on these layers");
                }
            }
            Action::Transform if self.canvas.active_computed() => self.say(self.no_pixels_msg()),
            Action::Transform if matches!(self.canvas.active_source(), Some(s) if !matches!(s, crate::source::Source::File(_))) => {
                if self.canvas.begin_vector_transform(&mut self.gpu) {
                    self.say(TRANSFORM_HELP);
                    self.xform_began();
                } else {
                    self.say("Nothing to transform on this layer");
                }
            }
            Action::Transform if self.canvas.active_source().is_some() => self.grab_file(),
            Action::Time(t) => self.time_act(t),
            Action::Transform => {
                if self.canvas.begin_transform(&mut self.gpu) {
                    self.say(TRANSFORM_HELP);
                    self.xform_began();
                } else if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                } else {
                    self.say("Nothing to transform on this layer");
                }
            }
            Action::Xf(a) => self.xform_act(a),
            Action::TransformApply | Action::TransformCancel => {}
            Action::Copy => self.copy(false, false),
            Action::CopyMerged => self.copy(true, false),
            Action::Cut => self.copy(false, true),
            Action::Paste => self.paste(),
            Action::ImageSizeDialog => self.dialog = Dialog::ImageSize { w: self.canvas.w, h: self.canvas.h, keep: true },
            Action::CanvasSizeDialog => self.dialog = Dialog::CanvasSize { w: self.canvas.w, h: self.canvas.h, anchor: 4 },
            Action::ResizeImage { w, h } => {
                self.canvas.resize(&mut self.gpu, w, h, None, "Image size");
                self.fit_view();
                self.say(format!("Image is now {w} x {h} px"));
            }
            Action::ResizeCanvas { w, h, dx, dy } => {
                self.canvas.resize(&mut self.gpu, w, h, Some([dx, dy]), "Canvas size");
                self.fit_view();
                self.say(format!("Canvas is now {w} x {h} px"));
            }
            Action::SelModifyDialog(kind) => {
                if self.canvas.sel.is_some() {
                    self.sel_dialog_open(kind);
                } else {
                    self.say("Nothing is selected");
                }
            }
            Action::Sel(a) => self.sel_act(a),
            Action::ColourRange => self.open_colour_range(),
            Action::ContentFill => self.open_content_fill(),
            Action::SeamScale => self.open_seam(),
            Action::CropToContent => self.crop_to_content(),
            Action::ModifySel { r, soft } => self.modify_selection(r, soft),
            Action::CropToSelection => match self.canvas.sel.as_ref().map(|s| s.bounds) {
                Some(r) if !r.is_empty() => {
                    self.canvas.resize(&mut self.gpu, r.w(), r.h(), Some([-r.x0, -r.y0]), "Crop");
                    self.fit_view();
                    self.say(format!("Cropped to {} x {} px", r.w(), r.h()));
                }
                _ => self.say("Select the area to crop to first"),
            },
            Action::Blend(m) => self.set_layer_blend(m),
            Action::BlendStep(next) => self.step_layer_blend(next),
            Action::ToggleClip => {
                if self.canvas.active == 0 {
                    self.say("The bottom layer has nothing below to clip to");
                } else {
                    self.canvas.toggle_clip();
                    let on = self.canvas.layers[self.canvas.active].clip;
                    self.say(if on { "Clipped to the layer below" } else { "Clipping released" });
                }
            }
            // Out of the object being edited first; its changes were asked about already.
            Action::New | Action::Open | Action::OpenPath(_) | Action::Quit if !self.outer.is_empty() && !self.is_dirty() => {
                self.leave_object();
                self.run_action(a);
            }
            Action::Save | Action::SaveAs if !self.outer.is_empty() => match self.keep_object() {
                Ok(()) => self.say("The object in the picture is up to date"),
                Err(e) => self.say(format!("Could not put the object back: {e}")),
            },
            Action::New => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::New };
                } else {
                    self.run_action(Action::NewConfirmed);
                }
            }
            Action::Color(c) => self.color_cmd(c),
            Action::NewConfirmed => self.dialog = Dialog::NewDoc { w: self.canvas.w, h: self.canvas.h, bg: 0, depth: Depth::U8, prof: Box::new(crate::color::Picker::new(&None, false)) },
            Action::Open => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Open };
                } else {
                    self.run_action(Action::OpenConfirmed);
                }
            }
            Action::OpenConfirmed => self.ask_open(),
            Action::OpenPath(p) => {
                if self.is_dirty() {
                    self.pending_open = Some(p);
                    self.dialog = Dialog::Confirm { after: After::OpenPath };
                } else {
                    self.open_path(p);
                }
            }
            Action::Save => match self.path.clone() {
                Some(p) => self.save_to(p, false),
                None => self.run_action(Action::SaveAs),
            },
            Action::SaveAs => self.ask_save(),
            Action::ExportPng | Action::ExportJpeg | Action::ExportPsd | Action::ExportOra | Action::ExportTiff | Action::ExportWebp => self.ask_export(a),
            Action::ExportFrames => self.export_dialog(),
            Action::ImportFrames => self.ask_animation(),
            Action::LapseRecord | Action::LapseExport | Action::LapseDelete => self.lapse_action(&a),
            Action::OpenReference => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Images", &io::IMAGE_EXTS).pick_file() {
                    self.open_reference(&p);
                }
            }
            Action::PlaceImage => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Images", &io::IMAGE_EXTS).pick_file() {
                    self.place_image(p);
                }
            }
            Action::Undo => match self.canvas.undo(&self.gpu) {
                Some(l) => self.say(format!("Undo: {l}")),
                None => self.say("Nothing to undo"),
            },
            Action::Redo => match self.canvas.redo(&self.gpu) {
                Some(l) => self.say(format!("Redo: {l}")),
                None => self.say("Nothing to redo"),
            },
            Action::NewLayer => self.canvas.add_layer(&self.gpu),
            Action::PickLayers => self.canvas.pick_every(),
            Action::Layers(c) => self.layer_cmd(c),
            Action::DuplicateLayer if self.canvas.several() => self.canvas.duplicate_picks(&self.gpu),
            Action::DuplicateLayer => self.canvas.duplicate_layer(&self.gpu),
            Action::DeleteLayer if self.canvas.several() => {
                if !self.canvas.delete_picks() {
                    self.say("One layer has to stay");
                }
            }
            Action::DeleteLayer => self.canvas.delete_layer(),
            Action::MergeDown if self.canvas.several() => match self.canvas.merge_picks(&mut self.gpu) {
                Ok(()) => self.say("Layers merged"),
                Err(e) => self.say(e),
            },
            Action::MergeDown => {
                let group = self.canvas.active_is_group();
                match self.canvas.merge_down(&mut self.gpu) {
                    Ok(()) => self.say(if group { "Group flattened into one layer" } else { "Merged down" }),
                    Err(e) => self.say(e),
                }
            }
            Action::GroupLayer if self.canvas.several() => {
                self.canvas.group_picks(&self.gpu);
                self.say("Grouped. Ctrl+Shift+G ungroups");
            }
            Action::GroupLayer => {
                if self.canvas.group_layer(&self.gpu) {
                    self.say("Grouped. Ctrl+Shift+G ungroups");
                }
            }
            Action::Ungroup => {
                if !self.canvas.ungroup() {
                    self.say("Pick a group to ungroup");
                }
            }
            Action::MoveLayerUp | Action::MoveLayerDown if self.canvas.several() => self.canvas.step_picks(a == Action::MoveLayerUp),
            Action::MoveLayerUp => self.canvas.move_up(),
            Action::MoveLayerDown => self.canvas.move_down(),
            Action::Reorient(how) => self.reorient_image(how),
            Action::SelectLayerPixels => self.select_layer_pixels(),
            Action::MergeVisible | Action::FlattenImage if (0..self.canvas.layers.len()).any(|i| self.canvas.layers[i].track.is_some() && (a == Action::FlattenImage || self.canvas.shows(i))) => self.say(crate::anim::ONE_FRAME),
            Action::MergeVisible => {
                if self.canvas.merge_visible(&mut self.gpu) {
                    self.say("Visible layers merged");
                } else {
                    self.say("Fewer than two visible layers");
                }
            }
            Action::FlattenImage => {
                if self.canvas.flatten_image(&mut self.gpu) {
                    self.say("Flattened into one layer");
                }
            }
            Action::Liquify => self.liquify_open(),
            Action::NewAdjust(k) => {
                let adj = crate::adjust::Adjust::new(k as usize, self.color, self.bg);
                self.canvas.add_adjust(&self.gpu, adj);
                self.edit_adjust();
            }
            Action::EditAdjust => self.edit_adjust(),
            Action::Path(c) => self.path_act(c),
            Action::PlaceFile | Action::OpenFile | Action::ReloadFile | Action::RelinkFile => self.file_action(&a),
            Action::Object(c) => self.object_action(c),
            Action::NewFill(_) | Action::EditFill | Action::DefinePattern | Action::RasterizeLayer => self.fill_action(&a),
            Action::Tint(k) => {
                self.dialog = Dialog::Tint(crate::adjust::Adjust::new(k as usize, self.color, self.bg));
                self.update_filter_preview();
            }
            Action::StyleDialog | Action::CopyStyle | Action::PasteStyle | Action::ClearStyle | Action::ToggleStyle | Action::RasterizeStyle => self.style_action(&a),
            Action::LevelsDialog => self.levels_open(),
            Action::CurvesDialog => self.curves_open(),
            Action::ClearLayer => self.canvas.clear_layer(&mut self.gpu),
            Action::FillFg => {
                let style = StrokeStyle::plain(self.color, 1.0, false);
                self.canvas.apply_full(&mut self.gpu, style, "Fill");
            }
            Action::FillBg => {
                let style = StrokeStyle::plain(self.bg, 1.0, false);
                self.canvas.apply_full(&mut self.gpu, style, "Fill with background");
            }
            Action::StepLayer(up) => self.step_layer(up),
            Action::BrushSize(up) if self.liquify.is_some() => {
                if let Some(l) = self.liquify.as_mut() {
                    l.size = if up { (l.size * 1.15).min(1500.0) } else { (l.size / 1.15).max(4.0) }.round();
                }
            }
            Action::BrushSize(up) if self.tool == Tool::SelBrush => {
                let s = &mut self.sel_opts.size;
                *s = (*s * if up { 1.15 } else { 1.0 / 1.15 }).clamp(2.0, 1000.0);
                let l = format!("Size {s:.0} px");
                self.show_osd(l);
            }
            Action::BrushSize(up) => {
                let b = self.current_brush_mut();
                b.size = if up { (b.size * 1.15).min(2000.0) } else { (b.size / 1.15).max(1.0) };
            }
            Action::BrushHardness(up) => {
                let b = self.current_brush_mut();
                b.hardness = (b.hardness + if up { 0.1 } else { -0.1 }).clamp(0.0, 1.0);
            }
            Action::Opacity(n) => self.set_opacity(n as f32 / 10.0),
            Action::OpacityStep(up) => {
                let v = if self.tool == Tool::Tone { self.tone.exposure } else { self.current_brush().opacity };
                self.set_opacity(((v * 10.0).round() + if up { 1.0 } else { -1.0 }).clamp(1.0, 10.0) / 10.0);
            }
            Action::SelectAll => self.select_all(),
            Action::Deselect => self.canvas.deselect(&self.gpu),
            Action::QuickMask => self.toggle_quick_mask(),
            Action::RadialSym => self.sym_radial = !self.sym_radial,
            Action::SplitView => self.toggle_split(),
            Action::SymCenter => self.sym_pick = !self.sym_pick,
            Action::InvertSel => self.invert_selection(),
            Action::Filter(kind) => self.filter_open(kind),
            Action::LastFilter => self.last_filter(),
            Action::Fade => self.fade_open(),
            Action::AutoLevels(how) => self.auto_levels(how),
            Action::Invert => self.canvas.apply_filter(&mut self.gpu, Filter::Invert, "Invert"),
            Action::Desaturate => self.canvas.apply_filter(&mut self.gpu, Filter::Desaturate, "Desaturate"),
            Action::FlipLayerH | Action::FlipLayerV if self.canvas.active_source().is_some() => self.canvas.flip_source(&mut self.gpu, matches!(a, Action::FlipLayerH)),
            Action::FlipLayerH => self.canvas.apply_filter(&mut self.gpu, Filter::FlipH, "Flip layer"),
            Action::FlipLayerV => self.canvas.apply_filter(&mut self.gpu, Filter::FlipV, "Flip layer"),
            Action::Fit => self.animate_fit(),
            Action::ActualSize => {
                let c = self.area_center();
                self.animate_zoom(1.0, c);
            }
            Action::ZoomIn | Action::ZoomOut => {
                let c = self.area_center();
                let z = next_zoom(self.goal_zoom(), a == Action::ZoomIn);
                self.animate_zoom(z, c);
            }
            Action::ResetRotation => {
                let r = self.goal_rot();
                self.animate_rotation(r - wrap_pi(r));
            }
            Action::RotateBy(deg) => {
                let r = self.goal_rot() + deg.to_radians();
                self.animate_rotation(r);
            }
            Action::FlipView => self.flip_view(),
            Action::CommandPalette => {
                self.ui.cmd = if self.ui.cmd.is_some() { None } else { Some(Default::default()) };
            }
            Action::Theme(pick) => self.pick_theme(pick),
            Action::ToggleDock => {
                self.ui.dock.hidden = !self.ui.dock.hidden;
                if self.persist {
                    self.save_settings();
                }
            }
            Action::Shortcuts => self.dialog = Dialog::Shortcuts,
            Action::FocusMode => self.toggle_focus_mode(),
            Action::Workspace(name) => self.use_workspace(name),
            Action::SaveWorkspaceDialog => {
                let name = self.settings.text("workspace").to_string();
                let name = if crate::ui::Dock::is_builtin(&name) || name.is_empty() { "My workspace".to_string() } else { name };
                self.dialog = Dialog::SaveWorkspace { name };
            }
            Action::DeleteWorkspace(name) => {
                crate::ui::Dock::delete_workspace(&mut self.settings, &name);
                if self.persist {
                    self.settings.save();
                }
            }
            Action::About => self.dialog = Dialog::About,
            Action::ToggleUi => {
                self.ui_hidden = !self.ui_hidden;
                if self.ui_hidden {
                    self.show_osd("Tab brings the panels back".into());
                }
            }
            Action::Close => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Close };
                } else {
                    self.go_home();
                }
            }
            Action::Quit => {
                if self.is_dirty() {
                    self.dialog = Dialog::Confirm { after: After::Quit };
                } else {
                    self.exit = true;
                }
            }
            Action::RestoreRecovery => self.restore_recovery(),
            Action::DiscardRecovery => {
                let _ = std::fs::remove_file(settings::recovery_path());
                self.dialog = Dialog::None;
            }
            Action::Preferences => self.dialog = Dialog::Preferences { tab: 0 },
            Action::AddMask => {
                if self.canvas.add_mask(&self.gpu) {
                    self.say("Mask added: black hides, white shows. Click the layer thumbnail to paint pixels again");
                } else {
                    self.say("This layer already has a mask");
                }
            }
            Action::DeleteMask => {
                if self.canvas.delete_mask(&self.gpu) {
                    self.say("Mask deleted");
                }
            }
            Action::ApplyMask => {
                if self.canvas.apply_layer_mask(&mut self.gpu) {
                    self.say("Mask applied to the pixels");
                } else {
                    let moves = self.canvas.active_layer().and_then(|l| l.track.as_ref()).is_some_and(|t| t.mask.is_some());
                    self.say(if moves { "The mask is animated. Stop animating it first (timeline)" } else { "This layer has no mask to apply" });
                }
            }
            Action::InvertMask => {
                if self.canvas.invert_mask(&self.gpu) {
                    self.say("Mask inverted");
                }
            }
            Action::EditMask(on) => {
                let has = self.canvas.mask_index().is_some_and(|i| self.canvas.layers[i].mask.is_some());
                self.canvas.edit_mask = on && has;
            }
            Action::ToggleGrid => self.show_grid = !self.show_grid,
            Action::ToggleGuides => self.show_guides = !self.show_guides,
            Action::ToggleRulers => {
                self.show_rulers = !self.show_rulers;
                if self.persist {
                    self.save_settings();
                }
            }
            Action::ToggleNavigator => {
                self.show_navigator = !self.show_navigator;
                if self.persist {
                    self.save_settings();
                }
            }
            Action::ClearGuides => {
                if !self.canvas.aids.guides.is_empty() {
                    self.canvas.aids.guides.clear();
                    self.canvas.touch();
                }
                self.say("Guides cleared");
            }
            Action::AddAssist(k) => self.assist_add(k),
            Action::ClearAssists => self.assist_clear(),
            Action::TileMode => {
                self.canvas.wrap = !self.canvas.wrap;
                self.canvas.touch();
                self.say(if self.canvas.wrap { "Tile mode: the picture repeats, strokes wrap over the edges" } else { "Tile mode off" });
            }
            Action::Perspective(n) => self.set_perspective(n),
            Action::DefineTip | Action::DefineTexture => self.define_brush_image(a == Action::DefineTip),
            Action::SavePalette => self.save_recent_palette(),
            Action::ImportBrushes => self.import_dialog(),
            Action::ExportBrushes => self.export_shown(),
            Action::LastBrush => self.last_brush(),
            Action::DiscardBrush => {
                self.discard_brush_changes();
                self.say("Brush as stored");
            }
            Action::StoreBrush => {
                self.store_preset();
                self.say("Preset stored");
            }
            Action::NewBrush => self.new_preset(),
            Action::BuiltInBrushes => self.add_built_in(),
            Action::ImportPalette => self.import_palette(),
            Action::ExportPalette => self.export_palette(),
            Action::PaletteFromPicture => self.palette_from_picture(),
            Action::PixelMode => self.toggle_pixel_mode(),
            Action::PixelGrid => self.pixel.grid = !self.pixel.grid,
            Action::EditGradient => self.open_gradient_editor(),
            Action::ImportGradients => self.import_gradients(),
        }
        self.window.request_redraw();
    }

    /// Light, dark, or None to follow Windows.
    fn pick_theme(&mut self, pick: Option<bool>) {
        match pick {
            Some(light) => self.settings.set("theme", light as u8),
            None => self.settings.remove("theme"),
        }
        let light = pick.unwrap_or_else(|| self.window.theme() == Some(winit::window::Theme::Light));
        crate::theme::set_light(&self.ctx, light);
        if self.persist {
            self.settings.save();
        }
    }

    /// Full screen with nothing but the picture, and back.
    fn toggle_focus_mode(&mut self) {
        self.focus_mode = !self.focus_mode;
        self.ui_hidden = self.focus_mode;
        // Real full screen only in a normal run: the self test keeps its window where it is.
        if self.persist {
            let fs = self.focus_mode.then_some(winit::window::Fullscreen::Borderless(None));
            self.window.set_fullscreen(fs);
        }
        if self.focus_mode {
            self.show_osd("Focus: F11 or Esc brings everything back".into());
        }
    }

    /// Lays the panels out as the named workspace has them.
    fn use_workspace(&mut self, name: String) {
        if let Some(d) = crate::ui::Dock::workspace(&self.settings, &name) {
            let w = self.ui.dock.width;
            self.ui.dock = d;
            self.ui.dock.width = w;
            self.settings.set("workspace", &name);
            self.say(format!("Workspace \"{name}\""));
            if self.persist {
                self.save_settings();
            }
        }
    }

    /// Makes the selected part of the picture the brush tip or the paper texture.
    fn define_brush_image(&mut self, tip: bool) {
        if self.canvas.sel.is_none() {
            self.say("Select the part of the picture to use first");
        } else if let Some((r, px)) = self.canvas.copy_straight(&mut self.gpu, true) {
            match crate::tips::save_from_pixels(&px, r.w(), r.h(), tip) {
                Ok(name) => {
                    let b = self.current_brush_mut();
                    if tip {
                        b.tip = brush::TIP_IMAGE;
                        b.tip_file = name;
                    } else {
                        b.texture = brush::TEX_IMAGE;
                        b.texture_file = name;
                        if b.grain < 0.3 {
                            b.grain = 0.6;
                        }
                    }
                    self.say(if tip { "The selection is now the brush tip" } else { "The selection is now the paper texture" });
                }
                Err(e) => self.say(format!("Could not save it: {e}")),
            }
        } else {
            self.say("The selection is empty");
        }
    }
}
