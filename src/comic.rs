//! Comic pages: panels that are drawn as a frame and cut with a line, each one the mask of
//! the layers in its group. And the settings of speed and focus lines (rays.rs).
//!
//! A panel is a group: at the bottom its area as a shape, at the top its border. Layers in
//! between are clipped to the area.

use egui::Ui;

use crate::app::{App, Drag, Tool};
use crate::canvas::{Canvas, IRect, Op};
use crate::gpu::{Gpu, Tex};
use crate::pathops::{self, Join};
use crate::rays::{MAX_LINES, Rays};
use crate::source::Source;
use crate::theme::{self, Tip};
use crate::vector::{Anchor, Path, Vector};

type P = [f32; 2];

/// What a drag with the comic tool does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pull {
    Frame,
    Cut,
    /// The middle of the lines of the active layer.
    Middle,
}

/// Lines before a change that is still going on.
struct Before {
    id: u64,
    source: Option<Box<Source>>,
    tex: Option<(Tex, [i32; 2])>,
}

pub struct Comic {
    pub cut: bool,
    /// Room between panels: between rows, between columns.
    pub gutter: P,
    pub border: f32,
    /// Rows and columns of a new grid.
    pub grid: [u32; 2],
    before: Option<Before>,
    due: bool,
}

impl Default for Comic {
    fn default() -> Self {
        Self { cut: false, gutter: [36.0, 18.0], border: 6.0, grid: [3, 2], before: None, due: false }
    }
}

impl Canvas {
    fn panel(&self, i: usize) -> Option<&Vector> {
        match self.layers.get(i)?.source.as_deref()? {
            Source::Vector(v) if v.panel => Some(v),
            _ => None,
        }
    }

    /// Area and border of the panel that a group is: their places in the list.
    pub fn panel_of(&self, group: u64) -> Option<(usize, usize)> {
        let mut own = (0..self.layers.len()).filter(|&i| group != 0 && self.layers[i].parent == group && self.panel(i).is_some());
        let base = own.next()?;
        Some((base, own.next_back()?))
    }

    /// Where a new layer goes when the active one belongs to a panel: below its border.
    pub(crate) fn panel_slot(&self) -> Option<(usize, u64)> {
        let l = self.layers.get(self.active)?;
        let gid = if l.group { l.id } else { l.parent };
        let (_, frame) = self.panel_of(gid)?;
        (l.group || self.active == frame).then_some((frame, gid))
    }

    /// A layer between area and border shows only inside the panel.
    pub(crate) fn clip_to_panel(&mut self, i: usize) {
        if let Some((base, frame)) = self.panel_of(self.layers[i].parent) {
            self.layers[i].clip |= base < i && i < frame;
        }
    }

    /// A new panel at place `at` under `parent`: its group and what undoes it.
    fn add_panel(&mut self, gpu: &Gpu, paths: Vec<Path>, look: &Vector, at: usize, parent: u64) -> (u64, Vec<Op>) {
        let mut n = 1;
        while self.layers.iter().any(|l| l.name == format!("Panel {n}")) {
            n += 1;
        }
        let mut g = self.create_group(gpu, &format!("Panel {n}"));
        (g.parent, g.open) = (parent, false);
        let gid = g.id;
        self.layers.insert(at.min(self.layers.len()), g);
        let mut ops = vec![Op::Remove { id: gid }];
        for (name, border) in [("Area", false), ("Border", true)] {
            let Some(i) = self.index_of(gid) else { break };
            self.active = i;
            let v = Vector { paths: paths.clone(), fill_on: !border, line_on: border, panel: true, sharp: true, ..look.clone() };
            let id = self.place_source(gpu, name, Source::Vector(v));
            if let Some(i) = self.index_of(id) {
                self.layers[i].clip = false;
            }
            ops.push(Op::Remove { id });
        }
        self.active = self.index_of(gid).unwrap_or(0);
        self.mark_all_dirty();
        (gid, ops)
    }

    fn set_paths(&mut self, gpu: &Gpu, i: usize, paths: &[Path]) -> Option<Op> {
        let v = Vector { paths: paths.to_vec(), ..self.panel(i)?.clone() };
        let tex = self.draw_vector(gpu, &v, self.full());
        let id = self.layers[i].id;
        self.swap_source(gpu, id, Some(Box::new(Source::Vector(v))), Some(tex))
    }

