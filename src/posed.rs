//! Layers moved by keyframes. The graphics card draws the layer, its mask worked in, at the
//! place, turn and size the frame asks for into one texture as big as what can be seen of
//! it; the compositor takes that instead of the layer. The layer's own pixels stay as they
//! are painted, and nothing is kept for any other frame.

use crate::canvas::{Canvas, IRect, Op};
use crate::gpu::{self, Gpu, Tex, cflag};
use crate::motion::{Motion, Pose};

/// Why a moved layer takes no brush.
pub const MOVED: &str = "Keyframes move this layer here. Switch off Show motion in the timeline to paint on it";

/// What a layer looks like on the frame shown.
struct Posed {
    layer: u64,
    pose: Pose,
    pivot: [f32; 2],
    /// What it was made from: the layer's `rev`, whether its mask counted, and whether a
    /// filter showed what it would do.
    from: (u64, bool, bool),
    /// None while it is where it was painted.
    tex: Option<Tex>,
    org: [i32; 2],
    /// Another number for every new picture, for the layer's effects.
    serial: u64,
}

#[derive(Default)]
pub struct PosedSet {
    list: Vec<Posed>,
    /// Layers stand where they were painted, to paint on them.
    pub off: bool,
    /// A pose being tried out, not yet part of the timeline.
    pub trial: Option<(u64, Pose)>,
    count: u64,
}

impl PosedSet {
    fn of(&self, layer: u64) -> Option<&Posed> {
        self.list.iter().find(|p| p.layer == layer)
    }

    /// The layer's moved picture and its top left corner.
    pub(crate) fn picture(&self, layer: u64) -> Option<(&Tex, [i32; 2])> {
        self.of(layer).and_then(|p| p.tex.as_ref().map(|t| (t, p.org)))
    }

    pub(crate) fn opacity(&self, layer: u64) -> f32 {
        self.of(layer).map_or(1.0, |p| p.pose.opacity)
    }

    /// The document area the moved picture covers, and its number.
    pub(crate) fn area(&self, layer: u64) -> Option<(IRect, u64)> {
        self.of(layer).filter(|p| p.tex.is_some()).map(|p| (p.rect(), p.serial))
    }

    pub fn bytes(&self) -> u64 {
        self.list.iter().filter_map(|p| p.tex.as_ref()).map(|t| t.bytes()).sum()
    }
}

impl Posed {
    fn rect(&self) -> IRect {
        let (w, h) = self.tex.as_ref().map_or((0, 0), |t| (t.w as i32, t.h as i32));
        IRect::new(self.org[0], self.org[1], self.org[0] + w, self.org[1] + h)
    }
}

/// The box around a rectangle after it was moved, whole pixels.
fn moved_box(r: IRect, pose: &Pose, pivot: [f32; 2]) -> IRect {
    let c = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| pose.forward(pivot, [x as f32, y as f32]));
    let low = |k: usize| c.iter().map(|p| p[k]).fold(f32::MAX, f32::min).clamp(-1e6, 1e6);
    let high = |k: usize| c.iter().map(|p| p[k]).fold(f32::MIN, f32::max).clamp(-1e6, 1e6);
    // One more on each side for the soft edge, unless it only moved by whole pixels.
    let edge = |v: f32, by: i32| if v == v.round() { v as i32 } else { v.floor() as i32 + by };
    IRect::new(edge(low(0), 0) - 1, edge(low(1), 0) - 1, edge(high(0), 1) + 1, edge(high(1), 1) + 1)
}

impl Canvas {
    /// The keyframes of a layer, or of the camera (0).
    pub fn motion_of(&self, layer: u64) -> Option<&Motion> {
        match layer {
            0 => self.anim.as_deref()?.more.camera.as_ref(),
            _ => self.layers[self.index_of(layer)?].track.as_ref()?.motion.as_deref(),
        }
    }

    /// Where a layer or the camera is on the frame shown.
    pub fn pose_of(&self, layer: u64) -> Pose {
        let f = self.anim.as_ref().map_or(0, |a| a.frame);
        self.motion_of(layer).map_or(Pose::default(), |m| m.at(f as f32))
    }

    /// What a layer turns round: its keyframes say, or the middle of what is drawn, which is
    /// what one would expect. The camera turns round the middle of the picture.
    fn pivot_of(&self, layer: u64) -> [f32; 2] {
        if let Some(m) = self.motion_of(layer) {
            return m.pivot;
        }
        let f = self.anim.as_ref().map_or(0, |a| a.frame);
        let r = self.index_of(layer).and_then(|i| self.layers[i].track.as_ref()).map(|t| t.keys[t.index_at(f)].cel.rect);
        match r.filter(|r| !r.is_empty()) {
            Some(r) => [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5],
            None => [self.w as f32 * 0.5, self.h as f32 * 0.5],
        }
    }

