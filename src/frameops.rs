//! Working with several drawings and keyframes of the timeline at once, over one or many
//! rows: move, copy, reverse, hold, mark, name, delete. Every command is one undo step; the
//! drawings themselves are shared, so none of them copies a pixel.

use std::sync::Arc;

use crate::anim::{Key, MAX_FRAMES, MAX_NAME, NOT_ANIMATED, Ready, Track};
use crate::canvas::{Canvas, Op};
use crate::gpu::Gpu;
use crate::keylist::{self as list, Timed};
use crate::motion::PoseKey;
use crate::pack::Cel;

/// Colours to mark drawings with.
pub const MARK_COLORS: [(&str, [u8; 3]); 7] = [
    ("Red", [214, 72, 64]),
    ("Orange", [226, 140, 48]),
    ("Yellow", [214, 190, 60]),
    ("Green", [92, 170, 84]),
    ("Blue", [70, 130, 214]),
    ("Violet", [150, 98, 206]),
    ("Grey", [140, 140, 144]),
];
pub const MARKS: usize = MARK_COLORS.len();

/// What a row of the timeline holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Cel,
    Mask,
    /// Keyframes of a layer, or of the camera (layer 0).
    Motion,
}

/// One picked place: whose it is and its key's id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pick {
    pub layer: u64,
    pub row: Row,
    pub key: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edit {
    /// By so many frames; what is in the way trades places.
    Move(i32),
    /// Together with everything after it.
    MoveRest(i32),
    /// Copies so many frames away, which replace what is there.
    CopyBy(i32),
    Reverse,
    Hold(u32),
    HoldBy(i32),
    /// Later ones close the gap (true), or the one before stays longer.
    Delete(bool),
    /// Colour in the timeline, 0 for none.
    Mark(u8),
    /// On the light table or off it.
    Lit,
}

impl Edit {
    fn label(self) -> &'static str {
        match self {
            Edit::Move(_) | Edit::MoveRest(_) => "Move frames",
            Edit::CopyBy(_) => "Copy frames",
            Edit::Reverse => "Reverse frames",
            Edit::Hold(_) | Edit::HoldBy(_) => "Frame hold",
            Edit::Delete(_) => "Delete frames",
            Edit::Mark(_) => "Mark frames",
            Edit::Lit => "Light table",
        }
    }
}

/// Copied drawings and keyframes, first row on top, counted from the first copied frame.
#[derive(Default)]
pub struct Clip {
    rows: Vec<ClipRow>,
    /// How many frames the whole takes.
    len: u32,
}

enum ClipRow {
    Keys(Row, Vec<Key>),
    Poses(bool, Vec<PoseKey>),
}

impl Clip {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Runs what works the same on every kind of row. Returns the picked keys afterwards and by
/// how many frames the row grew.
fn run<T: Timed>(v: &mut Vec<T>, sel: &[u32], e: Edit, end: u32) -> (Vec<u32>, i32) {
    let mut now = sel.to_vec();
    let mut grew = 0;
    match e {
        Edit::Move(d) => list::shift(v, sel, d),
        Edit::MoveRest(d) => {
            list::shift_rest(v, sel, d);
            grew = d.max(0);
        }
        Edit::CopyBy(d) => {
            let new = list::copies(v, sel, d);
            now = list::put(v, new);
        }
        Edit::Reverse => list::reverse(v, sel, end),
        Edit::Hold(n) => grew = list::set_hold(v, sel, end, |_| n),
        Edit::HoldBy(d) => grew = list::set_hold(v, sel, end, |n| n.saturating_add_signed(d)),
        Edit::Delete(pull) => {
            grew = -(list::delete(v, sel, pull, end) as i32);
            now.clear();
        }
        Edit::Mark(_) | Edit::Lit => {}
    }
    (now, grew)
}

impl Track {
    /// The drawings of a row, None for keyframes.
    pub fn row(&self, row: Row) -> Option<&Vec<Key>> {
        match row {
            Row::Cel => Some(&self.keys),
            Row::Mask => self.mask.as_ref().map(|m| &m.keys),
            Row::Motion => None,
        }
    }

