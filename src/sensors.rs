//! Brush dynamics: what the pen, the stroke and chance do to each dab. A brush has a list
//! of links, each one "this setting follows that sensor", with a curve of its own. Links
//! on the same setting multiply (or add up, for angle and colour). A brush without links
//! never comes here.

use crate::brush::Sample;

/// What a link changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Param {
    Size,
    Opacity,
    Flow,
    Angle,
    Roundness,
    Scatter,
    Hardness,
    Hue,
    Saturation,
    Brightness,
    /// Towards the background colour.
    Mix,
    FlipX,
    FlipY,
}

/// What it follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sensor {
    Pressure,
    /// 0 upright, 1 leaning 60 degrees or more.
    Tilt,
    TiltDir,
    Speed,
    Direction,
    /// The pen turned around its own axis, on pens that report it.
    Rotation,
    /// Way along the stroke in pixels.
    Distance,
    /// Dabs since the start.
    Fade,
    /// Seconds since the start.
    Time,
    RandomDab,
    RandomStroke,
}

impl Param {
    pub const ALL: [(Param, &'static str, &'static str); 13] = [
        (Param::Size, "size", "Size"),
        (Param::Opacity, "opacity", "Opacity"),
        (Param::Flow, "flow", "Flow"),
        (Param::Angle, "angle", "Angle"),
        (Param::Roundness, "roundness", "Roundness"),
        (Param::Scatter, "scatter", "Scatter"),
        (Param::Hardness, "hardness", "Hardness"),
        (Param::Hue, "hue", "Hue"),
        (Param::Saturation, "sat", "Saturation"),
        (Param::Brightness, "val", "Brightness"),
        (Param::Mix, "mix", "Background colour"),
        (Param::FlipX, "flipx", "Flip sideways"),
        (Param::FlipY, "flipy", "Flip upside down"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|p| p.0 == self).map_or("", |p| p.2)
    }
    fn key(self) -> &'static str {
        Self::ALL.iter().find(|p| p.0 == self).map_or("", |p| p.1)
    }
    pub fn colour(self) -> bool {
        matches!(self, Param::Hue | Param::Saturation | Param::Brightness | Param::Mix)
    }
    /// Settings a link moves both ways, so its strength can be negative.
    pub fn signed(self) -> bool {
        matches!(self, Param::Angle | Param::Hue | Param::Saturation | Param::Brightness)
    }
}

impl Sensor {
    pub const ALL: [(Sensor, &'static str, &'static str); 11] = [
        (Sensor::Pressure, "pressure", "Pressure"),
        (Sensor::Tilt, "tilt", "Tilt"),
        (Sensor::TiltDir, "tiltdir", "Tilt direction"),
        (Sensor::Speed, "speed", "Speed"),
        (Sensor::Direction, "direction", "Stroke direction"),
        (Sensor::Rotation, "rotation", "Pen rotation"),
        (Sensor::Distance, "distance", "Distance"),
        (Sensor::Fade, "fade", "Fade (dabs)"),
        (Sensor::Time, "time", "Time"),
        (Sensor::RandomDab, "dab", "Random per dab"),
        (Sensor::RandomStroke, "stroke", "Random per stroke"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|p| p.0 == self).map_or("", |p| p.2)
    }
    fn key(self) -> &'static str {
        Self::ALL.iter().find(|p| p.0 == self).map_or("", |p| p.1)
    }
    pub fn random(self) -> bool {
        matches!(self, Sensor::RandomDab | Sensor::RandomStroke)
    }
    /// The range of the sensor's length setting, where it has one, and its unit.
    pub fn span(self) -> Option<(f32, f32, &'static str)> {
        match self {
            Sensor::Speed => Some((50.0, 10000.0, " pt/s")),
            Sensor::Distance => Some((1.0, 20000.0, " px")),
            Sensor::Fade => Some((1.0, 9999.0, " dabs")),
            Sensor::Time => Some((0.05, 60.0, " s")),
            _ => None,
        }
    }
    pub fn default_span(self) -> f32 {
        match self {
            Sensor::Speed => 1500.0,
            Sensor::Distance => 500.0,
            Sensor::Fade => 100.0,
            _ => 1.0,
        }
    }
    /// Sensors that go on past their length can start over instead of staying at the end.
    pub fn repeats(self) -> bool {
        matches!(self, Sensor::Distance | Sensor::Fade | Sensor::Time)
    }
}

