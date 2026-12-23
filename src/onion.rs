//! Onion skin: the drawings before and after the one shown, tinted and see-through below
//! it. A guide only: export, colour picker, fill and flatten work on the picture without it.
//! The tint is worked into a small texture per drawing, so the compositor draws them like
//! any other layer. Off, or without animation, nothing here holds memory.

use std::sync::Arc;

use crate::anim::cel_tex;
use crate::canvas::{Canvas, IRect};
use crate::gpu::{Gpu, Tex};
use crate::pack::Cel;

/// Most drawings shown on each side.
pub const MAX_SIDE: u32 = 8;
/// Video memory for skins. The nearest ones come first, the rest is left out.
const BUDGET: u64 = 128 * 1024 * 1024;
/// How much of the tint goes into the colours, of 255.
const TINT: u32 = 190;

/// How the skins look, for the whole document. Which layers show them is up to each track.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Onion {
    /// How many drawings before and after.
    pub count: [u32; 2],
    /// Of the nearest drawing, in percent; those further away get fainter.
    pub opacity: u32,
    /// Colours for before and after.
    pub tint: [[u8; 3]; 2],
}

impl Default for Onion {
    fn default() -> Self {
        Self { count: [2, 1], opacity: 40, tint: [[225, 60, 50], [40, 130, 230]] }
    }
}

impl Onion {
    /// Opacity of the drawing `d` steps away (from 1) on `side`.
    fn fade(&self, side: usize, d: u32) -> f32 {
        let n = self.count[side].max(1);
        self.opacity as f32 / 100.0 * (n + 1 - d.min(n)) as f32 / n as f32
    }
}

struct Skin {
    layer: u64,
    cel: Arc<Cel>,
    tint: [u8; 3],
    opacity: f32,
    tex: Tex,
}

#[derive(Default)]
pub struct Skins {
    list: Vec<Skin>,
    /// Playback shows the picture alone.
    pub paused: bool,
    /// While the picture itself is wanted (`settle`).
    pub skip: bool,
}

/// Mixes the tint into premultiplied pixels.
fn tint(px: &mut [u8], c: [u8; 3]) {
    for p in px.chunks_exact_mut(4).filter(|p| p[3] > 0) {
        let a = p[3] as u32;
        for k in 0..3 {
            p[k] = ((p[k] as u32 * (255 - TINT) * 255 + c[k] as u32 * a * TINT + 32512) / 65025) as u8;
        }
    }
}

impl Skins {
    pub fn bytes(&self) -> u64 {
        self.list.iter().map(|s| s.tex.bytes()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The skins of a layer, furthest first, as the compositor draws them.
    pub(crate) fn of(&self, layer: u64) -> impl Iterator<Item = usize> + '_ {
        (0..self.list.len()).rev().filter(move |&k| !self.skip && self.list[k].layer == layer)
    }

    /// Texture, place and opacity of skin `k`.
    pub(crate) fn part(&self, k: usize) -> (&wgpu::TextureView, [i32; 2], f32) {
        let s = &self.list[k];
        (&s.tex.view, [s.cel.rect.x0, s.cel.rect.y0], s.opacity)
    }
}

impl Canvas {
    /// The drawings to show as skins: layer, drawing, tint and opacity, nearest first.
    fn wanted_skins(&self) -> Vec<(u64, Arc<Cel>, [u8; 3], f32)> {
        let mut out = Vec::new();
        let Some(a) = self.anim.as_deref().filter(|_| !self.skins.paused) else { return out };
        let o = a.onion;
        let most = o.count[0].max(o.count[1]);
        let mut room = BUDGET;
        for d in 1..=most {
            for l in self.layers.iter().filter(|l| l.visible) {
                let Some(t) = l.track.as_ref().filter(|t| t.onion) else { continue };
                let at = t.index_at(a.frame);
                for side in 0..2 {
                    if d > o.count[side] {
                        continue;
                    }
                    let k = if side == 0 { at.checked_sub(d as usize) } else { Some(at + d as usize) };
                    let Some(c) = k.and_then(|k| t.keys.get(k)).map(|k| &k.cel).filter(|c| !c.rect.is_empty()) else { continue };
                    let size = c.rect.w() as u64 * c.rect.h() as u64 * 4;
                    if d == 1 || size <= room {
                        room = room.saturating_sub(size);
                        out.push((l.id, c.clone(), o.tint[side], o.fade(side, d)));
                    }
                }
            }
        }
        out
    }

    /// Brings the skins in line with the frame shown. Called before every composite.
    pub(crate) fn sync_skins(&mut self, gpu: &Gpu) {
        if self.skins.skip || (self.anim.is_none() && self.skins.list.is_empty()) {
            return;
        }
        let want = self.wanted_skins();
        let same = |s: &Skin, w: &(u64, Arc<Cel>, [u8; 3], f32)| s.layer == w.0 && Arc::ptr_eq(&s.cel, &w.1) && s.tint == w.2 && s.opacity == w.3;
        if want.len() == self.skins.list.len() && self.skins.list.iter().zip(&want).all(|(s, w)| same(s, w)) {
            return;
        }
        let mut old = std::mem::take(&mut self.skins.list);
        let mut dirty: Vec<IRect> = old.iter().map(|s| s.cel.rect).collect();
        let mut buf = Vec::new();
        for (layer, cel, color, opacity) in want {
            dirty.push(cel.rect);
            let tex = match old.iter().position(|s| Arc::ptr_eq(&s.cel, &cel) && s.tint == color) {
                Some(k) => old.swap_remove(k).tex,
                None => cel_tex(gpu, &cel, &mut buf, |px| tint(px, color)),
            };
            self.skins.list.push(Skin { layer, cel, tint: color, opacity, tex });
        }
        for r in dirty {
            self.mark_dirty(r);
        }
    }

    /// Shows or hides the skins of a layer. Not a history step: the picture stays the same.
    pub fn set_onion(&mut self, i: usize, on: bool) {
        if let Some(t) = self.layers.get_mut(i).and_then(|l| l.track.as_mut()) {
            t.onion = on;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_keeps_alpha_and_stays_premultiplied() {
        let mut px = vec![0, 0, 0, 0, 100, 50, 0, 100, 255, 255, 255, 255];
        tint(&mut px, [255, 0, 0]);
        assert_eq!(px[..4], [0, 0, 0, 0]);
        assert_eq!((px[7], px[11]), (100, 255));
        assert_eq!(px[4], 100);
        assert!(px[5] < 20 && px[8] == 255 && px[9] < 80);
    }

    #[test]
    fn further_drawings_are_fainter() {
        let o = Onion { count: [4, 0], opacity: 80, ..Default::default() };
        assert_eq!([1, 2, 3, 4].map(|d| (o.fade(0, d) * 100.0).round() as u32), [80, 60, 40, 20]);
    }
}
