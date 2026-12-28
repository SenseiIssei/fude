//! Time lapse: writes down how a picture is made and plays it again later. No pictures of
//! the screen are kept. A stroke is its list of dabs, undoing it is a note of a few bytes,
//! and every other step is what its spot looked like afterwards, packed. The export paints
//! all of it again on a canvas of its own.
//!
//! The recording is in 8 bit, whatever the document has: it becomes a film.
//!
//! Off unless asked for. While off, every hook here is one comparison.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use crate::adjust::Adjust;
use crate::canvas::{Canvas, IRect, Layer, Op, Selection, StrokeStyle};
use crate::clone::Source;
use crate::dynamics::{DynColors, Wants};
use crate::depth::Depth;
use crate::dual::DualStyle;
use crate::fill::Fill;
use crate::gpu::{Gpu, StampInstance, Tex};
use crate::icc::{DocProfile, Profile};
use crate::pack::{Cel, take, take_u32};
use crate::style::Style;
use crate::tone::Tone;

/// A recording stops here, long before it could get in the way.
pub const LIMIT: usize = 64 * 1024 * 1024;
/// Events are kept in blocks of about this size, shared with a save in progress.
const BLOCK: usize = 1 << 20;

// Kinds of events. Each is stored as kind, length, content.
pub(crate) const SIZE: u8 = 1;
pub(crate) const LAYERS: u8 = 2;
pub(crate) const PIXELS: u8 = 3;
pub(crate) const MASK: u8 = 4;
const SELECT: u8 = 5;
const BRUSH: u8 = 6;
const STROKE: u8 = 7;
const SMUDGE: u8 = 8;
pub(crate) const SWAP: u8 = 9;
const TONE: u8 = 10;
const PROFILE: u8 = 11;
/// What the next stroke has beyond its style: speckles, wet edges and their width.
const MORE: u8 = 12;

/// Bit in how a smudge copies: in tile mode.
const TILED: u8 = 4;

pub(crate) fn is_stroke(kind: u8) -> bool {
    matches!(kind, STROKE | SMUDGE | TONE)
}

/// A stroke with more dabs than this is not one (they would need a buffer over 128 MB).
const MAX_DABS: usize = 3 << 20;

/// Instead of a length: this part of the layer is as it was.
const SAME: u32 = u32::MAX;

/// Strokes are numbered through all documents, so a step in the history can never be taken
/// for a stroke of another recording.
static NEXT_STROKE: AtomicU32 = AtomicU32::new(1);

/// Tip, paper and second tip of a brush: number and file of each.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Tools {
    pub tip: u32,
    pub tip_file: String,
    pub paper: u32,
    pub paper_file: String,
    pub second: u32,
    pub second_file: String,
}

/// What the recording knows of a layer.
#[derive(Clone, PartialEq)]
struct Known {
    /// The canvas gives layers new ids when a file is opened, these numbers stay.
    num: u32,
    id: u64,
    parent: u32,
    opacity: f32,
    blend: u32,
    /// Visible, lock alpha, clip, group, mask, mask on, fill layer.
    flags: u8,
    adjust: Vec<u8>,
    style: Vec<u8>,
    fill: Option<Fill>,
}

/// A spot to write down before the picture changes again.
struct Spot {
    layer: u64,
    mask: bool,
    r: IRect,
}

/// The stroke being painted.
struct Live {
    kind: u8,
    head: Vec<u8>,
    seeds: bool,
    more: [f32; 3],
    dabs: Vec<StampInstance>,
    /// Of a dual brush's second tip.
    second: Vec<StampInstance>,
}

pub struct Rec {
    pub on: bool,
    /// Why it stopped by itself.
    pub full: bool,
    limit: usize,
    blocks: Vec<Arc<[u8]>>,
    cur: Vec<u8>,
    /// Every layer's number, also of deleted ones: undo can bring them back.
    names: Vec<(u64, u32)>,
    /// Numbers given out so far.
    layers: u32,
    /// Strokes from before this recording cannot be swapped.
    first: u32,
    size: (u32, u32),
    known: Vec<Known>,
    spots: Vec<Spot>,
    /// Layers that show another drawing of the animation: written down only once
    /// something is painted, not for every frame stepped through.
    turned: Vec<u64>,
    sel: u32,
    profile: DocProfile,
    tools: Tools,
    live: Option<Live>,
    /// The stroke is being committed: the next history step is it.
    ending: bool,
}

/// A recording as files store it.
pub struct Saved {
    pub blocks: Vec<Arc<[u8]>>,
    pub on: bool,
    /// Each layer's number, bottom to top.
    pub nums: Vec<u32>,
    pub layers: u32,
}

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_f(out: &mut Vec<u8>, v: &[f32]) {
    for v in v {
        put(out, v.to_bits());
    }
}

fn floats<const N: usize>(b: &mut &[u8]) -> Option<[f32; N]> {
    let mut o = [0.0; N];
    for v in &mut o {
        *v = f32::from_bits(take_u32(b)?);
    }
    o.iter().all(|v| sane(*v)).then_some(o)
}

/// Whether a number can come from painting. Sums with it stay far inside what an i32 holds.
fn sane(v: f32) -> bool {
    v.abs() < 1e7
}

fn put_rect(out: &mut Vec<u8>, r: IRect) {
    for v in [r.x0, r.y0, r.x1, r.y1] {
        put(out, v as u32);
    }
}

fn rect(b: &mut &[u8], w: u32, h: u32) -> Option<IRect> {
    let mut n = || take_u32(b).map(|v| v as i32);
    let r = IRect::new(n()?, n()?, n()?, n()?);
    (r.x0 >= 0 && r.y0 >= 0 && r.x1 <= w as i32 && r.y1 <= h as i32 && !r.is_empty()).then_some(r)
}

fn deflate(out: &mut Vec<u8>, b: &[u8]) {
    let z = miniz_oxide::deflate::compress_to_vec(b, 4);
    put(out, z.len() as u32);
    out.extend_from_slice(&z);
}