/// A response curve through points, smooth in between (a natural cubic spline, as Krita
/// draws them), always inside 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve(pub Vec<[f32; 2]>);

/// More points than anyone sets; keeps damaged files small.
pub const MAX_POINTS: usize = 16;
const LUT: usize = 129;

impl Default for Curve {
    fn default() -> Self {
        Curve(vec![[0.0, 0.0], [1.0, 1.0]])
    }
}

impl Curve {
    pub fn falling() -> Self {
        Curve(vec![[0.0, 1.0], [1.0, 0.0]])
    }

    pub fn flipped(&self) -> Self {
        Curve(self.0.iter().map(|p| [p[0], 1.0 - p[1]]).collect())
    }

    /// Points in order, inside the square, at least two and none on top of another.
    pub fn tidy(mut self) -> Self {
        self.0.retain(|p| p[0].is_finite() && p[1].is_finite());
        self.0.iter_mut().for_each(|p| *p = [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)]);
        self.0.sort_by(|a, b| a[0].total_cmp(&b[0]));
        self.0.dedup_by(|b, a| b[0] - a[0] < 1e-3);
        self.0.truncate(MAX_POINTS);
        match self.0.len() {
            0 => Self::default(),
            1 => Curve(vec![[0.0, self.0[0][1]], [1.0, self.0[0][1]]]),
            _ => self,
        }
    }

    fn linear(&self) -> bool {
        self.0 == [[0.0, 0.0], [1.0, 1.0]]
    }

    /// The curve at evenly spaced places.
    pub fn table(&self) -> Vec<f32> {
        let p = &self.0;
        let n = p.len();
        if n < 2 {
            return vec![p.first().map_or(0.0, |p| p[1]); LUT];
        }
        // Second derivatives of the natural spline.
        let (mut m, mut u) = (vec![0.0f32; n], vec![0.0f32; n]);
        for i in 1..n - 1 {
            let (h0, h1) = (p[i][0] - p[i - 1][0], p[i + 1][0] - p[i][0]);
            let s = h0 / (h0 + h1);
            let q = s * m[i - 1] + 2.0;
            m[i] = (s - 1.0) / q;
            let d = (p[i + 1][1] - p[i][1]) / h1 - (p[i][1] - p[i - 1][1]) / h0;
            u[i] = (6.0 * d / (h0 + h1) - s * u[i - 1]) / q;
        }
        for i in (1..n - 1).rev() {
            m[i] = m[i] * m[i + 1] + u[i];
        }
        let mut k = 0;
        (0..LUT)
            .map(|i| {
                let x = i as f32 / (LUT - 1) as f32;
                if x <= p[0][0] {
                    return p[0][1];
                }
                if x >= p[n - 1][0] {
                    return p[n - 1][1];
                }
                while x > p[k + 1][0] {
                    k += 1;
                }
                let h = p[k + 1][0] - p[k][0];
                let (a, b) = ((p[k + 1][0] - x) / h, (x - p[k][0]) / h);
                let y = a * p[k][1] + b * p[k + 1][1] + ((a * a * a - a) * m[k] + (b * b * b - b) * m[k + 1]) * h * h / 6.0;
                y.clamp(0.0, 1.0)
            })
            .collect()
    }

    fn write(&self) -> String {
        self.0.iter().map(|p| format!("{}/{}", p[0], p[1])).collect::<Vec<_>>().join(":")
    }

    fn read(s: &str) -> Self {
        Curve(s.split(':').take(MAX_POINTS).filter_map(|p| p.split_once('/')).filter_map(|(x, y)| Some([x.parse().ok()?, y.parse().ok()?])).collect()).tidy()
    }
}

