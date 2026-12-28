//! Magnetic lasso: the outline runs along the strongest edge between the last anchor and
//! the pen. Every anchor works out the cheapest way to all pixels around it once, so
//! following the pen afterwards is only a walk back along that tree.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::Instant;

use crate::app::{App, Drag, Tool};
use crate::raster::SelMode;

/// How far from an anchor the way is worked out, in pixels to every side.
const REACH: i32 = 120;
/// Past this the pen sets an anchor by itself.
const AUTO: i32 = 84;

/// What it costs to step on a pixel: 1 on the strongest edges, up to 255 on flat areas.
pub fn edge_cost(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut g = vec![0u16; w * h];
    let mut most = 1u16;
    for y in 0..h {
        for x in 0..w {
            let at = |x: usize, y: usize, c: usize| rgba[(y * w + x) * 4 + c] as i32;
            let (l, r, u, d) = (x.saturating_sub(1), (x + 1).min(w - 1), y.saturating_sub(1), (y + 1).min(h - 1));
            let v = (0..4).map(|c| (at(r, y, c) - at(l, y, c)).abs() + (at(x, d, c) - at(x, u, c)).abs()).max().unwrap_or(0) as u16;
            g[y * w + x] = v;
            most = most.max(v);
        }
    }
    // The root keeps soft edges visible next to hard ones.
    g.iter().map(|&v| (255.0 - 254.0 * (v as f32 / most as f32).sqrt()) as u8).collect()
}

const STEPS: [[i32; 2]; 8] = [[1, 0], [-1, 0], [0, 1], [0, -1], [1, 1], [1, -1], [-1, 1], [-1, -1]];
const NONE: u8 = 255;

/// The cheapest ways from one pixel to everything in a square around it.
struct Tree {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    root: [i32; 2],
    /// Which step led to each pixel.
    by: Vec<u8>,
}

impl Tree {
    fn new(cost: &[u8], w: i32, h: i32, root: [i32; 2]) -> Self {
        let (x0, y0) = ((root[0] - REACH).max(0), (root[1] - REACH).max(0));
        let (tw, th) = ((root[0] + REACH + 1).min(w) - x0, (root[1] + REACH + 1).min(h) - y0);
        let n = (tw * th) as usize;
        let (mut by, mut dist) = (vec![NONE; n], vec![u32::MAX; n]);
        let mut open = BinaryHeap::new();
        let r = ((root[1] - y0) * tw + root[0] - x0) as u32;
        dist[r as usize] = 0;
        open.push(Reverse((0u32, r)));
        while let Some(Reverse((d, i))) = open.pop() {
            if d > dist[i as usize] {
                continue;
            }
            let (x, y) = (i as i32 % tw, i as i32 / tw);
            for (k, s) in STEPS.iter().enumerate() {
                let (nx, ny) = (x + s[0], y + s[1]);
                if nx < 0 || ny < 0 || nx >= tw || ny >= th {
                    continue;
                }
                // Slanted steps are longer: 7 to 5.
                let c = cost[((ny + y0) * w + nx + x0) as usize] as u32 + 1;
                let nd = d + c * if k < 4 { 5 } else { 7 };
                let j = (ny * tw + nx) as usize;
                if nd < dist[j] {
                    (dist[j], by[j]) = (nd, k as u8);
                    open.push(Reverse((nd, j as u32)));
                }
            }
        }
        Self { x0, y0, w: tw, h: th, root, by }
    }

    /// The way from the root to `p`, without the root. `p` is moved into the square.
    fn path(&self, p: [i32; 2]) -> Vec<[f32; 2]> {
        let (mut x, mut y) = ((p[0] - self.x0).clamp(0, self.w - 1), (p[1] - self.y0).clamp(0, self.h - 1));
        let mut out = Vec::new();
        while [x + self.x0, y + self.y0] != self.root {
            out.push([(x + self.x0) as f32 + 0.5, (y + self.y0) as f32 + 0.5]);
            let k = self.by[(y * self.w + x) as usize];
            if k == NONE {
                break;
            }
            let s = STEPS[k as usize];
            (x, y) = (x - s[0], y - s[1]);
        }
        out.reverse();
        out
    }
}

/// An outline being drawn.
pub struct Mag {
    /// The part that is fixed, and how many points it had at each anchor.
    pts: Vec<[f32; 2]>,
    anchors: Vec<usize>,
    /// From the last anchor to the pen.
    live: Vec<[f32; 2]>,
    cost: Vec<u8>,
    w: i32,
    h: i32,
    mode: SelMode,
    tree: Tree,
    /// When and where the last press was.
    last: Instant,
    at: [f32; 2],
}