fn inflate(b: &mut &[u8], len: usize) -> Option<Vec<u8>> {
    let n = take_u32(b)? as usize;
    let v = miniz_oxide::inflate::decompress_to_vec_with_limit(take(b, n)?, len).ok()?;
    (v.len() == len).then_some(v)
}

const FIELDS: usize = 9;

fn fields(s: &StampInstance) -> [u32; FIELDS] {
    [s.pos[0], s.pos[1], s.radius, s.angle, s.roundness, s.hardness, s.flow, s.opacity, s.seed].map(f32::to_bits)
}

/// Dabs, exactly: each number as its difference to the last dab's, sorted by byte, so the
/// parts that hardly change stand together and pack to almost nothing.
pub(crate) fn put_dabs(out: &mut Vec<u8>, dabs: &[StampInstance], seeds: bool) {
    let n = dabs.len();
    let mut b = vec![0u8; n * FIELDS * 4];
    let mut last = [0u32; FIELDS];
    for (i, d) in dabs.iter().enumerate() {
        let mut f = fields(d);
        if !seeds {
            // Only colour dynamics look at it.
            f[8] = 0;
        }
        for k in 0..FIELDS {
            for (p, v) in f[k].wrapping_sub(last[k]).to_le_bytes().into_iter().enumerate() {
                b[(k * 4 + p) * n + i] = v;
            }
        }
        last = f;
    }
    deflate(out, &b);
}

pub(crate) fn dabs(b: &mut &[u8], n: usize) -> Option<Vec<StampInstance>> {
    if n > MAX_DABS {
        return None;
    }
    let b = inflate(b, n * FIELDS * 4)?;
    let mut last = [0u32; FIELDS];
    let mut good = true;
    let one = |i: usize| {
        for (k, l) in last.iter_mut().enumerate() {
            let v = u32::from_le_bytes([0, 1, 2, 3].map(|p| b[(k * 4 + p) * n + i]));
            *l = l.wrapping_add(v);
        }
        let f = last.map(f32::from_bits);
        good &= f.iter().all(|v| sane(*v)) && f[2] >= 0.0;
        StampInstance { pos: [f[0], f[1]], radius: f[2], angle: f[3], roundness: f[4], hardness: f[5], flow: f[6], opacity: f[7], seed: f[8] }
    };
    let all = (0..n).map(one).collect();
    // One bad byte spoils every dab after it.
    good.then_some(all)
}

fn put_style(out: &mut Vec<u8>, s: &StrokeStyle) {
    put_f(out, &[s.color[0], s.color[1], s.color[2], s.opacity, s.grain, s.grain_scale]);
    out.extend_from_slice(&[s.erase as u8, s.tip as u8, s.paper as u8, s.extra.ceiling as u8, s.extra.colors.map_or(0, |c| 1 + c.tint as u8)]);
    out.extend_from_slice(&[s.grain_mode as u8, s.grain_invert as u8]);
    out.extend_from_slice(&s.dual.map_or([0; 3], |d| [1, d.mode as u8, d.tip as u8]));
    if let Some(c) = s.extra.colors {
        put_f(out, &c.fg);
        put_f(out, &c.bg);
        put_f(out, &c.jitter);
    }
}

fn more(s: &StrokeStyle) -> [f32; 3] {
    [s.extra.noise, s.extra.wet, s.extra.rim]
}

fn style(b: &mut &[u8]) -> Option<StrokeStyle> {
    let [r, g, bl, opacity, grain, grain_scale] = floats(b)?;
    let f = take(b, 10)?;
    let dual = (f[7] != 0).then(|| DualStyle { mode: f[8] as u32, tip: f[9] != 0 });
    let colors = if f[4] != 0 { Some(DynColors { fg: floats(b)?, bg: floats(b)?, jitter: floats(b)?, tint: f[4] == 2 }) } else { None };
    Some(StrokeStyle { color: [r, g, bl], opacity, grain, grain_scale, erase: f[0] != 0, tip: f[1] != 0, paper: f[2] != 0, grain_mode: f[5] as u32, grain_invert: f[6] != 0, dual, extra: Wants { ceiling: f[3] != 0, colors, ..Default::default() } })
}

impl Tools {
    fn write(&self, out: &mut Vec<u8>) {
        for (n, s) in [(self.tip, &self.tip_file), (self.paper, &self.paper_file), (self.second, &self.second_file)] {
            put(out, n);
            put(out, s.len() as u32);
            out.extend_from_slice(s.as_bytes());
        }
    }

    fn read(b: &mut &[u8]) -> Option<Self> {
        let mut one = || {
            let (n, len) = (take_u32(b)?, take_u32(b)?);
            Some((n, String::from_utf8_lossy(take(b, len as usize)?).into_owned()))
        };
        let ((tip, tip_file), (paper, paper_file), (second, second_file)) = (one()?, one()?, one()?);
        Some(Self { tip, tip_file, paper, paper_file, second, second_file })
    }
}

impl Rec {
    fn new() -> Self {
        Self {
            on: true,
            full: false,
            limit: LIMIT,
            blocks: Vec::new(),
            cur: Vec::new(),
            names: Vec::new(),
            layers: 0,
            first: NEXT_STROKE.load(Ordering::Relaxed),
            size: (0, 0),
            known: Vec::new(),
            spots: Vec::new(),
            turned: Vec::new(),
            sel: 0,
            profile: None,
            tools: Tools::default(),
            live: None,
            ending: false,
        }
    }

    pub fn bytes(&self) -> usize {
        self.blocks.iter().map(|b| b.len()).sum::<usize>() + self.cur.len()
    }