/// Reads a baked curve between its places.
fn at(t: &[f32], x: f32) -> f32 {
    let f = x.clamp(0.0, 1.0) * (LUT - 1) as f32;
    let i = (f as usize).min(LUT - 2);
    t[i] + (t[i + 1] - t[i]) * (f - i as f32)
}

/// One setting that follows one sensor.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub param: Param,
    pub sensor: Sensor,
    /// 0 leaves the setting alone. For sizes and strengths 1 lets the sensor take it down
    /// to nothing; for the angle 1 is a whole turn, for the hue the whole wheel.
    pub amount: f32,
    pub span: f32,
    pub repeat: bool,
    pub curve: Curve,
}

impl Link {
    pub fn new(param: Param, sensor: Sensor, amount: f32) -> Self {
        Self { param, sensor, amount, span: sensor.default_span(), repeat: false, curve: Curve::default() }
    }

    pub fn falling(self) -> Self {
        Self { curve: Curve::falling(), ..self }
    }

    pub fn over(self, span: f32) -> Self {
        Self { span, ..self }
    }

    pub fn curve(self, pts: &[[f32; 2]]) -> Self {
        Self { curve: Curve(pts.to_vec()).tidy(), ..self }
    }

    fn write(&self) -> String {
        format!("{},{},{},{},{},{}", self.param.key(), self.sensor.key(), self.amount, self.span, self.repeat as u8, self.curve.write())
    }

    fn read(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split(',').collect();
        let &[param, sensor, amount, span, repeat, curve] = &p[..] else { return None };
        let param = Param::ALL.iter().find(|k| k.1 == param)?.0;
        let sensor = Sensor::ALL.iter().find(|k| k.1 == sensor)?.0;
        let num = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite());
        let (lo, hi, _) = sensor.span().unwrap_or((1.0, 1.0, ""));
        let least = if param.signed() { -1.0 } else { 0.0 };
        Some(Self { param, sensor, amount: num(amount)?.clamp(least, 1.0), span: num(span)?.clamp(lo, hi), repeat: repeat == "1", curve: Curve::read(curve) })
    }
}

/// More links than this no brush needs.
pub const MAX_LINKS: usize = 32;

/// Everything a brush has beyond its plain settings. The default is a brush as it was
/// before all this.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Dynamics {
    pub links: Vec<Link>,
    /// The tip mirrored sideways and upside down.
    pub flip: [bool; 2],
    /// Speckles where the tip is not solid.
    pub noise: f32,
    /// Paint gathers at the edge of the stroke.
    pub wet: f32,
    /// Dabs a second while the pen rests (airbrush), 0 for none.
    pub air: f32,
    /// The hair tip: how many hairs and how thick they are, both 0..1.
    pub hair: [f32; 2],
}

impl Dynamics {
    pub fn links(links: impl Into<Vec<Link>>) -> Self {
        Self { links: links.into(), ..Default::default() }
    }

    pub fn has(&self, p: Param) -> bool {
        self.links.iter().any(|l| l.param == p && l.amount != 0.0)
    }

    pub fn colours(&self) -> bool {
        self.links.iter().any(|l| l.param.colour() && l.amount != 0.0)
    }

    /// Text for the presets file; empty for a plain brush. What a later version adds is
    /// skipped when this one reads it.
    pub fn write(&self) -> String {
        let mut o: Vec<String> = Vec::new();
        if self.flip != [false; 2] {
            o.push(format!("flip={},{}", self.flip[0] as u8, self.flip[1] as u8));
        }
        for (k, v) in [("noise", self.noise), ("wet", self.wet), ("air", self.air)] {
            if v != 0.0 {
                o.push(format!("{k}={v}"));
            }
        }
        if self.hair != [0.0; 2] {
            o.push(format!("hair={},{}", self.hair[0], self.hair[1]));
        }
        o.extend(self.links.iter().map(|l| format!("link={}", l.write())));
        o.join(" ")
    }

