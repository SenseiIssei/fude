//! Layer styles: drop shadow, outer and inner glow, inner shadow, colour overlay and
//! stroke, kept as settings next to the layer's pixels. This file holds the settings;
//! stylegpu.rs draws them and stylepsd.rs reads and writes them in Photoshop files.

use crate::canvas::{Canvas, Node, Op};
use crate::gpu::{self, Gpu, Tex};
use crate::stylegpu::Styled;

/// The effects, in drawing order from bottom to top.
pub const SHADOW: usize = 0;
pub const GLOW: usize = 1;
pub const OVERLAY: usize = 2;
pub const INNER_GLOW: usize = 3;
pub const INNER_SHADOW: usize = 4;
pub const STROKE: usize = 5;
pub const COUNT: usize = 6;
pub const NAMES: [&str; COUNT] = ["Drop shadow", "Outer glow", "Colour overlay", "Inner glow", "Inner shadow", "Stroke"];

/// Stroke positions.
pub const OUTSIDE: u8 = 0;
pub const INSIDE: u8 = 1;
pub const CENTER: u8 = 2;
pub const POSITIONS: [&str; 3] = ["Outside", "Inside", "Centre"];

pub const MAX_SIZE: f32 = 250.0;
pub const MAX_DIST: f32 = 1000.0;

/// One effect. Every effect has all fields; the ones it has no use for stay at 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    pub on: bool,
    /// Blend mode by fude's index.
    pub blend: u32,
    pub color: [f32; 3],
    /// 0..1.
    pub opacity: f32,
    /// How far a shadow or glow reaches, or the stroke's width, in pixels.
    pub size: f32,
    /// Part of the size that is solid before the blur starts (spread, choke), 0..1.
    pub spread: f32,
    /// Where the light comes from in degrees: 0 right, 90 top.
    pub angle: f32,
    pub dist: f32,
    pub pos: u8,
}

impl Fx {
    /// How far the shadow is moved, in whole pixels.
    pub fn shift(&self) -> [i32; 2] {
        let (s, c) = self.angle.to_radians().sin_cos();
        [(-c * self.dist).round() as i32, (s * self.dist).round() as i32]
    }

    /// The solid part of a shadow or glow, and the blurred rest, in pixels.
    pub fn grow_blur(&self) -> (f32, f32) {
        let g = self.size * self.spread;
        (g, self.size - g)
    }

    /// The effect draws something.
    pub fn live(&self) -> bool {
        self.on && self.opacity > 0.0
    }

    /// The blend mode the compositor uses. Black multiplied and white screened are the
    /// same as normal, and a group with only normal parts needs no buffer of its own.
    pub fn draw_mode(&self) -> u32 {
        match self.blend {
            1 if self.color == [0.0; 3] => 0,
            2 if self.color == [1.0; 3] => 0,
            m => m,
        }
    }

    /// Same shape: only colour, opacity or blend mode may differ.
    pub fn same_shape(&self, o: &Fx) -> bool {
        (self.live(), self.pos, self.shift()) == (o.live(), o.pos, o.shift()) && self.size == o.size && self.spread == o.spread
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// All effects shown (the "fx" switch of the layer).
    pub on: bool,
    pub fx: [Fx; COUNT],
}

impl Default for Style {
    /// Photoshop's starting values, every effect off.
    fn default() -> Self {
        let base = Fx { on: false, blend: 0, color: [0.0; 3], opacity: 1.0, size: 0.0, spread: 0.0, angle: 0.0, dist: 0.0, pos: 0 };
        let shadow = Fx { blend: 1, opacity: 0.6, size: 8.0, angle: 120.0, dist: 6.0, ..base };
        let glow = Fx { blend: 2, color: [1.0, 1.0, 0.745], opacity: 0.75, size: 10.0, ..base };
        Self {
            on: true,
            fx: [shadow, glow, Fx { color: [0.85, 0.2, 0.2], ..base }, glow, shadow, Fx { size: 3.0, ..base }],
        }
    }
}

impl Style {
    /// Any effect is switched on (whether shown or not).
    pub fn any(&self) -> bool {
        self.fx.iter().any(|f| f.on)
    }

    /// There is something to draw.
    pub fn live(&self) -> bool {
        self.on && self.fx.iter().any(|f| f.live())
    }

    /// Needs the layer's own pixels changed (overlay, inner effects, stroke inside).
    pub fn inner(&self) -> bool {
        self.on && (OVERLAY..=STROKE).any(|k| self.fx[k].live() && (k != STROKE || self.fx[k].pos != OUTSIDE))
    }

    /// Effect `k` draws behind the layer.
    pub fn behind(&self, k: usize) -> bool {
        let f = &self.fx[k];
        self.on && f.live() && (k == SHADOW || k == GLOW || (k == STROKE && f.pos != INSIDE))
    }

    /// Scales every length (image size).
    pub fn scale(&mut self, k: f32) {
        for f in &mut self.fx {
            f.size = (f.size * k).clamp(0.0, MAX_SIZE);
            f.dist = (f.dist * k).clamp(0.0, MAX_DIST);
        }
    }

