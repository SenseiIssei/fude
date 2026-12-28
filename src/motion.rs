//! Motion with keyframes: where a layer or the camera is on some frames, and how it gets
//! from one to the next. Only these numbers are stored, never the pictures in between.

use crate::anim::{MAX_FRAMES, new_key};
use crate::keylist::Timed;
use crate::pack::take_u32;

/// Place, turn, size and opacity at one moment.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    /// In document pixels, from where it was painted.
    pub x: f32,
    pub y: f32,
    /// Degrees, clockwise. More than a full turn turns more than once.
    pub turn: f32,
    /// How many times as wide and as high; negative mirrors. The camera's zoom.
    pub w: f32,
    pub h: f32,
    /// 0 to 1.
    pub opacity: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, turn: 0.0, w: 1.0, h: 1.0, opacity: 1.0 }
    }
}

/// Farthest a pose goes, in pixels, degrees and times the size.
const FAR: f32 = 100_000.0;
const MOST: f32 = 100.0;

impl Pose {
    fn list(&self) -> [f32; 6] {
        [self.x, self.y, self.turn, self.w, self.h, self.opacity]
    }

    fn of([x, y, turn, w, h, opacity]: [f32; 6]) -> Self {
        Self { x, y, turn, w, h, opacity }
    }

    fn mix(&self, to: &Pose, t: f32) -> Pose {
        let (a, b) = (self.list(), to.list());
        // Exactly the keyframe's numbers at both ends. Only the opacity has an end.
        let mut v: [f32; 6] = std::array::from_fn(|i| if a[i] == b[i] { a[i] } else { a[i] * (1.0 - t) + b[i] * t });
        v[5] = v[5].clamp(0.0, 1.0);
        Pose::of(v)
    }

    /// Leaves the picture as it was painted, apart from the opacity.
    pub fn stays(&self) -> bool {
        Pose { opacity: 1.0, ..*self } == Pose::default()
    }

    /// Within what the program works with; None for numbers that are none.
    pub fn sane(self) -> Option<Pose> {
        let v = self.list();
        v.iter().all(|v| v.is_finite()).then(|| {
            // Nothing can have no size at all, or there would be no way back.
            let size = |v: f32| if v < 0.0 { v.clamp(-MOST, -0.001) } else { v.clamp(0.001, MOST) };
            Pose { x: self.x.clamp(-FAR, FAR), y: self.y.clamp(-FAR, FAR), turn: self.turn.clamp(-FAR, FAR), w: size(self.w), h: size(self.h), opacity: self.opacity.clamp(0.0, 1.0) }
        })
    }

    /// Where a document point goes, turning and growing round `pivot`.
    pub fn forward(&self, pivot: [f32; 2], p: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.turn.to_radians().sin_cos();
        let (x, y) = ((p[0] - pivot[0]) * self.w, (p[1] - pivot[1]) * self.h);
        [pivot[0] + self.x + x * c - y * s, pivot[1] + self.y + x * s + y * c]
    }

    /// The way back.
    #[cfg(test)]
    pub fn back(&self, pivot: [f32; 2], p: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.turn.to_radians().sin_cos();
        let (x, y) = (p[0] - pivot[0] - self.x, p[1] - pivot[1] - self.y);
        [pivot[0] + (x * c + y * s) / self.w, pivot[1] + (y * c - x * s) / self.h]
    }
}

/// How the way to the next keyframe is spread over time.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Ease {
    #[default]
    Linear,
    /// Stays until the next keyframe, then jumps.
    Hold,
    /// The two middle points of a curve from 0, 0 to 1, 1: time across, way up.
    Curve([f32; 4]),
}

