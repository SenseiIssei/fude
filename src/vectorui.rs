//! The path tool: draws shape layers point by point and changes them later. Also the
//! settings of a shape in the options bar and what is drawn over the canvas.

use egui::{Color32, CornerRadius, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, vec2};

use crate::app::{App, Drag, Tool};
use crate::canvas::Op;
use crate::gpu::Tex;
use crate::source::Source;
use crate::theme::{self, Tip};
use crate::vector::{Anchor, Hit, Path, Vector};

/// A shape layer before a change that is still going on.
struct Before {
    id: u64,
    source: Option<Box<Source>>,
    /// Its pixels, once the first new ones replaced them.
    tex: Option<(Tex, [i32; 2])>,
    /// The shape the layer's pixels show, once it is not `source` any more.
    shown: Option<Vector>,
    /// Those pixels were changed bit by bit, not drawn as a whole.
    rough: bool,
}

#[derive(Default)]
pub struct VecTool {
    /// Settings for the next shape; its colours are the foreground and background colour.
    pub look: Vector,
    /// The shape tool makes shape layers.
    pub shapes: bool,
    /// Sides, corners and pressure (pathui.rs), panels and lines (comic.rs).
    pub extra: crate::pathui::Extra,
    pub comic: crate::comic::Comic,
    /// The path being drawn: layer and place in its list.
    cur: Option<(u64, usize)>,
    /// The point whose handles show: layer, path, point.
    sel: Option<(u64, usize, usize)>,
    before: Option<Before>,
    /// The shape changed since it was last drawn.
    due: bool,
}

impl VecTool {
    /// Another document: its layers may have the same numbers.
    pub fn forget(&mut self) {
        (self.cur, self.sel, self.before, self.due) = (None, None, None, false);
    }
}

/// What a drag with the path tool moves.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
    /// A new point: dragging pulls out its handles.
    New,
    Anchor,
    Handle(bool),
    Path,
}

