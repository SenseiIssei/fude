//! Polygon lasso and radial symmetry. Kept out of app.rs so the tool code there stays
//! a list of short hooks.

use std::time::Instant;

use egui::{pos2, Color32, Painter, Pos2, Shape, Stroke, Ui};

use crate::app::{App, Tool};
use crate::gpu::StampInstance;
use crate::raster::SelMode;
use crate::theme::{th, Tip};

/// A polygon lasso being clicked out: corners in document pixels.
pub struct Poly {
    pub pts: Vec<[f32; 2]>,
    pub mode: SelMode,
    last: Instant,
    /// Started from the freehand lasso with Alt: letting go of Alt closes it.
    from_alt: bool,
}

/// Two clicks this close in time and place close the polygon.
const DOUBLE_MS: u128 = 400;
/// Screen pixels around the first corner that close the polygon on a click.
const SNAP_PX: f32 = 8.0;

/// Copies every dab `n - 1` times, turned around `c`: radial symmetry. Works on the dabs
/// from `start` on, so the mirror copies the brush made turn along.
pub fn radial(stamps: &mut Vec<StampInstance>, start: usize, n: u32, c: [f32; 2]) {
    let end = stamps.len();
    for k in 1..n {
        let a = k as f32 / n as f32 * std::f32::consts::TAU;
        let (s, co) = a.sin_cos();
        for i in start..end {
            let st = stamps[i];
            let (dx, dy) = (st.pos[0] - c[0], st.pos[1] - c[1]);
            stamps.push(StampInstance { pos: [c[0] + dx * co - dy * s, c[1] + dx * s + dy * co], angle: st.angle + a, ..st });
        }
    }
}

impl App {
    /// The symmetry centre in document pixels: the picture's centre unless moved.
    pub fn sym_c(&self) -> [f32; 2] {
        let d = self.doc_size();
        self.canvas.aids.sym_center.unwrap_or([d[0] * 0.5, d[1] * 0.5])
    }

    /// Radial symmetry for the next stroke: axis count and centre.
    pub fn radial_now(&self) -> Option<(u32, [f32; 2])> {
        (self.sym_radial && self.sym_axes >= 2).then(|| (self.sym_axes as u32, self.sym_c()))
    }

    /// A click with the polygon lasso: a new corner, or the end of the polygon.
    pub(crate) fn poly_click(&mut self, d: [f32; 2], mode: SelMode) {
        let Some(p) = self.poly.as_ref() else {
            self.poly = Some(Poly { pts: vec![d], mode, last: Instant::now(), from_alt: false });
            return;
        };
        let last = *p.pts.last().unwrap_or(&d);
        let double = p.last.elapsed().as_millis() < DOUBLE_MS && self.near(last, d);
        let closes = p.pts.len() >= 3 && self.near(p.pts[0], d);
        if double || closes {
            self.poly_close();
            return;
        }
        let d = if self.mods.shift_key() { snap45(last, d) } else { d };
        let p = self.poly.as_mut().unwrap();
        p.pts.push(d);
        p.last = Instant::now();
    }

    /// Two document points that lie within a few screen pixels of each other.
    pub(crate) fn near(&self, a: [f32; 2], b: [f32; 2]) -> bool {
        let doc = self.doc_size();
        let (sa, sb) = (self.view.doc_to_screen(a, doc), self.view.doc_to_screen(b, doc));
        (sa[0] - sb[0]).hypot(sa[1] - sb[1]) < SNAP_PX * self.ppp()
    }

    /// The freehand lasso was let go with Alt held: it goes on as a polygon.
    pub(crate) fn poly_from_lasso(&mut self, pts: Vec<[f32; 2]>, mode: SelMode) {
        self.poly = Some(Poly { pts, mode, last: Instant::now(), from_alt: true });
    }

    /// Makes the selection from the polygon (three corners at least).
    pub(crate) fn poly_close(&mut self) {
        let Some(p) = self.poly.take() else { return };
        if p.pts.len() >= 3 {
            self.apply_selection(p.pts, p.mode);
        } else if p.mode == SelMode::Replace {
            self.canvas.deselect(&self.gpu);
        }
        self.window.request_redraw();
    }