    pub fn read(s: &str) -> Self {
        let mut d = Self::default();
        let num = |s: &str, hi: f32| s.parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, hi);
        for (k, v) in s.split(' ').filter_map(|p| p.split_once('=')) {
            let two = v.split_once(',');
            match (k, two) {
                ("flip", Some((a, b))) => d.flip = [a == "1", b == "1"],
                ("noise", _) => d.noise = num(v, 1.0),
                ("wet", _) => d.wet = num(v, 1.0),
                ("air", _) => d.air = num(v, 200.0),
                ("hair", Some((a, b))) => d.hair = [num(a, 1.0), num(b, 1.0)],
                ("link", _) if d.links.len() < MAX_LINKS => d.links.extend(Link::read(v)),
                _ => {}
            }
        }
        d
    }
}

/// What the links make of one dab.
#[derive(Clone, Copy, Debug)]
pub struct Mods {
    pub size: f32,
    pub opacity: f32,
    pub flow: f32,
    pub roundness: f32,
    pub scatter: f32,
    pub hardness: f32,
    /// Radians.
    pub angle: f32,
    /// Hue (1 is the whole wheel), saturation, brightness.
    pub hsv: [f32; 3],
    pub mix: f32,
    pub flip: [bool; 2],
}

impl Mods {
    /// Everything as the brush has it.
    pub const NONE: Self = Self { size: 1.0, opacity: 1.0, flow: 1.0, roundness: 1.0, scatter: 1.0, hardness: 1.0, angle: 0.0, hsv: [0.0; 3], mix: 0.0, flip: [false; 2] };
}

#[derive(Clone)]
struct Baked {
    param: Param,
    sensor: Sensor,
    amount: f32,
    span: f32,
    repeat: bool,
    /// None for the straight line.
    curve: Option<Vec<f32>>,
    /// This stroke's own random number.
    dice: f32,
}

/// How long the speed is averaged over, in seconds.
const SPEED_MEMORY: f32 = 0.04;

/// The links of the stroke being drawn and what its sensors have counted so far.
pub struct Run {
    links: Vec<Baked>,
    /// Whether the dabs have colours of their own.
    pub tint: bool,
    /// Way since the start, at the dab and at the beginning of the piece being drawn.
    travel: f32,
    start: f32,
    /// How far along the piece the dab is, 0..1.
    along: f32,
    dabs: u32,
    /// Seconds since the start, before and after the piece being drawn.
    clock: [f32; 2],
    speed: [f32; 2],
    way: f32,
    took: f32,
    last_time: f64,
    /// The last lean that had a direction.
    lean: f32,
    /// The size without what chance adds per dab: the spacing follows it.
    pub step_size: f32,
}

impl Run {
    pub fn new(links: &[Link], s: &Sample, rand: &mut dyn FnMut() -> f32) -> Option<Box<Self>> {
        let links: Vec<Baked> = links
            .iter()
            .filter(|l| l.amount != 0.0)
            .map(|l| Baked {
                param: l.param,
                sensor: l.sensor,
                amount: l.amount,
                span: l.span.max(1e-3),
                repeat: l.repeat,
                curve: (!l.curve.linear()).then(|| l.curve.table()),
                dice: if l.sensor == Sensor::RandomStroke { rand() } else { 0.0 },
            })
            .collect();
        (!links.is_empty()).then(|| Self::with(links, s.time))
    }

