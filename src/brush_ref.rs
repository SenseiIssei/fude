//! The stroke engine as it was in 0.3.1, word for word. The tests hold the engine of today
//! against it: a brush without dynamics must place the very same dabs, bit for bit.

use crate::brush::{AngleMode, Brush, Sample};
use crate::gpu::StampInstance;

pub struct StrokeEngine {
    prev: Option<Sample>,
    smooth: Option<Sample>,
    raw_last: Option<Sample>,
    to_next: f32,
    rng: u32,
    dir: f32,
    pub mirror_x: Option<f32>,
    pub mirror_y: Option<f32>,
    /// Pulled string stabiliser: length of the string in document pixels, 0 for off.
    /// The brush only moves when the pen is further away than that, and then is pulled
    /// along behind it, so small wobbles never reach the paper.
    pub string: f32,
    /// The brush end of the string.
    nozzle: Option<Sample>,
    /// Dual brush: the second tip's brush and its own run along the same line.
    second: Option<Box<(Brush, StrokeEngine)>>,
    /// The second tip's dabs since they were last taken.
    second_out: Vec<StampInstance>,
}

impl Default for StrokeEngine {
    fn default() -> Self {
        Self { prev: None, smooth: None, raw_last: None, to_next: 0.0, rng: 0x9e37_79b9, dir: 0.0, mirror_x: None, mirror_y: None, string: 0.0, nozzle: None, second: None, second_out: Vec::new() }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl StrokeEngine {
    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// The second tip's dabs of a dual brush, to be drained after every call.
    pub fn second_dabs(&mut self) -> &mut Vec<StampInstance> {
        &mut self.second_out
    }

    pub fn begin(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        self.second_out.clear();
        self.second = (b.dual.on && !b.smudge).then(|| {
            // Other random numbers than the first tip, or both would scatter alike.
            let e = StrokeEngine { rng: self.rng.rotate_left(13) ^ 0x5bd1_e995, mirror_x: self.mirror_x, mirror_y: self.mirror_y, ..Default::default() };
            Box::new((crate::dual::Dual::brush(b), e))
        });
        if let Some(d) = self.second.as_mut() {
            d.1.begin(s, &d.0, &mut self.second_out);
        }
        self.prev = Some(s);
        self.smooth = Some(s);
        self.raw_last = Some(s);
        self.nozzle = Some(s);
        self.to_next = 0.0;
        self.dir = 0.0;
        self.stamp(s, b, out);
        self.to_next = self.step(s.pressure, b);
    }

    fn smooth_factor(b: &Brush) -> f32 {
        1.0 - b.smoothing.clamp(0.0, 1.0).powf(0.7) * 0.93
    }

    /// Where the brush is pulled along by the string: None while the pen is still within
    /// the string's length of it.
    fn pull(&mut self, s: Sample) -> Option<Sample> {
        let Some(n) = self.nozzle.filter(|_| self.string > 0.0) else {
            self.nozzle = Some(s);
            return Some(s);
        };
        let (dx, dy) = (s.x - n.x, s.y - n.y);
        let d = dx.hypot(dy);
        if d <= self.string {
            return None;
        }
        let t = (d - self.string) / d;
        let moved = Sample { x: n.x + dx * t, y: n.y + dy * t, pressure: s.pressure, tilt: s.tilt, ..s };
        self.nozzle = Some(moved);
        Some(moved)
    }

    /// The brush and the pen end of the string while a stroke with a string is drawn.
    pub fn string_ends(&self) -> Option<([f32; 2], [f32; 2])> {
        let (n, p) = (self.nozzle?, self.raw_last?);
        (self.string > 0.0 && self.prev.is_some()).then_some(([n.x, n.y], [p.x, p.y]))
    }

    pub fn add(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        if let Some(d) = self.second.as_mut() {
            d.0.smoothing = b.smoothing;
            d.1.string = self.string;
            d.1.add(s, &d.0, &mut self.second_out);
        }
        self.raw_last = Some(s);
        let Some(s) = self.pull(s) else { return };
        let k = Self::smooth_factor(b);
        let sm = match self.smooth {
            Some(p) => Sample {
                x: lerp(p.x, s.x, k),
                y: lerp(p.y, s.y, k),
                pressure: lerp(p.pressure, s.pressure, (k * 1.5).min(1.0)),
                tilt: [lerp(p.tilt[0], s.tilt[0], k), lerp(p.tilt[1], s.tilt[1], k)],
                ..s
            },
            None => s,
        };
        self.smooth = Some(sm);
        self.segment(sm, b, out);
    }

    /// Lets the stabilised point catch up with the pen so the line ends where the pen left.
    pub fn end(&mut self, b: &Brush, out: &mut Vec<StampInstance>) {
        if let Some(mut d) = self.second.take() {
            d.1.string = self.string;
            d.1.end(&d.0, &mut self.second_out);
        }
        if let Some(raw) = self.raw_last {
            if b.smoothing > 0.0 || self.string > 0.0 {
                for _ in 0..60 {
                    let Some(p) = self.smooth else { break };
                    if (p.x - raw.x).abs() + (p.y - raw.y).abs() < 0.3 {
                        break;
                    }
                    let k = Self::smooth_factor(b).max(0.2);
                    let sm = Sample {
                        x: lerp(p.x, raw.x, k),
                        y: lerp(p.y, raw.y, k),
                        pressure: lerp(p.pressure, raw.pressure, k),
                        tilt: raw.tilt,
                        ..raw
                    };
                    self.smooth = Some(sm);
                    self.segment(sm, b, out);
                }
            }
        }
        self.prev = None;
        self.smooth = None;
        self.raw_last = None;
        self.nozzle = None;
    }

    fn step(&self, pressure: f32, b: &Brush) -> f32 {
        let d = Self::radius(pressure, b) * 2.0;
        (d * b.spacing).max(0.35)
    }

    fn radius(pressure: f32, b: &Brush) -> f32 {
        let f = 1.0 - b.size_pressure * (1.0 - pressure);
        (b.size * 0.5 * f).max(0.25)
    }

    fn segment(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        let Some(a) = self.prev else {
            self.prev = Some(s);
            return;
        };
        let dx = s.x - a.x;
        let dy = s.y - a.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-4 {
            self.prev = Some(Sample { pressure: s.pressure, ..a });
            return;
        }
        self.dir = dy.atan2(dx);
        let mut guard = 0;
        while self.to_next <= len && guard < 20000 {
            guard += 1;
            let t = self.to_next / len;
            let p = Sample {
                x: a.x + dx * t,
                y: a.y + dy * t,
                pressure: lerp(a.pressure, s.pressure, t),
                tilt: [lerp(a.tilt[0], s.tilt[0], t), lerp(a.tilt[1], s.tilt[1], t)],
                ..s
            };
            self.stamp(p, b, out);
            self.to_next += self.step(p.pressure, b);
        }
        self.to_next -= len;
        self.prev = Some(s);
    }

    fn stamp(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        let mut radius = Self::radius(s.pressure, b);
        if b.size_jitter > 0.0 {
            radius *= 1.0 - b.size_jitter * self.rand();
        }
        let flow = b.flow * (1.0 - b.flow_pressure * (1.0 - s.pressure));
        let mut angle = b.angle.to_radians();
        match b.angle_mode {
            AngleMode::Fixed => {}
            AngleMode::Direction => angle += self.dir,
            AngleMode::Tilt => {
                if s.tilt[0].abs() + s.tilt[1].abs() > 2.0 {
                    angle += s.tilt[1].atan2(s.tilt[0]);
                }
            }
        }
        if b.angle_jitter > 0.0 {
            angle += (self.rand() - 0.5) * std::f32::consts::TAU * b.angle_jitter;
        }
        let (mut x, mut y) = (s.x, s.y);
        if b.scatter > 0.0 {
            let r = self.rand().sqrt() * b.scatter * radius * 2.0;
            let a = self.rand() * std::f32::consts::TAU;
            x += r * a.cos();
            y += r * a.sin();
        }
        let base = StampInstance {
            pos: [x, y],
            radius,
            angle,
            roundness: b.roundness.clamp(0.05, 1.0),
            hardness: b.hardness.clamp(0.0, 1.0),
            flow: flow.clamp(0.0, 1.0),
            opacity: (1.0 - b.opacity_pressure * (1.0 - s.pressure)).clamp(0.0, 1.0),
            seed: self.rand(),
        };
        out.push(base);
        if let Some(ax) = self.mirror_x {
            out.push(StampInstance { pos: [2.0 * ax - x, y], angle: std::f32::consts::PI - angle, ..base });
        }
        if let Some(ay) = self.mirror_y {
            out.push(StampInstance { pos: [x, 2.0 * ay - y], angle: -angle, ..base });
            if let Some(ax) = self.mirror_x {
                out.push(StampInstance { pos: [2.0 * ax - x, 2.0 * ay - y], angle: angle + std::f32::consts::PI, ..base });
            }
        }
    }
}