    /// Enter closes the polygon, Esc drops it, Backspace takes back the last corner.
    pub(crate) fn poly_key(&mut self, key: &winit::keyboard::Key) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.poly.is_none() {
            return false;
        }
        match key {
            Key::Named(NamedKey::Enter) => self.poly_close(),
            Key::Named(NamedKey::Escape) => self.poly = None,
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                let p = self.poly.as_mut().unwrap();
                p.pts.pop();
                if p.pts.is_empty() {
                    self.poly = None;
                }
            }
            _ => return false,
        }
        self.window.request_redraw();
        true
    }

    /// Letting go of Alt ends a polygon that Alt started from the freehand lasso
    /// (called only while no button is down).
    pub(crate) fn poly_mods(&mut self, alt: bool) {
        if !alt && self.poly.as_ref().is_some_and(|p| p.from_alt) {
            self.poly_close();
        }
    }

    /// The open polygon with a line to the pointer, for the canvas overlay.
    pub(crate) fn poly_overlay(&self) -> Option<Vec<[f32; 2]>> {
        let p = self.poly.as_ref().filter(|_| matches!(self.tool, Tool::Lasso | Tool::PolyLasso))?;
        let mut v = p.pts.clone();
        if let Some(h) = self.hover {
            let d = self.view.screen_to_doc(h, self.doc_size());
            let last = *v.last()?;
            v.push(if self.mods.shift_key() { snap45(last, d) } else { d });
        }
        Some(v)
    }

    /// Mirror and radial symmetry in the brush options.
    pub(crate) fn symmetry_ui(&mut self, ui: &mut Ui) {
        // One menu instead of three buttons, so the brush options fit a narrow window.
        let on = self.sym_x || self.sym_y || self.sym_radial;
        let mut parts = Vec::new();
        if self.sym_x {
            parts.push("X".to_string());
        }
        if self.sym_y {
            parts.push("Y".to_string());
        }
        if self.sym_radial {
            parts.push(format!("{} axes", self.sym_axes));
        }
        let label = if on { format!("Symmetry: {}", parts.join(", ")) } else { "Symmetry".to_string() };
        let text = egui::RichText::new(label);
        let text = if on { text.color(crate::theme::th().accent) } else { text };
        let radial_tip = self.ka("Every dab turned around the centre", crate::app::Action::RadialSym);
        ui.menu_button(text, |ui| {
            ui.checkbox(&mut self.sym_x, "Left / right").tip("Mirrors around the vertical line through the centre");
            ui.checkbox(&mut self.sym_y, "Top / bottom").tip("Mirrors around the horizontal line through the centre");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.sym_radial, "Radial").tip(radial_tip);
                ui.add_enabled(self.sym_radial, egui::DragValue::new(&mut self.sym_axes).range(2..=16).suffix(" axes"));
            });
        })
        .response
        .tip("Mirror and radial symmetry");
        if on {
            let tip = self.ka("Click the canvas to move the symmetry centre", crate::app::Action::SymCenter);
            ui.toggle_value(&mut self.sym_pick, "Centre").tip(tip);
            if self.canvas.aids.sym_center.is_some() && ui.small_button("Reset").tip("Back to the middle of the picture").clicked() {
                self.canvas.aids.sym_center = None;
                self.canvas.touch();
            }
        }
    }

    /// Dashed lines for each symmetry axis and a dot at the centre.
    pub(crate) fn symmetry_guides(&self, painter: &Painter, to: &dyn Fn([f32; 2]) -> Pos2) {
        if !(self.sym_x || self.sym_y || self.sym_radial) {
            return;
        }
        let doc = self.doc_size();
        let c = self.sym_c();
        let guide = Stroke::new(1.0, th().accent.linear_multiply(0.6));
        let reach = doc[0] + doc[1];
        if self.sym_x {
            painter.extend(Shape::dashed_line(&[to([c[0], 0.0]), to([c[0], doc[1]])], guide, 6.0, 5.0));
        }
        if self.sym_y {
            painter.extend(Shape::dashed_line(&[to([0.0, c[1]]), to([doc[0], c[1]])], guide, 6.0, 5.0));
        }
        if self.sym_radial {
            let n = self.sym_axes.max(2) as u32;
            for k in 0..n {
                let a = k as f32 / n as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let end = [c[0] + a.cos() * reach, c[1] + a.sin() * reach];
                painter.extend(Shape::dashed_line(&[to(c), to(end)], guide, 6.0, 5.0));
            }
        }
        let p = to(c);
        painter.circle_filled(p, 4.0, th().accent);
        painter.circle_stroke(p, 4.0, Stroke::new(1.0, Color32::WHITE));
        if self.sym_pick {
            if let Some(h) = self.hover {
                let ppp = self.ppp();
                painter.circle_stroke(pos2(h[0] / ppp, h[1] / ppp), 6.0, Stroke::new(1.0, th().accent));
            }
        }
    }
}

/// `b` moved onto the nearest 45° line through `a` (Shift with the polygon lasso).
fn snap45(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx.hypot(dy);
    let step = std::f32::consts::FRAC_PI_4;
    let ang = (dy.atan2(dx) / step).round() * step;
    [a[0] + ang.cos() * len, a[1] + ang.sin() * len]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_turns_each_dab_around_the_centre() {
        let st = StampInstance { pos: [10.0, 0.0], radius: 1.0, angle: 0.0, roundness: 1.0, hardness: 1.0, flow: 1.0, opacity: 1.0, seed: 0.0 };
        let mut v = vec![st];
        radial(&mut v, 0, 4, [0.0, 0.0]);
        assert_eq!(v.len(), 4);
        let want = [[10.0, 0.0], [0.0, 10.0], [-10.0, 0.0], [0.0, -10.0]];
        for (s, w) in v.iter().zip(want) {
            assert!((s.pos[0] - w[0]).abs() < 1e-3 && (s.pos[1] - w[1]).abs() < 1e-3, "{:?}", s.pos);
        }
        assert!((v[1].angle - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }

    #[test]
    fn shift_snaps_to_45_degrees() {
        let p = snap45([0.0, 0.0], [10.0, 9.0]);
        assert!((p[0] - p[1]).abs() < 1e-3);
        let p = snap45([0.0, 0.0], [10.0, 1.0]);
        assert!(p[1].abs() < 1e-3);
    }
}