    fn row_mut(&mut self, row: Row) -> Option<&mut Vec<Key>> {
        match row {
            Row::Cel => Some(&mut self.keys),
            Row::Mask => self.mask.as_mut().map(|m| &mut m.keys),
            Row::Motion => None,
        }
    }
}

impl Canvas {
    /// Every row of the timeline from the top: whose and what.
    pub fn anim_rows(&self) -> Vec<(u64, Row)> {
        let mut out = Vec::new();
        for l in self.layers.iter().rev() {
            let Some(t) = &l.track else { continue };
            // A layer that only moves has nothing to show in a row of drawings, but it is
            // where its first drawing gets company.
            out.push((l.id, Row::Cel));
            out.extend(t.mask.as_ref().map(|_| (l.id, Row::Mask)));
            out.extend(t.motion.as_ref().map(|_| (l.id, Row::Motion)));
        }
        if !out.is_empty() && self.anim.as_ref().is_some_and(|a| a.more.camera.is_some()) {
            out.push((0, Row::Motion));
        }
        out
    }

    /// Id, frame and hold of everything in a row.
    pub fn row_places(&self, layer: u64, row: Row) -> Vec<(u32, u32, u32)> {
        fn all<T: Timed>(v: &[T], end: u32) -> Vec<(u32, u32, u32)> {
            (0..v.len()).map(|i| (v[i].id(), v[i].at(), list::hold(v, i, end))).collect()
        }
        let Some(a) = self.anim.as_deref() else { return Vec::new() };
        if layer == 0 {
            return a.more.camera.as_ref().map_or(Vec::new(), |m| all(&m.keys, a.end));
        }
        let Some(t) = self.index_of(layer).and_then(|i| self.layers[i].track.as_ref()) else { return Vec::new() };
        match row {
            Row::Motion => t.motion.as_ref().map_or(Vec::new(), |m| all(&m.keys, a.end)),
            _ => t.row(row).map_or(Vec::new(), |v| all(v, a.end)),
        }
    }

    fn place_of(&self, p: &Pick) -> Option<(u32, u32, u32)> {
        self.row_places(p.layer, p.row).into_iter().find(|k| k.0 == p.key)
    }

    /// The drawing under the playhead in the active row, for commands without a selection.
    pub fn pick_shown(&self) -> Option<Pick> {
        let f = self.anim.as_ref()?.frame;
        let l = self.active_layer()?;
        let row = if self.on_mask_row() { Row::Mask } else { Row::Cel };
        let keys = l.track.as_ref()?.row(row)?;
        let k = keys.partition_point(|k| k.at <= f).saturating_sub(1);
        Some(Pick { layer: l.id, row, key: keys.get(k)?.id })
    }