    /// The pose of layer `i` on the frame shown, None without keyframes.
    pub fn pose_shown(&self, i: usize) -> Option<(Pose, [f32; 2])> {
        let l = self.layers.get(i)?;
        l.track.as_ref()?;
        let trial = self.posed.trial.filter(|t| t.0 == l.id).map(|t| t.1);
        let pose = trial.or_else(|| self.motion_of(l.id).map(|_| self.pose_of(l.id)))?;
        Some((pose, self.pivot_of(l.id)))
    }

    /// Whether keyframes show one of these layers somewhere else than it is painted.
    pub fn any_moved(&self, set: &[usize]) -> bool {
        !self.posed.off && set.iter().any(|&i| self.pose_shown(i).is_some_and(|(p, _)| !p.stays()))
    }

    /// Whether keyframes show the active layer somewhere else than it is painted.
    pub fn active_moved(&self) -> bool {
        !self.posed.off && self.pose_shown(self.active).is_some_and(|(p, _)| !p.stays())
    }

    /// Brings the moved layers in line with the frame shown. Runs before every composite.
    pub(crate) fn sync_posed(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        if self.posed.list.is_empty() && self.anim.is_none() {
            return;
        }
        let mut old = std::mem::take(&mut self.posed.list);
        for i in 0..self.layers.len() {
            let Some((pose, pivot)) = self.pose_shown(i).filter(|_| !self.posed.off && self.shows(i)) else { continue };
            let l = &self.layers[i];
            let (id, from) = (l.id, (l.rev, l.live_mask().is_some(), self.preview == Some(l.id) && self.before != Some(l.id)));
            let was = old.iter().position(|p| p.layer == id).map(|k| old.swap_remove(k));
            if let Some(p) = &was {
                if (p.pose, p.pivot, p.from) == (pose, pivot, from) && !from.2 {
                    self.posed.list.extend(was);
                    continue;
                }
            }
            // Effects reach further than the layer itself.
            let wide = l.style.is_some();
            let own = if from.2 { self.full() } else { IRect::new(l.origin[0], l.origin[1], l.origin[0] + l.tex.w as i32, l.origin[1] + l.tex.h as i32) };
            let area = |p: &Posed| if p.tex.is_some() { p.rect() } else { own };
            let gone = was.as_ref().map_or(own, area);
            let new = self.pose_layer(gpu, enc, i, pose, pivot, from, was);
            let now = area(&new);
            self.posed.list.push(new);
            if wide {
                self.mark_all_dirty();
            } else {
                self.mark_dirty(gone);
                self.mark_dirty(now);
            }
        }
        // Hidden, without keyframes any more, or shown as painted.
        for p in old {
            self.mark_dirty(p.rect());
            if let Some(i) = self.index_of(p.layer) {
                self.mark_all_dirty();
                if let Some(s) = &mut self.layers[i].style {
                    s.free();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pose_layer(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, i: usize, pose: Pose, pivot: [f32; 2], from: (u64, bool, bool), was: Option<Posed>) -> Posed {
        self.posed.count += 1;
        let l = &self.layers[i];
        let mut p = Posed { layer: l.id, pose, pivot, from, tex: None, org: [0, 0], serial: self.posed.count };
        if pose.stays() {
            return p;
        }
        // What a filter would make of the layer stands in for it.
        let (own_tex, origin) = match self.scratch.as_ref().filter(|_| from.2) {
            Some(s) => (s, [0, 0]),
            None => (&l.tex, l.origin),
        };
        let (w, h) = (own_tex.w, own_tex.h);
        let own = IRect::new(origin[0], origin[1], origin[0] + w as i32, origin[1] + h as i32);
        let mut to = moved_box(own, &pose, pivot).intersect(&self.full());
        if to.is_empty() {
            // Out of the picture: one see-through pixel.
            to = IRect::new(0, 0, 1, 1);
        }
        p.org = [to.x0, to.y0];
        // While playing the size hardly changes: the same texture again.
        let tex = match was.and_then(|p| p.tex).filter(|t| (t.w, t.h, t.format) == (to.w(), to.h(), self.depth.format())) {
            Some(t) => t,
            None => Tex::layer(&gpu.device, "moved layer", to.w(), to.h(), self.depth),
        };
        let masked = l.live_mask().map(|m| {
            let t = Tex::layer(&gpu.device, "masked layer", w, h, self.depth);
            let u = gpu::CompUniform {
                color: [0.0; 4],
                layer_opacity: 1.0,
                stroke_opacity: 0.0,
                mode: 0,
                flags: cflag::BAKE | cflag::LMASK,
                offset: origin,
                origin,
                clip_off: [0, 0],
                pad: [0, 0],
            };
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &gpu.white.view, &own_tex.view, None, Some(&m.view));
            let mut pass = gpu::load_pass(enc, &t.view, "masked layer");
            pass.set_pipeline(&gpu.pipes(self.depth).comp);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            t
        });
        let src = masked.as_ref().unwrap_or(own_tex);
        let (s, c) = pose.turn.to_radians().sin_cos();
        let mid = pose.forward(pivot, [(own.x0 + own.x1) as f32 * 0.5, (own.y0 + own.y1) as f32 * 0.5]);
        let center = [mid[0] - to.x0 as f32, mid[1] - to.y0 as f32];
        let mut u = gpu::XformUniform::affine([c / pose.w, -s / pose.h, s / pose.w, c / pose.h], center, [w as f32, h as f32], false);
        // Pixel art keeps its hard pixels.
        if self.sampling == crate::canvas::Sampling::Nearest {
            u.way = self.sampling as u32;
        }
        let off = gpu.arena.push(&u);
        let bind = gpu.pair_bind::<gpu::XformUniform>(&src.view, &src.view);
        let mut pass = gpu::load_pass(enc, &tex.view, "moved layer");
        pass.set_pipeline(&gpu.pipes(self.depth).xform);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
        drop(pass);
        p.tex = Some(tex);
        p
    }

    /// Changes the keyframes of a layer (0: the camera) as one undo step. The layer gets
    /// motion, and drawings, when it has none; an empty list takes the motion away.
    pub fn motion_edit(&mut self, gpu: &Gpu, layer: u64, label: &'static str, f: impl FnOnce(&mut Motion, u32)) -> Result<(), &'static str> {
        self.posed.trial = None;
        let Some(doc) = self.anim.as_deref().filter(|_| self.animated()) else { return Err(crate::anim::NOT_ANIMATED) };
        let (frame, pivot) = (doc.frame, self.pivot_of(layer));
        if layer == 0 {
            self.anim_doc_edit(label, |a| {
                let mut m = a.more.camera.take().unwrap_or_else(|| Motion { keys: Vec::new(), pivot });
                f(&mut m, frame);
                a.more.camera = Some(m).filter(|m| !m.keys.is_empty());
            });
            return Ok(());
        }
        let Some(i) = self.index_of(layer) else { return Ok(()) };
        self.anim_stash(gpu);
        let before = self.anim_state(|l| l.id == layer);
        let Some(t) = self.layers[i].track.as_mut() else { return Err(crate::anim::NOT_ANIMATED) };
        let old = t.motion.take();
        let mut m = old.as_deref().cloned().unwrap_or_else(|| Motion { keys: Vec::new(), pivot });
        f(&mut m, frame);
        t.motion = Some(Box::new(m)).filter(|m| !m.keys.is_empty());
        if t.motion != old {
            self.push_history(label, vec![Op::Anim(before)]);
        }
        Ok(())
    }

    /// Puts a keyframe with this pose on the frame shown.
    pub fn motion_set(&mut self, gpu: &Gpu, layer: u64, pose: Pose) -> Result<(), &'static str> {
        let Some(pose) = pose.sane() else { return Ok(()) };
        self.motion_edit(gpu, layer, "Keyframe", |m, f| {
            m.set(f, pose);
        })
    }

    /// Whether the camera is at the same place on two frames.
    pub fn same_view(&self, a: u32, b: u32) -> bool {
        self.motion_of(0).is_none_or(|m| m.at(a as f32) == m.at(b as f32))
    }

    /// The camera's pose on the frame shown.
    pub fn camera_shown(&self) -> Option<(Pose, [f32; 2])> {
        self.anim.as_deref().filter(|_| self.animated())?;
        let trial = self.posed.trial.filter(|t| t.0 == 0).map(|t| t.1);
        let pose = trial.or_else(|| self.motion_of(0).map(|_| self.pose_of(0)))?;
        Some((pose, self.pivot_of(0)))
    }

    /// Corners of what the camera sees, clockwise from the top left.
    pub fn camera_quad(&self) -> Option<[[f32; 2]; 4]> {
        let (p, pivot) = self.camera_shown()?;
        let (w, h) = (self.w as f32, self.h as f32);
        let view = Pose { w: 1.0 / p.w, h: 1.0 / p.h, ..p };
        Some([[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]].map(|c| view.forward(pivot, c)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_hold_the_moved_layer() {
        let r = IRect::new(10, 20, 30, 40);
        let b = moved_box(r, &Pose { x: 5.0, ..Default::default() }, [0.0; 2]);
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (14, 19, 36, 41));
        let b = moved_box(r, &Pose { turn: 45.0, ..Default::default() }, [20.0, 30.0]);
        // Half the diagonal of 20 x 20 is 14.1.
        assert!(b.x0 <= 5 && b.x1 >= 35 && b.x0 >= 3 && b.x1 <= 37, "{b:?}");
        let b = moved_box(r, &Pose { w: 100.0, h: 100.0, x: 100_000.0, ..Default::default() }, [0.0; 2]);
        assert!(b.x1 > 100_000);
    }
}