    fn event(&mut self, kind: u8, f: impl FnOnce(&mut Vec<u8>)) {
        // Reached the limit in the middle of a step.
        if !self.on {
            return;
        }
        self.cur.push(kind);
        let at = self.cur.len();
        put(&mut self.cur, 0);
        f(&mut self.cur);
        let n = (self.cur.len() - at - 4) as u32;
        self.cur[at..at + 4].copy_from_slice(&n.to_le_bytes());
        if self.cur.len() >= BLOCK {
            self.blocks.push(std::mem::take(&mut self.cur).into());
        }
        if self.bytes() > self.limit {
            self.stop();
            self.full = true;
        }
    }

    fn stop(&mut self) {
        self.on = false;
        self.live = None;
        self.spots = Vec::new();
        self.turned = Vec::new();
    }

    pub(crate) fn second_dabs(&mut self, dabs: &[StampInstance]) {
        if let Some(l) = &mut self.live {
            l.second.extend_from_slice(dabs);
        }
    }

    fn num(&self, id: u64) -> Option<u32> {
        self.names.iter().find(|n| n.0 == id).map(|n| n.1)
    }

    fn spot(&mut self, layer: u64, mask: bool, r: IRect) {
        match self.spots.iter_mut().find(|s| s.layer == layer && s.mask == mask) {
            Some(s) => s.r = s.r.union(&r),
            None => self.spots.push(Spot { layer, mask, r }),
        }
    }

    /// What a step's undo data says about where it changed the picture. New, removed and
    /// moved layers and their settings need no hint, `lapse_flush` compares those.
    fn spots_of(&mut self, ops: &[Op], full: IRect) {
        for op in ops {
            match op {
                Op::Pixels { layer, x, y, tex, mask } => {
                    self.spot(*layer, *mask, IRect::new(*x as i32, *y as i32, (x + tex.w) as i32, (y + tex.h) as i32));
                }
                Op::Mask { id, .. } => self.spot(*id, true, full),
                // The film knows file and shape layers by their pixels.
                Op::Source { id, .. } => self.spot(*id, false, full),
                _ => {}
            }
        }
    }
}

/// A layer's settings as the recording stores them.
fn known(l: &Layer, num: u32, parent: u32) -> Known {
    let flags = [l.visible, l.lock_alpha, l.clip, l.group, l.mask.is_some(), l.mask_on, l.fill.is_some()];
    Known {
        num,
        id: l.id,
        parent,
        opacity: l.opacity,
        blend: l.blend,
        flags: flags.iter().enumerate().fold(0, |f, (k, &on)| f | (on as u8) << k),
        adjust: l.adjust.as_ref().map(|a| a.encode()).unwrap_or_default(),
        style: l.style.as_ref().map(|s| s.set.encode()).unwrap_or_default(),
        fill: l.fill.as_deref().cloned(),
    }
}

impl Canvas {
    pub fn lapse_on(&self) -> bool {
        self.lapse.as_ref().is_some_and(|r| r.on)
    }

    /// Starts, stops or goes on recording. Going on begins with the picture as it is.
    pub fn lapse_toggle(&mut self, gpu: &Gpu) {
        match &mut self.lapse {
            Some(r) if r.on => {
                self.lapse_flush(gpu, true);
                if let Some(r) = &mut self.lapse {
                    r.stop();
                }
            }
            Some(r) if r.bytes() <= r.limit => {
                r.on = true;
                r.size = (0, 0);
                r.first = NEXT_STROKE.load(Ordering::Relaxed);
                r.sel = 0;
            }
            Some(_) => {}
            None => self.lapse = Some(Box::new(Rec::new())),
        }
        self.lapse_flush(gpu, true);
    }