    /// Runs `e` on the picked places, or on the drawing shown when nothing is picked.
    /// Returns what is picked afterwards.
    pub fn anim_edit(&mut self, gpu: &Gpu, e: Edit, picks: &[Pick]) -> Result<Vec<Pick>, &'static str> {
        if !self.animated() {
            return Err(NOT_ANIMATED);
        }
        // Undo may have taken some of them away.
        let mut picks: Vec<Pick> = picks.iter().filter(|p| self.place_of(p).is_some()).copied().collect();
        if picks.is_empty() {
            picks.push(self.pick_shown().ok_or(NOT_ANIMATED)?);
        }
        let mut groups: Vec<(u64, Row, Vec<u32>)> = Vec::new();
        for p in &picks {
            match groups.iter_mut().find(|g| (g.0, g.1) == (p.layer, p.row)) {
                Some(g) => g.2.push(p.key),
                None => groups.push((p.layer, p.row, vec![p.key])),
            }
        }
        let e = match e {
            Edit::Reverse if groups.iter().all(|g| g.2.len() < 2) => return Err("Pick two or more frames first: click one, Shift+click another"),
            Edit::Delete(_) if groups.iter().any(|g| g.1 != Row::Motion && self.row_places(g.0, g.1).len() == g.2.len()) => {
                return Err("The only frame cannot be deleted. Clear it, or stop animating the layer");
            }
            Edit::Mark(_) | Edit::Lit if groups.iter().all(|g| g.1 == Row::Motion) => return Err("Only drawings can be marked"),
            Edit::Hold(0) => return Err("A frame shows at least once"),
            Edit::Move(d) | Edit::CopyBy(d) => {
                let d = list::limit(d, picks.iter().filter_map(|p| self.place_of(p)).map(|k| k.1));
                if d == 0 {
                    return Ok(picks);
                }
                if matches!(e, Edit::Move(_)) { Edit::Move(d) } else { Edit::CopyBy(d) }
            }
            Edit::MoveRest(d) => {
                // The row with the least room decides, so all stay in step.
                let d = groups.iter().fold(d, |d, g| {
                    let v: Vec<(u32, u32)> = self.row_places(g.0, g.1).iter().map(|k| (k.0, k.1)).collect();
                    list::limit_rest(&v, &g.2, d)
                });
                if d == 0 {
                    return Ok(picks);
                }
                Edit::MoveRest(d)
            }
            e => e,
        };
        self.anim_stash(gpu);
        let before = self.anim_state(|l| groups.iter().any(|g| g.0 == l.id));
        // Without other rows the animation gets shorter with its drawings.
        let alone = self.anim_rows().len() == groups.len() && self.anim.as_ref().is_some_and(|a| a.more.sound.is_none());
        let lit = matches!(e, Edit::Lit) && !picks.iter().all(|p| self.key_of(p).is_some_and(|k| k.lit));
        let Some(end) = self.anim.as_ref().map(|a| a.end) else { return Err(NOT_ANIMATED) };
        let (mut now, mut grew) = (Vec::new(), Vec::new());
        for (layer, row, sel) in &groups {
            let i = self.index_of(*layer);
            let motion = match i {
                Some(i) => self.layers[i].track.as_mut().map(|t| &mut t.motion),
                None => None,
            };
            let (ids, d) = if *row == Row::Motion {
                if let Some(slot) = motion {
                    let Some(m) = slot.as_mut() else { continue };
                    let r = run(&mut m.keys, sel, e, end);
                    if m.keys.is_empty() {
                        *slot = None;
                    }
                    r
                } else {
                    let Some(slot) = self.anim.as_mut().map(|a| &mut a.more.camera) else { continue };
                    let Some(m) = slot.as_mut() else { continue };
                    let r = run(&mut m.keys, sel, e, end);
                    if m.keys.is_empty() {
                        *slot = None;
                    }
                    r
                }
            } else {
                let Some(v) = i.and_then(|i| self.layers[i].track.as_mut()).and_then(|t| t.row_mut(*row)) else { continue };
                for k in v.iter_mut().filter(|k| sel.contains(&k.id)) {
                    match e {
                        Edit::Mark(m) => k.mark = m.min(MARKS as u8),
                        Edit::Lit => k.lit = lit,
                        _ => {}
                    }
                }
                run(v, sel, e, end)
            };
            now.extend(ids.into_iter().map(|key| Pick { layer: *layer, row: *row, key }));
            grew.push(d);
        }
        let last = now.iter().filter_map(|p| self.place_of(p)).map(|k| k.1).max().unwrap_or(0);
        let first = now.iter().filter_map(|p| self.place_of(p)).map(|k| k.1).min().unwrap_or(0);
        let Some(doc) = self.anim.as_mut() else { return Err(NOT_ANIMATED) };
        let most = grew.iter().copied().max().unwrap_or(0);
        if most > 0 {
            doc.end = (doc.end + most as u32).min(MAX_FRAMES);
        } else if alone && grew.iter().all(|g| *g == most) {
            doc.end = doc.end.saturating_add_signed(most).max(doc.start);
        }
        doc.end = doc.end.max(last);
        match e {
            // The playhead goes along with what it stood on.
            Edit::Move(d) | Edit::CopyBy(d) | Edit::MoveRest(d) if doc.frame.saturating_add_signed(d) >= first => doc.frame = doc.frame.saturating_add_signed(d).min(MAX_FRAMES),
            Edit::Delete(true) => doc.frame = doc.frame.min(doc.end),
            _ => {}
        }
        self.anim_show(gpu, &mut Ready::default(), 0);
        self.push_history(e.label(), vec![Op::Anim(before)]);
        Ok(now)
    }

    /// The drawing behind a pick, None for keyframes.
    pub fn key_of(&self, p: &Pick) -> Option<&Key> {
        let t = self.layers[self.index_of(p.layer)?].track.as_ref()?;
        t.row(p.row)?.iter().find(|k| k.id == p.key)
    }

