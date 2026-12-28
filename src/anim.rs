//! Frame by frame animation. A layer can carry a track of drawings (keys), each shown
//! until the next one. Only the drawing under the playhead is a texture; the others wait
//! packed in memory (pack.rs). A picture without a track pays for none of this.
//!
//! A track can also carry the drawings of the layer's mask, a track of its own inside it,
//! and keyframes that move the layer (motion.rs).
//!
//! History: the drawings are shared between steps, so a timeline step stores only the list
//! of keys from before (`AnimState`). Every step also remembers the frame it was made on;
//! undo goes there first, so pixels return to the drawing they came from.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::canvas::{Canvas, IRect, Layer, Op};
use crate::depth::Depth;
use crate::gpu::{Gpu, Tex};
use crate::keylist::{self, Timed};
use crate::motion::Motion;
use crate::onion::Onion;
use crate::pack::{Cel, take, take_u32};
use crate::sound::Sound;

pub const MAX_FPS: u32 = 60;
/// Longest timeline, in frames.
pub const MAX_FRAMES: u32 = 10_000;
/// Video memory for drawings kept ready while playing.
const PLAY_BUDGET: u64 = 64 * 1024 * 1024;

/// Why animated layers are not merged.
pub const ONE_FRAME: &str = "Merging would keep only the frame shown. Stop animating the layer first (timeline)";

pub(crate) const NOT_ANIMATED: &str = "This layer has no frames yet. New frame makes it an animated layer";

static NEXT_KEY: AtomicU32 = AtomicU32::new(1);

pub(crate) fn new_key() -> u32 {
    NEXT_KEY.fetch_add(1, Ordering::Relaxed)
}

/// One drawing of a layer, shown from frame `at` until the next one starts.
#[derive(Clone)]
pub struct Key {
    pub id: u32,
    pub at: u32,
    /// Out of date for the drawing being worked on, until `anim_stash`.
    pub cel: Arc<Cel>,
    pub name: Option<Arc<str>>,
    /// Colour in the timeline, 0 for none (frameops.rs).
    pub mark: u8,
    /// On the light table: shows through on every other frame (onion.rs).
    pub lit: bool,
}

impl Key {
    pub fn new(at: u32, cel: Arc<Cel>) -> Self {
        Self { id: new_key(), at, cel, name: None, mark: 0, lit: false }
    }
}

impl Timed for Key {
    fn id(&self) -> u32 {
        self.id
    }
    fn at(&self) -> u32 {
        self.at
    }
    fn set_at(&mut self, f: u32) {
        self.at = f;
    }
    fn renewed(&self, at: u32) -> Self {
        Self { id: new_key(), at, lit: false, ..self.clone() }
    }
}

/// A layer's drawings in time order; never empty. The first one also shows before its start.
#[derive(Clone)]
pub struct Track {
    pub keys: Vec<Key>,
    /// The key whose drawing is in the layer's texture, 0 when none is.
    pub live: u32,
    /// Shows the drawings before and after (onion.rs).
    pub onion: bool,
    /// The layer's `rev` when the live key's packed copy was last up to date.
    live_rev: u64,
    /// The layer mask's own drawings, when it is animated.
    pub mask: Option<Box<Track>>,
    /// Keyframes that move, turn, scale and fade the layer.
    pub motion: Option<Box<Motion>>,
}

impl Track {
    pub fn new(keys: Vec<Key>, live: u32) -> Self {
        Self { keys, live, onion: false, live_rev: u64::MAX, mask: None, motion: None }
    }

    /// For a copy of the layer: the same drawings, the shown one still to be packed.
    pub(crate) fn copied(&self) -> Self {
        let mask = self.mask.as_ref().map(|m| Box::new(m.copied()));
        Self { live_rev: u64::MAX, mask, ..self.clone() }
    }

    /// Memory of the drawings, each counted by its share.
    pub fn bytes(&self) -> u64 {
        let more = self.mask.as_ref().map_or(0, |m| m.bytes()) + self.motion.as_ref().map_or(0, |m| m.bytes());
        self.keys.iter().map(|k| std::mem::size_of::<Key>() as u64 + share(&k.cel)).sum::<u64>() + more
    }

    /// The packed copies are up to date with the layer's `rev`.
    fn fresh(&mut self, rev: u64) {
        self.live_rev = rev;
        if let Some(m) = &mut self.mask {
            m.live_rev = rev;
        }
    }

    /// Whether frames `a` and `b` show the layer the same way.
    fn same(&self, a: u32, b: u32) -> bool {
        let moves = |m: &Motion| m.at(a as f32) == m.at(b as f32);
        self.index_at(a) == self.index_at(b) && self.motion.as_ref().is_none_or(|m| moves(m)) && self.mask.as_ref().is_none_or(|m| m.same(a, b))
    }

    /// Whether the layer and its mask show what belongs on frame `f`.
    fn shows(&self, f: u32) -> bool {
        self.keys[self.index_at(f)].id == self.live && self.mask.as_ref().is_none_or(|m| m.shows(f))
    }

    /// After a swap of timelines: finds the key whose drawing is in the texture, by its id
    /// or its picture, and gives it the packed copy from right now.
    fn adopt(&mut self, id: u32, cel: Option<&Arc<Cel>>) {
        let is = |c: &Arc<Cel>| cel.is_some_and(|x| Arc::ptr_eq(x, c));
        let same = self.keys.iter().position(|k| k.id == id).or_else(|| self.keys.iter().position(|k| is(&k.cel)));
        if let (Some(k), Some(c)) = (same, cel) {
            self.keys[k].cel = c.clone();
        }
        self.live = same.map_or(0, |k| self.keys[k].id);
    }

    /// Whether key `id` is being worked on and newer than its packed copy.
    pub fn changed(&self, rev: u64, id: u32) -> bool {
        id == self.live && self.live_rev != rev
    }

    /// The packed copy of the drawing in the layer's texture.
    fn live_cel(&self) -> Option<Arc<Cel>> {
        self.keys.iter().find(|k| k.id == self.live).map(|k| k.cel.clone())
    }

    /// Which key shows at frame `f`.
    pub fn index_at(&self, f: u32) -> usize {
        self.keys.partition_point(|k| k.at <= f).saturating_sub(1)
    }

    /// How many frames key `i` stays; the last one stays to the end of the animation.
    pub fn hold(&self, i: usize, end: u32) -> u32 {
        keylist::hold(&self.keys, i, end)
    }

