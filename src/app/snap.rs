//! Snapping to guides and vanishing points, transform handles, shapes and gradients.

use crate::brush::{Brush, Sample};
use crate::canvas::XMode;
use crate::raster;
use super::{App, Drag, Grab, ShapeKind};

impl App {
    /// Transform handle under a screen point (physical px): corners and edge middles first,
    /// then inside the box moves and outside rotates.
    pub fn xform_hit(&self, at: [f32; 2]) -> Grab {
        let Some(x) = &self.canvas.xform else { return Grab::Move };
        let doc = self.doc_size();
        let reach = 11.0 * self.ppp();
        let near = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            (s[0] - at[0]).hypot(s[1] - at[1]) <= reach
        };
        if x.mode != XMode::Free {
            // Perspective and warp: points can be dragged, anywhere else moves it all.
            return match x.points().iter().position(|q| near(*q)) {
                Some(k) => Grab::Point(k),
                None => Grab::Move,
            };
        }
        let [w, h] = x.size();
        if self.xform_opts.point && near(x.pivot_now()) {
            return Grab::Pivot;
        }
        for k in 0..4 {
            let [gx, gy] = Grab::Corner(k).signs();
            if near(x.to_doc([gx * w * 0.5, gy * h * 0.5])) {
                return Grab::Corner(k);
            }
        }
        for k in 0..4 {
            let [gx, gy] = Grab::Edge(k).signs();
            if near(x.to_doc([gx * w * 0.5, gy * h * 0.5])) {
                return Grab::Edge(k);
            }
        }
        let l = x.to_local(self.view.screen_to_doc(at, doc));
        if l[0].abs() <= w * 0.5 && l[1].abs() <= h * 0.5 {
            Grab::Move
        } else {
            Grab::Rotate
        }
    }

    /// Shift keeps lines at 15° steps and makes rectangles and ellipses square and round.
    pub(super) fn shape_end(&self, a: [f32; 2], p: [f32; 2]) -> [f32; 2] {
        if !self.mods.shift_key() {
            return p;
        }
        let (dx, dy) = (p[0] - a[0], p[1] - a[1]);
        match self.shape {
            ShapeKind::Line => {
                let q = 15f32.to_radians();
                let ang = (dy.atan2(dx) / q).round() * q;
                let len = dx.hypot(dy);
                [a[0] + len * ang.cos(), a[1] + len * ang.sin()]
            }
            _ => {
                let s = dx.abs().max(dy.abs());
                [a[0] + s.copysign(dx), a[1] + s.copysign(dy)]
            }
        }
    }

    /// The shape's outline in document pixels (closed shapes without the repeated start).
    pub fn shape_path(&self, a: [f32; 2], b: [f32; 2]) -> Vec<[f32; 2]> {
        match self.shape {
            ShapeKind::Line => vec![a, b],
            ShapeKind::Rect if self.vector.extra.round <= 0.0 => vec![a, [b[0], a[1]], b, [a[0], b[1]]],
            ShapeKind::Ellipse => raster::ellipse_poly(a, b),
            _ => {
                let mut p = self.shape_curve(a, b).flat(0.0);
                p.pop();
                p
            }
        }
    }

    /// Pulls a document point onto a guide or grid line when it is within a few screen
    /// pixels of it (and snapping is on).
    pub(crate) fn snap_point(&self, d: [f32; 2]) -> [f32; 2] {
        if !self.snap {
            return d;
        }
        let tol = 8.0 * self.ppp() / self.view.zoom.max(1e-6);
        let mut out = d;
        // Guides first (they were put there on purpose), then the grid, then the edges;
        // an axis that found something keeps it.
        let mut done = [false; 2];
        let mut pass = |cands: &mut dyn Iterator<Item = (usize, f32)>, done: &mut [bool; 2]| {
            let mut best = [(tol, None); 2];
            for (axis, v) in cands {
                let e = (d[axis] - v).abs();
                if !done[axis] && e <= best[axis].0 {
                    best[axis] = (e, Some(v));
                }
            }
            for axis in 0..2 {
                if let Some(v) = best[axis].1 {
                    out[axis] = v;
                    done[axis] = true;
                }
            }
        };
        if self.show_guides {
            pass(&mut self.canvas.aids.guides.iter().map(|&(vertical, at)| (if vertical { 0 } else { 1 }, at)), &mut done);
        }
        if self.show_grid {
            let step = (self.grid_size / self.grid_sub.max(1) as f32).max(1.0);
            pass(&mut (0..2).map(|axis| (axis, (d[axis] / step).round() * step)), &mut done);
        }
        let doc = self.doc_size();
        pass(&mut [(0, 0.0), (0, doc[0]), (1, 0.0), (1, doc[1])].into_iter(), &mut done);
        out
    }

    pub(super) fn vp_hit(&self, at: [f32; 2]) -> Option<usize> {
        if self.canvas.aids.persp == 0 {
            return None;
        }
        let doc = self.doc_size();
        let reach = 9.0 * self.ppp();
        (0..self.canvas.aids.persp as usize).find(|&k| {
            let s = self.view.doc_to_screen(self.canvas.aids.vps[k], doc);
            (s[0] - at[0]).hypot(s[1] - at[1]) <= reach
        })
    }

    pub(super) fn guide_hit(&self, at: [f32; 2]) -> Option<usize> {
        if !self.show_guides {
            return None;
        }
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(at, doc);
        let tol = 5.0 * self.ppp() / self.view.zoom.max(1e-6);
        self.canvas.aids.guides.iter().position(|&(vertical, v)| (if vertical { d[0] } else { d[1] } - v).abs() <= tol)
    }

    /// The perspective line a stroke from `o` heading along `dir` should follow: toward one
    /// of the vanishing points, or level and upright where the guide has no point for them.
    pub(super) fn persp_direction(&self, o: [f32; 2], dir: [f32; 2]) -> [f32; 2] {
        let mut cands: Vec<[f32; 2]> = Vec::with_capacity(5);
        for vp in &self.canvas.aids.vps[..self.canvas.aids.persp as usize] {
            let v = [vp[0] - o[0], vp[1] - o[1]];
            let l = v[0].hypot(v[1]);
            if l > 1e-3 {
                cands.push([v[0] / l, v[1] / l]);
            }
        }
        // Turned by a quarter, what stood upright lies level.
        let upright = self.canvas.aids.upright();
        if self.canvas.aids.persp < 3 {
            cands.push(if upright { [1.0, 0.0] } else { [0.0, 1.0] });
        }
        if self.canvas.aids.persp < 2 {
            cands.push(if upright { [0.0, 1.0] } else { [1.0, 0.0] });
        }
        cands.into_iter().max_by(|a, b| {
            let da = (a[0] * dir[0] + a[1] * dir[1]).abs();
            let db = (b[0] * dir[0] + b[1] * dir[1]).abs();
            da.total_cmp(&db)
        }).unwrap_or(dir)
    }

    /// Strokes the shape with the current brush as a live, not yet committed stroke.
    pub(super) fn preview_shape(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.canvas.cancel_stroke();
        if (b[0] - a[0]).abs() < 0.5 && (b[1] - a[1]).abs() < 0.5 {
            return;
        }
        let brush = Brush { smoothing: 0.0, ..self.brush.clone() };
        let style = self.brush_style(&brush, false);
        if !self.canvas.begin_stroke(&self.gpu, style) {
            return;
        }
        let mut pts = self.shape_path(a, b);
        if self.shape != ShapeKind::Line {
            pts.push(pts[0]);
        }
        let pts: Vec<Sample> = pts.iter().map(|q| Sample { x: q[0], y: q[1], pressure: 1.0, ..Default::default() }).collect();
        self.stamp_path(&pts, &brush);
    }

    /// Dabs along a whole path for the stroke that has just begun.
    pub(crate) fn stamp_path(&mut self, pts: &[Sample], brush: &Brush) {
        let Some((first, rest)) = pts.split_first() else { return };
        let c = self.sym_c();
        self.engine.mirror_x = self.sym_x.then_some(c[0]);
        self.engine.mirror_y = self.sym_y.then_some(c[1]);
        self.engine.pixel = self.pixel_line();
        self.canvas.radial = self.radial_now();
        self.stamps.clear();
        self.engine.string = 0.0;
        self.engine_setup(0);
        self.engine.begin(*first, brush, &mut self.stamps);
        for &q in rest {
            self.engine.add(q, brush, &mut self.stamps);
        }
        self.engine.end(brush, &mut self.stamps);
        self.canvas.add_stamps(&mut self.gpu, &self.stamps);
        self.canvas.add_second(self.engine.second_dabs());
    }

    /// No perspective line guides the stroke.
    pub(crate) fn persp_free(&self) -> bool {
        self.persp_start.is_none()
    }

    /// The gradient the tool's options describe, from `a` to `b`.
    pub fn gradient(&self, a: [f32; 2], b: [f32; 2]) -> crate::canvas::Gradient {
        crate::canvas::Gradient { a, b, stops: self.tool_stops(), shape: self.grad.shape, repeat: self.grad.repeat, opacity: self.grad_opacity }
    }

    pub fn xform_drag_grab(&self) -> Option<Grab> {
        match self.drag {
            Drag::Xform { grab, .. } => Some(grab),
            _ => None,
        }
    }

    /// Perspective guide with n vanishing points, 0 is off.
    pub(super) fn set_perspective(&mut self, n: u8) {
        let n = n.min(3);
        if n != self.canvas.aids.persp {
            let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
            let horizon = h * 0.4;
            self.canvas.aids.vps = match n {
                1 => [[w * 0.5, horizon], [0.0; 2], [0.0; 2]],
                2 => [[-w * 0.25, horizon], [w * 1.25, horizon], [0.0; 2]],
                _ => [[-w * 0.25, horizon], [w * 1.25, horizon], [w * 0.5, h * 2.2]],
            };
            self.canvas.touch();
        }
        self.canvas.aids.persp = n;
        if n > 0 {
            self.say("Drag the vanishing points. Strokes follow the nearest guide line while Snap is on");
        }
    }
}