    /// Area and border keep the same outline: when one of them changed from `old`, the
    /// other follows.
    pub(crate) fn follow_panel(&mut self, gpu: &Gpu, i: usize, old: Option<&Source>) -> Option<Op> {
        let now = self.panel(i)?.paths.clone();
        let (base, frame) = self.panel_of(self.layers[i].parent)?;
        let twin = if i == base { frame } else if i == frame { base } else { return None };
        let Some(Source::Vector(old)) = old else { return None };
        (old.paths == self.panel(twin)?.paths && old.paths != now).then(|| self.set_paths(gpu, twin, &now)).flatten()
    }

    /// Cuts the panel `gid` along the line through `a` and `b`. The largest part keeps the
    /// layers, the others become panels of their own. None when the line leaves it whole.
    fn cut_panel(&mut self, gpu: &Gpu, gid: u64, a: P, b: P, gutter: f32, ops: &mut Vec<Op>) -> Option<Vec<u64>> {
        let (base, frame) = self.panel_of(gid)?;
        let (area, border) = (self.panel(base)?.clone(), self.panel(frame)?.clone());
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        if l < 1e-3 {
            return None;
        }
        let d = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
        // Long enough to go all the way through.
        let r = area.bounds();
        let far = [r.x0 as f32 - a[0], r.x1 as f32 - a[0]].iter().chain(&[r.y0 as f32 - a[1], r.y1 as f32 - a[1]]).fold(0f32, |m, v| m.max(v.abs())) * 1.5 + l + 10.0;
        let h = gutter.max(0.05) * 0.5;
        let at = |s: f32, o: f32| [a[0] + d[0] * s - d[1] * o, a[1] + d[1] * s + d[0] * o];
        let band = Path { pts: [at(-far, -h), at(far, -h), at(far, h), at(-far, h)].map(Anchor::corner).to_vec(), closed: true };
        let left = pathops::join(&area, &Vector { paths: vec![band], ..Default::default() }, Join::Subtract);
        // Twice the area. Holes run the other way round and count against it.
        let size = |p: &[Path]| {
            let one = |p: &Path| {
                let f = p.flat(0.0);
                (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])).map(|(a, b)| (a[0] - far) * (b[1] - a[1]) - (a[1] - far) * (b[0] - a[0])).sum::<f32>()
            };
            p.iter().map(one).sum::<f32>().abs() as i64
        };
        // Slivers at the edge are no panels.
        let mut parts: Vec<Vec<Path>> = pathops::islands(left).into_iter().filter(|p| size(p) > 32).collect();
        if parts.len() < 2 {
            return None;
        }
        parts.sort_by_key(|p| -size(p));
        let mut out = vec![gid];
        for i in [base, frame] {
            ops.extend(self.set_paths(gpu, i, &parts[0]));
        }
        let parent = self.layers[self.index_of(gid)?].parent;
        for p in &parts[1..] {
            let at = self.index_of(gid)? + 1;
            let look = Vector { paths: Vec::new(), width: border.width, line: border.line, fill: area.fill, holes: true, wind: true, ..Default::default() };
            let (id, more) = self.add_panel(gpu, p.clone(), &look, at, parent);
            ops.extend(more);
            out.push(id);
        }
        Some(out)
    }
}

/// Keeps what undo needs once: the oldest state of every layer, and nothing of layers that
/// are new.
fn tidy(ops: Vec<Op>) -> Vec<Op> {
    let new: Vec<u64> = ops.iter().filter_map(|o| if let Op::Remove { id } = o { Some(*id) } else { None }).collect();
    let mut seen = Vec::new();
    ops.into_iter()
        .filter(|o| match o {
            Op::Source { id, .. } => {
                let keep = !new.contains(id) && !seen.contains(id);
                seen.push(*id);
                keep
            }
            _ => true,
        })
        .collect()
}

impl App {
    pub(crate) fn follow_panel(&mut self, i: usize, old: Option<&Source>) -> Option<Op> {
        self.canvas.follow_panel(&self.gpu, i, old)
    }