impl Mag {
    pub fn new(cost: Vec<u8>, w: u32, h: u32, d: [f32; 2], width: f32, mode: SelMode) -> Self {
        let (w, h) = (w as i32, h as i32);
        let root = snap(&cost, w, h, d, width);
        let tree = Tree::new(&cost, w, h, root);
        Self { pts: vec![centre(root)], anchors: vec![1], live: Vec::new(), cost, w, h, mode, tree, last: Instant::now(), at: d }
    }

    /// The pen is at `d`: the outline follows it, with an anchor on the way when it is far.
    pub fn follow(&mut self, d: [f32; 2], width: f32) {
        for _ in 0..64 {
            let p = snap(&self.cost, self.w, self.h, d, width);
            self.live = self.tree.path(p);
            let far = |p: [i32; 2], r: [i32; 2]| (p[0] - r[0]).abs().max((p[1] - r[1]).abs());
            if far(p, self.tree.root) <= AUTO {
                return;
            }
            // Keep the first part, which changes least when the pen goes on.
            let root = self.tree.root;
            let keep = self.live.iter().position(|q| far([q[0] as i32, q[1] as i32], root) >= AUTO / 2).unwrap_or(self.live.len() - 1);
            self.live.truncate(keep + 1);
            self.anchor();
        }
    }

    /// Fixes the outline up to where it is now.
    pub fn anchor(&mut self) {
        let Some(&end) = self.live.last() else { return };
        self.pts.append(&mut self.live);
        self.anchors.push(self.pts.len());
        self.tree = Tree::new(&self.cost, self.w, self.h, [end[0] as i32, end[1] as i32]);
    }

    /// Takes the last anchor back. False when that was the first one.
    pub fn back(&mut self) -> bool {
        self.live.clear();
        self.anchors.pop();
        let Some(&n) = self.anchors.last() else { return false };
        self.pts.truncate(n);
        let end = self.pts[n - 1];
        self.tree = Tree::new(&self.cost, self.w, self.h, [end[0] as i32, end[1] as i32]);
        true
    }

    /// The closed outline: the last piece follows the edge too when the start is close.
    pub fn close(mut self) -> (Vec<[f32; 2]>, SelMode) {
        let first = self.pts[0].map(|v| v as i32);
        let r = self.tree.root;
        if (first[0] - r[0]).abs() <= REACH && (first[1] - r[1]).abs() <= REACH {
            self.pts.extend(self.tree.path(first));
        }
        (self.pts, self.mode)
    }

    pub fn outline(&self) -> Vec<[f32; 2]> {
        self.pts.iter().chain(&self.live).copied().collect()
    }
}

fn centre(p: [i32; 2]) -> [f32; 2] {
    [p[0] as f32 + 0.5, p[1] as f32 + 0.5]
}

/// The strongest edge within `width` pixels of a point; near ones win when equal.
fn snap(cost: &[u8], w: i32, h: i32, d: [f32; 2], width: f32) -> [i32; 2] {
    let c = [(d[0].floor() as i32).clamp(0, w - 1), (d[1].floor() as i32).clamp(0, h - 1)];
    let r = width.round().clamp(0.0, 64.0) as i32;
    let mut best = (f32::MAX, c);
    for y in (c[1] - r).max(0)..=(c[1] + r).min(h - 1) {
        for x in (c[0] - r).max(0)..=(c[0] + r).min(w - 1) {
            let away = ((x - c[0]) as f32).hypot((y - c[1]) as f32);
            if away <= r as f32 {
                let v = cost[(y * w + x) as usize] as f32 + away * 40.0 / (r as f32 + 1.0);
                if v < best.0 {
                    best = (v, [x, y]);
                }
            }
        }
    }
    best.1
}

impl App {
    /// A press with the magnetic lasso. True when it took the press.
    pub(crate) fn mag_press(&mut self, tool: Tool, d: [f32; 2]) -> bool {
        if self.mag.is_some() && !matches!(tool, Tool::MagLasso | Tool::Hand | Tool::Zoom | Tool::Rotate) {
            self.mag = None;
        }
        if tool != Tool::MagLasso {
            return false;
        }
        let width = self.sel_opts.mag_width;
        self.drag = Drag::Mag;
        let Some(m) = &mut self.mag else {
            let px = self.wand_pixels();
            let (w, h) = (self.canvas.w, self.canvas.h);
            let cost = edge_cost(&px, w as usize, h as usize);
            drop(px);
            let mode = self.sel_mode_now();
            self.mag = Some(Mag::new(cost, w, h, d, width, mode));
            return true;
        };
        let double = m.last.elapsed().as_millis() < 400;
        let (at, first) = (m.at, m.pts[0]);
        (m.last, m.at) = (Instant::now(), d);
        m.follow(d, width);
        let far = m.pts.len() + m.live.len() > 12;
        m.anchor();
        if (double && self.near(at, d)) || (far && self.near(first, d)) {
            self.mag_close();
        }
        true
    }