    /// Names the picked drawings; several get a number behind it. Empty takes names away.
    pub fn anim_name(&mut self, gpu: &Gpu, name: &str, picks: &[Pick]) {
        let mut picks: Vec<Pick> = picks.iter().filter(|p| self.key_of(p).is_some()).copied().collect();
        if picks.is_empty() {
            picks.extend(self.pick_shown());
        }
        let mut name = name.trim();
        while name.len() > MAX_NAME - 8 {
            name = name.char_indices().next_back().map_or("", |(i, _)| &name[..i]);
        }
        self.anim_stash(gpu);
        let before = self.anim_state(|l| picks.iter().any(|p| p.layer == l.id));
        // In the order they show, whatever they were picked in.
        picks.sort_by_key(|p| self.place_of(p).map_or(0, |k| k.1));
        let many = picks.len() > 1;
        for (n, p) in picks.iter().enumerate() {
            let Some(i) = self.index_of(p.layer) else { continue };
            let Some(k) = self.layers[i].track.as_mut().and_then(|t| t.row_mut(p.row)).and_then(|v| v.iter_mut().find(|k| k.id == p.key)) else { continue };
            k.name = (!name.is_empty()).then(|| if many { format!("{name} {}", n + 1).into() } else { Arc::from(name) });
        }
        if !picks.is_empty() {
            self.push_history("Name frames", vec![Op::Anim(before)]);
        }
    }

    /// Takes copies of the picked places along, for `anim_paste` here or in another picture.
    pub fn anim_copy(&mut self, gpu: &Gpu, picks: &[Pick]) -> Clip {
        self.anim_stash(gpu);
        let mut picks: Vec<Pick> = picks.iter().filter(|p| self.place_of(p).is_some()).copied().collect();
        if picks.is_empty() {
            picks.extend(self.pick_shown());
        }
        let places: Vec<(u32, u32, u32)> = picks.iter().filter_map(|p| self.place_of(p)).collect();
        let first = places.iter().map(|k| k.1).min().unwrap_or(0);
        let len = places.iter().map(|k| k.1 + k.2 - first).max().unwrap_or(0);
        fn some<T: Timed>(v: &[T], sel: &[u32], first: u32) -> Vec<T> {
            v.iter().filter(|k| sel.contains(&k.id())).map(|k| k.renewed(k.at() - first)).collect()
        }
        let mut rows = Vec::new();
        for (layer, row) in self.anim_rows() {
            let sel: Vec<u32> = picks.iter().filter(|p| (p.layer, p.row) == (layer, row)).map(|p| p.key).collect();
            if sel.is_empty() {
                continue;
            }
            let t = self.index_of(layer).and_then(|i| self.layers[i].track.as_ref());
            rows.extend(match (row, t) {
                (Row::Motion, None) => self.anim.as_ref().and_then(|a| a.more.camera.as_ref()).map(|m| ClipRow::Poses(true, some(&m.keys, &sel, first))),
                (Row::Motion, Some(t)) => t.motion.as_ref().map(|m| ClipRow::Poses(false, some(&m.keys, &sel, first))),
                (_, t) => t.and_then(|t| t.row(row)).map(|v| ClipRow::Keys(row, some(v, &sel, first))),
            });
        }
        Clip { rows, len }
    }