    /// Adds a drawing for the playhead at `f`: on a held frame right there, on a drawing's
    /// own frame right after it, moving later ones along when that place is taken.
    /// Returns its frame and how far the later ones moved.
    fn insert(&mut self, f: u32, cel: Arc<Cel>) -> (u32, u32) {
        let i = self.index_at(f);
        let at = if self.keys[i].at < f { f } else { self.keys[i].at + 1 };
        let taken = self.keys.get(i + 1).is_some_and(|k| k.at == at);
        if taken {
            for k in &mut self.keys[i + 1..] {
                k.at += 1;
            }
        }
        self.keys.insert(i + 1, Key::new(at, cel));
        (at, taken as u32)
    }

    /// Takes key `i` out and closes the gap. Returns how many frames went with it.
    fn remove(&mut self, i: usize, end: u32) -> u32 {
        let n = self.hold(i, end);
        self.keys.remove(i);
        for k in &mut self.keys[i..] {
            k.at -= n;
        }
        n
    }

    /// Key `i` stays `n` frames; later ones move along. Returns the change in frames.
    fn set_hold(&mut self, i: usize, n: u32, end: u32) -> i32 {
        let d = n.max(1) as i32 - self.hold(i, end) as i32;
        for k in &mut self.keys[i + 1..] {
            k.at = (k.at as i32 + d) as u32;
        }
        d
    }

    /// Swaps drawing `i` with its later neighbour; each keeps its hold.
    fn swap(&mut self, i: usize, end: u32) {
        if i + 1 < self.keys.len() {
            let n = self.hold(i + 1, end);
            self.keys.swap(i, i + 1);
            self.keys[i].at = self.keys[i + 1].at;
            self.keys[i + 1].at = self.keys[i].at + n;
        }
    }

    /// Puts drawing `i` on frame `to`; one already there trades places with it.
    fn move_to(&mut self, i: usize, to: u32) {
        let from = self.keys[i].at;
        if let Some(j) = self.keys.iter().position(|k| k.at == to) {
            self.keys[j].at = from;
        }
        self.keys[i].at = to;
        self.keys.sort_by_key(|k| k.at);
    }
}

/// Parts of the timeline few documents have.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Extras {
    /// What films show of the picture, None for all of it.
    pub camera: Option<Motion>,
    pub sound: Option<Sound>,
}

/// The document's timeline. Frames count from 0 here and from 1 on screen.
#[derive(Clone, PartialEq, Debug)]
pub struct Anim {
    pub fps: u32,
    pub frame: u32,
    /// First and last frame that plays and exports.
    pub start: u32,
    pub end: u32,
    pub looped: bool,
    pub onion: Onion,
    pub more: Extras,
}

impl Default for Anim {
    fn default() -> Self {
        Self { fps: 12, frame: 0, start: 0, end: 0, looped: true, onion: Onion::default(), more: Extras::default() }
    }
}

/// What a timeline step puts back.
pub struct AnimState {
    doc: Option<Anim>,
    tracks: Vec<TrackState>,
}

struct TrackState {
    layer: u64,
    track: Option<Box<Track>>,
    /// The layer's picture on the side of the step where it is not animated.
    still: Option<Arc<Cel>>,
}

impl AnimState {
    /// Packed drawings, each counted by its share: most are also in the timeline.
    pub fn bytes(&self) -> u64 {
        let still = |t: &TrackState| t.still.as_ref().map_or(0, share);
        64 + self.tracks.iter().map(|t| still(t) + t.track.as_ref().map_or(0, |t| t.bytes())).sum::<u64>()
    }
}

/// A packed drawing's part of its memory when several places hold on to it.
fn share(c: &Arc<Cel>) -> u64 {
    c.bytes() / Arc::strong_count(c).max(1) as u64
}

/// Timeline commands, all on the active layer, or on its mask while that is painted on and
/// animated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    /// Turns the layer into an animated one, or back into a still one.
    Animate,
    /// The same for the layer's mask.
    AnimateMask,
    /// An empty drawing after this one, or a copy of it.
    New,
    Duplicate,
    Delete,
    /// This drawing trades places with the one before (false) or after (true) it.
    Swap(bool),
    /// This drawing stays one frame longer (true) or shorter.
    Hold(bool),
    SetHold(u32),
    /// Moves the drawing starting at the first frame to the second one.
    Move(u32, u32),
    Range(u32, u32),
    Fps(u32),
}

impl Cmd {
    fn label(self) -> &'static str {
        match self {
            Cmd::Animate => "Animate layer",
            Cmd::AnimateMask => "Animate mask",
            Cmd::New => "New frame",
            Cmd::Duplicate => "Duplicate frame",
            Cmd::Delete => "Delete frame",
            Cmd::Swap(_) | Cmd::Move(..) => "Move frame",
            Cmd::Hold(_) | Cmd::SetHold(_) => "Frame hold",
            Cmd::Range(..) => "Animation range",
            Cmd::Fps(_) => "Frame rate",
        }
    }
}

/// Drawings kept as textures while playing, found by their packed copy.
#[derive(Default)]
pub struct Ready {
    texs: Vec<(Arc<Cel>, Tex)>,
    buf: Vec<u8>,
}

impl Ready {
    pub fn bytes(&self) -> u64 {
        self.texs.iter().map(|t| t.1.bytes()).sum()
    }

    fn has(&self, c: &Arc<Cel>) -> bool {
        self.texs.iter().any(|t| Arc::ptr_eq(&t.0, c))
    }

    fn take(&mut self, gpu: &Gpu, c: &Arc<Cel>) -> Tex {
        match self.texs.iter().position(|t| Arc::ptr_eq(&t.0, c)) {
            Some(i) => self.texs.swap_remove(i).1,
            None => cel_tex(gpu, c, &mut self.buf, |_| {}),
        }
    }
}

/// A drawing as a texture just big enough for it, its pixels changed by `f` on the way.
pub(crate) fn cel_tex(gpu: &Gpu, c: &Cel, buf: &mut Vec<u8>, f: impl FnOnce(&mut [u8])) -> Tex {
    let (w, h) = (c.rect.w().max(1), c.rect.h().max(1));
    c.unpack(buf);
    buf.resize(w as usize * h as usize * c.depth.bytes(), 0);
    f(buf);
    // An empty drawing has no depth of its own: the layer's is made when it is painted on.
    let tex = Tex::layer(&gpu.device, "drawing", w, h, c.depth);
    gpu.write_raw(&tex.texture, 0, 0, w, h, buf);
    tex
}

impl Canvas {
    /// Whether any layer is animated.
    pub fn animated(&self) -> bool {
        self.anim.is_some() && self.layers.iter().any(|l| l.track.is_some())
    }

    /// Packed size of every drawing, for the status line and the tests.
    pub fn anim_bytes(&self) -> u64 {
        let tracks = self.layers.iter().filter_map(|l| l.track.as_ref());
        tracks.flat_map(|t| t.keys.iter().chain(t.mask.iter().flat_map(|m| &m.keys))).map(|k| k.cel.bytes()).sum()
    }

