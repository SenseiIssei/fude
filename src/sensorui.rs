//! The dynamics of a brush in its settings: one row for each link between a setting and a
//! sensor, with a curve to bend it, and the special ways to put paint down.

use egui::{pos2, vec2, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Ui};

use crate::brush::{Brush, TIP_HAIRS};
use crate::sensors::{Curve, Link, Param, Sensor, MAX_LINKS, MAX_POINTS};
use crate::theme::{th, Tip};
use crate::ui::pct_slider;

/// Everything of `Brush::dy`, below the plain settings.
pub fn dynamics(ui: &mut Ui, b: &mut Brush) {
    let n = b.dy.links.len();
    let title = if n > 0 { format!("Dynamics ({n})") } else { "Dynamics".to_string() };
    egui::CollapsingHeader::new(title).id_salt("brush-dynamics").default_open(n > 0).show(ui, |ui| {
        let mut gone = None;
        for (i, l) in b.dy.links.iter_mut().enumerate() {
            if link_row(ui, i, l) {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            b.dy.links.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(b.dy.links.len() < MAX_LINKS, egui::Button::new("Add")).tip("Let a setting follow the pen, the stroke or chance. Several rows on one setting work together").clicked() {
                b.dy.links.push(next_link(&b.dy.links));
            }
            if n == 0 {
                crate::theme::hint(ui, "A setting follows the pen, the stroke or chance");
            }
        });
    });
    let special = b.tip == TIP_HAIRS || b.dy.flip != [false; 2] || b.dy.noise + b.dy.wet + b.dy.air > 0.0;
    egui::CollapsingHeader::new("Paint").id_salt("brush-paint").default_open(special).show(ui, |ui| {
        egui::Grid::new("brush-paint-grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            if b.tip == TIP_HAIRS && !b.smudge {
                if b.dy.hair == [0.0; 2] {
                    b.dy.hair = [0.4; 2];
                }
                ui.label("Hairs").tip("How many hairs the tip has. Its hardness says how low the brush is held, so more of them touch");
                pct_slider(ui, &mut b.dy.hair[0], "");
                ui.end_row();
                ui.label("Hair thickness");
                pct_slider(ui, &mut b.dy.hair[1], "");
                ui.end_row();
            }
            ui.label("Flip tip").tip("Mirrors the tip sideways or turns it upside down");
            ui.horizontal(|ui| {
                ui.checkbox(&mut b.dy.flip[0], "sideways");
                ui.checkbox(&mut b.dy.flip[1], "upside down");
            });
            ui.end_row();
            if !b.smudge {
                ui.label("Noise").tip("Speckles where the tip is not solid");
                pct_slider(ui, &mut b.dy.noise, "");
                ui.end_row();
                ui.label("Wet edges").tip("Paint gathers at the edge of the stroke and leaves its middle lighter, like watercolour");
                pct_slider(ui, &mut b.dy.wet, "");
                ui.end_row();
            }
            ui.label("Airbrush").tip("Dabs a second while the pen rests, so the paint builds up. 0 turns it off");
            ui.add(egui::Slider::new(&mut b.dy.air, 0.0..=200.0).max_decimals(0).suffix(" /s"));
            ui.end_row();
        });
    });
}

/// A new row starts with a setting that has none yet.
fn next_link(have: &[Link]) -> Link {
    let p = [Param::Size, Param::Opacity, Param::Angle, Param::Hardness, Param::Hue].into_iter().find(|p| !have.iter().any(|l| l.param == *p)).unwrap_or(Param::Size);
    let s = match p {
        Param::Size => Sensor::Speed,
        Param::Angle | Param::Hue => Sensor::RandomDab,
        Param::Hardness => Sensor::Tilt,
        _ => Sensor::Pressure,
    };
    Link::new(p, s, if p == Param::Hue { 0.1 } else { 0.5 })
}