pub struct VecDrag {
    grip: Grip,
    path: usize,
    pt: usize,
    start: [f32; 2],
    /// The shape when the drag began.
    from: Vector,
    label: &'static str,
    moved: bool,
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl App {
    fn vec_id(&self) -> Option<u64> {
        self.canvas.active_vector()?;
        Some(self.canvas.layers[self.canvas.active].id)
    }

    /// The path being drawn, as long as its layer is active and it is still there.
    fn vec_cur(&self) -> Option<usize> {
        let (id, p) = self.vector.cur.filter(|_| self.tool == Tool::Path)?;
        let path = self.canvas.active_vector()?.paths.get(p)?;
        (self.vec_id() == Some(id) && !path.closed && !path.pts.is_empty()).then_some(p)
    }

    pub(crate) fn vec_sel(&self) -> Option<(usize, usize)> {
        let (id, p, i) = self.vector.sel.filter(|_| self.tool == Tool::Path)?;
        self.canvas.active_vector()?.paths.get(p)?.pts.get(i)?;
        (self.vec_id() == Some(id)).then_some((p, i))
    }

    /// Shows the active shape layer as `v`. `vec_settle` makes a history step of it.
    pub(crate) fn vec_show(&mut self, v: Vector) {
        let Some(id) = self.vec_id() else { return };
        if self.vector.before.as_ref().is_some_and(|b| b.id != id) {
            self.vec_settle("Edit shape");
        }
        let old = self.canvas.layers[self.canvas.active].source.replace(Box::new(Source::Vector(v)));
        self.vector.before.get_or_insert(Before { id, source: old, tex: None, shown: None, rough: false });
        self.vector.due = true;
        self.window.request_redraw();
    }

    /// Draws a changed shape, at most once per frame.
    pub(crate) fn tend_vector(&mut self) {
        if !std::mem::take(&mut self.vector.due) {
            return;
        }
        let Some(b) = &mut self.vector.before else { return };
        let Some(i) = self.canvas.index_of(b.id) else { return };
        let Some(Source::Vector(now)) = self.canvas.layers[i].source.as_deref() else { return };
        if b.shown.as_ref() == Some(now) {
            return;
        }
        let now = now.clone();
        let was = match (&b.shown, b.source.as_deref()) {
            (Some(v), _) | (None, Some(Source::Vector(v))) => Some(v).filter(|v| v.same_paint(&now)),
            _ => None,
        };
        let old = match was {
            Some(v) => self.canvas.patch_vector(&self.gpu, i, v, b.tex.is_some()),
            None => self.canvas.redraw_vector(&self.gpu, i),
        };
        b.rough = was.is_some();
        b.shown = Some(now);
        if b.tex.is_none() {
            b.tex = old;
        }
    }

    /// Ends a change: one history step, or none when nothing is different.
    pub(crate) fn vec_settle(&mut self, label: &'static str) {
        self.tend_vector();
        let Some(b) = self.vector.before.take() else { return };
        let Some(i) = self.canvas.index_of(b.id) else { return };
        if self.canvas.layers[i].source == b.source {
            // Back where it was, so the pixels from before are right too.
            if let Some(t) = b.tex {
                self.canvas.swap_pixels(&self.gpu, i, t);
            }
        } else {
            if b.rough {
                self.canvas.redraw_vector(&self.gpu, i);
            }
            let twin = self.follow_panel(i, b.source.as_deref());
            let ops = [Op::Source { id: b.id, source: b.source, tex: b.tex }].into_iter().chain(twin).collect();
            self.canvas.push_history(label, ops);
        }
    }

    /// A press with the path tool, `raw` before snapping.
    pub(crate) fn vec_press(&mut self, raw: [f32; 2], snapped: [f32; 2]) {
        self.vec_settle("Edit shape");
        if self.canvas.active_hidden() {
            self.say("The active layer is hidden");
            self.drag_src = None;
            return;
        }
        let tol = 7.0 * self.ppp() / self.view.zoom;
        let (cur, sel) = (self.vec_cur(), self.vec_sel());
        let Some(id) = self.vec_id() else {
            let v = Vector { paths: vec![Path { pts: vec![Anchor::corner(snapped)], closed: false }], fill: self.bg, line: self.color, ..self.vector.look.clone() };
            let id = self.canvas.add_vector(&self.gpu, v.clone());
            (self.vector.cur, self.vector.sel) = (Some((id, 0)), Some((id, 0, 0)));
            self.vec_drag_from(Grip::New, 0, 0, snapped, v, "New shape layer");
            return;
        };
        let Some(mut v) = self.canvas.active_vector().cloned() else { return };
        if let Some(p) = cur {
            let path = &mut v.paths[p];
            if path.pts.len() > 1 && dist(path.pts[0].p, raw) <= tol {
                path.closed = true;
                self.vector.cur = None;
                self.vec_grab(v, Grip::New, id, p, 0, raw, "Close path");
                return;
            }
            let mut at = snapped;
            if let Some(last) = path.pts.last().filter(|_| self.mods.shift_key()) {
                at = self.vec_straight(last.p, at);
            }
            path.pts.push(Anchor::corner(at));
            let i = path.pts.len() - 1;
            self.vec_grab(v, Grip::New, id, p, i, at, "Add point");
            return;
        }
        let shift = self.mods.shift_key();
        match v.hit(raw, tol, sel) {
            Some(Hit::Anchor(p, _) | Hit::Seg(p, ..)) if shift => self.vec_grab(v, Grip::Path, id, p, 0, raw, "Move path"),
            Some(Hit::Handle(p, i, next)) => self.vec_grab(v, Grip::Handle(next), id, p, i, raw, "Edit path"),
            Some(Hit::Anchor(p, i)) if self.mods.alt_key() => {
                turn(&mut v.paths[p], i);
                self.vec_grab(v, Grip::Anchor, id, p, i, raw, "Corner or curve");
            }
            Some(Hit::Anchor(p, i)) => self.vec_grab(v, Grip::Anchor, id, p, i, raw, "Move point"),
            Some(Hit::Seg(p, i, t)) => {
                let i = v.paths[p].split(i, t);
                self.vec_grab(v, Grip::Anchor, id, p, i, raw, "Add point");
            }
            None => {
                v.paths.push(Path { pts: vec![Anchor::corner(snapped)], closed: false });
                let p = v.paths.len() - 1;
                self.vector.cur = Some((id, p));
                self.vec_grab(v, Grip::New, id, p, 0, snapped, "New path");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn vec_grab(&mut self, v: Vector, grip: Grip, id: u64, path: usize, pt: usize, start: [f32; 2], label: &'static str) {
        self.vector.sel = Some((id, path, pt));
        self.vec_show(v.clone());
        self.vec_drag_from(grip, path, pt, start, v, label);
    }

    fn vec_drag_from(&mut self, grip: Grip, path: usize, pt: usize, start: [f32; 2], from: Vector, label: &'static str) {
        self.drag = Drag::Vector(Box::new(VecDrag { grip, path, pt, start, from, label, moved: false }));
    }

    /// Onto the nearest 15 degree direction from `a`.
    fn vec_straight(&self, a: [f32; 2], p: [f32; 2]) -> [f32; 2] {
        let q = 15f32.to_radians();
        let ang = ((p[1] - a[1]).atan2(p[0] - a[0]) / q).round() * q;
        let l = dist(a, p);
        [a[0] + l * ang.cos(), a[1] + l * ang.sin()]
    }

    pub(crate) fn vec_move(&mut self, raw: [f32; 2]) {
        let Drag::Vector(d) = &self.drag else { return };
        // A press never holds quite still: nothing moves before it is meant to.
        if !d.moved && dist(d.start, raw) < 3.0 * self.ppp() / self.view.zoom {
            return;
        }
        let (grip, path, pt) = (d.grip, d.path, d.pt);
        let mut v = d.from.clone();
        let Some(a) = v.paths.get_mut(path).and_then(|p| p.pts.get_mut(pt)) else { return };
        let (p0, shift, alt) = (a.p, self.mods.shift_key(), self.mods.alt_key());
        let handle = if shift { self.vec_straight(p0, raw) } else { raw };
        let across = |h: [f32; 2]| [2.0 * p0[0] - h[0], 2.0 * p0[1] - h[1]];
        match grip {
            Grip::New => {
                let closing = v.paths[path].closed;
                let a = &mut v.paths[path].pts[pt];
                if !closing {
                    a.b = handle;
                }
                if !alt {
                    a.a = across(handle);
                }
            }
            Grip::Anchor => {
                let to = if shift { self.vec_straight(p0, raw) } else { self.snap_point([p0[0] + raw[0] - d.start[0], p0[1] + raw[1] - d.start[1]]) };
                let m = [to[0] - p0[0], to[1] - p0[1]];
                for h in [&mut a.p, &mut a.a, &mut a.b] {
                    *h = [h[0] + m[0], h[1] + m[1]];
                }
            }
            Grip::Handle(next) => {
                let smooth = a.smooth() && !alt;
                let (h, o) = if next { (&mut a.b, &mut a.a) } else { (&mut a.a, &mut a.b) };
                *h = handle;
                let l = dist(p0, handle);
                if smooth && l > 0.0 {
                    // The other side keeps its length and stays in line.
                    let k = dist(p0, *o) / l;
                    *o = [p0[0] - (handle[0] - p0[0]) * k, p0[1] - (handle[1] - p0[1]) * k];
                }
            }
            Grip::Path => {
                let m = [raw[0] - d.start[0], raw[1] - d.start[1]];
                v.paths[path].shift(m);
            }
        }
        if let Drag::Vector(d) = &mut self.drag {
            d.moved = true;
        }
        self.vec_show(v);
    }

    pub(crate) fn vec_release(&mut self, d: VecDrag) {
        self.vec_settle(d.label);
        // A click on the end of an open path goes on drawing from there.
        let Some(id) = self.vec_id().filter(|_| d.grip == Grip::Anchor && !d.moved && d.label == "Move point") else { return };
        let Some(mut v) = self.canvas.active_vector().cloned() else { return };
        let Some(path) = v.paths.get_mut(d.path).filter(|p| !p.closed) else { return };
        let last = path.pts.len() - 1;
        if d.pt == 0 && last > 0 {
            path.reverse();
            self.vec_show(v);
            self.vec_settle("Edit path");
        } else if d.pt != last {
            return;
        }
        self.vector.cur = Some((id, d.path));
        self.vector.sel = Some((id, d.path, last));
    }

    /// Gives up a drag: the shape is as it was before.
    pub(crate) fn vec_cancel(&mut self) {
        self.vector.due = false;
        let Some(b) = self.vector.before.take() else { return };
        self.canvas.swap_source(&self.gpu, b.id, b.source, b.tex);
    }

    /// Ends the path being drawn. One lone point is nothing to keep.
    fn vec_finish(&mut self) {
        let Some(p) = self.vec_cur() else { return };
        self.vector.cur = None;
        let Some(mut v) = self.canvas.active_vector().cloned() else { return };
        if v.paths[p].pts.len() < 2 {
            v.paths.remove(p);
            self.vector.sel = None;
            self.vec_show(v);
            self.vec_settle("Remove point");
        }
    }

    /// Keys of the path tool, before everything else. True when it took the key.
    pub(crate) fn vec_key(&mut self, key: &winit::keyboard::Key) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.tool != Tool::Path || self.canvas.xform.is_some() || !matches!(self.drag, Drag::None) {
            return false;
        }
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Escape) if self.vec_cur().is_some() => self.vec_finish(),
            Key::Named(NamedKey::Escape) if self.vec_sel().is_some() => self.vector.sel = None,
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                if !self.vec_point(true) {
                    return false;
                }
            }
            _ => return false,
        }
        self.window.request_redraw();
        true
    }

