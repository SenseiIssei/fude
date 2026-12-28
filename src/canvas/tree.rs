//! The layer tree: groups, clipping, what is shown and what is painted on.

use crate::gpu::Gpu;
use super::{Canvas, Layer, Op, Place};

impl Canvas {
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active)
    }

    pub(super) fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// True when layer `i` sits somewhere inside the group with id `group`.
    pub fn is_inside(&self, i: usize, group: u64) -> bool {
        let mut p = self.layers[i].parent;
        for _ in 0..64 {
            if p == 0 {
                return false;
            }
            if p == group {
                return true;
            }
            match self.index_of(p) {
                Some(j) => p = self.layers[j].parent,
                None => return false,
            }
        }
        false
    }

    /// Lowest index of layer `i`'s block: the layer itself, or a group with everything in it.
    pub fn block_start(&self, i: usize) -> usize {
        let l = &self.layers[i];
        if !l.group {
            return i;
        }
        let mut k = i;
        while k > 0 && self.is_inside(k - 1, l.id) {
            k -= 1;
        }
        k
    }

    /// Shown on the canvas: visible itself and every group around it visible.
    pub fn shows(&self, i: usize) -> bool {
        let mut j = i;
        for _ in 0..64 {
            let l = &self.layers[j];
            if !l.visible {
                return false;
            }
            match self.index_of(l.parent) {
                Some(p) if l.parent != 0 => j = p,
                _ => return true,
            }
        }
        true
    }

    /// The active layer when its pixels can be painted on (not a group or adjustment layer,
    /// and not drawn from a source).
    pub fn paint_index(&self) -> Option<usize> {
        self.layers.get(self.active).filter(|l| l.pixels() && l.source.is_none()).map(|_| self.active)
    }

    /// The active layer when a stroke can go to it: to its mask, or to its pixels.
    pub(super) fn stroke_index(&self) -> Option<usize> {
        if self.painting_mask() { self.mask_index() } else { self.paint_index() }
    }

    /// The active layer when it can have a mask (anything but a group).
    pub fn mask_index(&self) -> Option<usize> {
        self.layers.get(self.active).filter(|l| !l.group).map(|_| self.active)
    }

    /// The active layer is hidden, itself or by a hidden group around it.
    pub fn active_hidden(&self) -> bool {
        self.active < self.layers.len() && !self.shows(self.active)
    }

    /// The active layer has no pixels of its own (a group or an adjustment layer).
    pub fn active_no_pixels(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| !l.pixels())
    }

    pub fn active_is_group(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| l.group)
    }

    /// Where a new layer goes: inside the active group at its top, otherwise right above
    /// the active layer next to it. Returns (index, parent id).
    /// `new_slot` for the parts of the app that build groups.
    pub(crate) fn slot(&self) -> (usize, u64) {
        self.new_slot()
    }

    pub(super) fn new_slot(&self) -> (usize, u64) {
        if let Some(s) = self.panel_slot() {
            return s;
        }
        match self.layers.get(self.active) {
            Some(l) if l.group => (self.active, l.id),
            Some(l) => (self.active + 1, l.parent),
            None => (0, 0),
        }
    }

    /// Fixes a stack that breaks the rules (from a damaged file): every parent must be a
    /// group above its layers, and each group's layers must form one unbroken run.
    pub fn repair_tree(&mut self) {
        let mut chain: Vec<u64> = Vec::new();
        for i in (0..self.layers.len()).rev() {
            let p = self.layers[i].parent;
            match chain.iter().position(|&g| g == p) {
                Some(k) => chain.truncate(k + 1),
                None => {
                    chain.clear();
                    self.layers[i].parent = 0;
                }
            }
            if self.layers[i].group {
                chain.push(self.layers[i].id);
            }
        }
    }

    pub(super) fn add_layer_raw(&mut self, gpu: &Gpu, name: &str, fill: Option<([f32; 3], f32)>, index: usize) -> usize {
        let layer = self.create_layer(gpu, name, fill);
        let index = index.min(self.layers.len());
        self.layers.insert(index, layer);
        self.full_dirty = true;
        index
    }

    pub fn unique_name(&self, base: &str) -> String {
        let mut n = self.layers.len() + 1;
        loop {
            let name = format!("{base} {n}");
            if !self.layers.iter().any(|l| l.name == name) {
                return name;
            }
            n += 1;
        }
    }

    /// Moves layer `i` (with its contents when it is a group) to `place` under `parent`,
    /// as one history step.
    pub(super) fn relocate(&mut self, i: usize, place: Place, parent: u64, label: &'static str) {
        let start = self.block_start(i);
        let id = self.layers[i].id;
        let old: Vec<u64> = self.layers.iter().map(|l| l.id).collect();
        let block = old[start..=i].to_vec();
        let mut order: Vec<u64> = old.iter().filter(|x| !block.contains(x)).copied().collect();
        let pos = match place {
            Place::Above(x) => order.iter().position(|&r| r == x).map(|p| p + 1),
            Place::Below(x) => order.iter().position(|&r| r == x),
            Place::Stay => Some(start),
        };
        let Some(pos) = pos else { return };
        for (k, b) in block.iter().enumerate() {
            order.insert(pos + k, *b);
        }
        let mut ops = Vec::new();
        if order != old {
            let mut taken: Vec<Option<Layer>> = self.layers.drain(..).map(Some).collect();
            for x in &order {
                if let Some(l) = old.iter().position(|o| o == x).and_then(|p| taken[p].take()) {
                    self.layers.push(l);
                }
            }
            ops.push(Op::Order { ids: old });
        }
        let Some(now) = self.index_of(id) else { return };
        let before = self.layers[now].props();
        if before.6 != parent {
            self.layers[now].parent = parent;
            ops.push(Op::Props { id, props: before });
        }
        self.active = now;
        if ops.is_empty() {
            return;
        }
        self.full_dirty = true;
        self.push_history(label, ops);
    }

    /// The layer a clipped layer at `i` is clipped to, if any: the nearest unclipped layer
    /// below it in the same group. Groups are no clipping base.
    pub fn clip_base(&self, i: usize) -> Option<usize> {
        let l = self.layers.get(i)?;
        if !l.clip || l.group {
            return None;
        }
        let pid = l.parent;
        let b = (0..i).rev().find(|&j| self.layers[j].parent == pid && !self.layers[j].clip)?;
        self.layers[b].pixels().then_some(b)
    }
}
