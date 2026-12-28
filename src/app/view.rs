//! The view on the picture: zoom, rotation, mirroring and their animation.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::gpu::ViewUniform;
use super::App;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    pub zoom: f32,
    pub rot: f32,
    pub flip: bool,
    /// Screen position (physical px) of the document centre.
    pub pan: [f32; 2],
}

impl View {
    pub fn doc_to_screen(&self, d: [f32; 2], doc: [f32; 2]) -> [f32; 2] {
        let mut v = [(d[0] - doc[0] * 0.5) * self.zoom, (d[1] - doc[1] * 0.5) * self.zoom];
        if self.flip {
            v[0] = -v[0];
        }
        let (s, c) = self.rot.sin_cos();
        [v[0] * c - v[1] * s + self.pan[0], v[0] * s + v[1] * c + self.pan[1]]
    }

    pub fn screen_to_doc(&self, p: [f32; 2], doc: [f32; 2]) -> [f32; 2] {
        let v = [p[0] - self.pan[0], p[1] - self.pan[1]];
        let (s, c) = self.rot.sin_cos();
        let mut r = [v[0] * c + v[1] * s, -v[0] * s + v[1] * c];
        if self.flip {
            r[0] = -r[0];
        }
        [r[0] / self.zoom + doc[0] * 0.5, r[1] / self.zoom + doc[1] * 0.5]
    }

    /// Moves the view so document point `d` lands on screen point `p`.
    pub fn pin(&mut self, d: [f32; 2], p: [f32; 2], doc: [f32; 2]) {
        let now = self.doc_to_screen(d, doc);
        self.pan[0] += p[0] - now[0];
        self.pan[1] += p[1] - now[1];
    }
}

/// Where an animated view change is heading. Zoom and rotation ease toward their goals
/// while `anchor_doc` stays under the screen point `anchor`, which itself eases toward
/// `anchor_goal` (the same point for wheel zoom, the window centre for "fit").
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ViewGoal {
    pub zoom: f32,
    pub rot: f32,
    pub anchor_doc: [f32; 2],
    pub anchor: [f32; 2],
    pub anchor_goal: [f32; 2],
}

pub const MIN_ZOOM: f32 = 0.01;
pub const MAX_ZOOM: f32 = 64.0;
/// Time constant of the view easing. About 3 of these until the change is done.
const EASE: f32 = 0.05;

pub fn hit_test(ctx: &egui::Context, rect: &Cell<egui::Rect>, x_px: f32, y_px: f32) -> bool {
    let ppp = ctx.pixels_per_point();
    let p = egui::pos2(x_px / ppp, y_px / ppp);
    if !rect.get().contains(p) {
        return false;
    }
    match ctx.layer_id_at(p) {
        Some(l) => l.order == egui::Order::Background,
        None => true,
    }
}

/// Angle folded into -pi..pi.
pub fn wrap_pi(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a + PI).rem_euclid(TAU) - PI
}

pub fn zoom_label(z: f32) -> String {
    if z < 0.1 { format!("{:.1}%", z * 100.0) } else { format!("{:.0}%", z * 100.0) }
}

pub fn rot_label(r: f32) -> String {
    let d = wrap_pi(r).to_degrees();
    let d = if d.abs() < 0.05 { 0.0 } else { d };
    format!("{d:.0}°")
}

pub(super) fn next_zoom(z: f32, up: bool) -> f32 {
    const STEPS: [f32; 17] = [0.05, 0.0833, 0.125, 0.1667, 0.25, 0.333, 0.5, 0.667, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 16.0, 32.0];
    if up {
        STEPS.iter().copied().find(|&s| s > z * 1.01).unwrap_or(32.0)
    } else {
        STEPS.iter().rev().copied().find(|&s| s < z * 0.99).unwrap_or(0.05)
    }
}

impl App {
    pub fn canvas_hit(&self, x_px: f32, y_px: f32) -> bool {
        hit_test(&self.ctx, &self.canvas_all, x_px, y_px)
    }

    pub fn fit_view(&mut self) {
        let r = self.canvas_rect.get();
        if !r.is_positive() {
            self.needs_fit = true;
            return;
        }
        let ppp = self.ppp();
        let (aw, ah) = (r.width() * ppp, r.height() * ppp);
        let z = (aw / self.canvas.w as f32).min(ah / self.canvas.h as f32) * 0.92;
        self.view = View { zoom: z.max(0.01), rot: 0.0, flip: false, pan: [r.center().x * ppp, r.center().y * ppp] };
    }

    pub(crate) fn area_center(&self) -> [f32; 2] {
        let r = self.canvas_rect.get();
        let ppp = self.ppp();
        [r.center().x * ppp, r.center().y * ppp]
    }

    pub fn zoom_at(&mut self, factor: f32, at: [f32; 2]) {
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(at, doc);
        self.view.zoom = (self.view.zoom * factor).clamp(0.01, 64.0);
        self.view.pin(d, at, doc);
    }

    pub fn set_zoom(&mut self, z: f32) {
        let c = self.area_center();
        self.zoom_at(z / self.view.zoom, c);
    }

    pub fn set_rotation(&mut self, rot: f32) {
        let doc = self.doc_size();
        let c = self.area_center();
        let d = self.view.screen_to_doc(c, doc);
        self.view.rot = rot;
        self.view.pin(d, c, doc);
    }

    pub fn goal_zoom(&self) -> f32 {
        self.goal.map_or(self.view.zoom, |g| g.zoom)
    }

    pub fn goal_rot(&self) -> f32 {
        self.goal.map_or(self.view.rot, |g| g.rot)
    }

