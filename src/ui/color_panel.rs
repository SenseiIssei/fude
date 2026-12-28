//! The colour panel: wheel, current colour and palettes.

use egui::{Color32, CornerRadius, pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App, hsv_to_rgb, rgb_to_hsv};
use crate::theme::{th, Tip};
use super::c32;

/// HSV wheel: hue ring around a saturation / value square.
pub(super) fn color_wheel_in(ui: &mut Ui, rect: Rect, id: egui::Id, hsv: &mut [f32; 3], zone: &mut u8) -> bool {
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let size = rect.width();
    let c = rect.center();
    let r_out = size * 0.5 - 2.0;
    let r_in = r_out * 0.82;
    let half = r_in * 0.68;
    let sq = Rect::from_center_size(c, vec2(half * 2.0, half * 2.0));
    let p = ui.painter_at(rect);
    // Meshes get no anti-aliasing from egui, so the ring fades out over one screen pixel
    // on both edges itself.
    let feather = 0.5 / ui.ctx().pixels_per_point();
    let mut mesh = egui::Mesh::default();
    let n = 180;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let a = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let col = c32(hsv_to_rgb(t, 1.0, 1.0));
        let (s, co) = a.sin_cos();
        for (r, k) in [(r_in - feather, Color32::TRANSPARENT), (r_in + feather, col), (r_out - feather, col), (r_out + feather, Color32::TRANSPARENT)] {
            mesh.colored_vertex(pos2(c.x + co * r, c.y + s * r), k);
        }
        if i > 0 {
            let b = (i * 4) as u32;
            for k in 0..3 {
                let (a0, a1, b0, b1) = (b - 4 + k, b - 3 + k, b + k, b + 1 + k);
                mesh.add_triangle(a0, a1, b0);
                mesh.add_triangle(a1, b1, b0);
            }
        }
    }
    p.add(Shape::mesh(mesh));

    let mut mesh = egui::Mesh::default();
    let g = 16;
    for j in 0..=g {
        for i in 0..=g {
            let (sx, vy) = (i as f32 / g as f32, j as f32 / g as f32);
            let col = c32(hsv_to_rgb(hsv[0], sx, 1.0 - vy));
            mesh.colored_vertex(pos2(sq.min.x + sx * sq.width(), sq.min.y + vy * sq.height()), col);
        }
    }
    for j in 0..g {
        for i in 0..g {
            let a = (j * (g + 1) + i) as u32;
            let b = a + 1;
            let cc = a + (g + 1) as u32;
            let d = cc + 1;
            mesh.add_triangle(a, b, cc);
            mesh.add_triangle(b, d, cc);
        }
    }
    p.add(Shape::mesh(mesh));
    p.rect_stroke(sq, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_black_alpha(90)), StrokeKind::Outside);

    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        if resp.drag_started() || resp.clicked() || *zone == 0 {
            let d = (pos - c).length();
            *zone = if d >= r_in - 3.0 && d <= r_out + 6.0 {
                1
            } else if sq.expand(6.0).contains(pos) {
                2
            } else {
                3
            };
        }
        match *zone {
            1 => {
                let v = pos - c;
                let a = v.y.atan2(v.x) + std::f32::consts::FRAC_PI_2;
                hsv[0] = (a / std::f32::consts::TAU).rem_euclid(1.0);
                changed = true;
            }
            2 => {
                hsv[1] = ((pos.x - sq.min.x) / sq.width()).clamp(0.0, 1.0);
                hsv[2] = 1.0 - ((pos.y - sq.min.y) / sq.height()).clamp(0.0, 1.0);
                changed = true;
            }
            _ => {}
        }
    }
    if !resp.dragged() && !resp.is_pointer_button_down_on() {
        *zone = 0;
    }

    let a = hsv[0] * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    let hm = pos2(c.x + a.cos() * (r_in + r_out) * 0.5, c.y + a.sin() * (r_in + r_out) * 0.5);
    let hr = (r_out - r_in) * 0.5;
    p.circle_filled(hm, hr, c32(hsv_to_rgb(hsv[0], 1.0, 1.0)));
    p.circle_stroke(hm, hr, Stroke::new(2.0, Color32::WHITE));
    p.circle_stroke(hm, hr + 1.5, Stroke::new(1.0, Color32::from_black_alpha(160)));
    let sm = pos2(sq.min.x + hsv[1] * sq.width(), sq.min.y + (1.0 - hsv[2]) * sq.height());
    p.circle_filled(sm, 6.5, c32(hsv_to_rgb(hsv[0], hsv[1], hsv[2])));
    p.circle_stroke(sm, 6.5, Stroke::new(2.0, Color32::WHITE));
    p.circle_stroke(sm, 8.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
    changed
}