    /// The drawings a frame needs, in layer order.
    fn cels_at(&self, f: u32) -> impl Iterator<Item = &Arc<Cel>> {
        self.layers.iter().filter_map(move |l| l.track.as_ref().map(|t| &t.keys[t.index_at(f)].cel))
    }

    /// Whether two frames show the same drawings at the same places on every layer.
    pub fn same_frame(&self, a: u32, b: u32) -> bool {
        self.layers.iter().filter_map(|l| l.track.as_ref()).all(|t| t.same(a, b))
    }

    /// Brings the packed copies of the drawings being worked on up to date.
    pub fn anim_stash(&mut self, gpu: &Gpu) {
        for l in &mut self.layers {
            let Some(t) = l.track.as_mut() else { continue };
            if t.live_rev != l.rev {
                if let Some(k) = t.keys.iter_mut().find(|k| k.id == t.live) {
                    let px = gpu.read_raw(&l.tex.texture, 0, 0, l.tex.w, l.tex.h);
                    k.cel = Arc::new(Cel::pack_in(self.depth, &px, l.tex.w, l.origin));
                    t.live_rev = l.rev;
                }
            }
            if let (Some(m), Some(tex)) = (t.mask.as_mut().filter(|m| m.live_rev != l.rev), &l.mask) {
                if let Some(k) = m.keys.iter_mut().find(|k| k.id == m.live) {
                    k.cel = Arc::new(Cel::pack_mask(&gpu.read_r8(&tex.texture, 0, 0, tex.w, tex.h), tex.w));
                    m.live_rev = l.rev;
                }
            }
        }
    }

    /// Goes to frame `f`: the drawings that change trade places with the ones shown.
    pub fn anim_goto(&mut self, gpu: &Gpu, f: u32) {
        let f = f.min(MAX_FRAMES);
        let Some(a) = &mut self.anim else { return };
        a.frame = f;
        if self.layers.iter().filter_map(|l| l.track.as_ref()).any(|t| !t.shows(f)) {
            self.anim_stash(gpu);
            self.anim_show(gpu, &mut Ready::default(), 0);
        }
    }

    /// Puts the current frame's drawings into the layers. Textures come from `ready` and
    /// the ones taken out go back there, up to `keep` bytes.
    pub(crate) fn anim_show(&mut self, gpu: &Gpu, ready: &mut Ready, keep: u64) {
        let Some(f) = self.anim.as_ref().map(|a| a.frame) else { return };
        for i in 0..self.layers.len() {
            self.show_mask(gpu, i, f);
            let l = &mut self.layers[i];
            let Some(t) = l.track.as_mut() else { continue };
            let k = &t.keys[t.index_at(f)];
            if k.id == t.live {
                continue;
            }
            let old = t.live_cel();
            let new = if k.cel.rect.is_empty() { Tex::layer(&gpu.device, "drawing", 1, 1, self.depth) } else { ready.take(gpu, &k.cel) };
            let tex = std::mem::replace(&mut l.tex, new);
            let was = IRect::new(l.origin[0], l.origin[1], l.origin[0] + tex.w as i32, l.origin[1] + tex.h as i32);
            let now = k.cel.rect;
            l.origin = if now.is_empty() { [0, 0] } else { [now.x0, now.y0] };
            // Only a texture that is exactly its packed copy can be shown again as it is.
            if let Some(c) = old.filter(|c| t.live_rev == l.rev && c.rect == was) {
                if ready.bytes() + tex.bytes() <= keep {
                    ready.texs.push((c, tex));
                }
            }
            t.live = k.id;
            l.rev += 1;
            t.fresh(l.rev);
            l.seen_rev = l.rev;
            self.mark_dirty(was);
            self.mark_dirty(now);
            self.lapse_turned(i);
            // A layer mask only lines up with a document sized layer.
            if self.layers[i].mask.is_some() {
                self.ensure_full(gpu, i);
            }
        }
    }

    /// Puts the mask that belongs on frame `f` into layer `i`.
    fn show_mask(&mut self, gpu: &Gpu, i: usize, f: u32) {
        let l = &mut self.layers[i];
        let (Some(t), Some(tex)) = (l.track.as_mut(), &l.mask) else { return };
        let Some(m) = t.mask.as_mut().filter(|m| m.keys[m.index_at(f)].id != m.live) else { return };
        let k = &m.keys[m.index_at(f)];
        // The same texture again: a mask always covers the whole document.
        gpu.write_rgba(&tex.texture, 0, 0, tex.w, tex.h, &k.cel.unpack_mask(tex.w, tex.h), 1);
        m.live = k.id;
        l.rev += 1;
        t.fresh(l.rev);
        self.mark_all_dirty();
        self.lapse_mask_turned(i);
    }

    /// The next frame while playing. Nothing is being edited, so nothing needs packing.
    pub fn play_show(&mut self, gpu: &Gpu, f: u32, ready: &mut Ready) {
        if let Some(a) = &mut self.anim {
            a.frame = f;
        }
        self.anim_show(gpu, ready, PLAY_BUDGET);
    }

    /// Unpacks one drawing that comes up soon, if there is room. Drawings not needed again
    /// for longest make room. Returns true when it did something.
    pub fn play_prepare(&self, gpu: &Gpu, ready: &mut Ready) -> bool {
        let Some(a) = &self.anim else { return false };
        let len = a.end + 1 - a.start;
        let soon = (1..len).map(|d| a.start + (a.frame.saturating_sub(a.start) + d) % len);
        let shown = |c: &Arc<Cel>| self.cels_at(a.frame).any(|s| Arc::ptr_eq(s, c));
        // How many frames away a drawing is needed next.
        let far = |c: &Arc<Cel>| soon.clone().position(|f| self.cels_at(f).any(|x| Arc::ptr_eq(x, c))).unwrap_or(usize::MAX);
        for (n, f) in soon.clone().enumerate() {
            for c in self.cels_at(f) {
                if c.rect.is_empty() || shown(c) || ready.has(c) {
                    continue;
                }
                let size = c.rect.w() as u64 * c.rect.h() as u64 * c.depth.bytes() as u64;
                while !ready.texs.is_empty() && ready.bytes() + size > PLAY_BUDGET {
                    let Some((d, k)) = ready.texs.iter().enumerate().map(|(k, t)| (far(&t.0), k)).max() else { break };
                    if d <= n {
                        return false;
                    }
                    ready.texs.swap_remove(k);
                }
                // One drawing bigger than all the room is only unpacked right before its turn.
                if size > PLAY_BUDGET && n > 0 {
                    return false;
                }
                let tex = cel_tex(gpu, c, &mut ready.buf, |_| {});
                ready.texs.push((c.clone(), tex));
                return true;
            }
        }
        false
    }