impl Ease {
    pub const SMOOTH: Ease = Ease::Curve([0.42, 0.0, 0.58, 1.0]);
    pub const PRESETS: [(&'static str, Ease); 7] = [
        ("Even", Ease::Linear),
        ("Smooth", Ease::SMOOTH),
        ("Slow start", Ease::Curve([0.42, 0.0, 1.0, 1.0])),
        ("Slow end", Ease::Curve([0.0, 0.0, 0.58, 1.0])),
        ("Swing back", Ease::Curve([0.36, -0.4, 0.66, 1.0])),
        ("Overshoot", Ease::Curve([0.34, 1.56, 0.64, 1.0])),
        ("Jump", Ease::Hold),
    ];

    /// The middle points of the curve, for the editor.
    pub fn points(self) -> [f32; 4] {
        match self {
            Ease::Curve(p) => p,
            _ => [1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0],
        }
    }

    /// How much of the way is done after the part `t` of the time.
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let Ease::Curve([x1, y1, x2, y2]) = self else {
            return if self == Ease::Hold && t < 1.0 { 0.0 } else { t };
        };
        if t == 0.0 || t == 1.0 {
            return t;
        }
        let on = |a: f32, b: f32, s: f32| {
            let r = 1.0 - s;
            3.0 * a * s * r * r + 3.0 * b * s * s * r + s * s * s
        };
        // Time only runs forward along the curve, so halving always finds the place.
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let m = (lo + hi) * 0.5;
            if on(x1, x2, m) < t { lo = m } else { hi = m }
        }
        on(y1, y2, (lo + hi) * 0.5)
    }

    fn sane(self) -> Option<Ease> {
        let Ease::Curve(p) = self else { return Some(self) };
        p.iter().all(|v| v.is_finite()).then(|| Ease::Curve([p[0].clamp(0.0, 1.0), p[1].clamp(-2.0, 3.0), p[2].clamp(0.0, 1.0), p[3].clamp(-2.0, 3.0)]))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct PoseKey {
    pub id: u32,
    pub at: u32,
    pub pose: Pose,
    pub ease: Ease,
}

impl PoseKey {
    pub fn new(at: u32, pose: Pose, ease: Ease) -> Self {
        Self { id: new_key(), at, pose, ease }
    }
}

impl Timed for PoseKey {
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
        Self::new(at, self.pose, self.ease)
    }
}

/// The keyframes of a layer or the camera, in time order; never empty.
#[derive(Clone, PartialEq, Debug)]
pub struct Motion {
    pub keys: Vec<PoseKey>,
    /// Turns and grows round this document point.
    pub pivot: [f32; 2],
}

impl Motion {
    #[cfg(test)]
    pub fn new(at: u32, pivot: [f32; 2]) -> Self {
        Self { keys: vec![PoseKey::new(at, Pose::default(), Ease::SMOOTH)], pivot }
    }

    /// The keyframe that rules frame `f`: the last one up to it, or the first.
    pub fn index_at(&self, f: u32) -> usize {
        self.keys.partition_point(|k| k.at <= f).saturating_sub(1)
    }

    /// The pose at a moment, given in frames.
    pub fn at(&self, f: f32) -> Pose {
        let i = self.keys.partition_point(|k| k.at as f32 <= f);
        let (Some(a), Some(b)) = (i.checked_sub(1).and_then(|i| self.keys.get(i)), self.keys.get(i)) else {
            return self.keys.get(i.min(self.keys.len().saturating_sub(1))).map_or(Pose::default(), |k| k.pose);
        };
        let t = a.ease.at((f - a.at as f32) / (b.at - a.at) as f32);
        a.pose.mix(&b.pose, t)
    }

    /// Changes the pose on frame `f`, making a keyframe there when there is none. A new one
    /// takes over the curve it splits. Returns its id.
    pub fn set(&mut self, f: u32, pose: Pose) -> u32 {
        if let Some(k) = self.keys.iter_mut().find(|k| k.at == f) {
            k.pose = pose;
            return k.id;
        }
        let i = self.keys.partition_point(|k| k.at < f);
        let ease = i.checked_sub(1).map_or(Ease::SMOOTH, |i| self.keys[i].ease);
        let k = PoseKey::new(f, pose, ease);
        let id = k.id;
        self.keys.insert(i, k);
        id
    }

    /// The picture got another size: everything `by` times as large, or the same moved by
    /// `off` on a larger or smaller canvas.
    pub fn resized(&mut self, by: [f32; 2], off: Option<[f32; 2]>) {
        let (by, off) = if off.is_some() { ([1.0; 2], off.unwrap_or_default()) } else { (by, [0.0; 2]) };
        for k in &mut self.keys {
            (k.pose.x, k.pose.y) = (k.pose.x * by[0], k.pose.y * by[1]);
        }
        self.pivot = [self.pivot[0] * by[0] + off[0], self.pivot[1] * by[1] + off[1]];
    }

    /// The picture was turned, scaled or pulled straight; `to` says where a point goes now.
    pub fn mapped(&mut self, to: &dyn Fn([f32; 2]) -> [f32; 2]) {
        let old = self.pivot;
        self.pivot = to(old);
        for p in self.keys.iter_mut().map(|k| &mut k.pose) {
            let at = to([old[0] + p.x, old[1] + p.y]);
            (p.x, p.y) = (at[0] - self.pivot[0], at[1] - self.pivot[1]);
        }
    }