    /// Deletes the picked point, or turns it from a corner into a curve and back.
    pub(crate) fn vec_point(&mut self, delete: bool) -> bool {
        let Some((p, i)) = self.vec_sel() else { return false };
        let Some(mut v) = self.canvas.active_vector().cloned() else { return false };
        if !delete {
            turn(&mut v.paths[p], i);
            self.vec_put(v, "Corner or curve");
            return true;
        }
        v.paths[p].pts.remove(i);
        let left = v.paths[p].pts.len();
        if left < 3 {
            v.paths[p].closed = false;
        }
        if left == 0 {
            v.paths.remove(p);
        }
        let id = self.vec_id().unwrap_or(0);
        self.vector.sel = (left > 0).then(|| (id, p, i.saturating_sub(1)));
        self.vec_put(v, "Delete point");
        true
    }

    /// The shape tool in shape layer mode: a layer from the dragged box or line.
    pub(crate) fn vec_shape(&mut self, a: [f32; 2], b: [f32; 2]) {
        let path = self.shape_curve(a, b);
        self.canvas.add_vector(&self.gpu, Vector { paths: vec![path], fill: self.bg, line: self.color, ..self.vector.look.clone() });
        self.remember_color();
    }

    /// Fill and line of the active shape, or of the next one.
    pub(crate) fn vec_bar(&mut self, ui: &mut Ui) {
        let active = self.canvas.active_vector().cloned();
        let old = active.clone().unwrap_or_else(|| Vector { fill: self.bg, line: self.color, ..self.vector.look.clone() });
        let mut v = old.clone();
        let color = |ui: &mut Ui, c: &mut [f32; 3]| {
            let mut b = c.map(|v| (v * 255.0).round() as u8);
            if ui.add_enabled_ui(active.is_some(), |ui| crate::theme::swatch_rim(ui.color_edit_button_srgb(&mut b))).inner.tip("New shapes take the foreground colour for the line and the background colour for the fill").changed() {
                *c = b.map(|v| v as f32 / 255.0);
            }
        };
        ui.checkbox(&mut v.line_on, "Line");
        color(ui, &mut v.line);
        ui.add_enabled(v.line_on, egui::Slider::new(&mut v.width, 0.5..=200.0).logarithmic(true).max_decimals(1).clamping(egui::SliderClamping::Edits).suffix(" px"));
        ui.checkbox(&mut v.sharp, "Sharp corners").tip("Pointed corners and flat ends instead of round ones");
        self.look_bar(ui, &mut v);
        ui.separator();
        ui.checkbox(&mut v.fill_on, "Fill");
        color(ui, &mut v.fill);
        ui.checkbox(&mut v.holes, "Holes").tip("A path inside another one cuts a hole");
        self.point_bar(ui, &mut v);
        if v != old {
            self.vector.look = Vector { paths: Vec::new(), ..v.clone() };
            if active.is_some() {
                self.vec_show(v);
            }
        }
        // One history step per drag of a slider or colour, written once it is let go.
        if self.vector.before.is_some() && !matches!(self.drag, Drag::Vector(_)) && !ui.input(|i| i.pointer.any_down()) {
            self.vec_settle("Shape settings");
        }
    }