    /// Everything a timeline step may change. Packed copies must be up to date.
    pub(crate) fn anim_state(&self, pick: impl Fn(&Layer) -> bool) -> AnimState {
        let state = |l: &Layer| TrackState { layer: l.id, track: l.track.clone(), still: l.track.as_ref().and_then(|t| t.live_cel()) };
        AnimState { doc: self.anim.as_deref().cloned(), tracks: self.layers.iter().filter(|l| pick(l)).map(state).collect() }
    }

    /// Swaps a stored timeline in and returns the one it replaces. `anim_sync` then shows
    /// the right drawings.
    pub(crate) fn anim_swap(&mut self, gpu: &Gpu, mut s: AnimState) -> AnimState {
        self.anim_stash(gpu);
        let now = self.anim.take();
        self.anim = s.doc.take().map(|mut d| {
            // Looping and onion skin are ways to watch, not a part of the picture's history.
            if let Some(n) = &now {
                (d.looped, d.onion) = (n.looped, n.onion);
            }
            Box::new(d)
        });
        s.doc = now.map(|b| *b);
        for t in &mut s.tracks {
            let Some(i) = self.index_of(t.layer) else { continue };
            // The mask in the texture right now, when it is one of several.
            let mask = self.layers[i].track.as_ref().and_then(|t| t.mask.as_ref()).map(|m| (m.live, m.live_cel()));
            // The drawing in the texture right now.
            let (id, cel) = match &self.layers[i].track {
                Some(old) => (old.live, old.live_cel()),
                None => (0, t.still.clone()),
            };
            std::mem::swap(&mut self.layers[i].track, &mut t.track);
            let l = &mut self.layers[i];
            if let (Some(new), Some(old)) = (&mut l.track, &t.track) {
                new.onion = old.onion;
            }
            let is = |c: &Arc<Cel>| cel.as_ref().is_some_and(|x| Arc::ptr_eq(x, c));
            match (&mut l.track, &t.still) {
                (Some(new), _) => {
                    // The drawing in the texture stays. What a step did to its pixels has an
                    // op of its own, which may come before or after this one, so its packed
                    // copy is the one from right now and never the one from the step.
                    new.adopt(id, cel.as_ref());
                    if let Some(m) = &mut new.mask {
                        match &mask {
                            Some((id, cel)) => m.adopt(*id, cel.as_ref()),
                            None => m.live = 0,
                        }
                    }
                    new.fresh(l.rev);
                }
                (None, Some(c)) if !is(c) => {
                    l.tex = cel_tex(gpu, c, &mut Vec::new(), |_| {});
                    l.origin = if c.rect.is_empty() { [0, 0] } else { [c.rect.x0, c.rect.y0] };
                    l.rev += 1;
                    self.ensure_full(gpu, i);
                    self.mark_all_dirty();
                    self.lapse_turned(i);
                }
                _ => {}
            }
        }
        s
    }

    /// After undo or redo: shows the current frame's drawings and returns the frame.
    pub(crate) fn anim_sync(&mut self, gpu: &Gpu) -> u32 {
        let f = self.anim.as_ref().map_or(0, |a| a.frame);
        self.anim_goto(gpu, f);
        f
    }