    /// Writes down whatever changed apart from strokes. `all` includes the drawings of
    /// frames that were only looked at so far. Must run before the picture changes again.
    pub fn lapse_flush(&mut self, gpu: &Gpu, all: bool) {
        let Some(mut r) = self.lapse.take_if(|r| r.on) else { return };
        let full = self.full();
        if r.size != (self.w, self.h) {
            r.size = (self.w, self.h);
            r.known.clear();
            r.spots.clear();
            r.sel = 0;
            let (w, h) = r.size;
            r.event(SIZE, |o| {
                put(o, w);
                put(o, h);
            });
        }
        if r.profile != self.profile {
            r.profile = self.profile.clone();
            let p = &self.profile;
            r.event(PROFILE, |o| {
                if let Some(p) = p {
                    o.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&p.bytes, 6));
                }
            });
        }
        // Layers: numbers for new ones first, a parent can come after its layers.
        let mut nums = Vec::with_capacity(self.layers.len());
        for l in &self.layers {
            nums.push(r.num(l.id).unwrap_or_else(|| {
                r.layers += 1;
                r.names.push((l.id, r.layers));
                r.layers
            }));
        }
        let num_of = |id: u64| self.layers.iter().position(|l| l.id == id).filter(|_| id != 0).map_or(0, |i| nums[i]);
        let now: Vec<Known> = self.layers.iter().zip(&nums).map(|(l, &n)| known(l, n, num_of(l.parent))).collect();
        if now != r.known {
            for k in &now {
                let old = r.known.iter().find(|o| o.num == k.num).map(|o| o.flags);
                if k.flags & (8 | 64) == 0 && k.adjust.is_empty() && old.is_none() {
                    r.spots.retain(|s| s.layer != k.id);
                    r.spot(k.id, false, full);
                }
                if k.flags & 16 != 0 && old.is_none_or(|o| o & 16 == 0) {
                    r.spot(k.id, true, full);
                }
            }
            let before = std::mem::take(&mut r.known);
            r.event(LAYERS, |o| {
                put(o, now.len() as u32);
                for k in &now {
                    put(o, k.num);
                    put(o, k.parent);
                    put_f(o, &[k.opacity]);
                    put(o, k.blend);
                    o.push(k.flags);
                    for part in [&k.adjust, &k.style] {
                        put(o, part.len() as u32);
                        o.extend_from_slice(part);
                    }
                    if let Some(f) = &k.fill {
                        // A pattern can hold a big picture, so only what changed is written.
                        if before.iter().any(|b| b.num == k.num && b.fill == k.fill) {
                            put(o, SAME);
                        } else {
                            let f = f.encode();
                            put(o, f.len() as u32);
                            o.extend_from_slice(&f);
                        }
                    }
                }
            });
            r.known = now;
        }
        if all {
            for id in std::mem::take(&mut r.turned) {
                r.spot(id, false, full);
            }
        }
        for s in std::mem::take(&mut r.spots) {
            let (Some(i), Some(num)) = (self.index_of(s.layer), r.num(s.layer)) else { continue };
            let l = &self.layers[i];
            let at = s.r.intersect(&full);
            if at.is_empty() {
                continue;
            }
            if s.mask {
                let Some(m) = &l.mask else { continue };
                let px = gpu.read_r8(&m.texture, at.x0 as u32, at.y0 as u32, at.w(), at.h());
                r.event(MASK, |o| {
                    put(o, num);
                    put_rect(o, at);
                    deflate(o, &px);
                });
            } else if l.pixels() {
                // An idle layer's texture may be smaller than the picture.
                let tex = IRect::new(l.origin[0], l.origin[1], l.origin[0] + l.tex.w as i32, l.origin[1] + l.tex.h as i32);
                let part = at.intersect(&tex);
                let cel = if part.is_empty() {
                    Cel::empty()
                } else {
                    let px = gpu.read_raw(&l.tex.texture, (part.x0 - tex.x0) as u32, (part.y0 - tex.y0) as u32, part.w(), part.h());
                    let px = self.depth.converted(px, Depth::U8);
                    Cel::pack(&px, part.w(), [part.x0, part.y0])
                };
                r.event(PIXELS, |o| {
                    put(o, num);
                    put_rect(o, at);
                    cel.write(o);
                });
            }
        }
        self.lapse = Some(r);
    }

    /// The tip and paper in use, told by the app before a stroke.
    pub fn lapse_tools(&mut self, t: impl FnOnce() -> Tools) {
        let Some(r) = self.lapse.as_mut().filter(|r| r.on) else { return };
        let t = t();
        if t != r.tools {
            r.event(BRUSH, |o| t.write(o));
            r.tools = t;
        }
    }

    /// A stroke begins: `smudge` has strength and paint of a stroke that works dab by dab.
    pub(crate) fn lapse_begin(&mut self, gpu: &Gpu, smudge: Option<(f32, [f32; 4], Option<Source>)>) {
        if !self.lapse_on() {
            return;
        }
        self.lapse_flush(gpu, true);
        // The selection limits strokes and shows nowhere else, so it is noted only here.
        let crc = self.sel.as_ref().map_or(0, |s| crc32fast::hash(&s.mask).max(1));
        let w = self.w as usize;
        let Some(r) = self.lapse.as_mut().filter(|r| r.on) else { return };
        if crc != r.sel {
            r.sel = crc;
            let sel = self.sel.as_ref().filter(|s| !s.bounds.is_empty());
            r.event(SELECT, |o| {
                if let Some(Selection { mask, bounds: b, .. }) = sel {
                    put_rect(o, *b);
                    let rows: Vec<u8> = (b.y0 as usize..b.y1 as usize).flat_map(|y| &mask[y * w + b.x0 as usize..y * w + b.x1 as usize]).copied().collect();
                    deflate(o, &rows);
                }
            });
        }
        let Some(st) = &self.stroke else { return };
        let Some(num) = r.num(st.layer) else { return };
        let mut head = Vec::with_capacity(64);
        put(&mut head, num);
        let kind = match smudge {
            Some((strength, paint, clone)) => {
                put_f(&mut head, &[strength]);
                put_f(&mut head, &paint);
                // The dabs are noted as the pen made them, so tile mode has to be known.
                head.push(clone.map_or(0, |c| 1 + c.heal as u8) | if self.wrap { TILED } else { 0 });
                put_f(&mut head, &clone.map_or([0.0; 2], |c| c.offset));
                SMUDGE
            }
            None => {
                head.push(st.on_mask as u8);
                put_style(&mut head, &st.style);
                STROKE
            }
        };
        r.live = Some(Live { kind, head, seeds: st.style.extra.colors.is_some(), more: more(&st.style), dabs: Vec::new(), second: Vec::new() });
    }

    /// The smudge that just began is a dodge, burn or sponge stroke.
    pub(crate) fn lapse_tone(&mut self, s: &StrokeStyle, t: Tone) {
        if let Some(l) = self.lapse.as_mut().and_then(|r| r.live.as_mut()) {
            l.kind = TONE;
            // Behind the layer's number.
            l.head.truncate(4);
            l.more = more(s);
            put_style(&mut l.head, s);
            l.head.extend_from_slice(&t.to_bytes());
            put_f(&mut l.head, &[t.exposure]);
        }
    }

    pub(crate) fn lapse_dabs(&mut self, from: usize) {
        if let Some(l) = self.lapse.as_mut().and_then(|r| r.live.as_mut()) {
            l.dabs.extend_from_slice(&self.pending[from..]);
        }
    }

    pub(crate) fn lapse_smudge(&mut self, dabs: &[StampInstance]) {
        if let Some(l) = self.lapse.as_mut().and_then(|r| r.live.as_mut()) {
            l.dabs.extend_from_slice(dabs);
        }
    }

    /// Around the commit of a stroke; false also drops one that was cancelled.
    pub(crate) fn lapse_ending(&mut self, on: bool) {
        if let Some(r) = &mut self.lapse {
            r.ending = on;
            if !on {
                r.live = None;
            }
        }
    }

    /// Every history step passes here. Returns the stroke's number, 0 for other steps.
    pub(crate) fn lapse_step(&mut self, ops: &[Op]) -> u32 {
        let full = self.full();
        let Some(r) = self.lapse.as_mut().filter(|r| r.on) else { return 0 };
        let ending = r.ending;
        match r.live.take_if(|_| ending) {
            Some(l) => {
                let n = NEXT_STROKE.fetch_add(1, Ordering::Relaxed);
                if l.more != [0.0; 3] {
                    r.event(MORE, |o| put_f(o, &l.more));
                }
                r.event(l.kind, |o| {
                    put(o, n);
                    put(o, l.dabs.len() as u32);
                    o.extend_from_slice(&l.head);
                    put_dabs(o, &l.dabs, l.seeds);
                    if !l.second.is_empty() {
                        put(o, l.second.len() as u32);
                        put_dabs(o, &l.second, false);
                    }
                });
                n
            }
            None => {
                r.spots_of(ops, full);
                0
            }
        }
    }

    /// Undo or redo of a step, once its frame shows and before its data is applied.
    pub(crate) fn lapse_undo(&mut self, gpu: &Gpu, stroke: u32, ops: &[Op]) {
        if !self.lapse_on() {
            return;
        }
        self.lapse_flush(gpu, true);
        let full = self.full();
        let Some(r) = self.lapse.as_mut().filter(|r| r.on) else { return };
        if stroke >= r.first && stroke != 0 {
            r.event(SWAP, |o| put(o, stroke));
        } else {
            r.spots_of(ops, full);
        }
    }

    /// The animation put another drawing into a layer.
    pub(crate) fn lapse_turned(&mut self, i: usize) {
        let id = self.layers[i].id;
        if let Some(r) = self.lapse.as_mut().filter(|r| r.on && !r.turned.contains(&id)) {
            r.turned.push(id);
        }
    }

    /// The animation put another drawing into a layer's mask.
    pub(crate) fn lapse_mask_turned(&mut self, i: usize) {
        let (id, full) = (self.layers[i].id, self.full());
        if let Some(r) = self.lapse.as_mut().filter(|r| r.on) {
            r.spot(id, true, full);
        }
    }

    /// For a file. `lapse_flush` must have run.
    pub fn lapse_data(&self) -> Option<Saved> {
        let r = self.lapse.as_ref()?;
        let mut blocks = r.blocks.clone();
        blocks.push(r.cur.as_slice().into());
        Some(Saved { blocks, on: r.on, nums: self.layers.iter().map(|l| r.num(l.id).unwrap_or(0)).collect(), layers: r.layers })
    }

    /// Takes over a recording from a file, which goes on where it was.
    pub fn set_lapse_data(&mut self, s: Saved) {
        // Numbers in the file must not come up again.
        let last = events(&s.blocks).filter(|e| is_stroke(e.0)).filter_map(|(_, mut b)| take_u32(&mut b)).max().unwrap_or(0);
        NEXT_STROKE.fetch_max(last.saturating_add(1), Ordering::Relaxed);
        let mut r = Rec { on: s.on, layers: s.layers, blocks: s.blocks, ..Rec::new() };
        // Continues without a break when every layer is known, else from a fresh start.
        if s.nums.len() == self.layers.len() && !s.nums.contains(&0) {
            let num_of = |id: u64| self.layers.iter().position(|l| l.id == id).filter(|_| id != 0).map_or(0, |i| s.nums[i]);
            r.known = self.layers.iter().zip(&s.nums).map(|(l, &n)| known(l, n, num_of(l.parent))).collect();
            r.names = r.known.iter().map(|k| (k.id, k.num)).collect();
            r.size = (self.w, self.h);
        }
        r.profile = self.profile.clone();
        // Whatever selection or brush came last in the file, the next stroke states its own.
        r.sel = u32::MAX;
        r.tools.tip = u32::MAX;
        self.lapse = Some(Box::new(r));
    }
}

