//! Working on several layers at once: which ones are picked in the panel, and the layer
//! commands for all of them, each as one history step. The active layer is always one of
//! them; with only that one picked the list is empty and nothing here costs anything.

use crate::gpu::{self, Gpu};
use super::{Canvas, Layer, LayerProps, node_depth, Op, Place};

impl Canvas {
    /// Runs `f` and records everything it does as one step.
    pub(crate) fn as_one<R>(&mut self, label: &'static str, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = self.batch.is_some();
        if !outer {
            self.batch = Some(Vec::new());
        }
        let r = f(self);
        if !outer && let Some(ops) = self.batch.take().filter(|o| !o.is_empty()) {
            self.push_history(label, ops);
        }
        r
    }

    fn active_id(&self) -> u64 {
        self.layers.get(self.active).map_or(0, |l| l.id)
    }

    /// Whether layer `i` is picked: it is active, or picked together with the active one.
    pub fn is_picked(&self, i: usize) -> bool {
        i == self.active || (!self.picked.is_empty() && self.picked.contains(&self.active_id()) && self.layers.get(i).is_some_and(|l| self.picked.contains(&l.id)))
    }

    /// Positions of the picked layers, bottom to top.
    pub fn picks(&self) -> Vec<usize> {
        (0..self.layers.len()).filter(|&i| self.is_picked(i)).collect()
    }

    /// More than one layer is picked.
    pub fn several(&self) -> bool {
        !self.picked.is_empty() && (0..self.layers.len()).any(|i| i != self.active && self.is_picked(i))
    }

    /// The picked layers without those inside a picked group, which go along with it.
    pub fn roots(&self) -> Vec<usize> {
        let all = self.picks();
        all.iter().copied().filter(|&i| !all.iter().any(|&g| self.layers[g].group && self.is_inside(i, self.layers[g].id))).collect()
    }

    /// Makes layer `i` the only picked one.
    pub fn pick_only(&mut self, i: usize) {
        self.picked = Vec::new();
        self.active = i;
    }

    /// Adds layer `i` to the picked ones and makes it active, or takes it out again.
    pub fn pick_toggle(&mut self, i: usize) {
        let mut all = self.picks();
        match all.iter().position(|&k| k == i) {
            // One always stays.
            Some(_) if all.len() == 1 => return,
            Some(k) => {
                all.remove(k);
                if i == self.active {
                    self.active = all[k.min(all.len() - 1)];
                }
            }
            None => {
                all.push(i);
                self.active = i;
            }
        }
        self.pick_all(&all);
    }

    /// Picks exactly `all`; the active layer has to be one of them.
    pub fn pick_all(&mut self, all: &[usize]) {
        self.picked = if all.len() < 2 { Vec::new() } else { all.iter().map(|&i| self.layers[i].id).collect() };
        self.edit_mask = false;
    }

    /// Picks `ids`, the last of them active.
    pub(crate) fn pick_ids(&mut self, ids: Vec<u64>, active: u64) {
        if let Some(i) = self.index_of(active) {
            self.active = i;
        }
        self.picked = if ids.len() < 2 { Vec::new() } else { ids };
        self.edit_mask = false;
    }

    /// Whether layer `i` is linked with layer `k`.
    pub fn linked(&self, i: usize, k: usize) -> bool {
        self.layers[i].tags.link != 0 && self.layers[i].tags.link == self.layers[k].tags.link
    }

    /// Whether layer `i` goes along when the layer with id `id` is moved: it is that layer,
    /// picked or linked with it, or in a group that is.
    pub(crate) fn goes_along(&self, i: usize, id: u64) -> bool {
        if self.layers[i].id == id || self.is_inside(i, id) {
            return true;
        }
        if self.picked.is_empty() && self.layers.iter().all(|l| l.tags.link == 0) {
            return false;
        }
        let Some(a) = self.index_of(id) else { return false };
        // Picked together only counts when the layer that is moved is a picked one.
        let with = |k: usize| if self.is_picked(a) { self.is_picked(k) || (0..self.layers.len()).any(|p| self.is_picked(p) && self.linked(k, p)) } else { k == a || self.linked(k, a) };
        let mut k = i;
        for _ in 0..64 {
            if with(k) {
                return true;
            }
            match self.index_of(self.layers[k].parent) {
                Some(p) if self.layers[k].parent != 0 => k = p,
                _ => return false,
            }
        }
        false
    }

    /// Whether layer `i` is shown moved while `id` is dragged.
    pub(crate) fn travels(&self, i: usize, id: u64) -> bool {
        self.goes_along(i, id) && !self.locked(i, super::lock::POSITION)
    }