    /// Sets the range that plays, or the frame rate, as one undo step.
    fn anim_doc_cmd(&mut self, cmd: Cmd) -> Result<(), &'static str> {
        let Some(doc) = self.anim.as_mut() else { return Err(NOT_ANIMATED) };
        let old = (**doc).clone();
        match cmd {
            Cmd::Range(a, b) => {
                doc.start = a.min(MAX_FRAMES);
                doc.end = b.clamp(doc.start, MAX_FRAMES);
            }
            Cmd::Fps(n) => doc.fps = n.clamp(1, MAX_FPS),
            _ => {}
        }
        if **doc != old {
            self.push_history(cmd.label(), vec![Op::Anim(AnimState { doc: Some(old), tracks: Vec::new() })]);
        }
        Ok(())
    }

    /// Changes something of the timeline itself as one undo step.
    pub(crate) fn anim_doc_edit(&mut self, label: &'static str, f: impl FnOnce(&mut Anim)) {
        let Some(doc) = self.anim.as_mut() else { return };
        let old = (**doc).clone();
        f(doc);
        if **doc != old {
            self.push_history(label, vec![Op::Anim(AnimState { doc: Some(old), tracks: Vec::new() })]);
        }
    }

    /// Whether timeline commands mean the drawings of the active layer's mask.
    pub fn on_mask_row(&self) -> bool {
        self.edit_mask && self.active_layer().and_then(|l| l.track.as_ref()).is_some_and(|t| t.mask.is_some())
    }

    /// Runs a timeline command as one undo step. Err says why it cannot be done.
    pub fn anim_cmd(&mut self, gpu: &Gpu, cmd: Cmd) -> Result<(), &'static str> {
        if matches!(cmd, Cmd::Range(..) | Cmd::Fps(_)) {
            return self.anim_doc_cmd(cmd);
        }
        let Some(i) = self.paint_index() else {
            return Err(match self.active_source() {
                Some(_) => "File, shape and text layers have no frames. Rasterize the layer first (Layer menu)",
                None if self.active_fill().is_some() => "Fill layers have no frames. Rasterize the layer first (Layer menu)",
                None => "Pick a layer with pixels first: groups and adjustment layers have no frames",
            });
        };
        let id = self.layers[i].id;
        let still = self.layers[i].track.is_none();
        if still && !matches!(cmd, Cmd::Animate | Cmd::AnimateMask | Cmd::New | Cmd::Duplicate) {
            return Err(NOT_ANIMATED);
        }
        if cmd == Cmd::AnimateMask && self.layers[i].mask.is_none() {
            return Err("The layer has no mask. Add one first (Layer menu)");
        }
        let on_mask = self.on_mask_row() && !matches!(cmd, Cmd::Animate | Cmd::AnimateMask);
        if matches!(cmd, Cmd::New | Cmd::Duplicate) && self.anim.as_ref().is_some_and(|a| a.end.max(a.frame) >= MAX_FRAMES) {
            return Err("The animation has reached its longest");
        }
        self.anim_stash(gpu);
        let mut before = self.anim_state(|l| l.id == id);
        let first = self.anim.get_or_insert_with(Default::default).start;
        if still {
            // The layer as it is becomes the first drawing.
            let k = Key::new(first, Arc::new(Cel::empty()));
            let live = k.id;
            self.layers[i].track = Some(Box::new(Track::new(vec![k], live)));
            self.anim_stash(gpu);
            before.tracks[0].still = self.layers[i].track.as_ref().and_then(|t| t.live_cel());
        }
        let others = self.layers.iter().any(|l| l.id != id && l.track.is_some());
        let (Some(doc), Some(t)) = (self.anim.as_mut(), self.layers[i].track.as_mut()) else { return Err(NOT_ANIMATED) };
        // Masks and motion share the time as other layers do.
        let others = others || t.motion.is_some() || t.mask.is_some() || doc.more != Extras::default();
        let t: &mut Track = if on_mask { t.mask.as_mut().ok_or(NOT_ANIMATED)? } else { t };
        // Longer or shorter by `d` frames, together with the drawings that moved. A shared
        // timeline is never cut: it would take frames from the other layers.
        let stretch = |doc: &mut Anim, d: i32| {
            if d > 0 || !others {
                doc.end = (doc.end as i32 + d).max(doc.start as i32) as u32;
            }
        };
        let f = doc.frame;
        let k = t.index_at(f);
        match cmd {
            Cmd::Animate => {
                if !still {
                    self.layers[i].track = None;
                    if !others {
                        self.anim = None;
                    }
                }
            }
            Cmd::AnimateMask => match t.mask {
                Some(_) => t.mask = None,
                None => {
                    let k = Key::new(first, Arc::new(Cel::empty()));
                    let live = k.id;
                    t.mask = Some(Box::new(Track::new(vec![k], live)));
                }
            },
            Cmd::New | Cmd::Duplicate => {
                let cel = if cmd == Cmd::New { Arc::new(Cel::empty()) } else { t.keys[k].cel.clone() };
                let (at, moved) = t.insert(f, cel);
                stretch(doc, moved as i32);
                doc.end = doc.end.max(at);
                doc.frame = at;
            }
            Cmd::Delete => {
                if t.keys.len() == 1 {
                    return Err("The only frame cannot be deleted. Clear it, or stop animating the layer");
                }
                let n = t.remove(k, doc.end);
                stretch(doc, -(n as i32));
                doc.frame = t.keys[k.min(t.keys.len() - 1)].at;
            }
            Cmd::Swap(later) => {
                let Some(a) = (if later { Some(k) } else { k.checked_sub(1) }).filter(|&a| a + 1 < t.keys.len()) else {
                    return Err(if later { "This is the last frame already" } else { "This is the first frame already" });
                };
                let id = t.keys[k].id;
                t.swap(a, doc.end);
                doc.frame = t.keys.iter().find(|k| k.id == id).map_or(f, |k| k.at);
            }
            Cmd::Hold(_) | Cmd::SetHold(_) => {
                let now = t.hold(k, doc.end);
                let want = match cmd {
                    Cmd::SetHold(n) => n,
                    Cmd::Hold(true) => now + 1,
                    _ => now - 1,
                };
                if want == 0 {
                    return Err("A frame shows at least once");
                }
                let want = want.min(MAX_FRAMES.saturating_sub(doc.end) + now);
                if want == now {
                    return Ok(());
                }
                if want < now && others && k + 1 == t.keys.len() {
                    return Err("The last frame stays until the end of the animation. Move the end to change that");
                }
                let d = t.set_hold(k, want, doc.end);
                stretch(doc, d);
                let at = t.keys[k].at;
                if f >= at {
                    doc.frame = f.min(at + want - 1);
                }
            }
            Cmd::Move(from, to) => {
                let to = to.min(MAX_FRAMES);
                let Some(k) = t.keys.iter().position(|k| k.at == from).filter(|_| to != from) else { return Ok(()) };
                t.move_to(k, to);
                doc.end = doc.end.max(to);
                doc.frame = to;
            }
            Cmd::Range(..) | Cmd::Fps(_) => {}
        }
        self.anim_stash(gpu);
        self.anim_show(gpu, &mut Ready::default(), 0);
        self.push_history(cmd.label(), vec![Op::Anim(before)]);
        Ok(())
    }

    /// Changes every drawing of the layers `pick` chooses in the same way (resize, turn,
    /// apply a mask); `f` gets and returns whole document pictures in the document's depth,
    /// one at a time, and the width of its result is `w`. The drawing being shown is left to
    /// the caller. Returns what to add at the end of the history step, None without
    /// animation.
    pub(crate) fn anim_map(&mut self, gpu: &mut Gpu, pick: Option<u64>, w: u32, f: &mut dyn FnMut(&mut Gpu, Vec<u8>) -> Vec<u8>) -> Option<Op> {
        if !self.animated() {
            return None;
        }
        self.anim_stash(gpu);
        let before = self.anim_state(|l| l.track.is_some() && pick.is_none_or(|id| id == l.id));
        let (dw, dh) = (self.w, self.h);
        // Drawings shared by several keys are worked out once and stay shared.
        let mut done: Vec<(Arc<Cel>, Arc<Cel>)> = Vec::new();
        for l in self.layers.iter_mut().filter(|l| pick.is_none_or(|id| id == l.id)) {
            let Some(t) = l.track.as_mut() else { continue };
            for k in t.keys.iter_mut().filter(|k| !k.cel.rect.is_empty()) {
                if k.id == t.live {
                    continue;
                }
                let new = match done.iter().find(|d| Arc::ptr_eq(&d.0, &k.cel)) {
                    Some(d) => d.1.clone(),
                    None => {
                        let px = f(gpu, k.cel.unpack_doc(dw, dh));
                        let new = Arc::new(Cel::pack_in(self.depth, &px, w, [0, 0]));
                        done.push((k.cel.clone(), new.clone()));
                        new
                    }
                };
                k.cel = new;
            }
        }
        Some(Op::Anim(before))
    }

    /// The part of `anim_map` for animated masks and for motion, after it: `f` gets and
    /// returns whole masks, `g` changes how things move.
    pub(crate) fn anim_map_rest(&mut self, [w, h]: [u32; 2], f: &dyn Fn(&[u8]) -> Vec<u8>, g: &dyn Fn(&mut Motion)) {
        let (dw, dh) = (self.w, self.h);
        for t in self.layers.iter_mut().filter_map(|l| l.track.as_mut()) {
            if let Some(m) = &mut t.mask {
                for k in m.keys.iter_mut().filter(|k| k.id != m.live) {
                    k.cel = Arc::new(Cel::pack_mask(&f(&k.cel.unpack_mask(dw, dh)), w));
                }
            }
            if let Some(m) = &mut t.motion {
                g(m);
            }
        }
        if let Some(c) = self.anim.as_mut().and_then(|a| a.more.camera.as_mut()) {
            g(c);
            c.round([w as f32 * 0.5, h as f32 * 0.5]);
        }
    }

    /// Every drawing not shown right now in another depth.
    pub(crate) fn anim_in_depth(&mut self, gpu: &Gpu, to: Depth) -> Option<Op> {
        if !self.animated() {
            return None;
        }
        self.anim_stash(gpu);
        let before = self.anim_state(|l| l.track.is_some());
        let mut done: Vec<(Arc<Cel>, Arc<Cel>)> = Vec::new();
        for t in self.layers.iter_mut().filter_map(|l| l.track.as_mut()) {
            for k in t.keys.iter_mut().filter(|k| k.id != t.live && !k.cel.rect.is_empty()) {
                k.cel = match done.iter().find(|d| Arc::ptr_eq(&d.0, &k.cel)) {
                    Some(d) => d.1.clone(),
                    None => {
                        let new = Arc::new(k.cel.in_depth(to));
                        done.push((k.cel.clone(), new.clone()));
                        new
                    }
                };
            }
        }
        Some(Op::Anim(before))
    }
}