    /// The picture, `w` x `h` before, was turned by `how` quarters or mirrored left to right
    /// (4) or top to bottom (5).
    pub fn turned(&mut self, how: u32, w: f32, h: f32) {
        let [x, y] = self.pivot;
        self.pivot = match how {
            1 => [h - y, x],
            2 => [w - x, h - y],
            3 => [y, w - x],
            4 => [w - x, y],
            _ => [x, h - y],
        };
        for p in self.keys.iter_mut().map(|k| &mut k.pose) {
            (p.x, p.y) = match how {
                1 => (-p.y, p.x),
                2 => (-p.x, -p.y),
                3 => (p.y, -p.x),
                4 => (-p.x, p.y),
                _ => (p.x, -p.y),
            };
            if matches!(how, 1 | 3) {
                std::mem::swap(&mut p.w, &mut p.h);
            } else if how > 3 {
                p.turn = -p.turn;
            }
        }
    }

    /// Turns round another point without anything moving at the keyframes' own numbers.
    pub fn round(&mut self, pivot: [f32; 2]) {
        for p in self.keys.iter_mut().map(|k| &mut k.pose) {
            let at = p.forward(self.pivot, pivot);
            (p.x, p.y) = (at[0] - pivot[0], at[1] - pivot[1]);
        }
        self.pivot = pivot;
    }

    pub fn bytes(&self) -> u64 {
        (self.keys.len() * std::mem::size_of::<PoseKey>()) as u64
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let mut n = |v: u32| out.extend_from_slice(&v.to_le_bytes());
        n(self.pivot[0].to_bits());
        n(self.pivot[1].to_bits());
        n(self.keys.len() as u32);
        for k in &self.keys {
            n(k.at);
            k.pose.list().iter().for_each(|v| n(v.to_bits()));
            n(match k.ease {
                Ease::Linear => 0,
                Ease::Hold => 1,
                Ease::Curve(_) => 2,
            });
            if let Ease::Curve(p) = k.ease {
                p.iter().for_each(|v| n(v.to_bits()));
            }
        }
    }

    /// None when it is damaged.
    pub fn read(b: &mut &[u8]) -> Option<Self> {
        let mut f = || Some(f32::from_bits(take_u32(b)?));
        let pivot = [f()?, f()?];
        if !pivot.iter().all(|v| v.abs() <= FAR) {
            return None;
        }
        let n = take_u32(b)?;
        if n == 0 || n > MAX_FRAMES + 1 {
            return None;
        }
        let mut keys: Vec<PoseKey> = Vec::new();
        for _ in 0..n {
            let at = take_u32(b)?;
            if at > MAX_FRAMES || keys.last().is_some_and(|k| k.at >= at) {
                return None;
            }
            let mut v = [0.0; 6];
            for v in &mut v {
                *v = f32::from_bits(take_u32(b)?);
            }
            let ease = match take_u32(b)? {
                0 => Ease::Linear,
                1 => Ease::Hold,
                2 => {
                    let mut p = [0.0; 4];
                    for v in &mut p {
                        *v = f32::from_bits(take_u32(b)?);
                    }
                    Ease::Curve(p)
                }
                _ => return None,
            };
            keys.push(PoseKey::new(at, Pose::of(v).sane()?, ease.sane()?));
        }
        Some(Self { keys, pivot })
    }
}