    fn with(links: Vec<Baked>, last_time: f64) -> Box<Self> {
        let tint = links.iter().any(|l| l.param.colour());
        Box::new(Self { links, tint, travel: 0.0, start: 0.0, along: 0.0, dabs: 0, clock: [0.0; 2], speed: [0.0; 2], way: 0.0, took: 0.0, last_time, lean: 0.0, step_size: 1.0 })
    }

    /// The same stroke for a second tip, which only takes over how large it is.
    pub fn of_size(&self) -> Option<Box<Self>> {
        let links: Vec<Baked> = self.links.iter().filter(|l| l.param == Param::Size && l.sensor != Sensor::RandomDab).cloned().collect();
        (!links.is_empty()).then(|| Self::with(links, self.last_time))
    }

    /// The next dab is `t` (0..1) of the way along the current piece, `d` pixels from its
    /// start.
    pub fn at(&mut self, t: f32, d: f32) {
        self.along = t;
        self.travel = self.start + d;
    }

    /// A piece of `len` pixels is done.
    pub fn passed(&mut self, len: f32) {
        self.start += len;
        self.travel = self.start;
        self.along = 1.0;
    }

    /// The pen moved by `d` points on screen until `time`.
    pub fn moved(&mut self, d: f32, time: f64) {
        let dt = (time - self.last_time).clamp(0.0, 3600.0) as f32;
        self.last_time = time;
        // Events often come in bundles with one time; way and time are added up first.
        let keep = (-dt / SPEED_MEMORY).exp();
        self.way = self.way * keep + d;
        self.took = self.took * keep + dt;
        self.speed = [self.speed[1], if self.took > 1e-4 { self.way / self.took } else { 0.0 }];
        self.clock = [self.clock[1], self.clock[1] + dt];
    }

    /// Time passes while the pen rests.
    pub fn rested(&mut self, dt: f32) {
        self.clock = [self.clock[1] + dt; 2];
        self.last_time += dt as f64;
        self.speed = [0.0; 2];
        (self.way, self.took) = (0.0, 0.0);
    }

    /// The links' word on a dab at `s`.
    pub fn dab(&mut self, s: &Sample, dir: f32, rand: &mut dyn FnMut() -> f32) -> Mods {
        use std::f32::consts::TAU;
        let mut m = Mods::NONE;
        let (tx, ty) = (s.tilt[0], s.tilt[1]);
        if tx.abs() + ty.abs() > 2.0 {
            self.lean = (ty.atan2(tx) / TAU).rem_euclid(1.0);
        }
        let t = self.along;
        let mix2 = |a: [f32; 2]| a[0] + (a[1] - a[0]) * t;
        let (clock, speed) = (mix2(self.clock), mix2(self.speed));
        let mut chance = 1.0;
        for l in &self.links {
            let along = |v: f32| if l.repeat { (v / l.span).fract() } else { (v / l.span).min(1.0) };
            let x = match l.sensor {
                Sensor::Pressure => s.pressure,
                Sensor::Tilt => tilt(tx, ty),
                Sensor::TiltDir => self.lean,
                Sensor::Speed => (speed / l.span).min(1.0),
                Sensor::Direction => (dir / TAU).rem_euclid(1.0),
                Sensor::Rotation => (s.twist / 360.0).rem_euclid(1.0),
                Sensor::Distance => along(self.travel),
                Sensor::Fade => along(self.dabs as f32),
                Sensor::Time => along(clock),
                Sensor::RandomDab => rand(),
                Sensor::RandomStroke => l.dice,
            };
            let v = l.curve.as_ref().map_or(x, |c| at(c, x));
            // Sizes and strengths: 1 leaves the setting as it is.
            let f = 1.0 - l.amount * (1.0 - v);
            // Angle and colour: chance goes both ways, everything else from the setting on.
            let add = l.amount * if l.sensor.random() { v - 0.5 } else { v };
            match l.param {
                Param::Size if l.sensor == Sensor::RandomDab => chance *= f,
                Param::Size => m.size *= f,
                Param::Opacity => m.opacity *= f,
                Param::Flow => m.flow *= f,
                Param::Roundness => m.roundness *= f,
                Param::Scatter => m.scatter *= f,
                Param::Hardness => m.hardness *= f,
                Param::Angle => m.angle += add * TAU,
                Param::Hue => m.hsv[0] += add,
                Param::Saturation => m.hsv[1] += add,
                Param::Brightness => m.hsv[2] += add,
                Param::Mix => m.mix += (1.0 - m.mix) * l.amount * v,
                Param::FlipX => m.flip[0] ^= v * l.amount >= 0.5,
                Param::FlipY => m.flip[1] ^= v * l.amount >= 0.5,
            }
        }
        self.step_size = m.size;
        m.size *= chance;
        self.dabs += 1;
        m
    }
}