/// The animation as files store it, tied to layers by position.
pub struct AnimData {
    pub doc: Anim,
    pub tracks: Vec<TrackData>,
    pub depth: Depth,
}

pub struct TrackData {
    pub layer: usize,
    pub keys: Vec<Key>,
    /// Which key's drawing is in the layer's pixels.
    pub live: usize,
    pub onion: bool,
    /// The mask's drawings and which of them is in the layer's mask.
    pub mask: Option<(Vec<Key>, usize)>,
    pub motion: Option<Motion>,
}

/// Longest name of a drawing, in bytes.
pub const MAX_NAME: usize = 200;

/// In a file: the drawing is the layer's own picture.
const IN_LAYER: u32 = u32::MAX;

impl AnimData {
    pub fn write(&self, out: &mut Vec<u8>) {
        let mut n = |v: u32| out.extend_from_slice(&v.to_le_bytes());
        let d = &self.doc;
        let [[r0, g0, b0], [r1, g1, b1], _] = d.onion.tint;
        // The layout's number. Drawings of more than 8 bits have one of their own, which
        // older versions turn down instead of showing noise.
        if self.depth == Depth::U8 {
            n(1);
        } else {
            n(2);
            n(self.depth.bits());
        }
        for v in [d.fps, d.frame, d.start, d.end, d.looped as u32, d.onion.count[0], d.onion.count[1], d.onion.opacity] {
            n(v);
        }
        n(u32::from_le_bytes([r0, g0, b0, 0]));
        n(u32::from_le_bytes([r1, g1, b1, 0]));
        let mut cels: Vec<&Arc<Cel>> = Vec::new();
        n(self.tracks.len() as u32);
        for t in &self.tracks {
            for v in [t.layer as u32, t.onion as u32, t.keys.len() as u32] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            write_keys(out, &t.keys, t.live, &mut cels);
        }
        write_cels(out, &cels);
    }

    /// Whether there is anything `write` has no place for.
    pub fn has_more(&self) -> bool {
        let o = &self.doc.onion;
        self.doc.more != Extras::default()
            || (o.tint[2], o.light, o.plain) != (Onion::default().tint[2], Onion::default().light, false)
            || self.tracks.iter().any(|t| t.mask.is_some() || t.motion.is_some() || t.keys.iter().any(Key::told))
    }

    /// What came later than the first layout, in a block of its own that older versions
    /// skip: names and marks, animated masks, motion, camera, light table and sound.
    pub fn write_more(&self, out: &mut Vec<u8>) {
        let n = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        let o = &self.doc.onion;
        let [r, g, b] = o.tint[2];
        n(out, 1);
        n(out, u32::from_le_bytes([r, g, b, o.plain as u8]));
        n(out, o.light);
        n(out, self.tracks.len() as u32);
        let mut cels = Vec::new();
        for t in &self.tracks {
            write_notes(out, &t.keys);
            n(out, t.mask.as_ref().map_or(0, |m| m.0.len() as u32));
            if let Some((keys, live)) = &t.mask {
                write_keys(out, keys, *live, &mut cels);
                write_notes(out, keys);
            }
            n(out, t.motion.is_some() as u32);
            if let Some(m) = &t.motion {
                m.write(out);
            }
        }
        write_cels(out, &cels);
        n(out, self.doc.more.camera.is_some() as u32);
        if let Some(m) = &self.doc.more.camera {
            m.write(out);
        }
        n(out, self.doc.more.sound.is_some() as u32);
        if let Some(s) = &self.doc.more.sound {
            s.write(out);
        }
    }

    /// Adds what `write_more` wrote, or nothing when it is damaged or for another timeline.
    pub fn read_more(&mut self, b: &mut &[u8], w: u32, h: u32) -> Option<()> {
        if take_u32(b)? != 1 {
            return None;
        }
        let [r, g, bl, plain] = take_u32(b)?.to_le_bytes();
        let light = take_u32(b)?.min(100);
        if take_u32(b)? as usize != self.tracks.len() {
            return None;
        }
        let mut got = Vec::new();
        for t in &self.tracks {
            let notes = read_notes(b, t.keys.len())?;
            let count = take_u32(b)?;
            let mask = if count == 0 { None } else { Some((read_keys(b, count)?, read_notes(b, count as usize)?)) };
            let motion = if take_u32(b)? != 0 { Some(Motion::read(b)?) } else { None };
            got.push((notes, mask, motion));
        }
        let cels = read_cels(b, Depth::U8, w.div_ceil(4), h)?;
        let camera = if take_u32(b)? != 0 { Some(Motion::read(b)?) } else { None };
        let sound = if take_u32(b)? != 0 { Some(Sound::read(b)?) } else { None };
        let mut masks = Vec::new();
        for (_, mask, _) in &mut got {
            masks.push(match mask.take() {
                Some((refs, notes)) => {
                    let (mut keys, live) = keys_of(refs, &cels)?;
                    note(&mut keys, notes);
                    Some((keys, live))
                }
                None => None,
            });
        }
        // All of it is sound: now it counts.
        for ((t, (notes, _, motion)), mask) in self.tracks.iter_mut().zip(got).zip(masks) {
            note(&mut t.keys, notes);
            (t.mask, t.motion) = (mask, motion);
        }
        let o = &mut self.doc.onion;
        (o.tint[2], o.light, o.plain) = ([r, g, bl], light, plain != 0);
        self.doc.more = Extras { camera, sound };
        Some(())
    }