    fn start_goal(&mut self, g: ViewGoal) {
        if self.goal.is_none() {
            // Count the first frame as one display frame so the motion starts right away.
            self.last_tick = Instant::now() - Duration::from_millis(8);
        }
        self.goal = Some(g);
        self.window.request_redraw();
    }

    /// Eases the zoom to `z`, keeping the document point under `at` in place.
    pub fn animate_zoom(&mut self, z: f32, at: [f32; 2]) {
        let mut z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        // Settle on exactly 100% when passing close to it, so pixels stay crisp.
        if (z - 1.0).abs() < 0.03 {
            z = 1.0;
        }
        let d = self.view.screen_to_doc(at, self.doc_size());
        let rot = self.goal_rot();
        self.start_goal(ViewGoal { zoom: z, rot, anchor_doc: d, anchor: at, anchor_goal: at });
        self.show_osd(zoom_label(z));
    }

    /// Eases the rotation around the middle of the canvas area.
    pub fn animate_rotation(&mut self, rot: f32) {
        let c = self.area_center();
        let d = self.view.screen_to_doc(c, self.doc_size());
        let zoom = self.goal_zoom();
        self.start_goal(ViewGoal { zoom, rot, anchor_doc: d, anchor: c, anchor_goal: c });
        self.show_osd(rot_label(rot));
    }

    /// Eases to the whole document centred in the window, unrotated.
    pub fn animate_fit(&mut self) {
        let r = self.canvas_rect.get();
        if !r.is_positive() {
            return;
        }
        let ppp = self.ppp();
        let z = ((r.width() * ppp / self.canvas.w as f32).min(r.height() * ppp / self.canvas.h as f32) * 0.92).max(MIN_ZOOM);
        let doc = self.doc_size();
        let mid = [doc[0] * 0.5, doc[1] * 0.5];
        let now = self.view.doc_to_screen(mid, doc);
        // Rotate the short way round.
        let rot = self.view.rot - wrap_pi(self.view.rot);
        self.start_goal(ViewGoal { zoom: z, rot, anchor_doc: mid, anchor: now, anchor_goal: self.area_center() });
        self.show_osd(zoom_label(z));
    }

    /// Advances the view animation. Returns true while it still runs.
    pub fn tick(&mut self) -> bool {
        self.play_tick();
        self.export_tick();
        self.quick_tick();
        self.import_tick();
        // Steps made with the pen or in a panel; a slider being dragged is not finished.
        if self.canvas.lapse.is_some() && !self.canvas.stroke_active() && self.ui.props_before.is_none() && self.style_old.is_none() && self.fill_old.is_none() {
            self.lapse_poll();
        }
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        let Some(mut g) = self.goal else { return false };
        let k = 1.0 - (-dt / EASE).exp();
        let lz = self.view.zoom.ln();
        let gz = g.zoom.ln();
        let dr = wrap_pi(g.rot - self.view.rot);
        let da = [g.anchor_goal[0] - g.anchor[0], g.anchor_goal[1] - g.anchor[1]];
        let done = (gz - lz).abs() * (1.0 - k) < 0.002 && dr.abs() * (1.0 - k) < 0.0008 && (da[0].abs() + da[1].abs()) * (1.0 - k) < 0.4;
        if done {
            self.view.zoom = g.zoom;
            self.view.rot = g.rot;
            g.anchor = g.anchor_goal;
            self.goal = None;
        } else {
            self.view.zoom = (lz + (gz - lz) * k).exp();
            self.view.rot += dr * k;
            g.anchor = [g.anchor[0] + da[0] * k, g.anchor[1] + da[1] * k];
            self.goal = Some(g);
        }
        let doc = self.doc_size();
        self.view.pin(g.anchor_doc, g.anchor, doc);
        self.goal.is_some()
    }

    /// Jumps to the end of a running view animation (before strokes and view drags).
    pub fn finish_view_anim(&mut self) {
        if let Some(g) = self.goal.take() {
            self.view.zoom = g.zoom;
            self.view.rot = g.rot;
            let doc = self.doc_size();
            self.view.pin(g.anchor_doc, g.anchor_goal, doc);
        }
    }

    pub fn show_osd(&mut self, s: String) {
        self.osd = Some((s, Instant::now()));
    }

    pub fn view_uniform(&self) -> ViewUniform {
        self.view_uniform_of(&self.view)
    }

    pub fn view_uniform_of(&self, v: &View) -> ViewUniform {
        let z = v.zoom;
        let (s, c) = v.rot.sin_cos();
        let fx = if v.flip { -1.0 } else { 1.0 };
        let m = [fx * c / z, fx * s / z, -s / z, c / z];
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let p = v.pan;
        let mut paste = crate::theme::editor_rgba();
        if self.canvas.wrap {
            // Tells the view shader to repeat the picture.
            paste[3] = 2.0;
        }
        let t = [w * 0.5 - (m[0] * p[0] + m[1] * p[1]), h * 0.5 - (m[2] * p[0] + m[3] * p[1])];
        ViewUniform {
            m,
            t,
            doc_size: [w, h],
            paste,
            target_size: [0.0, 0.0],
            scale: 1.0 / z,
            checker: 8.0 * self.ppp(),
        }
    }

    /// Mirrors the view around the middle of the canvas area.
    pub(super) fn flip_view(&mut self) {
        self.finish_view_anim();
        let doc = self.doc_size();
        let c = self.area_center();
        let d = self.view.screen_to_doc(c, doc);
        self.view.flip = !self.view.flip;
        self.view.pin(d, c, doc);
        self.show_osd(if self.view.flip { "Mirrored".into() } else { "Not mirrored".into() });
    }
}
