//! Arranging layers: align and distribute, links and locks, the layer under the pen for
//! the move tool, and a new layer with the picture of what is shown (stamp).

use crate::gpu::{self, Gpu, Tex};
use super::{Canvas, IRect, Op, lock};

pub const LOCKED_PIXELS: &str = "The pixels of this layer are locked. Right click it in the layers panel to unlock it";
pub const LOCKED_PLACE: &str = "This layer is locked in its place. Right click it in the layers panel to unlock it";
pub const LOCKED_ALL: &str = "This layer is locked. Right click it in the layers panel to unlock it";

/// What `Canvas::align` lines up, in the menu's order.
pub const ALIGN: [&str; 6] = ["Left edges", "Horizontal centres", "Right edges", "Top edges", "Vertical centres", "Bottom edges"];

impl Canvas {
    /// The layers of a block that can move, as positions.
    fn movable(&self, root: usize) -> Vec<usize> {
        (self.block_start(root)..=root)
            .filter(|&i| {
                let l = &self.layers[i];
                (l.pixels() || l.mask.is_some()) && !self.locked(i, lock::POSITION)
            })
            .collect()
    }

    /// Where a block of layers has paint.
    fn block_bounds(&self, gpu: &Gpu, root: usize) -> IRect {
        let mut r = IRect::EMPTY;
        for i in self.block_start(root)..=root {
            let b = match self.layers[i].source.as_deref() {
                // Also what lies outside the document.
                Some(s) => s.bounds(),
                None => self.paint_bounds(gpu, i),
            };
            r = if r.is_empty() { b } else if b.is_empty() { r } else { r.union(&b) };
        }
        r
    }

    /// The picked blocks that have paint and can move: position, bounds.
    fn blocks(&self, gpu: &Gpu) -> Vec<(u64, IRect)> {
        self.roots().into_iter().filter(|&i| !self.movable(i).is_empty()).map(|i| (self.layers[i].id, self.block_bounds(gpu, i))).filter(|b| !b.1.is_empty()).collect()
    }

    /// Moves whole blocks, each by its own way, as one step.
    fn shift_blocks(&mut self, gpu: &mut Gpu, moves: Vec<(u64, [i32; 2])>, label: &'static str) -> bool {
        let moves: Vec<_> = moves.into_iter().filter(|m| m.1 != [0, 0]).collect();
        self.as_one(label, |c| {
            for &(id, off) in &moves {
                let Some(i) = c.index_of(id) else { continue };
                let list = c.movable(i);
                c.move_layers(gpu, list, off, label);
            }
        });
        !moves.is_empty()
    }

    /// Lines up the picked layers with the selection, with each other, or a single one
    /// with the document. `how`: a position in `ALIGN`. None: there is nothing to move.
    pub fn align(&mut self, gpu: &mut Gpu, how: u8) -> Option<bool> {
        let list = self.blocks(gpu);
        let first = list.first()?.1;
        let to = match &self.sel {
            Some(s) => s.bounds,
            None if list.len() > 1 => list.iter().fold(first, |r, b| r.union(&b.1)),
            None => self.full(),
        };
        let mid = |a: i32, b: i32, c: i32, d: i32| (c + d - a - b).div_euclid(2);
        let moves = list
            .iter()
            .map(|&(id, b)| {
                let off = match how {
                    0 => [to.x0 - b.x0, 0],
                    1 => [mid(b.x0, b.x1, to.x0, to.x1), 0],
                    2 => [to.x1 - b.x1, 0],
                    3 => [0, to.y0 - b.y0],
                    4 => [0, mid(b.y0, b.y1, to.y0, to.y1)],
                    _ => [0, to.y1 - b.y1],
                };
                (id, off)
            })
            .collect();
        Some(self.shift_blocks(gpu, moves, "Align layers"))
    }

    /// Spreads the middles of the picked layers evenly between the outermost two. None:
    /// fewer than three have paint.
    pub fn distribute(&mut self, gpu: &mut Gpu, down: bool) -> Option<bool> {
        // Twice the middle, so it stays a whole number.
        let mid = |r: &IRect| if down { r.y0 + r.y1 } else { r.x0 + r.x1 };
        let mut list = self.blocks(gpu);
        if list.len() < 3 {
            return None;
        }
        list.sort_by_key(|b| mid(&b.1));
        let (a, b) = (mid(&list[0].1) as f32, mid(&list[list.len() - 1].1) as f32);
        let step = (b - a) / (list.len() - 1) as f32;
        let moves = list
            .iter()
            .enumerate()
            .map(|(k, (id, r))| {
                let off = ((a + step * k as f32 - mid(r) as f32) * 0.5).round() as i32;
                (*id, if down { [0, off] } else { [off, 0] })
            })
            .collect();
        Some(self.shift_blocks(gpu, moves, "Distribute layers"))
    }