/// The part of the picture a camera sees: every pixel of the `w` x `h` result looks up
/// where it comes from. Premultiplied RGBA; outside the picture it is see-through.
pub fn film(px: &[u8], from: [u32; 2], pose: &Pose, pivot: [f32; 2], w: u32, h: u32) -> Vec<u8> {
    let (fw, fh) = (from[0] as i32, from[1] as i32);
    // Result pixels to document points: the whole result is the picture as large as the
    // document, then the camera's place, turn and zoom on top.
    let kx = from[0] as f32 / w.max(1) as f32;
    let ky = from[1] as f32 / h.max(1) as f32;
    let view = Pose { w: 1.0 / pose.w, h: 1.0 / pose.h, opacity: 1.0, ..*pose };
    let at = |x: f32, y: f32| view.forward(pivot, [x * kx, y * ky]);
    let (o, ex, ey) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
    let (dx, dy) = ([ex[0] - o[0], ex[1] - o[1]], [ey[0] - o[0], ey[1] - o[1]]);
    // From far away one pixel covers many: look at several places in it.
    let wide = dx[0].hypot(dx[1]).max(dy[0].hypot(dy[1]));
    let n = (wide.ceil() as i32).clamp(1, 8);
    let one = |x: i32, y: i32| -> [f32; 4] {
        if x < 0 || y < 0 || x >= fw || y >= fh {
            return [0.0; 4];
        }
        let i = (y as usize * fw as usize + x as usize) * 4;
        std::array::from_fn(|k| px[i + k] as f32)
    };
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let step = 1.0 / n as f32;
    for (y, row) in out.chunks_exact_mut(w.max(1) as usize * 4).enumerate() {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let mut sum = [0f32; 4];
            for j in 0..n {
                for i in 0..n {
                    let (u, v) = (x as f32 + (i as f32 + 0.5) * step, y as f32 + (j as f32 + 0.5) * step);
                    let (sx, sy) = (o[0] + dx[0] * u + dy[0] * v - 0.5, o[1] + dx[1] * u + dy[1] * v - 0.5);
                    let (x0, y0) = (sx.floor(), sy.floor());
                    let (tx, ty) = (sx - x0, sy - y0);
                    let (x0, y0) = (x0 as i32, y0 as i32);
                    for (cx, cy, k) in [(x0, y0, (1.0 - tx) * (1.0 - ty)), (x0 + 1, y0, tx * (1.0 - ty)), (x0, y0 + 1, (1.0 - tx) * ty), (x0 + 1, y0 + 1, tx * ty)] {
                        // Half of the samples of an unturned camera weigh nothing.
                        if k > 0.0 {
                            let c = one(cx, cy);
                            for m in 0..4 {
                                sum[m] += c[m] * k;
                            }
                        }
                    }
                }
            }
            for k in 0..4 {
                p[k] = (sum[k] / (n * n) as f32 + 0.5) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A point of the drawing ends up where the turned picture has it.
    #[test]
    fn motion_follows_the_picture() {
        let pose = Pose { x: 7.0, y: -3.0, turn: 30.0, w: 2.0, h: 0.5, opacity: 1.0 };
        let m = Motion { keys: vec![PoseKey::new(0, pose, Ease::Linear)], pivot: [20.0, 10.0] };
        let (w, h) = (100.0f32, 60.0f32);
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
        for how in 1..=5 {
            let go = |[x, y]: [f32; 2]| match how {
                1 => [h - y, x],
                2 => [w - x, h - y],
                3 => [y, w - x],
                4 => [w - x, y],
                _ => [x, h - y],
            };
            let mut t = m.clone();
            t.turned(how, w, h);
            for p in [[0.0, 0.0], [33.0, 12.0]] {
                let (a, b) = (go(pose.forward(m.pivot, p)), t.keys[0].pose.forward(t.pivot, go(p)));
                assert!(near(a, b), "{how}: {a:?} {b:?}");
            }
        }
        let mut t = m.clone();
        t.resized([1.0, 1.0], Some([5.0, 6.0]));
        assert!(near(t.keys[0].pose.forward(t.pivot, [8.0, 8.0]), pose.forward(m.pivot, [3.0, 2.0]).map(|v| v).iter().zip([5.0, 6.0]).map(|(a, b)| a + b).collect::<Vec<_>>().try_into().unwrap()));
        let mut t = m.clone();
        t.round([50.0, 50.0]);
        assert!(near(t.keys[0].pose.forward(t.pivot, [3.0, 2.0]), pose.forward(m.pivot, [3.0, 2.0])));
    }

    #[test]
    fn curves_start_and_end_on_the_keys() {
        for (name, e) in Ease::PRESETS {
            assert_eq!((e.at(0.0), e.at(1.0)), (0.0, 1.0), "{name}");
        }
        assert_eq!(Ease::Linear.at(0.25), 0.25);
        assert_eq!(Ease::Hold.at(0.99), 0.0);
        // Known values of the same curves in browsers (cubic-bezier).
        assert!((Ease::SMOOTH.at(0.25) - 0.1292).abs() < 1e-3, "{}", Ease::SMOOTH.at(0.25));
        assert!((Ease::SMOOTH.at(0.5) - 0.5).abs() < 1e-4);
        assert!(Ease::PRESETS[5].1.at(0.6) > 1.0 && Ease::PRESETS[4].1.at(0.2) < 0.0);
    }

    #[test]
    fn poses_between_the_keys() {
        let mut m = Motion::new(2, [50.0, 40.0]);
        m.set(6, Pose { x: 40.0, turn: 90.0, w: 3.0, opacity: 0.0, ..Default::default() });
        m.keys[0].ease = Ease::Linear;
        assert_eq!(m.at(0.0), Pose::default());
        assert_eq!(m.at(4.0), Pose { x: 20.0, turn: 45.0, w: 2.0, opacity: 0.5, ..Default::default() });
        assert_eq!(m.at(3.5).x, 15.0);
        assert_eq!(m.at(99.0), m.keys[1].pose);
        // A keyframe in the middle takes over the curve and changes nothing by itself.
        let p = m.at(4.0);
        m.set(4, p);
        assert_eq!((m.keys.len(), m.keys[1].ease, m.at(5.0).x), (3, Ease::Linear, 30.0));
        m.set(4, Pose::default());
        assert_eq!((m.keys.len(), m.at(4.0)), (3, Pose::default()));
    }

    #[test]
    fn there_and_back() {
        let p = Pose { x: 12.0, y: -7.0, turn: 33.0, w: 1.5, h: -0.5, opacity: 1.0 };
        let q = p.forward([10.0, 20.0], [31.0, 4.0]);
        let r = p.back([10.0, 20.0], q);
        assert!((r[0] - 31.0).abs() < 1e-3 && (r[1] - 4.0).abs() < 1e-3);
        // A quarter turn is clockwise on screen: right goes down.
        let q = Pose { turn: 90.0, ..Default::default() }.forward([0.0; 2], [5.0, 0.0]);
        assert!(q[0].abs() < 1e-3 && (q[1] - 5.0).abs() < 1e-3);
        assert_eq!(Pose { w: 0.0, x: f32::MAX, ..Default::default() }.sane().map(|p| (p.w, p.x)), Some((0.001, FAR)));
        assert!(Pose { y: f32::NAN, ..Default::default() }.sane().is_none());
    }

    #[test]
    fn files_keep_motion() {
        let mut m = Motion::new(0, [1.5, 2.0]);
        m.set(5, Pose { x: 3.25, y: -1.0, turn: 720.0, w: 2.0, h: 0.5, opacity: 0.25 });
        m.set(9, Pose::default());
        m.keys[1].ease = Ease::Hold;
        m.keys[2].ease = Ease::Linear;
        let mut b = Vec::new();
        m.write(&mut b);
        let back = Motion::read(&mut b.as_slice()).unwrap();
        let plain = |m: &Motion| m.keys.iter().map(|k| (k.at, k.pose, k.ease)).collect::<Vec<_>>();
        assert_eq!((back.pivot, plain(&back)), (m.pivot, plain(&m)));
        for cut in 0..b.len() {
            assert!(Motion::read(&mut &b[..cut]).is_none());
        }
    }

    #[test]
    fn the_camera_sees_its_part() {
        // Left half red, right half blue, 8 x 4.
        let px: Vec<u8> = (0..32).flat_map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let see = |p: Pose, w, h| film(&px, [8, 4], &p, [4.0, 2.0], w, h);
        assert_eq!(see(Pose::default(), 8, 4), px);
        // Two pixels to the right: the border comes two pixels earlier, nothing at the end.
        let s = see(Pose { x: 2.0, ..Default::default() }, 8, 4);
        assert_eq!((&s[4..8], &s[8..12], &s[24..28]), (&[255, 0, 0, 255][..], &[0, 0, 255, 255][..], &[0; 4][..]));
        // Twice as near, looking at the blue half only.
        let s = see(Pose { x: 2.0, w: 2.0, h: 2.0, ..Default::default() }, 8, 4);
        assert!(s.chunks_exact(4).skip(2).step_by(8).all(|p| p == [0, 0, 255, 255]), "{s:?}");
        // From far away both halves are there in the middle, small.
        let s = see(Pose { w: 0.5, h: 0.5, ..Default::default() }, 8, 4);
        assert_eq!((s[(8 + 1) * 4 + 3], &s[(8 + 2) * 4..(8 + 3) * 4], &s[(8 + 5) * 4..(8 + 6) * 4]), (0, &[255, 0, 0, 255][..], &[0, 0, 255, 255][..]));
    }
}