/// A labelled colour rail:`value` is 0..1, shown as 0..`scale`; `col(t)` paints the rail.
pub(super) fn gradient_slider(ui: &mut Ui, label: &str, value: &mut f32, scale: f32, col: impl Fn(f32) -> [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized(vec2(12.0, 18.0), egui::Label::new(egui::RichText::new(label).color(th().text_dim).size(11.5)));
        let w = (ui.available_width() - 52.0).max(60.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 18.0), Sense::click_and_drag());
        let rail = rect.shrink2(vec2(0.0, 4.0));
        let p = ui.painter();
        let mut mesh = egui::Mesh::default();
        let n = 32;
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let c = c32(col(t));
            let x = rail.min.x + t * rail.width();
            mesh.colored_vertex(pos2(x, rail.min.y), c);
            mesh.colored_vertex(pos2(x, rail.max.y), c);
            if i > 0 {
                let b = (i * 2) as u32;
                mesh.add_triangle(b - 2, b - 1, b);
                mesh.add_triangle(b - 1, b + 1, b);
            }
        }
        p.add(Shape::mesh(mesh));
        p.rect_stroke(rail, CornerRadius::same(2), Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Outside);
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - rail.min.x) / rail.width()).clamp(0.0, 1.0);
            if (t - *value).abs() > 1e-5 {
                *value = t;
                changed = true;
            }
        }
        let kx = rail.min.x + value.clamp(0.0, 1.0) * rail.width();
        let knob = Rect::from_center_size(pos2(kx, rect.center().y), vec2(6.0, 16.0));
        p.rect_filled(knob, CornerRadius::same(2), c32(col(*value)));
        p.rect_stroke(knob, CornerRadius::same(2), Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
        let mut shown = (*value * scale).round();
        let r = ui.add(egui::DragValue::new(&mut shown).range(0.0..=scale).speed(1.0).max_decimals(0));
        if r.changed() {
            *value = (shown / scale).clamp(0.0, 1.0);
            changed = true;
        }
    });
    changed
}