    /// The picked layers move together from now on, or each alone again.
    pub fn link_picks(&mut self, on: bool) -> bool {
        let n = if on { self.layers.iter().map(|l| l.tags.link).max().unwrap_or(0) + 1 } else { 0 };
        self.change_picks(if on { "Link layers" } else { "Unlink layers" }, |l| l.tags.link = n)
    }

    /// Switches a lock of the picked layers, all to what the active one gets.
    pub fn lock_picks(&mut self, bit: u8) -> bool {
        let Some(on) = self.layers.get(self.active).map(|l| l.tags.lock & bit == 0) else { return false };
        self.change_picks(if on { "Lock layers" } else { "Unlock layers" }, |l| l.tags.lock = if on { l.tags.lock | bit } else { l.tags.lock & !bit });
        on
    }

    /// The topmost shown layer with paint at a point of the document. Reads one pixel of
    /// each layer, all in one go.
    pub fn layer_at(&self, gpu: &mut Gpu, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return None;
        }
        let n = self.layers.len() as u32;
        let px = Tex::editable(&gpu.device, "layer at", n, 1, self.depth.format());
        let masks = Tex::mask(&gpu.device, "mask at", n, 1);
        let mut enc = gpu.encoder("layer at");
        let mut there = vec![false; n as usize];
        for (i, l) in self.layers.iter().enumerate() {
            let p = [x - l.origin[0], y - l.origin[1]];
            if !self.shows(i) || l.group || l.adjust.is_some() {
                continue;
            }
            if l.pixels() {
                if p[0] < 0 || p[1] < 0 || p[0] >= l.tex.w as i32 || p[1] >= l.tex.h as i32 {
                    continue;
                }
                gpu::copy_region(&mut enc, &l.tex.texture, (p[0] as u32, p[1] as u32), &px.texture, (i as u32, 0), 1, 1);
            }
            if let Some(m) = l.live_mask() {
                gpu::copy_region(&mut enc, &m.texture, (x as u32, y as u32), &masks.texture, (i as u32, 0), 1, 1);
            }
            there[i] = true;
        }
        gpu.submit(enc);
        let px = gpu.read_raw(&px.texture, 0, 0, n, 1);
        let masks = gpu.read_r8(&masks.texture, 0, 0, n, 1);
        let b = self.depth.bytes();
        (0..n as usize).rev().find(|&i| {
            let l = &self.layers[i];
            // A fill layer has paint wherever its mask lets it through.
            let a = if l.pixels() { self.depth.get(&px[i * b..])[3] } else { 1.0 };
            let m = if l.live_mask().is_some() { masks[i] as f32 / 255.0 } else { 1.0 };
            there[i] && a * m > 0.05
        })
    }

    /// Makes the layer under a point the active one, or the group around it. A layer that is
    /// already picked keeps the others picked with it.
    pub fn pick_at(&mut self, gpu: &mut Gpu, x: i32, y: i32, group: bool) -> bool {
        let Some(mut i) = self.layer_at(gpu, x, y) else { return false };
        while let Some(p) = self.index_of(self.layers[i].parent).filter(|_| group && self.layers[i].parent != 0) {
            i = p;
        }
        if self.is_picked(i) { self.active = i } else { self.pick_only(i) }
        self.edit_mask = false;
        true
    }

    /// A new layer above the active one with the picture of everything shown, or with
    /// `below` only of the active layer and what lies under it. Nothing else changes.
    pub fn stamp_layers(&mut self, gpu: &mut Gpu, below: bool) -> bool {
        self.settle(gpu);
        let top = if below { self.active } else { self.layers.len() };
        if !(0..self.layers.len()).any(|i| i <= top && !self.layers[i].group && self.shows(i)) {
            return false;
        }
        let keep: Vec<(usize, bool)> = (0..self.layers.len()).filter(|&i| i > top && !self.layers[i].group).map(|i| (i, self.layers[i].visible)).collect();
        keep.iter().for_each(|&(i, _)| self.layers[i].visible = false);
        self.full_dirty = true;
        self.settle(gpu);
        let (at, parent) = self.new_slot();
        let mut layer = self.create_layer(gpu, if below { "Stamp below" } else { "Stamp" }, None);
        layer.parent = parent;
        let mut enc = gpu.encoder("stamp");
        gpu::copy_region(&mut enc, &self.comp[self.final_idx].texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        keep.iter().for_each(|&(i, v)| self.layers[i].visible = v);
        let id = layer.id;
        self.layers.insert(at, layer);
        self.pick_only(at);
        self.full_dirty = true;
        self.push_history("Stamp layers", vec![Op::Remove { id }]);
        true
    }
}