    fn panel_look(&self) -> Vector {
        Vector { width: self.vector.comic.border, line: self.color, fill: self.bg, ..Default::default() }
    }

    // ---------- the tool ----------

    pub(crate) fn comic_press(&mut self, raw: P, d: P) {
        let what = if matches!(self.canvas.active_source(), Some(Source::Rays(_))) {
            Pull::Middle
        } else if self.vector.comic.cut {
            Pull::Cut
        } else {
            Pull::Frame
        };
        self.drag = Drag::Comic { a: if what == Pull::Middle { raw } else { d }, b: d, what };
        self.comic_move(raw);
    }

    pub(crate) fn comic_move(&mut self, raw: P) {
        let Drag::Comic { a, what, .. } = self.drag else { return };
        let mut b = if what == Pull::Middle { raw } else { self.snap_point(raw) };
        if self.mods.shift_key() && what == Pull::Cut {
            let q = 15f32.to_radians();
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let (s, c) = ((dy.atan2(dx) / q).round() * q).sin_cos();
            let l = dx.hypot(dy);
            b = [a[0] + l * c, a[1] + l * s];
        }
        self.drag = Drag::Comic { a, b, what };
        if what == Pull::Middle {
            self.rays_change(&|r| (r.m[4], r.m[5]) = (b[0], b[1]));
        }
        self.window.request_redraw();
    }

    pub(crate) fn comic_release(&mut self, a: P, b: P, what: Pull) {
        match what {
            Pull::Middle => self.rays_settle(),
            Pull::Cut => self.cut_panels(a, b),
            Pull::Frame => {
                if (a[0] - b[0]).abs() < 8.0 || (a[1] - b[1]).abs() < 8.0 {
                    self.say("Drag a box for a panel. Cut splits panels with a line");
                    return;
                }
                self.new_panel(Path::rect([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]));
            }
        }
    }

    /// Where a new panel goes: above the active layer, but never inside another panel.
    fn panel_place(&self) -> (usize, u64) {
        let c = &self.canvas;
        let mut i = c.active;
        while let Some(l) = c.layers.get(i) {
            let gid = if l.group { l.id } else { l.parent };
            match c.panel_of(gid).and_then(|_| c.index_of(gid)) {
                Some(g) if l.group || g != i => {
                    let l = &c.layers[g];
                    if l.parent == 0 {
                        return (g + 1, 0);
                    }
                    i = c.index_of(l.parent).unwrap_or(c.layers.len());
                    if c.panel_of(l.parent).is_none() {
                        return (g + 1, l.parent);
                    }
                }
                _ => return (i + 1, l.parent),
            }
        }
        (c.layers.len(), 0)
    }

    fn new_panel(&mut self, p: Path) {
        let (at, parent) = self.panel_place();
        let look = self.panel_look();
        let (_, ops) = self.canvas.add_panel(&self.gpu, vec![p], &look, at, parent);
        self.canvas.push_history("New panel", ops);
        self.remember_color();
        self.say("New layers in this group show only inside the panel");
    }

    fn all_panels(&self) -> Vec<u64> {
        self.canvas.layers.iter().filter(|l| l.group && self.canvas.panel_of(l.id).is_some()).map(|l| l.id).collect()
    }

    fn gap(&self, a: P, b: P) -> f32 {
        // A level line parts rows, an upright one columns.
        let g = self.vector.comic.gutter;
        if (b[0] - a[0]).abs() >= (b[1] - a[1]).abs() { g[0] } else { g[1] }
    }