    /// Picks everything between the layers `a` and `b` among `rows`, `b` active.
    pub fn pick_range(&mut self, a: usize, b: usize, rows: &[usize]) {
        let all: Vec<usize> = rows.iter().copied().filter(|&r| r >= a.min(b) && r <= a.max(b)).collect();
        self.active = b;
        self.pick_all(&all);
    }

    /// The layers the panel shows a row for, those in folded groups left out.
    pub fn open_rows(&self) -> Vec<usize> {
        let mut folded = vec![false; self.layers.len()];
        for i in (0..self.layers.len()).rev() {
            let p = self.layers[i].parent;
            if let Some(j) = self.index_of(p).filter(|&j| p != 0 && j > i) {
                folded[i] = folded[j] || !self.layers[j].open;
            }
        }
        (0..self.layers.len()).filter(|&i| !folded[i]).collect()
    }

    /// Picks every layer; the active one stays active.
    pub fn pick_every(&mut self) {
        let all: Vec<usize> = (0..self.layers.len()).collect();
        self.pick_all(&all);
    }

    /// Changes the settings of every picked layer that `f` changes, as one step. Returns
    /// whether anything changed.
    pub fn change_picks(&mut self, label: &'static str, mut f: impl FnMut(&mut Layer)) -> bool {
        let mut before = Vec::new();
        for i in self.picks() {
            let l = &mut self.layers[i];
            let old = l.props();
            f(l);
            before.push((l.id, old));
        }
        self.record_changes(label, before)
    }

    /// Records changes already made: `before` is what each layer had. One step for all.
    pub fn record_changes(&mut self, label: &'static str, before: Vec<(u64, LayerProps)>) -> bool {
        let ops: Vec<Op> = before.into_iter().filter(|(id, p)| self.index_of(*id).is_some_and(|i| self.layers[i].props() != *p)).map(|(id, props)| Op::Props { id, props }).collect();
        if ops.is_empty() {
            return false;
        }
        self.full_dirty = true;
        self.push_history(label, ops);
        true
    }

    /// The id of the lowest layer in the block of the layer `id`.
    fn lowest(&self, id: u64) -> Option<u64> {
        self.index_of(id).map(|i| self.layers[self.block_start(i)].id)
    }

    /// Stacks the blocks `ids` (top to bottom) right below each other, the first at `place`.
    fn stack(&mut self, ids: &[u64], mut place: Place, parent: u64, label: &'static str) {
        for &id in ids {
            let Some(i) = self.index_of(id) else { continue };
            self.relocate(i, place, parent, label);
            if let Some(low) = self.lowest(id) {
                place = Place::Below(low);
            }
        }
    }

    /// The picked layers' ids, top to bottom, without those inside a picked group.
    fn root_ids(&self) -> Vec<u64> {
        self.roots().into_iter().rev().map(|i| self.layers[i].id).collect()
    }

    /// Deletes every picked layer. Returns false when no layer would be left.
    pub fn delete_picks(&mut self) -> bool {
        let gone: usize = self.roots().iter().map(|&i| i + 1 - self.block_start(i)).sum();
        if gone >= self.layers.len() {
            return false;
        }
        let ids = self.root_ids();
        self.as_one("Delete layers", |c| {
            for id in ids {
                if let Some(i) = c.index_of(id) {
                    c.active = i;
                    c.delete_layer();
                }
            }
        });
        self.picked = Vec::new();
        true
    }

    /// Duplicates every picked layer; the copies lie together above the topmost one and
    /// are the picked ones afterwards.
    pub fn duplicate_picks(&mut self, gpu: &Gpu) {
        let ids = self.root_ids();
        let Some(top) = ids.first().and_then(|&id| self.index_of(id)) else { return };
        let (top_id, parent, was) = (self.layers[top].id, self.layers[top].parent, self.active_id());
        let mut copies = Vec::with_capacity(ids.len());
        let mut active = 0;
        self.as_one("Duplicate layers", |c| {
            for &id in &ids {
                if let Some(i) = c.index_of(id) {
                    c.active = i;
                    c.duplicate_layer(gpu);
                    copies.push(c.active_id());
                    if id == was || active == 0 {
                        active = c.active_id();
                    }
                }
            }
            c.stack(&copies, Place::Above(top_id), parent, "Duplicate layers");
        });
        self.pick_ids(copies, active);
    }

    /// Puts every picked layer into one new group where the topmost of them is.
    pub fn group_picks(&mut self, gpu: &Gpu) {
        let ids = self.root_ids();
        let Some(top) = ids.first().and_then(|&id| self.index_of(id)) else { return };
        self.as_one("Group", |c| {
            c.active = top;
            c.group_layer(gpu);
            let gid = c.active_id();
            c.stack(&ids, Place::Below(gid), gid, "Group");
            c.pick_ids(Vec::new(), gid);
        });
    }