/// How far the pen leans: 0 upright, 1 at 60 degrees, the most pens report.
fn tilt(tx: f32, ty: f32) -> f32 {
    let t = |d: f32| d.clamp(-80.0, 80.0).to_radians().tan();
    (t(tx).hypot(t(ty)).atan().to_degrees() / 60.0).min(1.0)
}

/// Four independent numbers in 0..1 from a dab's seed, the same as in stamp.wgsl.
fn rand4(seed: f32) -> [f32; 4] {
    let mut x = ((seed * 16777216.0) as u32).wrapping_mul(747796405).wrapping_add(2891336453);
    [0; 4].map(|_: i32| {
        x = x.wrapping_mul(747796405).wrapping_add(2891336453);
        let w = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277803737);
        (((w >> 22) ^ w) >> 8) as f32 / 16777216.0
    })
}

/// The colour of a dab: the brush's own colour jitter as the shader does it, then what the
/// links add. `ink` is the brush and the background colour, `jitter` hue, saturation,
/// brightness and background.
pub fn colour(ink: &[[f32; 3]; 2], jitter: [f32; 4], seed: f32, m: &Mods) -> [f32; 3] {
    let r = rand4(seed);
    let mix = (r[0] * jitter[3] + m.mix).clamp(0.0, 1.0);
    let base = [0, 1, 2].map(|k| ink[0][k] + (ink[1][k] - ink[0][k]) * mix);
    let mv = [0, 1, 2].map(|k| (r[k + 1] - 0.5) * jitter[k] + m.hsv[k]);
    if mv == [0.0; 3] {
        return base;
    }
    let hsv = crate::app::rgb_to_hsv(base);
    crate::app::hsv_to_rgb(hsv[0] + mv[0], (hsv[1] + mv[1]).clamp(0.0, 1.0), (hsv[2] + mv[2]).clamp(0.0, 1.0))
}

/// Ten bits per channel in the place of a dab's seed. The bits make an ordinary number
/// between 2^-63 and 2, which every file and card keeps as it is.
pub fn pack_colour(c: [f32; 3]) -> f32 {
    let q = c.map(|v| (v.clamp(0.0, 1.0) * 1023.0).round() as u32);
    let v = q[0] | q[1] << 10 | q[2] << 20;
    f32::from_bits((v & 0x7f_ffff) | (((v >> 23) & 0x3f) + 64) << 23 | (v >> 29) << 31)
}