    /// The names of the effects that are on, for the layers panel.
    pub fn names(&self) -> String {
        let v: Vec<&str> = (0..COUNT).rev().filter(|&k| self.fx[k].on).map(|k| NAMES[k]).collect();
        v.join(", ")
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.on as u8, COUNT as u8];
        for f in &self.fx {
            out.extend_from_slice(&[f.on as u8, f.blend as u8, f.pos, 0]);
            for v in [f.color[0], f.color[1], f.color[2], f.opacity, f.size, f.spread, f.angle, f.dist] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    /// Reads what `encode` wrote; None for damaged data.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let mut s = Style { on: *b.first()? != 0, ..Default::default() };
        let n = *b.get(1)? as usize;
        for k in 0..n.min(COUNT) {
            let r = b.get(2 + k * 36..2 + (k + 1) * 36)?;
            let mut v = [0.0f32; 8];
            for (i, x) in v.iter_mut().enumerate() {
                *x = f32::from_le_bytes(r[4 + i * 4..8 + i * 4].try_into().ok()?);
                if !x.is_finite() {
                    return None;
                }
            }
            s.fx[k] = Fx {
                on: r[0] != 0,
                blend: (r[1] as u32).min(crate::canvas::BLEND_NAMES.len() as u32 - 1),
                pos: r[2].min(CENTER),
                color: [v[0], v[1], v[2]].map(|c| c.clamp(0.0, 1.0)),
                opacity: v[3].clamp(0.0, 1.0),
                size: v[4].clamp(0.0, MAX_SIZE),
                spread: v[5].clamp(0.0, 1.0),
                angle: v[6].clamp(-360.0, 360.0),
                dist: v[7].clamp(0.0, MAX_DIST),
            };
        }
        Some(s)
    }
}

impl Canvas {
    /// The active layer when it can have a style.
    pub fn style_index(&self) -> Option<usize> {
        self.layers.get(self.active).filter(|l| l.pixels() || l.fill.is_some() || l.group).map(|_| self.active)
    }

    pub fn active_style(&self) -> Option<&Style> {
        self.layers.get(self.active)?.style.as_ref().map(|s| &s.set)
    }

    /// Changes or removes layer `i`'s style; returns the one it had.
    pub(crate) fn set_style(&mut self, i: usize, new: Option<Style>) -> Option<Style> {
        let l = &mut self.layers[i];
        let old = l.style.as_ref().map(|s| s.set.clone());
        if old == new {
            return old;
        }
        match (&mut l.style, new) {
            // The pictures stay: only what really changed is made again.
            (Some(s), Some(n)) => s.set = n,
            (s, n) => *s = n.map(Styled::new),
        }
        self.full_dirty = true;
        old
    }

    /// Shows new settings while the dialog is open, without a history step.
    pub fn preview_style(&mut self, id: u64, new: Option<Style>) {
        if let Some(i) = self.index_of(id) {
            self.set_style(i, new);
        }
    }

    /// One history step from `old` to the layer's current style. A style without any
    /// effect is dropped.
    pub fn commit_style(&mut self, id: u64, old: Option<Style>, label: &'static str) {
        let Some(i) = self.index_of(id) else { return };
        if self.layers[i].style.as_ref().is_some_and(|s| !s.set.any()) {
            self.set_style(i, None);
        }
        if self.layers[i].style.as_ref().map(|s| &s.set) != old.as_ref() {
            self.push_history(label, vec![Op::Style { id, style: old.map(Box::new) }]);
        }
    }

    /// Gives the active layer a style (or takes it away) as one step.
    pub fn apply_style(&mut self, new: Option<Style>, label: &'static str) -> bool {
        let Some(i) = self.style_index() else { return false };
        let id = self.layers[i].id;
        let old = self.set_style(i, new);
        self.commit_style(id, old, label);
        true
    }

    /// Scales every style with the picture; returns the steps that undo it.
    pub(crate) fn scale_styles(&mut self, k: f32) -> Vec<Op> {
        let mut ops = Vec::new();
        for i in 0..self.layers.len() {
            let Some(mut s) = self.layers[i].style.as_ref().map(|s| s.set.clone()) else { continue };
            s.scale(k);
            let old = self.set_style(i, Some(s));
            ops.push(Op::Style { id: self.layers[i].id, style: old.map(Box::new) });
        }
        ops
    }