impl Saved {
    pub fn write(&self, out: &mut Vec<u8>) {
        for v in [1, self.on as u32, self.layers, self.nums.len() as u32] {
            put(out, v);
        }
        for &n in &self.nums {
            put(out, n);
        }
        put(out, self.blocks.iter().map(|b| b.len()).sum::<usize>() as u32);
        for b in &self.blocks {
            out.extend_from_slice(b);
        }
    }

    pub fn read(b: &mut &[u8]) -> Option<Self> {
        if take_u32(b)? != 1 {
            return None;
        }
        let (on, layers, n) = (take_u32(b)? != 0, take_u32(b)?, take_u32(b)?);
        let nums = (0..n).map(|_| take_u32(b)).collect::<Option<_>>()?;
        let len = take_u32(b)? as usize;
        let all: Arc<[u8]> = take(b, len)?.into();
        // Whole events only.
        let mut end = 0;
        for (_, e) in events(std::slice::from_ref(&all)) {
            end += 5 + e.len();
        }
        (end == all.len()).then_some(Self { blocks: vec![all], on, nums, layers })
    }
}

/// Kind and content of every event.
pub(crate) fn events(blocks: &[Arc<[u8]>]) -> impl Iterator<Item = (u8, &[u8])> {
    blocks.iter().flat_map(|b| {
        let mut rest = &b[..];
        std::iter::from_fn(move || {
            let kind = *rest.first()?;
            let mut r = &rest[1..];
            let n = take_u32(&mut r)? as usize;
            let e = take(&mut r, n)?;
            rest = r;
            Some((kind, e))
        })
    })
}

/// How much of the film an event is worth: long strokes take longer, but not by much.
fn weight(kind: u8, mut b: &[u8]) -> f32 {
    match kind {
        STROKE | SMUDGE | TONE => {
            let _ = take_u32(&mut b);
            1.0 + (take_u32(&mut b).unwrap_or(0) as f32).sqrt() * 0.3
        }
        SWAP | PIXELS | MASK => 2.0,
        _ => 0.0,
    }
}