/// `pack_colour` backwards, as the shader does it.
pub fn unpack_colour(f: f32) -> [f32; 3] {
    let b = f.to_bits();
    let v = (b & 0x7f_ffff) | (((b >> 23) & 0xff).wrapping_sub(64) & 0x3f) << 23 | (b >> 31) << 29;
    [v & 1023, (v >> 10) & 1023, (v >> 20) & 1023].map(|q| q as f32 / 1023.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pressure: f32) -> Sample {
        Sample { x: 0.0, y: 0.0, pressure, tilt: [0.0; 2], twist: 0.0, time: 0.0 }
    }

    fn one(l: Link, set: impl Fn(&mut Run, &mut Sample)) -> Mods {
        let mut s = sample(1.0);
        let mut r = Run::new(&[l], &s, &mut || 0.25).unwrap();
        r.along = 1.0;
        set(&mut r, &mut s);
        r.dab(&s, 0.0, &mut || 0.25)
    }

    #[test]
    fn every_sensor_moves_a_setting() {
        let size = |s, set: &dyn Fn(&mut Run, &mut Sample)| one(Link::new(Param::Size, s, 1.0), set).size;
        assert!((size(Sensor::Pressure, &|_, s| s.pressure = 0.4) - 0.4).abs() < 1e-5);
        assert_eq!(size(Sensor::Tilt, &|_, _| ()), 0.0);
        assert!((size(Sensor::Tilt, &|_, s| s.tilt = [30.0, 0.0]) - 0.5).abs() < 1e-4);
        assert_eq!(size(Sensor::Tilt, &|_, s| s.tilt = [70.0, 70.0]), 1.0);
        assert!((size(Sensor::TiltDir, &|_, s| s.tilt = [0.0, 30.0]) - 0.25).abs() < 1e-4);
        assert_eq!(size(Sensor::Rotation, &|_, s| s.twist = 90.0), 0.25);
        assert_eq!(size(Sensor::Distance, &|r, _| r.travel = 125.0), 0.25);
        assert_eq!(size(Sensor::Distance, &|r, _| r.travel = 9e9), 1.0);
        assert_eq!(size(Sensor::RandomDab, &|_, _| ()), 0.25);
        assert_eq!(size(Sensor::RandomStroke, &|_, _| ()), 0.25);
        // 750 points in a second. When events come in pairs with one time, the first of a
        // pair knows the time but not all of the way yet.
        for (bundle, near) in [(1, 0.01), (2, 0.11)] {
            let v = size(Sensor::Speed, &|r, _| (1..=100).for_each(|k| r.moved(7.5, (k / bundle * bundle) as f64 * 0.01)));
            assert!((v - 0.5).abs() < near, "{bundle}: {v}");
        }
        assert!((size(Sensor::Time, &|r, _| (1..=4).for_each(|k| r.moved(1.0, k as f64 * 0.1))) - 0.4).abs() < 1e-4);
        let mut r = Run::new(&[Link::new(Param::Flow, Sensor::Fade, 1.0).falling().over(4.0)], &sample(1.0), &mut || 0.0).unwrap();
        let v: Vec<f32> = (0..6).map(|_| r.dab(&sample(1.0), 0.0, &mut || 0.0).flow).collect();
        assert_eq!(v, [1.0, 0.75, 0.5, 0.25, 0.0, 0.0]);
    }

    #[test]
    fn links_combine_and_chance_goes_both_ways() {
        let links = [Link::new(Param::Size, Sensor::Pressure, 0.5), Link::new(Param::Size, Sensor::Rotation, 1.0), Link::new(Param::Size, Sensor::RandomDab, 1.0)];
        let mut r = Run::new(&links, &sample(1.0), &mut || 0.0).unwrap();
        let m = r.dab(&Sample { twist: 180.0, ..sample(0.5) }, 0.0, &mut || 0.5);
        assert_eq!((m.size, r.step_size), (0.75 * 0.5 * 0.5, 0.75 * 0.5));
        assert_eq!(one(Link::new(Param::Angle, Sensor::RandomDab, 1.0), |_, _| ()).angle, -0.25 * std::f32::consts::TAU);
        assert_eq!(one(Link::new(Param::Angle, Sensor::Rotation, -1.0), |_, s| s.twist = 90.0).angle, -0.25 * std::f32::consts::TAU);
        assert_eq!(one(Link::new(Param::Mix, Sensor::Pressure, 1.0).falling(), |_, s| s.pressure = 0.25).mix, 0.75);
        assert!(!one(Link::new(Param::FlipX, Sensor::RandomDab, 1.0), |_, _| ()).flip[0]);
        assert!(one(Link::new(Param::FlipX, Sensor::Pressure, 1.0), |_, _| ()).flip[0]);
        assert!(Run::new(&[Link::new(Param::Size, Sensor::Pressure, 0.0)], &sample(1.0), &mut || 0.0).is_none());
    }

    #[test]
    fn curves_go_through_their_points_and_stay_inside() {
        let c = Curve(vec![[0.0, 0.0], [0.3, 0.9], [0.5, 0.2], [1.0, 1.0]]);
        let t = c.table();
        for p in &c.0 {
            assert!((at(&t, p[0]) - p[1]).abs() < 0.03, "{p:?} {}", at(&t, p[0]));
        }
        assert!(t.iter().all(|v| (0.0..=1.0).contains(v)));
        let line = Curve::default().table();
        assert!((0..=10).all(|k| (at(&line, k as f32 / 10.0) - k as f32 / 10.0).abs() < 1e-5));
        assert_eq!(Curve(vec![[f32::NAN, 0.0]]).tidy(), Curve::default());
        assert_eq!(Curve(vec![[0.5, 0.3]]).tidy().table()[7], 0.3);
        assert_eq!(Curve(vec![[1.0, 2.0], [0.0, -1.0], [1.0, 0.5]]).tidy().0.len(), 2);
    }

    #[test]
    fn dynamics_survive_the_presets_file_and_damage() {
        let d = Dynamics {
            links: vec![Link::new(Param::Hue, Sensor::Tilt, -0.4), Link { repeat: true, ..Link::new(Param::Size, Sensor::Distance, 0.7).over(33.0).curve(&[[0.0, 1.0], [0.4, 0.1], [1.0, 0.6]]) }],
            flip: [true, false],
            noise: 0.3,
            wet: 0.5,
            air: 40.0,
            hair: [0.4, 0.7],
        };
        assert_eq!(Dynamics::read(&d.write()), d);
        assert_eq!(Dynamics::default().write(), "");
        assert_eq!(Dynamics::read(""), Dynamics::default());
        let odd = Dynamics::read("later=5 link=size,pressure,9,1,0,0/0:1/1 link=size,nothing,1,1,0, noise=nan air=1e9 flip=1");
        assert_eq!((odd.links.len(), odd.links[0].amount, odd.noise, odd.air, odd.flip), (1, 1.0, 0.0, 200.0, [false; 2]));
    }

    #[test]
    fn colours_fit_in_a_seed() {
        for c in [[0.0; 3], [1.0; 3], [0.25, 0.5, 0.75], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.003, 0.5]] {
            let f = pack_colour(c);
            assert!(f.is_normal() && f.abs() <= 2.0, "{c:?} {f}");
            let b = unpack_colour(f);
            assert!((0..3).all(|k| (b[k] - c[k]).abs() < 0.0006), "{c:?} {b:?}");
        }
        for v in (0..1u32 << 30).step_by(99_991) {
            let c = [v & 1023, (v >> 10) & 1023, v >> 20].map(|q| q as f32 / 1023.0);
            assert_eq!(unpack_colour(pack_colour(c)), c);
        }
    }

    #[test]
    fn colour_links_move_the_colour() {
        let ink = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let m = one(Link::new(Param::Mix, Sensor::Pressure, 1.0), |_, s| s.pressure = 0.5);
        assert_eq!(colour(&ink, [0.0; 4], 0.3, &m), [0.5, 0.0, 0.5]);
        let m = one(Link::new(Param::Hue, Sensor::Pressure, 1.0), |_, s| s.pressure = 1.0 / 3.0);
        let c = colour(&ink, [0.0; 4], 0.3, &m);
        assert!(c[1] > 0.99 && c[0] < 0.01 && c[2] < 0.01, "{c:?}");
    }
}