    /// Moves every picked layer one step up or down the stack.
    pub fn step_picks(&mut self, up: bool) {
        let was = self.active_id();
        let mut ids = self.root_ids();
        if !up {
            ids.reverse();
        }
        let keep = self.picked.clone();
        let at = |c: &Canvas| c.layers.iter().map(|l| (l.id, l.parent)).collect::<Vec<_>>();
        self.as_one("Move layers", |c| {
            // A layer that has nowhere to go holds up the picked ones right behind it.
            let mut stuck: Option<u64> = None;
            for id in ids {
                let Some(i) = c.index_of(id) else { continue };
                let next = if up { c.layers.get(i + 1).filter(|n| n.id != c.layers[i].parent).map(|_| c.block_above(i)) } else { c.block_start(i).checked_sub(1).map(|k| c.layers[k].id) };
                if stuck.is_some() && next == stuck {
                    stuck = Some(id);
                    continue;
                }
                let before = at(c);
                c.active = i;
                if up {
                    c.move_up();
                } else {
                    c.move_down();
                }
                if at(c) == before {
                    stuck = Some(id);
                }
            }
        });
        self.pick_ids(keep, was);
    }

    /// The id of the layer or group that lies right above layer `i` in the same group (0 for none).
    fn block_above(&self, i: usize) -> u64 {
        let p = self.layers[i].parent;
        self.layers[i + 1..].iter().find(|l| l.parent == p).map_or(0, |l| l.id)
    }

    /// Drag and drop of the picked layers onto row `dst`, like `drop_layer` for one.
    /// `src` is the row that was grabbed.
    pub fn drop_picks(&mut self, src: usize, dst: usize) {
        if !self.is_picked(src) || !self.several() {
            return self.drop_layer(src, dst);
        }
        let n = self.layers.len();
        if dst >= n || self.roots().iter().any(|&r| r == dst || self.is_inside(dst, self.layers[r].id)) {
            return;
        }
        let (ids, keep, was) = (self.root_ids(), self.picked.clone(), self.active_id());
        let d = &self.layers[dst];
        let (did, parent) = (d.id, d.parent);
        let (place, parent) = match d.group {
            true => (Place::Below(did), did),
            false if dst < src => (Place::Below(did), parent),
            false => (Place::Above(did), parent),
        };
        self.as_one(if place_into(&place, parent) { "Move into group" } else { "Reorder layers" }, |c| c.stack(&ids, place, parent, "Reorder layers"));
        self.pick_ids(keep, was);
    }

    /// Merges the picked layers into one where the topmost of them is. Hidden ones are
    /// dropped. Err says why nothing happened.
    pub fn merge_picks(&mut self, gpu: &mut Gpu) -> Result<(), &'static str> {
        let roots = self.roots();
        let Some(&top) = roots.last() else { return Err("No layer") };
        let blocks: Vec<usize> = roots.iter().flat_map(|&r| self.block_start(r)..=r).collect();
        if blocks.iter().any(|&i| self.layers[i].track.is_some()) {
            return Err(crate::anim::ONE_FRAME);
        }
        if !blocks.iter().any(|&i| !self.layers[i].group && self.layers[i].adjust.is_none() && self.shows(i)) {
            return Err("None of these layers shows anything to merge");
        }
        let (name, parent, top_id) = (self.layers[top].name.clone(), self.layers[top].parent, self.layers[top].id);
        let mut enc = gpu.encoder("merge layers");
        self.bake_styles(gpu, &mut enc, 0..0);
        let mut nodes = Vec::new();
        for &r in &roots {
            nodes.extend(self.build_nodes(self.block_start(r), r + 1, self.layers[r].parent));
        }
        let mut layer = self.create_layer(gpu, &name, None);
        if !nodes.is_empty() {
            self.ensure_levels(gpu, 1 + node_depth(&nodes));
            let fi = self.compose(gpu, &mut enc, &nodes, 1, self.full());
            gpu::copy_region(&mut enc, &self.group_comp[0][fi].texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
        }
        gpu.submit(enc);
        layer.parent = parent;
        let id = layer.id;
        let Some(at) = self.index_of(top_id) else { return Err("No layer") };
        self.layers.insert(at + 1, layer);
        let mut ops = vec![Op::Remove { id }];
        for &j in blocks.iter().rev() {
            ops.push(Op::Insert { index: j, layer: Box::new(self.layers.remove(j)) });
        }
        self.pick_ids(Vec::new(), id);
        self.full_dirty = true;
        self.push_history("Merge layers", ops);
        Ok(())
    }
}

/// Whether a drop at `place` puts the layers into the group they were dropped on.
fn place_into(place: &Place, parent: u64) -> bool {
    matches!(place, Place::Below(id) if *id == parent)
}
