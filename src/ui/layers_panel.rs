//! The layer list.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App, Tool};
use crate::canvas::{BLEND_MENU, BLEND_NAMES};
use crate::theme::{self, Icon, th, Tip};

fn draw_eye(p: &egui::Painter, r: Rect, open: bool, col: Color32) {
    let c = r.center();
    let s = Stroke::new(1.4, col);
    let pts: Vec<Pos2> = (0..=16).map(|i| {
        let t = i as f32 / 16.0 * std::f32::consts::PI;
        pos2(c.x - 7.0 * t.cos(), c.y - 4.5 * t.sin())
    }).collect();
    let pts2: Vec<Pos2> = pts.iter().map(|q| pos2(q.x, 2.0 * c.y - q.y)).collect();
    p.add(Shape::line(pts, s));
    p.add(Shape::line(pts2, s));
    if open {
        p.circle_filled(c, 2.4, col);
    } else {
        p.line_segment([pos2(c.x - 7.0, c.y + 6.0), pos2(c.x + 7.0, c.y - 6.0)], s);
    }
}

/// The rim of a picture, blue where painting goes.
fn frame(on: bool) -> Stroke {
    if on { Stroke::new(2.0, th().accent) } else { Stroke::new(1.0, th().line) }
}

impl App {
    pub(super) fn layers_panel(&mut self, ui: &mut Ui) {
        // Properties of the active layer
        let active = self.canvas.active;
        if let Some(l) = self.canvas.layers.get(active) {
            let snapshot = l.props();
            let mut blend = l.blend;
            let mut opacity = l.opacity;
            let mut lock = l.lock_alpha;
            let mut clip = l.clip;
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("blend").width(112.0).height(640.0).selected_text(BLEND_NAMES[blend as usize]).show_ui(ui, |ui| {
                    for (g, group) in BLEND_MENU.iter().enumerate() {
                        if g > 0 {
                            ui.separator();
                        }
                        for &i in *group {
                            ui.selectable_value(&mut blend, i, BLEND_NAMES[i as usize]);
                        }
                    }
                });
                // Leave room for the value box so the panel does not grow every frame.
                ui.spacing_mut().slider_width = (ui.available_width() - 64.0).max(40.0);
                let r = ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                if r.changed() && self.ui.props_before.is_none() {
                    self.ui.props_before = Some(self.canvas.picks().into_iter().map(|i| (self.canvas.layers[i].id, self.canvas.layers[i].props())).collect());
                }
            });
            let group = l.group;
            let pixels = l.pixels();
            ui.horizontal(|ui| {
                self.lock_row(ui, &mut lock, &mut clip, pixels, active > 0 && !group);
            });
            // One history step per opacity drag, written once the pointer is released.
            if !ui.input(|i| i.pointer.any_down()) && let Some(before) = self.ui.props_before.take() {
                self.canvas.record_changes("Layer properties", before);
            }
            // Every picked layer gets what was changed here.
            if opacity != snapshot.1 {
                for i in self.canvas.picks() {
                    self.canvas.layers[i].opacity = opacity;
                }
                self.canvas.mark_all_dirty();
            }
            if blend != snapshot.2 || lock != snapshot.4 || clip != snapshot.5 {
                self.canvas.change_picks("Layer properties", |l| {
                    if blend != snapshot.2 {
                        l.blend = blend;
                    }
                    if lock != snapshot.4 {
                        l.lock_alpha = lock && l.pixels();
                    }
                    if clip != snapshot.5 {
                        l.clip = clip && !l.group;
                    }
                });
            }
        }

        // Buttons
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if theme::icon_button(ui, Icon::Add, 26.0, false, &self.ka("New layer", Action::NewLayer)).clicked() {
                self.actions.push(Action::NewLayer);
            }
            if theme::icon_button(ui, Icon::Folder, 26.0, false, &self.ka("Put the layer in a new group", Action::GroupLayer)).clicked() {
                self.actions.push(Action::GroupLayer);
            }
            let r = theme::icon_button(ui, Icon::Adjust, 26.0, false, "New fill or adjustment layer: a colour, gradient or pattern, or a change to the colours of everything below without touching their pixels");
            egui::Popup::menu(&r).show(|ui| {
                for (k, name) in crate::fill::KINDS.iter().enumerate() {
                    if ui.button(format!("{name} fill")).clicked() {
                        self.actions.push(Action::NewFill(k as u8));
                    }
                }
                ui.separator();
                for (k, name) in crate::adjust::KINDS.iter().enumerate() {
                    if ui.button(*name).clicked() {
                        self.actions.push(Action::NewAdjust(k as u8));
                    }
                }
            });
            if theme::icon_button(ui, Icon::Duplicate, 26.0, false, &self.ka("Duplicate", Action::DuplicateLayer)).clicked() {
                self.actions.push(Action::DuplicateLayer);
            }
            let merge_tip = self.ka(if self.canvas.several() { "Merge the selected layers" } else if self.canvas.active_is_group() { "Flatten the group into one layer" } else { "Merge down" }, Action::MergeDown);
            if theme::icon_button(ui, Icon::Merge, 26.0, false, &merge_tip).clicked() {
                self.actions.push(Action::MergeDown);
            }
            if theme::icon_button(ui, Icon::Up, 26.0, false, &self.ka("Move layer up (into and out of groups)", Action::MoveLayerUp)).clicked() {
                self.actions.push(Action::MoveLayerUp);
            }
            if theme::icon_button(ui, Icon::Down, 26.0, false, &self.ka("Move layer down (into and out of groups)", Action::MoveLayerDown)).clicked() {
                self.actions.push(Action::MoveLayerDown);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(ui, Icon::Delete, 26.0, false, &self.ka("Delete layer", Action::DeleteLayer)).clicked() {
                    self.actions.push(Action::DeleteLayer);
                }
            });
        });
        ui.add_space(4.0);
        self.filter_row(ui);
        let flat = self.ui.layers.filters();

        let mut rows = std::mem::take(&mut self.ui.layer_rows);
        rows.clear();
        let mut dropped: Option<(usize, Pos2)> = None;
        egui::ScrollArea::vertical().id_salt("layers").auto_shrink([false, false]).show(ui, |ui| {
            let n = self.canvas.layers.len();
            // Nesting depth, and whether a closed group above hides the row (parents
            // always sit above their layers, so one pass from the top settles both).
            let mut depth = vec![0usize; n];
            let mut folded = vec![false; n];
            for i in (0..n).rev() {
                let p = self.canvas.layers[i].parent;
                if let Some(j) = self.canvas.index_of(p).filter(|&j| p != 0 && j > i) {
                    depth[i] = depth[j] + 1;
                    folded[i] = folded[j] || !self.canvas.layers[j].open;
                }
            }
            for i in (0..n).rev() {
                if flat {
                    // What was found shows as a plain list, also from closed groups.
                    depth[i] = 0;
                    folded[i] = !self.ui.layers.shows(&self.canvas.layers[i]);
                }
                if folded[i] {
                    continue;
                }
                let (id, name, visible, opacity, blend, lock, clipped, group, open) = {
                    let l = &self.canvas.layers[i];
                    (l.id, l.name.clone(), l.visible, l.opacity, l.blend, l.lock_alpha, self.canvas.clip_base(i).is_some(), l.group, l.open)
                };
                let nest = depth[i] as f32 * 14.0;
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(vec2(w, self.ui.layers.row_height(group)), Sense::click_and_drag());
                rows.push((i, rect));
                let selected = i == self.canvas.active;
                let picked = !selected && self.canvas.is_picked(i);
                let p = ui.painter().clone();
                let bg = if selected {
                    th().select
                } else if picked {
                    th().select.gamma_multiply(0.6)
                } else if resp.hovered() {
                    th().hover
                } else {
                    Color32::TRANSPARENT
                };
                p.rect_filled(rect, CornerRadius::same(theme::RADIUS), bg);
                if !selected && !picked {
                    p.hline(rect.x_range().shrink(4.0), rect.bottom() - 0.5, Stroke::new(1.0, th().line.gamma_multiply(0.5)));
                }
                super::layerui::row_signs(&p, rect, &self.canvas.layers[i]);
                // Guide lines show which group a row belongs to.
                for d in 0..depth[i] {
                    let x = rect.min.x + 40.0 + d as f32 * 14.0;
                    p.line_segment([pos2(x, rect.min.y), pos2(x, rect.max.y)], Stroke::new(1.0, th().line));
                }
                // Eye
                let eye = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(24.0, 24.0));
                let eye_resp = ui.interact(eye, ui.scope_id().with(("eye", id)), Sense::click());
                draw_eye(&p, eye, visible, if eye_resp.hovered() { th().text } else { th().text_dim });
                if eye_resp.clicked() {
                    self.canvas.layers[i].visible = !visible;
                    self.canvas.mark_all_dirty();
                }
                let x0 = rect.min.x + 34.0 + nest;
                let mut arrow_resp = None;
                let thumb_at;
                let text_x = if group {
                    // Open/close arrow and a folder in place of the thumbnail.
                    let ar = Rect::from_center_size(pos2(x0 + 9.0, rect.center().y), vec2(18.0, 22.0));
                    let r = ui.interact(ar, ui.scope_id().with(("fold", id)), Sense::click());
                    let col = if r.hovered() { th().text } else { th().text_dim };
                    let c = ar.center();
                    let tri = if open {
                        vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)]
                    } else {
                        vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)]
                    };
                    p.add(Shape::convex_polygon(tri, col, Stroke::NONE));
                    if r.clicked() {
                        self.canvas.layers[i].open = !open;
                    }
                    arrow_resp = Some(r);
                    thumb_at = Rect::from_center_size(pos2(x0 + 34.0, rect.center().y), vec2(24.0, 24.0));
                    theme::folder(&p, pos2(x0 + 34.0, rect.center().y), 18.0, Stroke::new(theme::crisp_width(ui.ctx().pixels_per_point()), th().text_dim));
                    if self.canvas.layers[i].mask.is_some() {
                        let k = rect.height() - 8.0;
                        let mr = Rect::from_min_size(pos2(x0 + 50.0, rect.min.y + 4.0), vec2(k, k));
                        self.mask_box(ui, i, mr, selected, self.canvas.layers[i].mask_on);
                        mr.max.x + 10.0
                    } else {
                        x0 + 54.0
                    }
                } else {
                    // Thumbnail, indented with a hook arrow when clipped to the layer below
                    let indent = if clipped { 14.0 } else { 0.0 };
                    if clipped {
                        let x = x0 + 4.0;
                        let (y0, y1) = (rect.max.y - 38.0_f32.min(rect.height() - 8.0), rect.max.y - 4.0);
                        let st = Stroke::new(1.5, th().accent);
                        p.line_segment([pos2(x - 3.0, y0), pos2(x + 1.0, y0)], st);
                        p.line_segment([pos2(x + 1.0, y0), pos2(x + 1.0, y1)], st);
                        p.line_segment([pos2(x - 2.5, y1 - 4.0), pos2(x + 1.0, y1)], st);
                        p.line_segment([pos2(x + 4.5, y1 - 4.0), pos2(x + 1.0, y1)], st);
                    }
                    let [tw, tall] = self.ui.layers.thumb();
                    let thumb = Rect::from_min_size(pos2(x0 + indent, rect.min.y + 4.0), vec2(tw - indent, tall));
                    p.rect_filled(thumb, CornerRadius::same(3), th().chrome);
                    thumb_at = thumb;
                    if self.canvas.layers[i].adjust.is_some() {
                        theme::icon(&p, Rect::from_center_size(thumb.center(), vec2(26.0, 26.0)), Icon::Adjust, th().text_dim);
                    } else if self.canvas.layers[i].fill.as_deref().is_some_and(|f| crate::fillui::swatch(&p, thumb, f)) {
                    } else if let Some(t) = self.thumbs.get(&id) {
                        p.image(t.id, thumb, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    let (has_mask, mask_on) = {
                        let l = &self.canvas.layers[i];
                        (l.mask.is_some(), l.mask_on)
                    };
                    let on_mask = selected && has_mask && self.canvas.edit_mask;
                    p.rect_stroke(thumb, CornerRadius::same(3), frame(selected && has_mask && !on_mask), StrokeKind::Outside);
                    if has_mask {
                        // Click the picture to paint pixels, the mask to paint the mask.
                        let tr = ui.interact(thumb, ui.scope_id().with(("pix", id)), Sense::click());
                        if tr.clicked() {
                            self.click_layer(ui, i, true);
                            self.actions.push(Action::EditMask(false));
                        }
                        let mr = Rect::from_min_size(pos2(thumb.max.x + 5.0, thumb.min.y), vec2(tall, tall));
                        self.mask_box(ui, i, mr, on_mask, mask_on);
                        mr.max.x + 10.0
                    } else {
                        thumb.max.x + 10.0
                    }
                };
                let arrow_hovered = arrow_resp.as_ref().is_some_and(|r| r.hovered());
                // Name or rename field
                let ty = rect.center().y - 14.0;
                let renaming = matches!(&self.ui.rename, Some((rid, _)) if *rid == id);
                if renaming {
                    let tr = Rect::from_min_size(pos2(text_x, ty - 4.0), vec2(rect.max.x - text_x - 6.0, 22.0));
                    let mut done = false;
                    if let Some((_, buf)) = self.ui.rename.as_mut() {
                        let r = ui.put(tr, egui::TextEdit::singleline(buf));
                        r.request_focus();
                        if r.lost_focus() {
                            done = true;
                        }
                    }
                    if done {
                        if let Some((_, buf)) = self.ui.rename.take() {
                            let buf = buf.trim().to_string();
                            if !buf.is_empty() && buf != name {
                                let before = self.canvas.layers[i].props();
                                self.canvas.layers[i].name = buf;
                                self.canvas.record_props(id, before);
                            }
                        }
                    }
                } else {
                    p.text(pos2(text_x, ty), Align2::LEFT_TOP, &name, FontId::proportional(theme::BODY), th().text);
                    let mut info = Vec::new();
                    if blend != 0 {
                        info.push(BLEND_NAMES[blend as usize].to_string());
                    }
                    if opacity < 0.999 {
                        info.push(format!("{:.0}%", opacity * 100.0));
                    }
                    if lock {
                        info.push("locked alpha".into());
                    }
                    if let Some(s) = &self.canvas.layers[i].style {
                        info.push(if s.set.on { "fx" } else { "fx off" }.into());
                    }
                    match self.canvas.layers[i].source.as_deref() {
                        Some(s) => info.push(s.kind()),
                        None => {}
                    }
                    if !info.is_empty() {
                        p.text(pos2(text_x, ty + 18.0), Align2::LEFT_TOP, info.join("  "), FontId::proportional(10.5), th().text_dim);
                    }
                }
                if resp.clicked() && !eye_resp.hovered() && !arrow_hovered {
                    self.click_layer(ui, i, resp.interact_pointer_pos().is_some_and(|q| thumb_at.contains(q)));
                }
                if resp.double_clicked() {
                    // Like Photoshop: an adjustment layer opens its settings, its name renames.
                    let on_name = ui.ctx().pointer_latest_pos().is_some_and(|q| q.x >= text_x);
                    if self.canvas.layers[i].adjust.as_deref().is_some_and(|a| a.editable()) && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::EditAdjust);
                    } else if self.canvas.layers[i].fill.is_some() && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::EditFill);
                    } else if matches!(self.canvas.layers[i].source.as_deref(), Some(crate::source::Source::File(_))) && !on_name {
                        self.canvas.active = i;
                        let inside = self.canvas.active_object().is_some();
                        self.actions.push(if inside { Action::Object(crate::object::Cmd::Edit) } else { Action::OpenFile });
                    } else if self.canvas.layers[i].source.is_some() && !on_name {
                        self.canvas.active = i;
                        self.tool = match self.canvas.layers[i].source.as_deref() {
                            Some(crate::source::Source::Text(_)) => Tool::Text,
                            Some(crate::source::Source::Rays(_)) => Tool::Panel,
                            _ => Tool::Path,
                        };
                    } else if self.canvas.layers[i].pixels() && !on_name {
                        self.canvas.active = i;
                        self.actions.push(Action::StyleDialog);
                    } else {
                        self.ui.rename = Some((id, name.clone()));
                    }
                }
                if resp.secondary_clicked() && !self.canvas.is_picked(i) {
                    self.canvas.pick_only(i);
                }
                resp.context_menu(|ui| self.row_menu(ui));
                if resp.drag_started() && !flat {
                    self.ui.layer_drag = Some(i);
                }
                if resp.drag_stopped() {
                    if let (Some(src), Some(pos)) = (self.ui.layer_drag.take(), ui.ctx().pointer_latest_pos()) {
                        dropped = Some((src, pos));
                    }
                }
            }
        });
        if let Some(src) = self.ui.layer_drag {
            if let Some(pos) = ui.ctx().pointer_latest_pos() {
                if let Some((_, r)) = rows.iter().find(|(_, r)| r.contains(pos)) {
                    ui.painter().rect_stroke(*r, CornerRadius::same(6), Stroke::new(1.5, th().accent), StrokeKind::Inside);
                }
                let _ = src;
            }
        }
        if let Some((src, pos)) = dropped {
            if let Some((dst, _)) = rows.iter().find(|(_, r)| r.contains(pos)) {
                self.canvas.drop_picks(src, *dst);
            }
        }
        self.ui.layer_rows = rows;
    }

    /// The picture of layer `i`'s mask: a click paints on it, Shift+click switches it off.
    fn mask_box(&mut self, ui: &mut Ui, i: usize, mr: Rect, active: bool, on: bool) {
        let (id, p) = (self.canvas.layers[i].id, ui.painter().clone());
        p.rect_filled(mr, CornerRadius::same(3), Color32::BLACK);
        if let Some(t) = self.thumbs.get(&(id ^ crate::app::MASK_THUMB)) {
            p.image(t.id, mr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        p.rect_stroke(mr, CornerRadius::same(3), frame(active), StrokeKind::Outside);
        if !on {
            p.line_segment([mr.left_top(), mr.right_bottom()], Stroke::new(2.0, th().danger));
            p.line_segment([mr.right_top(), mr.left_bottom()], Stroke::new(2.0, th().danger));
        }
        let r = ui.interact(mr, ui.scope_id().with(("mask", id)), Sense::click()).tip("Layer mask: click to paint on it, Shift+click switches it off and on, Ctrl+click selects it");
        if r.clicked() {
            self.canvas.pick_only(i);
            if ui.input(|i| i.modifiers.command) {
                self.actions.push(Action::Sel(crate::selcmd::Act::FromMask));
            } else if ui.input(|i| i.modifiers.shift) {
                self.canvas.toggle_mask_on();
            } else {
                self.actions.push(Action::EditMask(true));
            }
        }
    }

    /// A click on row `i`: alone, with Ctrl one more or less, with Shift everything from the
    /// last one clicked. Ctrl on the thumbnail or folder loads the pixels as a selection instead.
    fn click_layer(&mut self, ui: &Ui, i: usize, thumb: bool) {
        let m = ui.input(|inp| inp.modifiers);
        let id = self.canvas.layers[i].id;
        if m.command && thumb {
            self.canvas.pick_only(i);
            self.actions.push(if self.canvas.layers[i].group { Action::Sel(crate::selcmd::Act::FromGroup) } else { Action::SelectLayerPixels });
        } else if m.command {
            self.canvas.pick_toggle(i);
        } else if m.shift {
            let from = self.ui.pick_from.and_then(|f| self.canvas.index_of(f)).unwrap_or(self.canvas.active);
            let rows = self.canvas.open_rows();
            self.canvas.pick_range(from, i, &rows);
            return;
        } else {
            self.canvas.pick_only(i);
        }
        self.ui.pick_from = Some(id);
    }
}