    /// The paths of the active shape with the points that can be moved.
    pub(crate) fn vec_overlay(&self, p: &egui::Painter, to: &dyn Fn([f32; 2]) -> Pos2) {
        if self.tool != Tool::Path || self.canvas.xform.is_some() {
            return;
        }
        let Some(v) = self.canvas.active_vector() else { return };
        let accent = theme::th().accent;
        let dark = Stroke::new(3.0, Color32::from_black_alpha(90));
        let dot = |c: Pos2, on: bool| {
            let r = Rect::from_center_size(c, vec2(7.0, 7.0));
            p.rect_filled(r, CornerRadius::same(1), if on { accent } else { Color32::WHITE });
            p.rect_stroke(r, CornerRadius::same(1), Stroke::new(1.0, if on { Color32::WHITE } else { accent }), StrokeKind::Outside);
        };
        for path in &v.paths {
            let line: Vec<Pos2> = path.flat(0.0).into_iter().map(to).collect();
            p.add(Shape::line(line.clone(), dark));
            p.add(Shape::line(line, Stroke::new(1.2, accent)));
        }
        let sel = self.vec_sel();
        if let Some((k, i)) = sel {
            let a = &v.paths[k].pts[i];
            for h in [a.a, a.b].into_iter().filter(|h| *h != a.p) {
                p.line_segment([to(a.p), to(h)], dark);
                p.line_segment([to(a.p), to(h)], Stroke::new(1.0, Color32::WHITE));
                p.circle_filled(to(h), 4.0, Color32::WHITE);
                p.circle_stroke(to(h), 4.0, Stroke::new(1.0, accent));
            }
        }
        for (k, path) in v.paths.iter().enumerate() {
            for (i, a) in path.pts.iter().enumerate() {
                dot(to(a.p), sel == Some((k, i)));
            }
        }
        // Where the next piece would go.
        if let (Some(k), Some(h), Drag::None) = (self.vec_cur(), self.hover, &self.drag) {
            let d = self.view.screen_to_doc(h, self.doc_size());
            if let Some(last) = v.paths[k].pts.last() {
                let next = Path { pts: vec![*last, Anchor::corner(d)], closed: false };
                p.add(Shape::line(next.flat(0.0).into_iter().map(to).collect(), Stroke::new(1.0, accent.gamma_multiply(0.7))));
            }
        }
    }
}

/// A corner becomes a curve, a curve a corner.
fn turn(path: &mut Path, i: usize) {
    if path.pts[i].has_handles() {
        let a = &mut path.pts[i];
        (a.a, a.b) = (a.p, a.p);
    } else {
        round(path, i);
    }
}

/// Turns a corner into a curve: handles along the line between its neighbours.
fn round(path: &mut Path, i: usize) {
    let n = path.pts.len();
    let (prev, next) = if path.closed { ((i + n - 1) % n, (i + 1) % n) } else { (i.saturating_sub(1), (i + 1).min(n - 1)) };
    let (p, u, w) = (path.pts[i].p, path.pts[prev].p, path.pts[next].p);
    let l = dist(u, w);
    if l > 0.0 {
        let dir = [(w[0] - u[0]) / l, (w[1] - u[1]) / l];
        let (a, b) = (dist(p, u) / 3.0, dist(p, w) / 3.0);
        path.pts[i].a = [p[0] - dir[0] * a, p[1] - dir[1] * a];
        path.pts[i].b = [p[0] + dir[0] * b, p[1] + dir[1] * b];
    }
}