    /// Layer `lo` at full opacity in normal mode, with layer `up` over it, as one new
    /// document sized texture. Masks and styles are baked in.
    fn styled_picture(&mut self, gpu: &mut Gpu, lo: usize, up: Option<usize>) -> Tex {
        let before = self.layers[lo].props();
        let up_clip = up.map(|u| self.layers[u].clip);
        {
            let l = &mut self.layers[lo];
            (l.opacity, l.blend, l.clip) = (1.0, 0, false);
        }
        if let Some(u) = up {
            // Two layers clipped to the same base stay as they are to each other.
            self.layers[u].clip &= !before.5;
        }
        let mut enc = gpu.encoder("styled picture");
        self.bake_styles(gpu, &mut enc, lo..up.unwrap_or(lo) + 1);
        let mut nodes: Vec<Node> = Vec::new();
        for i in [Some(lo), up.filter(|&u| self.layers[u].visible)].into_iter().flatten() {
            nodes.extend(self.style_nodes(i).map(|s| Node::Fx(i, s)));
            nodes.push(Node::Layer(i));
        }
        self.ensure_levels(gpu, 1);
        let fi = self.compose(gpu, &mut enc, &nodes, 1, self.full());
        let out = Tex::layer(&gpu.device, "layer", self.w, self.h, self.depth);
        gpu::copy_region(&mut enc, &self.group_comp[0][fi].texture, (0, 0), &out.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        let l = &mut self.layers[lo];
        (l.opacity, l.blend, l.clip) = (before.1, before.2, before.5);
        if let (Some(u), Some(c)) = (up, up_clip) {
            self.layers[u].clip = c;
        }
        self.full_dirty = true;
        out
    }

    /// Puts `tex` in place of layer `i`'s pixels, mask and style; returns the undo steps.
    fn bake_down(&mut self, i: usize, tex: Tex) -> Vec<Op> {
        let l = &mut self.layers[i];
        let id = l.id;
        let old = std::mem::replace(&mut l.tex, tex);
        l.rev += 1;
        let mut ops = vec![Op::Pixels { layer: id, x: 0, y: 0, tex: old, mask: false }];
        if let Some(m) = l.mask.take() {
            // A mask that was switched off had no part in it, so it can go as well.
            ops.push(Op::Mask { id, tex: Some(m) });
            if i == self.active {
                self.edit_mask = false;
            }
        }
        if let Some(s) = self.set_style(i, None) {
            ops.push(Op::Style { id, style: Some(Box::new(s)) });
        }
        ops
    }

    /// Merges layer `i` into the one below when either has a style.
    pub(crate) fn merge_styled(&mut self, gpu: &mut Gpu, i: usize) {
        let tex = self.styled_picture(gpu, i - 1, Some(i));
        let mut ops = self.bake_down(i - 1, tex);
        let upper = self.layers.remove(i);
        self.active = i - 1;
        self.edit_mask = false;
        self.full_dirty = true;
        ops.push(Op::Insert { index: i, layer: Box::new(upper) });
        self.push_history("Merge down", ops);
    }

    /// Turns the active layer's style into pixels.
    pub fn rasterize_style(&mut self, gpu: &mut Gpu) -> bool {
        let Some(i) = self.style_index().filter(|&i| self.layers[i].style.is_some()) else { return false };
        if self.layers[i].group {
            self.rasterize_group(gpu, i, "Rasterize layer style");
            return true;
        }
        self.ensure_full(gpu, i);
        let tex = self.styled_picture(gpu, i, None);
        if self.layers[i].fill.is_some() || self.layers[i].source.is_some() {
            self.replace_layer(gpu, i, tex, false, "Rasterize layer style");
            return true;
        }
        let ops = self.bake_down(i, tex);
        self.push_history("Rasterize layer style", ops);
        true
    }

    /// Layer `i` with its style and mask baked in, in the document's depth, for formats
    /// that know neither.
    pub fn read_styled(&mut self, gpu: &mut Gpu, i: usize) -> Vec<u8> {
        let tex = self.styled_picture(gpu, i, None);
        gpu.read_raw(&tex.texture, 0, 0, self.w, self.h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_survives_saving() {
        let mut s = Style::default();
        s.on = false;
        s.fx[STROKE] = Fx { on: true, blend: 7, color: [0.1, 0.5, 0.9], opacity: 0.4, size: 12.5, spread: 0.25, angle: -45.0, dist: 33.0, pos: CENTER };
        assert_eq!(Style::decode(&s.encode()), Some(s.clone()));
        assert_eq!(Style::decode(&[]), None);
        assert_eq!(Style::decode(&s.encode()[..40]), None);
        let mut b = s.encode();
        b[6..10].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(Style::decode(&b), None);
    }

    #[test]
    fn light_from_the_top_left_throws_the_shadow_down_right() {
        let f = Fx { angle: 135.0, dist: 10.0, ..Style::default().fx[SHADOW] };
        assert_eq!(f.shift(), [7, 7]);
        assert_eq!(Fx { angle: 90.0, ..f }.shift(), [0, 10]);
    }

    #[test]
    fn which_effects_need_what() {
        let mut s = Style::default();
        assert!(!s.any() && !s.live() && !s.inner());
        s.fx[STROKE].on = true;
        assert!(s.live() && !s.inner() && s.behind(STROKE));
        s.fx[STROKE].pos = INSIDE;
        assert!(s.inner() && !s.behind(STROKE));
        s.fx[STROKE].pos = CENTER;
        assert!(s.inner() && s.behind(STROKE));
        s.on = false;
        assert!(s.any() && !s.live() && !s.inner() && !s.behind(STROKE));
    }
}
