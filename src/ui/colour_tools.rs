//! The colour panel's other ways to a colour: sliders in five models, the disc with a
//! gamut mask, harmonies and shades.

use egui::{Color32, CornerRadius, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::app::{App, hsv_to_rgb};
use crate::colours::{self, HARMONIES, MASKS, MODELS, Mask, PATCHES, SHADES, Sliders};
use crate::settings::Settings;
use crate::theme::{Tip, th};
use super::c32;
use super::color_panel::gradient_slider;

/// The tabs of the colour panel.
pub const TABS: [&str; 4] = ["Wheel", "Sliders", "Shades", "Mixer"];

pub struct State {
    pub sliders: Sliders,
    /// Which models have their sliders out, one bit each.
    pub models: u8,
    pub harmony: usize,
    /// The disc of hue and saturation instead of the ring with a square.
    pub disc: bool,
    pub mask: Option<Mask>,
    /// Corners of the mask can be dragged.
    pub edit: bool,
    /// Where the disc was last drawn.
    pub at: Rect,
    grab: Option<(usize, usize)>,
}

impl State {
    pub fn load(s: &Settings) -> Self {
        Self {
            sliders: Sliders::default(),
            models: s.usize("colour_models", 0b01001) as u8 & 0b11111,
            harmony: s.usize("harmony", 0).min(HARMONIES.len() - 1),
            disc: s.usize("colour_disc", 0) == 1,
            mask: Mask::from_text(s.text("gamut_mask")),
            edit: false,
            at: Rect::ZERO,
            grab: None,
        }
    }

    pub fn store(&self, s: &mut Settings) {
        s.set("colour_models", self.models);
        s.set("harmony", self.harmony);
        s.set("colour_disc", self.disc as u8);
        match &self.mask {
            Some(m) => s.set("gamut_mask", m.to_text()),
            None => s.remove("gamut_mask"),
        }
    }
}

impl App {
    /// Sliders of the chosen models, each rail showing the colours it leads to.
    pub(super) fn color_sliders(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (m, (name, _)) in MODELS.iter().enumerate() {
                let on = self.colour.models >> m & 1 == 1;
                if ui.selectable_label(on, *name).tip("Show or hide these sliders").clicked() {
                    self.colour.models ^= 1 << m;
                }
            }
        });
        self.colour.sliders.follow(self.color, None);
        let out = self.colour.models;
        for (m, (_, names)) in MODELS.iter().enumerate().filter(|(m, _)| out >> m & 1 == 1) {
            ui.add_space(3.0);
            let was = self.colour.sliders.vals[m];
            let mut v = was;
            let mut changed = false;
            ui.push_id(m, |ui| {
                for (i, n) in names.iter().enumerate() {
                    let rail = |t: f32| {
                        let mut q = was;
                        q[i] = t;
                        match (m, i) {
                            // A hue is told by its full colour, and black still shows what comes.
                            (0, 0) => [q[1], q[2]] = [1.0, 1.0],
                            (1, 0) => [q[1], q[2]] = [1.0, 0.5],
                            (2, 2) => [q[0], q[1]] = [0.72, 0.4],
                            (0, 1) => q[2] = q[2].max(0.15),
                            (1, 1) => q[2] = q[2].clamp(0.15, 0.85),
                            _ => {}
                        }
                        colours::from_model(m, q)
                    };
                    changed |= gradient_slider(ui, n, &mut v[i], colours::span(m, i), rail);
                }
            });
            if changed {
                self.colour.sliders.vals[m] = v;
                self.set_color(colours::from_model(m, v));
                if m == 0 {
                    self.hsv = [v[0], v[1], v[2]];
                }
                self.colour.sliders.follow(self.color, Some(m));
            }
        }
    }

    /// Hue around, saturation outwards, the value on a slider below.
    pub(super) fn colour_disc(&mut self, ui: &mut Ui, size: f32) {
        let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
        self.colour.at = rect;
        let (c, r) = (rect.center(), size * 0.5 - 4.0);
        let to = |p: [f32; 2]| pos2(c.x + p[0] * r, c.y + p[1] * r);
        let v = self.hsv[2];
        let p = ui.painter_at(rect);
        const RINGS: u32 = 8;
        const TURNS: u32 = 90;
        let mut mesh = egui::Mesh::default();
        for j in 0..=RINGS + 1 {
            // The last ring fades out over a pixel.
            let edge = 0.5 / ui.ctx().pixels_per_point() / r;
            let s = if j <= RINGS { (j as f32 / RINGS as f32).min(1.0 - edge) } else { 1.0 + edge };
            for i in 0..=TURNS {
                let h = i as f32 / TURNS as f32;
                let col = if j <= RINGS { c32(hsv_to_rgb(h, s, v.max(0.25))) } else { Color32::TRANSPARENT };
                mesh.colored_vertex(to(colours::on_disc(h, s)), col);
                if i > 0 && j > 0 {
                    let b = j * (TURNS + 1) + i;
                    let a = b - TURNS - 1;
                    mesh.add_triangle(a - 1, a, b);
                    mesh.add_triangle(a - 1, b, b - 1);
                }
            }
        }
        p.add(Shape::mesh(mesh));
        if let Some(m) = &self.colour.mask {
            for s in m.turned() {
                let pts: Vec<egui::Pos2> = s.iter().map(|q| to(*q)).collect();
                p.add(Shape::closed_line(pts.clone(), Stroke::new(3.0, Color32::from_black_alpha(150))));
                p.add(Shape::closed_line(pts.clone(), Stroke::new(1.5, Color32::WHITE)));
                if self.colour.edit {
                    for q in pts {
                        p.circle(q, 4.5, Color32::WHITE, Stroke::new(1.0, Color32::BLACK));
                    }
                }
            }
        }
        if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.clicked()) {
            let q = [(at.x - c.x) / r, (at.y - c.y) / r];
            if ui.input(|i| i.pointer.primary_pressed()) {
                self.colour.grab = self.colour.mask.as_ref().filter(|_| self.colour.edit).and_then(|m| {
                    let far = |p: &[f32; 2]| to(*p).distance(at);
                    let shapes = m.turned();
                    let all = shapes.iter().enumerate().flat_map(|(s, v)| v.iter().enumerate().map(move |(i, p)| ((s, i), far(p))));
                    all.filter(|a| a.1 < 10.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|a| a.0)
                });
            }
            match (self.colour.grab, &mut self.colour.mask) {
                (Some((s, i)), Some(m)) => m.pull(s, i, q),
                (_, mask) => {
                    let [h, s] = colours::from_disc(mask.as_ref().map_or(q, |m| m.clamp(q)));
                    // In the very middle the hue stays what it was.
                    self.hsv = [if s < 0.004 { self.hsv[0] } else { h }, s, v];
                    self.color = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
                }
            }
        } else {
            self.colour.grab = None;
        }
        let q = to(colours::on_disc(self.hsv[0], self.hsv[1]));
        p.circle(q, 6.0, c32(self.color), Stroke::new(2.0, Color32::WHITE));
        p.circle_stroke(q, 7.5, Stroke::new(1.0, Color32::from_black_alpha(160)));
        for h in colours::harmony(self.colour.harmony, self.hsv) {
            let q = to(colours::on_disc(h[0], h[1]));
            p.circle(q, 4.0, c32(hsv_to_rgb(h[0], h[1], h[2])), Stroke::new(1.5, Color32::WHITE));
        }
    }

    /// Below the wheel: which wheel, the gamut mask and the colours that go along.
    pub(super) fn wheel_extras(&mut self, ui: &mut Ui) {
        if self.colour.disc {
            let mut v = self.hsv[2];
            let [h, s, _] = self.hsv;
            if gradient_slider(ui, "V", &mut v, 100.0, |t| hsv_to_rgb(h, s, t)) {
                self.hsv[2] = v;
                self.color = hsv_to_rgb(h, s, v);
            }
        }
        ui.horizontal(|ui| {
            if ui.selectable_label(self.colour.disc, "Disc").tip("Hue around and saturation outwards, instead of the ring with a square").clicked() {
                self.colour.disc = !self.colour.disc;
                if !self.colour.disc {
                    self.colour.mask = None;
                }
            }
            let name = if self.colour.mask.is_some() { "Gamut mask" } else { "No gamut mask" };
            egui::ComboBox::from_id_salt("gamut mask").width(104.0).selected_text(name).show_ui(ui, |ui| {
                if ui.selectable_label(self.colour.mask.is_none(), "No gamut mask").clicked() {
                    self.colour.mask = None;
                }
                for (k, n) in MASKS.iter().enumerate() {
                    if ui.selectable_label(false, *n).clicked() {
                        self.colour.mask = Some(Mask { turn: self.hsv[0] * 360.0, ..Mask::preset(k) });
                        self.colour.disc = true;
                    }
                }
            });
            if let Some(m) = &mut self.colour.mask {
                let mut t = m.turn.rem_euclid(360.0);
                if ui.add(egui::DragValue::new(&mut t).speed(1.0).max_decimals(0).suffix("°")).tip("Turns the mask").changed() {
                    m.turn = t.rem_euclid(360.0);
                }
                ui.toggle_value(&mut self.colour.edit, "Edit").tip("Drag the corners of the mask");
            }
        });
        let all = colours::harmony(self.colour.harmony, self.hsv);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("harmony").width(136.0).selected_text(HARMONIES[self.colour.harmony].0).show_ui(ui, |ui| {
                for (k, (n, _)) in HARMONIES.iter().enumerate() {
                    ui.selectable_value(&mut self.colour.harmony, k, *n);
                }
            });
            for h in all {
                let c = hsv_to_rgb(h[0], h[1], h[2]);
                if patch(ui, vec2(26.0, 20.0), c, false).clicked() {
                    self.hsv = h;
                    self.color = c;
                }
            }
        });
    }

    /// Rows of colours next to the current one: lighter, stronger, another hue, warmer,
    /// and on the way to the background colour.
    pub(super) fn shades(&mut self, ui: &mut Ui) {
        let (c, bg) = (self.color, self.bg);
        ui.spacing_mut().item_spacing = vec2(2.0, 4.0);
        let w = ((ui.available_width() - 52.0) / PATCHES as f32 - 2.0).max(10.0);
        for (row, name) in SHADES.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(48.0, 22.0), egui::Label::new(egui::RichText::new(*name).color(th().text_dim).size(11.5)));
                for i in 0..PATCHES {
                    let s = colours::shade(row, i, c, bg);
                    if patch(ui, vec2(w, 22.0), s, row < 4 && i == PATCHES / 2).clicked() {
                        self.set_color(s);
                    }
                }
            });
        }
        ui.label(egui::RichText::new("The last row mixes with the background colour").color(th().text_dim).size(11.0));
    }
}

/// A colour to click on.
fn patch(ui: &mut Ui, size: egui::Vec2, c: [f32; 3], marked: bool) -> egui::Response {
    let (r, resp): (Rect, _) = ui.allocate_exact_size(size, Sense::click());
    let rim = if resp.hovered() || marked { Stroke::new(1.5, th().text) } else { Stroke::new(1.0, if th().light { Color32::from_black_alpha(40) } else { Color32::from_white_alpha(26) }) };
    ui.painter().rect_filled(r, CornerRadius::same(3), c32(c));
    ui.painter().rect_stroke(r, CornerRadius::same(3), rim, StrokeKind::Inside);
    resp.tip(format!("#{}", crate::app::hex(c)))
}