    /// Cuts every panel that the line from `a` to `b` touches.
    pub(crate) fn cut_panels(&mut self, a: P, b: P) {
        let gap = self.gap(a, b);
        let active = self.canvas.layers.get(self.canvas.active).map(|l| l.id);
        let (mut ops, mut n) = (Vec::new(), 0);
        for gid in self.all_panels() {
            let Some(v) = self.canvas.panel_of(gid).filter(|&(b, _)| self.canvas.shows(b)).and_then(|(b, _)| self.canvas.panel(b)) else { continue };
            let hit = (0..=64).map(|k| k as f32 / 64.0).any(|t| v.paths.iter().any(|p| pathops::within(p, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])));
            if hit {
                n += self.canvas.cut_panel(&self.gpu, gid, a, b, gap, &mut ops).map_or(0, |v| v.len() - 1);
            }
        }
        if let Some(i) = active.and_then(|id| self.canvas.index_of(id)) {
            self.canvas.active = i;
        }
        if n == 0 {
            self.say("Drag the line across a panel to cut it in two");
            return;
        }
        self.canvas.push_history("Cut panels", tidy(ops));
        self.say(format!("{n} new panel{}. The layers stay in the largest part", if n == 1 { "" } else { "s" }));
    }

    /// The active panel in rows and columns, or a page of panels when none is active.
    pub(crate) fn panel_grid(&mut self) {
        let [rows, cols] = self.vector.comic.grid;
        let c = &self.canvas;
        let own = c.layers.get(c.active).map(|l| if l.group { l.id } else { l.parent }).filter(|&g| c.panel_of(g).is_some());
        let mut ops = Vec::new();
        let gid = match own {
            Some(g) => g,
            None => {
                let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
                let m = (w.min(h) * 0.05).round();
                let (at, parent) = self.panel_place();
                let look = self.panel_look();
                let (g, more) = self.canvas.add_panel(&self.gpu, vec![Path::rect([m, m], [w - m, h - m])], &look, at, parent);
                ops = more;
                g
            }
        };
        let Some(v) = self.canvas.panel_of(gid).and_then(|(b, _)| self.canvas.panel(b)) else { return };
        let pts = v.paths.iter().flat_map(|p| p.flat(0.0));
        let (lo, hi) = pts.fold(([f32::MAX; 2], [f32::MIN; 2]), |(a, b), p| ([a[0].min(p[0]), a[1].min(p[1])], [b[0].max(p[0]), b[1].max(p[1])]));
        let g = self.vector.comic.gutter;
        let mut all = vec![gid];
        for (axis, n, g) in [(1, rows, g[0]), (0, cols, g[1])] {
            let step = (hi[axis] - lo[axis] + g) / n as f32;
            for k in 1..n {
                let at = lo[axis] + k as f32 * step - g * 0.5;
                let (a, b) = if axis == 1 { ([lo[0], at], [hi[0], at]) } else { ([at, lo[1]], [at, hi[1]]) };
                for id in std::mem::take(&mut all) {
                    match self.canvas.cut_panel(&self.gpu, id, a, b, g, &mut ops) {
                        Some(v) => all.extend(v),
                        None => all.push(id),
                    }
                }
            }
        }
        if let Some(i) = self.canvas.index_of(gid) {
            self.canvas.active = i;
        }
        self.tool = Tool::Panel;
        if ops.is_empty() {
            self.say("Pick more than one row or column first (bar of the comic tool)");
            return;
        }
        self.canvas.push_history("Panel grid", tidy(ops));
        self.say(format!("{} panels", all.len()));
    }

    /// What is dragged, for the overlay: the outline and whether it is closed.
    pub(crate) fn comic_outline(&self, a: P, b: P, what: Pull) -> (Vec<P>, bool) {
        match what {
            Pull::Frame => (crate::raster::rect_poly(a, b), true),
            Pull::Middle => (Vec::new(), false),
            Pull::Cut => {
                let l = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-3);
                let h = self.gap(a, b) * 0.5 / l;
                let o = [(a[1] - b[1]) * h, (b[0] - a[0]) * h];
                (vec![[a[0] + o[0], a[1] + o[1]], [b[0] + o[0], b[1] + o[1]], [b[0] - o[0], b[1] - o[1]], [a[0] - o[0], a[1] - o[1]]], true)
            }
        }
    }

    // ---------- balloons and lines ----------

    pub(crate) fn new_balloon(&mut self, kind: u8) {
        self.tool = Tool::Text;
        let c = self.view.screen_to_doc(self.area_center(), self.doc_size());
        self.text_begin([c[0].clamp(0.0, self.canvas.w as f32), c[1].clamp(0.0, self.canvas.h as f32)]);
        self.text_balloon(kind);
        self.say("Write what is said. The balloon grows with it");
    }

    pub(crate) fn new_rays(&mut self, speed: bool) {
        let doc = [self.canvas.w as f32, self.canvas.h as f32];
        // Around what is selected, else in the middle.
        let at = self.canvas.sel.as_ref().map(|s| {
            let mut r = IRect::EMPTY;
            s.outlines.iter().flatten().for_each(|p| r.add_circle(p[0], p[1], 0.0));
            [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5]
        });
        let r = Rays::new(speed, at.filter(|_| !speed).unwrap_or([doc[0] * 0.5, doc[1] * 0.5]), doc, self.color);
        let name = if speed { "Speed lines" } else { "Focus lines" };
        self.canvas.add_source(&self.gpu, name, Source::Rays(r), name);
        self.edit_rays();
        self.remember_color();
    }

    /// Screentone in the foreground colour; the selection becomes its mask.
    pub(crate) fn new_tone(&mut self) {
        use crate::fill::{Fill, Pattern, Tile};
        let c = |c: [f32; 3], a: f32| [c[0], c[1], c[2], a];
        let p = Pattern { tile: Tile::Tone { lines: false, density: 30 }, fg: c(self.color, 1.0), bg: c(self.bg, 0.0), scale: 0.5, angle: 0.0, offset: [0.0; 2] };
        self.canvas.add_fill(&self.gpu, Fill::Pattern(p));
        self.open_fill(true);
    }

    pub(crate) fn edit_rays(&mut self) {
        if matches!(self.canvas.active_source(), Some(Source::Rays(_))) {
            self.tool = Tool::Panel;
            self.say("Drag on the picture to move the middle. The settings are in the bar");
        } else {
            self.say("Pick a layer with speed or focus lines first");
        }
    }

    fn rays_change(&mut self, f: &dyn Fn(&mut Rays)) {
        let i = self.canvas.active;
        let Some(Source::Rays(r)) = self.canvas.active_source() else { return };
        let mut r = r.clone();
        f(&mut r);
        let id = self.canvas.layers[i].id;
        if self.vector.comic.before.as_ref().is_some_and(|b| b.id != id) {
            self.rays_settle();
        }
        let old = self.canvas.layers[i].source.replace(Box::new(Source::Rays(r)));
        self.vector.comic.before.get_or_insert(Before { id, source: old, tex: None });
        self.vector.comic.due = true;
        self.window.request_redraw();
    }

    /// Draws changed lines, at most once per frame.
    pub(crate) fn tend_rays(&mut self) {
        if !std::mem::take(&mut self.vector.comic.due) {
            return;
        }
        let Some(b) = &mut self.vector.comic.before else { return };
        let Some(i) = self.canvas.index_of(b.id) else { return };
        let old = self.canvas.redraw_source(&self.gpu, i);
        if b.tex.is_none() {
            b.tex = old;
        }
    }

    /// Ends a change of the lines as one history step.
    pub(crate) fn rays_settle(&mut self) {
        self.tend_rays();
        let Some(b) = self.vector.comic.before.take() else { return };
        let Some(i) = self.canvas.index_of(b.id) else { return };
        if self.canvas.layers[i].source != b.source {
            self.canvas.push_history("Lines", vec![Op::Source { id: b.id, source: b.source, tex: b.tex }]);
        } else if let Some(t) = b.tex {
            self.canvas.swap_pixels(&self.gpu, i, t);
        }
    }

    pub(crate) fn rays_cancel(&mut self) {
        self.vector.comic.due = false;
        if let Some(b) = self.vector.comic.before.take() {
            self.canvas.swap_source(&self.gpu, b.id, b.source, b.tex);
        }
    }

    // ---------- the bar ----------

    pub(crate) fn panel_bar(&mut self, ui: &mut Ui) {
        if let Some(Source::Rays(r)) = self.canvas.active_source() {
            let mut r = r.clone();
            if rays_bar(ui, &mut r) {
                self.rays_change(&|x| *x = r.clone());
            }
            if !matches!(self.drag, Drag::Comic { .. }) && !ui.input(|i| i.pointer.any_down()) {
                self.rays_settle();
            }
            return;
        }
        let c = &mut self.vector.comic;
        ui.selectable_value(&mut c.cut, false, "Frame").tip("Drag a box for a new panel");
        ui.selectable_value(&mut c.cut, true, "Cut").tip("Drag a line across panels, Shift keeps it at 15° steps");
        ui.separator();
        ui.label("Gutter");
        ui.add(egui::DragValue::new(&mut c.gutter[0]).range(0.0..=1000.0).speed(0.5).max_decimals(0).suffix(" px")).tip("Room between rows");
        ui.add(egui::DragValue::new(&mut c.gutter[1]).range(0.0..=1000.0).speed(0.5).max_decimals(0).suffix(" px")).tip("Room between columns");
        ui.label("Border");
        ui.add(egui::DragValue::new(&mut c.border).range(0.5..=200.0).speed(0.1).max_decimals(1).suffix(" px")).tip("Border of new panels, in the foreground colour. The path tool changes the one of a finished panel");
        ui.separator();
        ui.label("Grid");
        ui.add(egui::DragValue::new(&mut c.grid[0]).range(1..=12)).tip("Rows");
        ui.label("x");
        ui.add(egui::DragValue::new(&mut c.grid[1]).range(1..=12)).tip("Columns");
        if ui.button("Make").tip("Parts the active panel, or makes a page of panels").clicked() {
            self.actions.push(crate::app::Action::Path(crate::pathui::Cmd::Panels));
        }
        ui.separator();
        ui.menu_button("Balloons and lines", |ui| self.comic_menu(ui));
    }

    /// The entries of Layer > Comic.
    pub(crate) fn comic_menu(&mut self, ui: &mut Ui) {
        use crate::app::Action::Path as A;
        use crate::pathui::Cmd;
        for (k, n) in crate::balloon::KINDS.iter().enumerate() {
            self.item(ui, &format!("Balloon: {n}"), "", A(Cmd::Balloon(k as u8)));
        }
        ui.separator();
        self.item(ui, "Focus lines", "", A(Cmd::Rays(false)));
        self.item(ui, "Speed lines", "", A(Cmd::Rays(true)));
        ui.separator();
        self.item(ui, "Screentone...", "", A(Cmd::Tone));
        self.item(ui, "Panel grid", "", A(Cmd::Panels));
    }
}