    /// None when it is damaged. A layout from a later version counts as damaged too.
    pub fn read(b: &mut &[u8], w: u32, h: u32, layers: usize) -> Option<Self> {
        let depth = match take_u32(b)? {
            1 => Depth::U8,
            2 => Depth::from_bits(take_u32(b)?)?,
            _ => return None,
        };
        let mut n = || take_u32(b);
        let (fps, frame, start, end, looped) = (n()?, n()?, n()?, n()?, n()? != 0);
        let count = [n()?, n()?].map(|v| v.min(crate::onion::MAX_SIDE));
        let opacity = n()?.min(100);
        let [before, after] = [n()?, n()?].map(|v| v.to_le_bytes()).map(|[r, g, b, _]| [r, g, b]);
        if fps == 0 || fps > MAX_FPS || start > end || end > MAX_FRAMES || frame > MAX_FRAMES {
            return None;
        }
        let first = Onion::default();
        let doc = Anim { fps, frame, start, end, looped, onion: Onion { count, opacity, tint: [before, after, first.tint[2]], ..first }, more: Extras::default() };
        let mut refs = Vec::new();
        for _ in 0..n()? {
            let (layer, onion, keys) = (take_u32(b)? as usize, take_u32(b)? != 0, take_u32(b)?);
            if layer >= layers {
                return None;
            }
            refs.push((layer, onion, read_keys(b, keys)?));
        }
        let cels = read_cels(b, depth, w, h)?;
        let track = |(layer, onion, refs)| {
            let (keys, live) = keys_of(refs, &cels)?;
            Some(TrackData { layer, keys, live, onion, mask: None, motion: None })
        };
        Some(Self { doc, tracks: refs.into_iter().map(track).collect::<Option<_>>()?, depth })
    }
}

impl Key {
    /// Whether someone wrote something about this drawing.
    fn told(&self) -> bool {
        self.name.is_some() || self.mark != 0 || self.lit
    }
}

/// Frame and drawing of every key. Drawings used by several keys are stored once.
fn write_keys<'a>(out: &mut Vec<u8>, keys: &'a [Key], live: usize, cels: &mut Vec<&'a Arc<Cel>>) {
    for (k, key) in keys.iter().enumerate() {
        let c = if k == live {
            IN_LAYER
        } else {
            cels.iter().position(|x| Arc::ptr_eq(x, &key.cel)).unwrap_or_else(|| {
                cels.push(&key.cel);
                cels.len() - 1
            }) as u32
        };
        out.extend_from_slice(&key.at.to_le_bytes());
        out.extend_from_slice(&c.to_le_bytes());
    }
}

fn read_keys(b: &mut &[u8], n: u32) -> Option<Vec<(u32, u32)>> {
    if n == 0 || n > MAX_FRAMES + 1 {
        return None;
    }
    let keys: Vec<(u32, u32)> = (0..n).map(|_| Some((take_u32(b)?, take_u32(b)?))).collect::<Option<_>>()?;
    (keys.last()?.0 <= MAX_FRAMES && keys.windows(2).all(|k| k[0].0 < k[1].0)).then_some(keys)
}

fn write_cels(out: &mut Vec<u8>, cels: &[&Arc<Cel>]) {
    out.extend_from_slice(&(cels.len() as u32).to_le_bytes());
    cels.iter().for_each(|c| c.write(out));
}

fn read_cels(b: &mut &[u8], depth: Depth, w: u32, h: u32) -> Option<Vec<Arc<Cel>>> {
    (0..take_u32(b)?).map(|_| Cel::read_in(depth, b, w, h).map(Arc::new)).collect()
}

/// The keys with their drawings, and which one is in the layer.
fn keys_of(refs: Vec<(u32, u32)>, cels: &[Arc<Cel>]) -> Option<(Vec<Key>, usize)> {
    let live = refs.iter().position(|k| k.1 == IN_LAYER)?;
    let empty = Arc::new(Cel::empty());
    let cel = |c: u32| if c == IN_LAYER { Some(empty.clone()) } else { cels.get(c as usize).cloned() };
    Some((refs.into_iter().map(|(at, c)| Some(Key::new(at, cel(c)?))).collect::<Option<_>>()?, live))
}

type Note = (usize, u8, bool, Option<Arc<str>>);

/// Names, colours and the light table, only of the keys that have any.
fn write_notes(out: &mut Vec<u8>, keys: &[Key]) {
    let n = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    n(out, keys.iter().filter(|k| k.told()).count() as u32);
    for (i, k) in keys.iter().enumerate().filter(|k| k.1.told()) {
        let name = k.name.as_deref().unwrap_or("");
        n(out, i as u32);
        n(out, k.mark as u32 | (k.lit as u32) << 8);
        n(out, name.len() as u32);
        out.extend_from_slice(name.as_bytes());
    }
}

fn read_notes(b: &mut &[u8], keys: usize) -> Option<Vec<Note>> {
    let n = take_u32(b)? as usize;
    if n > keys {
        return None;
    }
    let one = |_| {
        let (i, m, len) = (take_u32(b)? as usize, take_u32(b)?, take_u32(b)? as usize);
        if i >= keys || len > MAX_NAME {
            return None;
        }
        let name = std::str::from_utf8(take(b, len)?).ok()?;
        Some((i, (m as u8).min(crate::frameops::MARKS as u8), m & 256 != 0, (!name.is_empty()).then(|| name.into())))
    };
    (0..n).map(one).collect()
}

fn note(keys: &mut [Key], notes: Vec<Note>) {
    for (i, mark, lit, name) in notes {
        if let Some(k) = keys.get_mut(i) {
            (k.mark, k.lit, k.name) = (mark, lit, name);
        }
    }
}

impl Canvas {
    /// The timeline for a file. The drawing being worked on is in the layer's own pixels.
    pub fn anim_data(&self) -> Option<AnimData> {
        let doc = self.anim.as_deref().filter(|_| self.animated())?.clone();
        let live = |t: &Track| t.keys.iter().position(|k| k.id == t.live).unwrap_or(0);
        let track = |(layer, l): (usize, &Layer)| {
            let t = l.track.as_ref()?;
            let mask = t.mask.as_ref().filter(|_| l.mask.is_some()).map(|m| (m.keys.clone(), live(m)));
            Some(TrackData { layer, keys: t.keys.clone(), live: live(t), onion: t.onion, mask, motion: t.motion.as_deref().cloned() })
        };
        Some(AnimData { doc, tracks: self.layers.iter().enumerate().filter_map(track).collect(), depth: self.depth })
    }