/// Paints a recording again.
pub struct Replay {
    blocks: Vec<Arc<[u8]>>,
    /// Block and place in it.
    at: (usize, usize),
    /// Its layers have the numbers of the recording as ids.
    pub canvas: Canvas,
    /// Strokes that get undone or redone later and how often, then what was below them.
    swaps: Vec<(u32, u32)>,
    saved: Vec<(u32, Op)>,
    /// Whether the brush's tip and paper pictures are there.
    have: [bool; 3],
    /// From MORE, for the next stroke.
    more: [f32; 3],
    stroke: Option<Painting>,
    total: f32,
    done: f32,
    /// Go no further than this many bytes of the recording (the self test looks at the
    /// picture there).
    pub stop: usize,
}

struct Painting {
    n: u32,
    dabs: Vec<StampInstance>,
    second: Vec<StampInstance>,
    next: usize,
    weight: f32,
    from: f32,
}

impl Replay {
    pub fn new(gpu: &Gpu, s: Saved) -> Self {
        let mut swapped: Vec<u32> = events(&s.blocks).filter(|e| e.0 == SWAP).filter_map(|(_, mut b)| take_u32(&mut b)).collect();
        swapped.sort_unstable();
        let swaps = swapped.chunk_by(|a, b| a == b).map(|c| (c[0], c.len() as u32)).collect();
        let total = events(&s.blocks).map(|(k, b)| weight(k, b)).sum();
        Self { blocks: s.blocks, at: (0, 0), canvas: Canvas::new(gpu, 1, 1, None, Depth::U8), swaps, saved: Vec::new(), have: [false; 3], more: [0.0; 3], stroke: None, total, done: 0.0, stop: usize::MAX }
    }

    /// Paints up to `part` (0..1) of the recording. False when `until` came first; call
    /// again then. `tools` loads a brush's tip and paper and says which of them exist.
    pub fn run(&mut self, gpu: &mut Gpu, part: f32, until: Instant, tools: &mut dyn FnMut(&mut Gpu, &Tools) -> [bool; 3]) -> bool {
        let goal = if part >= 1.0 { f32::INFINITY } else { self.total * part };
        loop {
            if Instant::now() >= until {
                return false;
            }
            if let Some(p) = &mut self.stroke {
                let share = ((goal - p.from) / p.weight).clamp(0.0, 1.0);
                // In pieces, so that a long smudge does not hold up the window.
                let to = ((p.dabs.len() as f32 * share) as usize).min(p.next + 2000);
                if to > p.next {
                    self.canvas.add_stamps(gpu, &p.dabs[p.next..to]);
                    // The second tip keeps pace.
                    let at = |k: usize| p.second.len() * k / p.dabs.len();
                    self.canvas.add_second(&mut p.second[at(p.next)..at(to)].to_vec());
                    p.next = to;
                }
                if p.next < p.dabs.len() {
                    if to < (p.dabs.len() as f32 * share) as usize {
                        continue;
                    }
                    return true;
                }
                let (n, end) = (p.n, p.from + p.weight);
                self.stroke = None;
                self.done = end;
                self.canvas.end_stroke(gpu, "");
                self.keep(n);
                continue;
            }
            if self.done >= goal || self.blocks[..self.at.0].iter().map(|b| b.len()).sum::<usize>() + self.at.1 >= self.stop {
                return true;
            }
            let Some((kind, e)) = self.next() else { return true };
            let blocks = self.blocks[e.0].clone();
            let mut b = &blocks[e.1..e.2];
            let from = self.done;
            let w = weight(kind, b);
            // A damaged event is left out; the ones after it still make sense.
            let _ = self.apply(gpu, kind, &mut b, w, tools);
            if self.stroke.is_none() {
                self.done = from + w;
            }
        }
    }

    /// The next event as kind, block, start and end.
    fn next(&mut self) -> Option<(u8, (usize, usize, usize))> {
        loop {
            let b = self.blocks.get(self.at.0)?;
            let Some(kind) = b.get(self.at.1) else {
                self.at = (self.at.0 + 1, 0);
                continue;
            };
            let start = self.at.1 + 5;
            let len = u32::from_le_bytes(b.get(self.at.1 + 1..start)?.try_into().ok()?) as usize;
            let end = start.checked_add(len).filter(|&e| e <= b.len())?;
            self.at.1 = end;
            return Some((*kind, (self.at.0, start, end)));
        }
    }

    /// Takes the undo data of the stroke just painted, if it is needed again.
    fn keep(&mut self, n: u32) {
        let op = self.canvas.undo.pop().and_then(|mut e| e.ops.pop());
        self.canvas.undo.clear();
        if let Some(op) = op.filter(|_| self.swaps.iter().any(|s| s.0 == n)) {
            self.saved.push((n, op));
        }
    }

    fn layer(&self, b: &mut &[u8]) -> Option<usize> {
        self.canvas.index_of(take_u32(b)? as u64)
    }