    /// Puts copied places in at the playhead: the top row on the active layer, further rows
    /// on the animated layers below it. What is on the same frames gives way.
    pub fn anim_paste(&mut self, gpu: &Gpu, c: &Clip) -> Result<Vec<Pick>, &'static str> {
        if c.is_empty() {
            return Err("No frames were copied yet");
        }
        if !self.active_layer().is_some_and(|l| l.track.is_some()) {
            return Err(NOT_ANIMATED);
        }
        let f = self.anim.as_ref().map_or(0, |a| a.frame);
        if f + c.len > MAX_FRAMES {
            return Err("The animation has reached its longest");
        }
        self.anim_stash(gpu);
        let before = self.anim_state(|l| l.track.is_some());
        let mut now = Vec::new();
        // The layer the next row of drawings goes to; masks and motion stay with it.
        let mut below: Vec<usize> = (0..=self.active).filter(|&i| self.layers[i].track.is_some()).collect();
        let mut at = None;
        for row in &c.rows {
            if matches!(row, ClipRow::Keys(Row::Cel, _)) || at.is_none() && !matches!(row, ClipRow::Poses(true, _)) {
                at = below.pop();
            }
            match row {
                ClipRow::Keys(row, keys) => {
                    let (w, h, depth) = (self.w, self.h, self.depth);
                    let Some(l) = at.map(|i| &mut self.layers[i]) else { continue };
                    let id = l.id;
                    let Some(v) = l.track.as_mut().and_then(|t| t.row_mut(*row)) else { continue };
                    let new = keys.iter().map(|k| {
                        let mut k = k.renewed(k.at + f);
                        // From a picture of another size or depth.
                        if !k.cel.rect.is_empty() {
                            let fits = if *row == Row::Mask { (w.div_ceil(4), h) } else { (w, h) };
                            let deep = if *row == Row::Mask { k.cel.depth } else { depth };
                            if let Some(c) = k.cel.made_to_fit(fits.0, fits.1, deep) {
                                k.cel = Arc::new(c);
                            }
                        }
                        k
                    });
                    let ids = list::put(v, new.collect());
                    now.extend(ids.into_iter().map(|key| Pick { layer: id, row: *row, key }));
                }
                ClipRow::Poses(camera, keys) => {
                    let new: Vec<PoseKey> = keys.iter().map(|k| k.renewed(k.at + f)).collect();
                    let pivot = [self.w as f32 * 0.5, self.h as f32 * 0.5];
                    let put = |m: &mut Option<crate::motion::Motion>| match m {
                        Some(m) => list::put(&mut m.keys, new.clone()),
                        None => {
                            let ids = new.iter().map(|k| k.id).collect();
                            *m = Some(crate::motion::Motion { keys: new.clone(), pivot });
                            ids
                        }
                    };
                    let (id, ids) = if *camera {
                        let Some(a) = self.anim.as_mut() else { continue };
                        (0, put(&mut a.more.camera))
                    } else {
                        let Some(l) = at.map(|i| &mut self.layers[i]) else { continue };
                        let Some(t) = l.track.as_mut() else { continue };
                        let mut m = t.motion.take().map(|m| *m);
                        let ids = put(&mut m);
                        t.motion = m.map(Box::new);
                        (l.id, ids)
                    };
                    now.extend(ids.into_iter().map(|key| Pick { layer: id, row: Row::Motion, key }));
                }
            }
        }
        if now.is_empty() {
            return Err("The copied frames find no place here: pick an animated layer, for masks one with an animated mask");
        }
        if let Some(a) = &mut self.anim {
            a.end = a.end.max(f + c.len - 1);
        }
        self.anim_show(gpu, &mut Ready::default(), 0);
        self.push_history("Paste frames", vec![Op::Anim(before)]);
        Ok(now)
    }
}

impl Cel {
    /// A copy for a document of another size or depth; None when it fits as it is.
    pub fn made_to_fit(&self, w: u32, h: u32, depth: crate::depth::Depth) -> Option<Cel> {
        let r = self.rect;
        let inside = r.x0 >= 0 && r.y0 >= 0 && r.x1 <= w as i32 && r.y1 <= h as i32;
        if inside && self.depth == depth {
            return None;
        }
        let part = r.intersect(&crate::canvas::IRect::full(w, h));
        if part.is_empty() {
            return Some(Cel::empty());
        }
        let n = self.depth.bytes();
        let mut px = Vec::new();
        self.unpack(&mut px);
        let mut out = Vec::with_capacity(part.w() as usize * part.h() as usize * n);
        for y in part.y0..part.y1 {
            let at = ((y - r.y0) as usize * r.w() as usize + (part.x0 - r.x0) as usize) * n;
            out.extend_from_slice(&px[at..at + part.w() as usize * n]);
        }
        Some(Cel::pack_in(depth, &self.depth.converted(out, depth), part.w(), [part.x0, part.y0]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::Depth;

    #[test]
    fn drawings_fit_into_smaller_pictures() {
        let c = Cel::pack(&[255; 6 * 4 * 4], 6, [2, 1]);
        assert!(c.made_to_fit(8, 5, Depth::U8).is_none());
        let s = c.made_to_fit(5, 3, Depth::U16).unwrap();
        assert_eq!((s.rect.x0, s.rect.y0, s.rect.x1, s.rect.y1, s.depth), (2, 1, 5, 3, Depth::U16));
        assert!(c.made_to_fit(2, 9, Depth::U8).unwrap().rect.is_empty());
    }
}