impl App {
    pub(super) fn color_panel(&mut self, ui: &mut Ui) {
        match self.ui.color_mode {
            0 => {
                let size = ui.available_width().min(212.0);
                ui.vertical_centered(|ui| {
                    if self.colour.disc {
                        self.colour_disc(ui, size);
                        return;
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                    let id = ui.scope_id().with("wheel");
                    if color_wheel_in(ui, rect, id, &mut self.hsv, &mut self.ui.wheel_zone) {
                        self.color = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
                    }
                    // Where the colours of the harmony lie on the ring.
                    let ring = (size * 0.5 - 2.0) * 0.91;
                    for h in crate::colours::harmony(self.colour.harmony, self.hsv) {
                        let q = crate::colours::on_disc(h[0], 1.0);
                        let c = c32(hsv_to_rgb(h[0], h[1], h[2]));
                        ui.painter().circle(rect.center() + vec2(q[0], q[1]) * ring, 4.5, c, Stroke::new(1.5, Color32::WHITE));
                    }
                });
                self.wheel_extras(ui);
            }
            1 => self.color_sliders(ui),
            2 => self.shades(ui),
            _ => self.mixer_pane(ui),
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(36.0, 22.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(5), c32(self.color));
            // Next to it what was painted with last; a click goes back to it.
            if let Some(last) = self.recent.first().copied().filter(|l| (0..3).any(|k| (l[k] - self.color[k]).abs() > 0.002)) {
                let half = Rect::from_min_max(pos2(r.center().x, r.min.y), r.max);
                ui.painter().rect_filled(half, CornerRadius { nw: 0, sw: 0, ne: 5, se: 5 }, c32(last));
                if ui.interact(half, ui.scope_id().with("last colour"), Sense::click()).tip("The colour painted with last").clicked() {
                    self.set_color(last);
                }
            }
            ui.painter().rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, Color32::from_white_alpha(30)), StrokeKind::Inside);
            let rgb = [(self.color[0] * 255.0).round() as u8, (self.color[1] * 255.0).round() as u8, (self.color[2] * 255.0).round() as u8];
            if rgb != self.ui.hex_for {
                self.ui.hex = format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                self.ui.hex_for = rgb;
            }
            ui.label("#");
            let resp = ui.add(egui::TextEdit::singleline(&mut self.ui.hex).desired_width(64.0).char_limit(6));
            if resp.changed() && self.ui.hex.len() == 6 {
                if let Ok(v) = u32::from_str_radix(&self.ui.hex, 16) {
                    let c = [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0];
                    self.set_color(c);
                    self.ui.hex_for = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                }
            }
            let hsv = rgb_to_hsv(self.color);
            ui.label(egui::RichText::new(format!("H{:.0} S{:.0} V{:.0}", self.hsv[0] * 360.0, hsv[1] * 100.0, hsv[2] * 100.0)).color(th().text_dim).size(11.0));
        });
        ui.add_space(4.0);
        // Palette row: recent colours or a saved palette.
        if self.palette_sel.is_some_and(|i| i >= self.palettes.len()) {
            self.palette_sel = None;
        }
        let mut save = false;
        ui.horizontal(|ui| {
            let name = self.palette_sel.map(|i| self.palettes[i].name.clone()).unwrap_or_else(|| "Recent colours".into());
            egui::ComboBox::from_id_salt("palette").selected_text(name).width(130.0).show_ui(ui, |ui| {
                save |= ui.selectable_value(&mut self.palette_sel, None, "Recent colours").changed();
                for (i, p) in self.palettes.iter().enumerate() {
                    save |= ui.selectable_value(&mut self.palette_sel, Some(i), &p.name).changed();
                }
            });
            match self.palette_sel {
                Some(i) => {
                    if ui.small_button("+").tip("Add the current colour").clicked() {
                        let c = self.color;
                        let cols = &mut self.palettes[i].colors;
                        if !cols.iter().any(|x| (0..3).all(|k| (x[k] - c[k]).abs() < 0.002)) {
                            cols.push(c);
                            save = true;
                        }
                    }
                    if ui.small_button("Delete").tip("Delete this palette").clicked() {
                        self.palettes.remove(i);
                        self.palette_sel = None;
                        save = true;
                    }
                }
                None => {
                    if ui.small_button("Save").tip("Keep the recent colours as a palette").clicked() {
                        self.actions.push(Action::SavePalette);
                    }
                }
            }
            ui.menu_button("...", |ui| {
                for (n, tip, a) in [
                    ("Import...", "A .gpl, .aco or .ase palette, or the colours of a picture", Action::ImportPalette),
                    ("Export...", "The palette shown as .gpl, .aco or .ase", Action::ExportPalette),
                    ("From this picture", "Typical colours of the picture, or of the selection", Action::PaletteFromPicture),
                ] {
                    if ui.button(n).tip(tip).clicked() {
                        self.actions.push(a);
                        ui.close();
                    }
                }
            })
            .response
            .tip("Import, export and palettes from pictures");
        });
        if let Some(i) = self.palette_sel {
            if let Some(p) = self.palettes.get_mut(i) {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Name").color(th().text_dim).size(11.0));
                    save |= ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(140.0)).lost_focus();
                });
            }
        }
        // Swatches: an even grid across the panel, each with a faint rim so black and near
        // black still show on the dark panel. Recent colours fill two rows at most.
        let colors: Vec<[f32; 3]> = match self.palette_sel {
            Some(i) => self.palettes[i].colors.clone(),
            None => self.recent.clone(),
        };
        let gap = 4.0;
        let avail = ui.available_width();
        let cols = ((avail + gap) / (20.0 + gap)).floor().max(1.0) as usize;
        let cell = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
        let shown = colors.len().min(cols * if self.palette_sel.is_some() { 60 } else { 3 });
        let rows = shown.div_ceil(cols);
        let (area, _) = ui.allocate_exact_size(vec2(avail, (rows as f32 * (cell.min(22.0) + gap) - gap).max(0.0)), Sense::hover());
        let h = cell.min(22.0);
        let mut pick = None;
        let mut remove = None;
        for (k, c) in colors.iter().take(shown).enumerate() {
            let (row, col) = (k / cols, k % cols);
            let r = Rect::from_min_size(area.min + vec2(col as f32 * (cell + gap), row as f32 * (h + gap)), vec2(cell, h));
            let resp = ui.interact(r, ui.scope_id().with(("swatch", k)), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(4), c32(*c));
            let rim = if resp.hovered() { Stroke::new(1.5, th().text) } else { Stroke::new(1.0, if th().light { Color32::from_black_alpha(40) } else { Color32::from_white_alpha(26) }) };
            p.rect_stroke(r, CornerRadius::same(4), rim, StrokeKind::Inside);
            if resp.secondary_clicked() {
                remove = Some(k);
            }
            let tip = if self.palette_sel.is_some() { "
Right click removes it" } else { "" };
            if resp.tip(format!("#{:02X}{:02X}{:02X}{tip}", (c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8)).clicked() {
                pick = Some(*c);
            }
        }
        if let (Some(k), Some(i)) = (remove, self.palette_sel) {
            self.palettes[i].colors.remove(k);
            save = true;
        }
        if let Some(c) = pick {
            self.set_color(c);
        }
        if save && self.persist {
            crate::app::save_palettes(&self.palettes);
            self.save_settings();
        }
    }
}