    /// Takes over a timeline read from a file, after the layers are in place.
    pub fn set_anim_data(&mut self, gpu: &Gpu, data: AnimData) {
        for t in data.tracks {
            let Some(l) = self.layers.get_mut(t.layer).filter(|l| l.pixels() && l.source.is_none()) else { continue };
            let mut keys = t.keys;
            // A picture too deep for this graphics card opened in another depth.
            if data.depth != self.depth {
                keys.iter_mut().filter(|k| !k.cel.rect.is_empty()).for_each(|k| k.cel = Arc::new(k.cel.in_depth(self.depth)));
            }
            let Some(live) = keys.get(t.live).map(|k| k.id) else { continue };
            let mask = t.mask.filter(|_| l.mask.is_some()).and_then(|(keys, live)| keys.get(live).map(|k| k.id).map(|id| Box::new(Track::new(keys, id))));
            l.track = Some(Box::new(Track { onion: t.onion, mask, motion: t.motion.map(Box::new), ..Track::new(keys, live) }));
        }
        if self.layers.iter().any(|l| l.track.is_some()) {
            let f = data.doc.frame;
            self.anim = Some(Box::new(data.doc));
            self.anim_goto(gpu, f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(at: &[u32]) -> Track {
        let c = Arc::new(Cel::empty());
        Track::new(at.iter().map(|&a| Key::new(a, c.clone())).collect(), 0)
    }

    fn at(t: &Track) -> Vec<u32> {
        t.keys.iter().map(|k| k.at).collect()
    }

    #[test]
    fn files_keep_the_timeline() {
        let shared = Arc::new(Cel::pack(&[255; 4 * 4 * 3], 4, [2, 1]));
        let keys = || vec![Key::new(0, shared.clone()), Key::new(2, Arc::new(Cel::empty())), Key::new(7, shared.clone())];
        let plain = || TrackData { layer: 1, live: 1, onion: true, keys: keys(), mask: None, motion: None };
        let onion = Onion { count: [3, 0], opacity: 25, tint: [[1, 2, 3], [4, 5, 6], Onion::default().tint[2]], ..Default::default() };
        let doc = Anim { fps: 24, frame: 3, start: 1, end: 9, looped: false, onion, more: Extras::default() };
        let mut b = Vec::new();
        let data = AnimData { doc: doc.clone(), tracks: vec![plain()], depth: Depth::U8 };
        assert!(!data.has_more());
        data.write(&mut b);
        let back = AnimData::read(&mut b.as_slice(), 10, 10, 2).unwrap();
        assert_eq!(back.doc, doc);
        let t = &back.tracks[0];
        assert_eq!((t.layer, t.live, t.onion), (1, 1, true));
        assert_eq!(t.keys.iter().map(|k| k.at).collect::<Vec<_>>(), [0, 2, 7]);
        assert!(Arc::ptr_eq(&t.keys[0].cel, &t.keys[2].cel));
        assert_eq!(t.keys[0].cel.unpack_doc(10, 10), shared.unpack_doc(10, 10));
        // Everything that came later sits in a block of its own.
        let mut full = plain();
        full.keys[2].name = Some("Sprung \u{e4}".into());
        full.keys[0].mark = 3;
        full.keys[1].lit = true;
        let masks = vec![Key::new(0, Arc::new(Cel::pack_mask(&[9; 100], 10))), Key::new(4, Arc::new(Cel::empty()))];
        full.mask = Some((masks, 1));
        full.motion = Some(Motion::new(3, [5.0, 5.0]));
        let mut doc = doc;
        doc.onion.light = 70;
        doc.more = Extras { camera: Some(Motion::new(1, [2.0, 2.0])), sound: Some(Sound::new("a.wav".into())) };
        let data = AnimData { doc: doc.clone(), tracks: vec![full], depth: Depth::U8 };
        assert!(data.has_more());
        let (mut first, mut more) = (Vec::new(), Vec::new());
        data.write(&mut first);
        data.write_more(&mut more);
        let mut got = AnimData::read(&mut first.as_slice(), 10, 10, 2).unwrap();
        got.read_more(&mut more.as_slice(), 10, 10).unwrap();
        assert_eq!((got.doc.onion, &got.doc.more.sound), (doc.onion, &doc.more.sound));
        assert_eq!(got.doc.more.camera.map(|m| (m.keys[0].at, m.pivot)), Some((1, [2.0, 2.0])));
        let t = &got.tracks[0];
        assert_eq!(t.keys.iter().map(|k| (k.mark, k.lit, k.name.as_deref())).collect::<Vec<_>>(), [(3, false, None), (0, true, None), (0, false, Some("Sprung \u{e4}"))]);
        let (m, live) = t.mask.as_ref().unwrap();
        assert_eq!((m.len(), *live, m[0].cel.unpack_mask(10, 10)), (2, 1, vec![9; 100]));
        assert_eq!(t.motion.as_ref().map(|m| m.keys[0].at), Some(3));
        for cut in 0..more.len() {
            let mut got = AnimData::read(&mut first.as_slice(), 10, 10, 2).unwrap();
            assert!(got.read_more(&mut &more[..cut], 10, 10).is_none() && got.tracks[0].mask.is_none(), "cut at {cut}");
        }
        // Damaged: a layer that is not there, a drawing outside the picture, a cut end.
        assert!(AnimData::read(&mut b.as_slice(), 10, 10, 1).is_none());
        assert!(AnimData::read(&mut b.as_slice(), 4, 10, 2).is_none());
        for cut in 0..b.len() {
            assert!(AnimData::read(&mut &b[..cut], 10, 10, 2).is_none(), "cut at {cut}");
        }
    }

    #[test]
    fn a_drawing_shows_until_the_next_one() {
        let t = track(&[2, 5, 6]);
        assert_eq!([0, 2, 4, 5, 6, 99].map(|f| t.index_at(f)), [0, 0, 0, 1, 2, 2]);
        assert_eq!([t.hold(0, 9), t.hold(1, 9), t.hold(2, 9), t.hold(2, 3)], [3, 1, 4, 1]);
    }

    #[test]
    fn new_drawings_find_their_place() {
        let c = || Arc::new(Cel::empty());
        let mut t = track(&[0]);
        assert_eq!(t.insert(0, c()), (1, 0));
        // Between two drawings: the later one makes room.
        assert_eq!(t.insert(0, c()), (1, 1));
        assert_eq!(at(&t), [0, 1, 2]);
        // On a held frame: right there.
        let mut t = track(&[0, 8]);
        assert_eq!(t.insert(4, c()), (4, 0));
        assert_eq!(at(&t), [0, 4, 8]);
    }

    #[test]
    fn delete_hold_and_move_keep_the_others_in_step() {
        let mut t = track(&[0, 3, 5]);
        assert_eq!(t.remove(0, 9), 3);
        assert_eq!(at(&t), [0, 2]);
        let mut t = track(&[0, 3, 5]);
        assert_eq!(t.set_hold(1, 4, 9), 2);
        assert_eq!(at(&t), [0, 3, 7]);
        assert_eq!(t.set_hold(1, 1, 9), -3);
        assert_eq!(at(&t), [0, 3, 4]);
        let mut t = track(&[0, 3, 5]);
        let ids: Vec<u32> = t.keys.iter().map(|k| k.id).collect();
        t.swap(0, 9);
        assert_eq!(at(&t), [0, 2, 5]);
        assert_eq!(t.keys[0].id, ids[1]);
        t.move_to(0, 7);
        assert_eq!(at(&t), [2, 5, 7]);
        assert_eq!(t.keys[2].id, ids[1]);
        // Onto another drawing: they trade places.
        t.move_to(0, 7);
        assert_eq!((t.keys[2].id, t.keys[0].id), (ids[0], ids[1]));
    }
}