    fn apply(&mut self, gpu: &mut Gpu, kind: u8, b: &mut &[u8], weight: f32, tools: &mut dyn FnMut(&mut Gpu, &Tools) -> [bool; 3]) -> Option<()> {
        let c = &mut self.canvas;
        match kind {
            SIZE => {
                let (w, h) = (take_u32(b)?, take_u32(b)?);
                if w == 0 || h == 0 {
                    return None;
                }
                crate::guard::fits(w, h, gpu.max_tex).ok()?;
                crate::guard::room(w as u64 * h as u64 * 16).ok()?;
                let profile = c.profile.take();
                *c = Canvas::new(gpu, w, h, None, Depth::U8);
                c.profile = profile;
                c.remove_all_layers();
            }
            LAYERS => self.layers(gpu, b)?,
            PIXELS => {
                let i = self.layer(b)?;
                let c = &mut self.canvas;
                let r = rect(b, c.w, c.h)?;
                let cel = Cel::read(b, c.w, c.h)?;
                // Anything else has a texture of another size.
                if !c.layers[i].pixels() {
                    return None;
                }
                c.ensure_full(gpu, i);
                let mut px = vec![0u8; r.w() as usize * r.h() as usize * 4];
                let mut small = Vec::new();
                cel.unpack(&mut small);
                let (cw, w) = (cel.rect.w() as usize * 4, r.w() as usize * 4);
                if !cel.rect.is_empty() {
                    let (dx, dy) = (usize::try_from(cel.rect.x0 - r.x0).ok()? * 4, usize::try_from(cel.rect.y0 - r.y0).ok()?);
                    for (y, row) in small.chunks_exact(cw).enumerate() {
                        px.get_mut((dy + y) * w + dx..(dy + y) * w + dx + cw)?.copy_from_slice(row);
                    }
                }
                gpu.write_rgba(&c.layers[i].tex.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h(), &px, 4);
                c.layers[i].rev += 1;
                c.mark_dirty(r);
            }
            MASK => {
                let i = self.layer(b)?;
                let c = &mut self.canvas;
                let r = rect(b, c.w, c.h)?;
                let px = inflate(b, (r.w() * r.h()) as usize)?;
                c.ensure_full(gpu, i);
                gpu.write_rgba(&c.layers[i].mask.as_ref()?.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h(), &px, 1);
                c.mark_dirty(r);
            }
            SELECT => {
                c.sel = None;
                if !b.is_empty() {
                    let r = rect(b, c.w, c.h)?;
                    let rows = inflate(b, (r.w() * r.h()) as usize)?;
                    let mut mask = vec![0u8; (c.w * c.h) as usize];
                    for (y, row) in rows.chunks_exact(r.w() as usize).enumerate() {
                        let at = (r.y0 as usize + y) * c.w as usize + r.x0 as usize;
                        mask[at..at + row.len()].copy_from_slice(row);
                    }
                    c.set_selection(gpu, mask, Vec::new());
                }
            }
            BRUSH => self.have = tools(gpu, &Tools::read(b)?),
            MORE => self.more = floats(b)?,
            PROFILE => {
                c.profile = if b.is_empty() {
                    None
                } else {
                    Profile::for_document(miniz_oxide::inflate::decompress_to_vec_with_limit(b, 64 << 20).ok()?).ok()?
                };
            }
            STROKE | SMUDGE | TONE => {
                // Painted dabs were noted with their twins across the edges.
                self.canvas.wrap = false;
                let (n, count) = (take_u32(b)?, take_u32(b)? as usize);
                let i = self.layer(b)?;
                let c = &mut self.canvas;
                c.active = i;
                let paint = |s: &mut Self, b: &mut &[u8]| {
                    let dabs = dabs(b, count)?;
                    let second = if b.is_empty() { Vec::new() } else { take_u32(b).and_then(|n| self::dabs(b, n as usize))? };
                    s.stroke = Some(Painting { n, dabs, second, next: 0, weight, from: s.done });
                    Some(())
                };
                let [noise, wet, rim] = std::mem::take(&mut self.more);
                let brush = |b: &mut &[u8], have: [bool; 3]| {
                    let mut s = style(b)?;
                    (s.extra.noise, s.extra.wet, s.extra.rim) = (noise.clamp(0.0, 1.0), wet.clamp(0.0, 1.0), rim.clamp(0.0, 64.0));
                    s.tip &= have[0];
                    s.paper &= have[1];
                    if let Some(d) = &mut s.dual {
                        d.tip &= have[2];
                    }
                    Some(s)
                };
                let ok = match kind {
                    STROKE => {
                        c.edit_mask = take(b, 1)?[0] != 0;
                        let s = brush(b, self.have)?;
                        paint(self, b)?;
                        self.canvas.begin_stroke(gpu, s)
                    }
                    TONE => {
                        c.edit_mask = false;
                        let s = brush(b, self.have)?;
                        let t = take(b, 3)?;
                        let t = Tone::from_bytes([t[0], t[1], t[2]], floats::<1>(b)?[0]);
                        paint(self, b)?;
                        self.canvas.begin_tone(gpu, s, t)
                    }
                    _ => {
                        c.edit_mask = false;
                        let [strength] = floats(b)?;
                        let wet = floats(b)?;
                        let how = take(b, 1)?[0];
                        let clone = how & !TILED;
                        c.wrap = how & TILED != 0;
                        let offset = floats(b)?;
                        paint(self, b)?;
                        self.canvas.begin_smudge(gpu, strength, wet, (clone > 0).then_some(Source { offset, heal: clone > 1 }))
                    }
                };
                if !ok {
                    self.stroke = None;
                }
            }
            SWAP => {
                let n = take_u32(b)?;
                let k = self.saved.iter().position(|s| s.0 == n)?;
                let (_, op) = self.saved.swap_remove(k);
                // The canvas can have another size than when the stroke was painted.
                if let Op::Pixels { layer, x, y, tex, .. } = &op {
                    let i = self.canvas.index_of(*layer)?;
                    if !self.canvas.layers[i].pixels() && !matches!(&op, Op::Pixels { mask: true, .. }) || x + tex.w > self.canvas.w || y + tex.h > self.canvas.h {
                        return None;
                    }
                }
                let back = self.canvas.apply_op(gpu, op)?;
                let left = self.swaps.iter_mut().find(|s| s.0 == n)?;
                left.1 -= 1;
                if left.1 > 0 {
                    self.saved.push((n, back));
                }
            }
            _ => {}
        }
        Some(())
    }