fn rays_bar(ui: &mut Ui, r: &mut Rays) -> bool {
    let old = r.clone();
    ui.label(egui::RichText::new(if r.speed { "Speed lines" } else { "Focus lines" }).strong());
    ui.add(egui::Slider::new(&mut r.count, 3..=MAX_LINES).logarithmic(true).text("Lines"));
    ui.add(egui::Slider::new(&mut r.width, 0.5..=200.0).logarithmic(true).max_decimals(1).suffix(" px").text("Width"));
    let mut v = r.vary * 100.0;
    if ui.add(egui::Slider::new(&mut v, 0.0..=100.0).max_decimals(0).suffix(" %").text("Uneven")).changed() {
        r.vary = v / 100.0;
    }
    if r.speed {
        ui.checkbox(&mut r.both, "Thin at both ends");
        let mut a = r.m[1].atan2(r.m[0]).to_degrees();
        if ui.add(egui::DragValue::new(&mut a).range(-180.0..=180.0).max_decimals(0).suffix("°")).tip("Direction").changed() {
            let (s, c) = a.to_radians().sin_cos();
            (r.m[0], r.m[1], r.m[2], r.m[3]) = (c, s, -s, c);
        }
    } else {
        ui.label("Middle");
        for (k, t) in ["Width of the empty middle", "Height of the empty middle"].into_iter().enumerate() {
            ui.add(egui::DragValue::new(&mut r.hole[k]).range(0.0..=20000.0).speed(1.0).max_decimals(0).suffix(" px")).tip(t);
        }
    }
    let mut b = r.color.map(|v| (v * 255.0).round() as u8);
    if theme::swatch_rim(ui.color_edit_button_srgb(&mut b)).changed() {
        r.color = b.map(|v| v as f32 / 255.0);
    }
    if ui.button("Shuffle").tip("Other lines with the same settings").clicked() {
        r.seed = r.seed.wrapping_add(1);
    }
    *r != old
}