    /// The pen went up: after a drawn piece that is an anchor, at the start the end.
    pub(crate) fn mag_release(&mut self, d: [f32; 2]) {
        let Some((at, first)) = self.mag.as_ref().map(|m| (m.at, m.pts[0])) else { return };
        if self.near(at, d) {
            return;
        }
        if let Some(m) = &mut self.mag {
            m.anchor();
        }
        if self.near(first, d) {
            self.mag_close();
        }
    }

    pub(crate) fn mag_close(&mut self) {
        let Some((pts, mode)) = self.mag.take().map(Mag::close) else { return };
        self.drag = Drag::None;
        self.drag_src = None;
        if pts.len() >= 3 {
            self.apply_selection(pts, mode);
        }
        self.window.request_redraw();
    }

    /// Enter closes the outline, Esc drops it, Backspace takes the last anchor back.
    pub(crate) fn mag_key(&mut self, key: &winit::keyboard::Key) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let Some(m) = &mut self.mag else { return false };
        match key {
            Key::Named(NamedKey::Enter) => self.mag_close(),
            Key::Named(NamedKey::Escape) => self.mag = None,
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                if !m.back() {
                    self.mag = None;
                }
            }
            _ => return false,
        }
        self.window.request_redraw();
        true
    }

    /// Lets the outline follow the pen, once a frame.
    pub(crate) fn mag_follow(&mut self) {
        if self.tool != Tool::MagLasso {
            self.mag = None;
        }
        let Some(p) = self.cursor_px().or(self.hover).filter(|_| self.mag.is_some()) else { return };
        let (d, width) = (self.view.screen_to_doc(p, self.doc_size()), self.sel_opts.mag_width);
        if let Some(m) = &mut self.mag {
            m.follow(d, width);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white disc on black.
    fn disc(n: usize, r: f32) -> Vec<u8> {
        let c = n as f32 / 2.0;
        (0..n * n).flat_map(|i| {
            let d = ((i % n) as f32 + 0.5 - c).hypot((i / n) as f32 + 0.5 - c);
            let v = if d < r { 255 } else { 0 };
            [v, v, v, 255]
        }).collect()
    }

    #[test]
    fn the_outline_keeps_to_the_edge() {
        let (n, r) = (200, 70.0);
        let cost = edge_cost(&disc(n, r), n, n);
        let at = |deg: f32, r: f32| [100.0 + r * deg.to_radians().cos(), 100.0 + r * deg.to_radians().sin()];
        // The hand is up to 6 pixels off.
        let mut m = Mag::new(cost, n as u32, n as u32, at(0.0, r + 5.0), 12.0, SelMode::Replace);
        for k in 1..36 {
            m.follow(at(k as f32 * 10.0, r + if k % 2 == 0 { 6.0 } else { -6.0 }), 12.0);
        }
        m.anchor();
        let anchors = m.anchors.len();
        assert!(anchors > 3, "it sets anchors by itself: {anchors}");
        let (pts, _) = m.close();
        let off = pts.iter().map(|p| ((p[0] - 100.0).hypot(p[1] - 100.0) - r).abs()).fold(0.0, f32::max);
        assert!(off < 2.5, "{off}");
        let area = crate::raster::polygon_mask(n as u32, n as u32, &pts).iter().filter(|&&v| v > 127).count() as f32;
        let want = std::f32::consts::PI * r * r;
        assert!((area - want).abs() < want * 0.03, "{area} {want}");
    }

    #[test]
    fn anchors_go_back_one_by_one() {
        let cost = edge_cost(&disc(100, 30.0), 100, 100);
        let mut m = Mag::new(cost, 100, 100, [80.0, 50.0], 4.0, SelMode::Add);
        m.follow([50.0, 80.0], 4.0);
        m.anchor();
        let n = m.pts.len();
        m.follow([20.0, 50.0], 4.0);
        m.anchor();
        assert!(m.pts.len() > n);
        assert!(m.back() && m.pts.len() == n);
        assert!(m.back() && m.pts.len() == 1);
        assert!(!m.back());
        // Outside of the picture is as good as the border.
        let cost = edge_cost(&[9; 4 * 16], 4, 4);
        let mut m = Mag::new(cost, 4, 4, [-50.0, 900.0], 20.0, SelMode::Add);
        m.follow([1e6, -1e6], 20.0);
        assert!(!m.outline().is_empty());
    }
}