    /// Makes the list of layers match: keeps the ones there are, adds and drops the others.
    fn layers(&mut self, gpu: &Gpu, b: &mut &[u8]) -> Option<()> {
        /// What the event says about one layer.
        struct Told<'a> {
            num: u32,
            parent: u32,
            opacity: f32,
            blend: u32,
            flags: u8,
            adjust: Option<Adjust>,
            look: &'a [u8],
            fill: Option<Fill>,
        }
        // All of it is read before any layer is touched: a damaged event changes nothing.
        let mut told = Vec::new();
        for _ in 0..take_u32(b)? {
            let (num, parent, [opacity], blend, flags) = (take_u32(b)?, take_u32(b)?, floats(b)?, take_u32(b)?, take(b, 1)?[0]);
            let len = take_u32(b)? as usize;
            let adjust = take(b, len)?;
            let len = take_u32(b)? as usize;
            let look = take(b, len)?;
            let fill = match flags & 64 != 0 {
                true => Some(take_u32(b)?).filter(|&n| n != SAME),
                false => None,
            };
            let fill = match fill {
                Some(n) => Some(Fill::decode(take(b, n as usize)?)?),
                None => None,
            };
            let adjust = if adjust.is_empty() { None } else { Some(Adjust::decode(adjust)?) };
            told.push(Told { num, parent, opacity, blend, flags, adjust, look, fill });
        }
        let c = &mut self.canvas;
        let mut old: Vec<Layer> = std::mem::take(&mut c.layers);
        for t in told {
            let flags = t.flags;
            let mut l = match old.iter().position(|l| l.id == t.num as u64) {
                Some(k) => old.swap_remove(k),
                None if flags & 8 != 0 => c.create_group(gpu, ""),
                None => match (&t.fill, &t.adjust) {
                    (Some(f), _) => c.create_fill(gpu, "", f.clone()),
                    (None, Some(a)) => c.create_adjust(gpu, "", a.clone()),
                    (None, None) => c.create_layer(gpu, "", None),
                },
            };
            if let (Some(now), Some(a)) = (&mut l.adjust, t.adjust) {
                **now = a;
                l.tex = now.upload(gpu, Depth::U8, None);
            }
            (l.opacity, l.blend) = (t.opacity.clamp(0.0, 1.0), t.blend.min(crate::io::LAST_BLEND));
            (l.visible, l.lock_alpha, l.clip, l.mask_on) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0, flags & 32 != 0);
            if (flags & 16 != 0) != l.mask.is_some() {
                l.mask = (flags & 16 != 0).then(|| Tex::mask(&gpu.device, "layer mask", c.w, c.h));
            }
            (l.id, l.parent) = (t.num as u64, t.parent as u64);
            c.layers.push(l);
            if let Some(f) = t.fill {
                c.set_fill(gpu, t.num as u64, f);
            }
            c.set_style(c.layers.len() - 1, if t.look.is_empty() { None } else { Style::decode(t.look) });
        }
        // A group sits above its layers, so a damaged file cannot make a circle.
        for i in 0..c.layers.len() {
            let p = c.layers[i].parent;
            if p != 0 && !c.layers[i + 1..].iter().any(|l| l.id == p && l.group) {
                c.layers[i].parent = 0;
            }
        }
        c.active = c.active.min(c.layers.len().saturating_sub(1));
        for i in 0..c.layers.len() {
            if c.layers[i].mask.is_some() {
                c.ensure_full(gpu, i);
            }
        }
        c.mark_all_dirty();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dab(i: usize) -> StampInstance {
        let t = i as f32;
        StampInstance { pos: [100.0 + t * 1.37, 50.0 + (t * 0.1).sin() * 30.0], radius: 12.0 + (t * 0.02).cos(), angle: 0.3, roundness: 1.0, hardness: 0.8, flow: 0.5 + t * 0.001, opacity: 1.0, seed: t * 0.7 % 1.0 }
    }

    #[test]
    fn dabs_come_back_exactly_and_small() {
        let all: Vec<StampInstance> = (0..400).map(dab).collect();
        let mut b = Vec::new();
        put_dabs(&mut b, &all, true);
        let back = dabs(&mut b.as_slice(), 400).unwrap();
        assert!(back.iter().zip(&all).all(|(a, b)| fields(a) == fields(b)));
        b.clear();
        put_dabs(&mut b, &all, false);
        assert!(b.len() < 400 * 16, "{} bytes", b.len());
        assert!(dabs(&mut b.as_slice(), 401).is_none());
    }

    #[test]
    fn a_full_recording_stops_whole() {
        let mut r = Rec::new();
        r.limit = 100;
        for n in 0..50 {
            r.event(SWAP, |o| put(o, n));
        }
        assert!(!r.on && r.full && r.bytes() > 100 && r.bytes() < 120);
        assert_eq!(events(&[r.cur.clone().into()]).count(), r.bytes() / 9);
    }

    #[test]
    fn styles_and_files_come_back() {
        let mut s = StrokeStyle::plain([0.1, 0.2, 0.3], 0.4, true);
        s.extra.colors = Some(DynColors { fg: [0.5; 3], bg: [0.6; 3], jitter: [0.1, 0.2, 0.3, 0.4], tint: true });
        let mut b = Vec::new();
        put_style(&mut b, &s);
        let t = style(&mut b.as_slice()).unwrap();
        assert!(t.color == s.color && t.opacity == s.opacity && t.erase && !t.tip && t.extra == s.extra);

        let mut r = Rec::new();
        r.event(SWAP, |o| put(o, 7));
        let tools = Tools { tip: 3, tip_file: "a b.png".into(), ..Default::default() };
        r.event(BRUSH, |o| tools.write(o));
        let saved = Saved { blocks: vec![r.cur.clone().into()], on: true, nums: vec![1, 2], layers: 5 };
        let mut b = Vec::new();
        saved.write(&mut b);
        let back = Saved::read(&mut b.as_slice()).unwrap();
        assert_eq!((back.on, back.nums, back.layers), (true, vec![1, 2], 5));
        let e: Vec<_> = events(&back.blocks).collect();
        assert_eq!((e.len(), e[0].0), (2, SWAP));
        assert_eq!(Tools::read(&mut &e[1].1[..]).unwrap(), tools);
        for cut in 0..b.len() {
            assert!(Saved::read(&mut &b[..cut]).is_none());
        }
    }
}