/// One link; true when it is to go.
fn link_row(ui: &mut Ui, i: usize, l: &mut Link) -> bool {
    let mut gone = false;
    ui.push_id(("link", i), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            egui::ComboBox::from_id_salt("param").width(104.0).selected_text(l.param.name()).show_ui(ui, |ui| {
                for (p, _, n) in Param::ALL {
                    if ui.selectable_value(&mut l.param, p, n).changed() && !p.signed() {
                        l.amount = l.amount.abs();
                    }
                }
            });
            let was = l.sensor;
            egui::ComboBox::from_id_salt("sensor").width(118.0).selected_text(l.sensor.name()).show_ui(ui, |ui| {
                for (s, _, n) in Sensor::ALL {
                    ui.selectable_value(&mut l.sensor, s, n);
                }
            });
            if l.sensor != was {
                l.span = l.sensor.default_span();
                l.repeat = false;
            }
            gone = ui.button("\u{d7}").tip("Remove this row").clicked();
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().slider_width = 72.0;
            let least = if l.param.signed() { -1.0 } else { 0.0 };
            ui.add(egui::Slider::new(&mut l.amount, least..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)))
                .tip(amount_tip(l.param));
            if let Some((lo, hi, unit)) = l.sensor.span() {
                let speed = (l.span * 0.01).max(0.01);
                ui.add(egui::DragValue::new(&mut l.span).range(lo..=hi).speed(speed).max_decimals(if hi > 100.0 { 0 } else { 2 }).suffix(unit)).tip("Where the sensor reaches its end");
            }
            if l.sensor.repeats() {
                ui.checkbox(&mut l.repeat, "Repeat").tip("Start over at the end instead of staying there");
            }
        });
        egui::CollapsingHeader::new(egui::RichText::new("Curve").size(crate::theme::SMALL)).id_salt("curve").show(ui, |ui| curve_editor(ui, &mut l.curve));
    });
    ui.add_space(3.0);
    gone
}

fn amount_tip(p: Param) -> &'static str {
    match p {
        Param::Angle => "How far the tip turns: 100% is a whole turn",
        Param::Hue => "How far the hue moves: 100% is the whole wheel",
        Param::Saturation | Param::Brightness => "How far the colour moves; below zero the other way",
        Param::Mix => "How far the colour goes towards the background colour",
        Param::FlipX | Param::FlipY => "The tip is flipped when the sensor times this is over a half",
        _ => "How far the sensor can take the setting down: 100% is all the way to nothing",
    }
}

/// The curve in a square: a click adds a point, dragging moves one, a right click takes it
/// away.
fn curve_editor(ui: &mut Ui, c: &mut Curve) {
    let size = 116.0;
    let (rect, bg) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let p = ui.painter_at(rect.expand(6.0));
    let t = th();
    p.rect_filled(rect, CornerRadius::same(4), t.chrome);
    for i in 1..4 {
        let f = i as f32 / 4.0;
        p.vline(rect.min.x + f * size, rect.y_range(), Stroke::new(1.0, t.line));
        p.hline(rect.x_range(), rect.min.y + f * size, Stroke::new(1.0, t.line));
    }
    let to = |q: [f32; 2]| pos2(rect.min.x + q[0] * size, rect.max.y - q[1] * size);
    let from = |q: Pos2| [((q.x - rect.min.x) / size).clamp(0.0, 1.0), ((rect.max.y - q.y) / size).clamp(0.0, 1.0)];
    let table = c.table();
    let last = (table.len() - 1) as f32;
    p.add(Shape::line(table.iter().enumerate().map(|(i, v)| to([i as f32 / last, *v])).collect(), Stroke::new(2.0, t.accent)));
    let n = c.0.len();
    let mut gone = None;
    for i in 0..n {
        let resp = ui.interact(Rect::from_center_size(to(c.0[i]), vec2(14.0, 14.0)), ui.scope_id().with(("point", i)), Sense::click_and_drag());
        if let Some(q) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
            // Points never pass each other, so the curve stays a curve.
            let lo = if i > 0 { c.0[i - 1][0] + 0.01 } else { 0.0 };
            let hi = if i + 1 < n { c.0[i + 1][0] - 0.01 } else { 1.0 };
            let [x, y] = from(q);
            c.0[i] = [x.clamp(lo.min(hi), hi.max(lo)), y];
        }
        if resp.secondary_clicked() && n > 2 {
            gone = Some(i);
        }
        let hot = resp.hovered() || resp.dragged();
        p.circle_filled(to(c.0[i]), 4.5, if hot { Color32::WHITE } else { Color32::from_gray(222) });
        p.circle_stroke(to(c.0[i]), 4.5, Stroke::new(1.0, Color32::BLACK));
    }
    if let Some(i) = gone {
        c.0.remove(i);
    } else if let Some(q) = bg.interact_pointer_pos().filter(|_| bg.clicked() && n < MAX_POINTS) {
        c.0.push(from(q));
        *c = std::mem::take(c).tidy();
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui.small_button("Straight").clicked() {
            *c = Curve::default();
        }
        if ui.small_button("Turn over").clicked() {
            *c = c.flipped();
        }
    });
    crate::theme::hint(ui, "Click adds a point, right click removes one");
}
