//! Brush settings, presets, the pressure curve and the stroke engine that turns pen
//! samples into evenly spaced stamps.

use crate::gpu::StampInstance;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AngleMode {
    Fixed,
    Direction,
    Tilt,
}

#[derive(Clone, Debug)]
pub struct Brush {
    pub name: String,
    /// Diameter in document pixels.
    pub size: f32,
    pub opacity: f32,
    pub flow: f32,
    pub hardness: f32,
    /// Distance between stamps as a fraction of the diameter.
    pub spacing: f32,
    pub roundness: f32,
    /// Degrees.
    pub angle: f32,
    pub angle_mode: AngleMode,
    /// 0: pressure leaves the size alone, 1: zero pressure means zero size.
    pub size_pressure: f32,
    pub flow_pressure: f32,
    /// 0: pressure leaves the opacity alone, 1: light pressure paints nearly clear. Unlike
    /// flow, a light dab never builds up past its own opacity.
    pub opacity_pressure: f32,
    /// Colour dynamics, each dab its own colour: hue (1 = the whole wheel), saturation and
    /// brightness, each up to half of it either way, and how far towards the background
    /// colour a dab may go.
    pub hue_jitter: f32,
    pub sat_jitter: f32,
    pub val_jitter: f32,
    pub bg_jitter: f32,
    /// Smudge brushes: how much of the brush colour each dab mixes into the paint it
    /// drags along (wet mixing). 0 only smears.
    pub paint_load: f32,
    pub grain: f32,
    pub grain_scale: f32,
    /// How the texture cuts into the paint: one of `dual::MODES`.
    pub grain_mode: u32,
    pub grain_invert: bool,
    /// A second tip that masks the first (dual brush).
    pub dual: crate::dual::Dual,
    pub scatter: f32,
    pub size_jitter: f32,
    pub angle_jitter: f32,
    /// 0..1, how strongly the line is stabilised.
    pub smoothing: f32,
    /// Smudge instead of paint: drags the layer's own pixels along the stroke.
    /// Opacity is then the strength of the pull.
    pub smudge: bool,
    /// Tip shape: one of `TIPS`, or `TIP_IMAGE` for a picture tip (`tip_file`).
    pub tip: u32,
    /// Paper texture the grain uses: one of `TEXTURES`, or `TEX_IMAGE` (`texture_file`).
    pub texture: u32,
    /// File name inside the tips folder, for a picture tip.
    pub tip_file: String,
    pub texture_file: String,
}

/// Built-in tip shapes, drawn in the stamp shader.
pub const TIPS: [&str; 5] = ["Round", "Square", "Bristles", "Splatter", "Rake"];
pub const TIP_IMAGE: u32 = 100;
/// Built-in paper textures for the grain.
pub const TEXTURES: [&str; 4] = ["Noise", "Canvas", "Paper fibres", "Sponge"];
pub const TEX_IMAGE: u32 = 100;

/// Folder for picture tips and textures made from a selection.
pub fn tips_dir() -> std::path::PathBuf {
    crate::settings::dir("APPDATA").join("tips")
}

impl Brush {
    /// True when the dabs vary in colour.
    pub fn colour_dynamics(&self) -> bool {
        self.hue_jitter + self.sat_jitter + self.val_jitter + self.bg_jitter > 0.0 && !self.smudge
    }

    pub fn base(name: &str) -> Self {
        Self {
            name: name.into(),
            size: 12.0,
            opacity: 1.0,
            flow: 1.0,
            hardness: 0.9,
            spacing: 0.08,
            roundness: 1.0,
            angle: 0.0,
            angle_mode: AngleMode::Fixed,
            size_pressure: 0.85,
            flow_pressure: 0.0,
            opacity_pressure: 0.0,
            hue_jitter: 0.0,
            sat_jitter: 0.0,
            val_jitter: 0.0,
            bg_jitter: 0.0,
            paint_load: 0.0,
            grain: 0.0,
            grain_scale: 2.0,
            grain_mode: 0,
            grain_invert: false,
            dual: crate::dual::Dual::default(),
            scatter: 0.0,
            size_jitter: 0.0,
            angle_jitter: 0.0,
            smoothing: 0.3,
            smudge: false,
            tip: 0,
            texture: 0,
            tip_file: String::new(),
            texture_file: String::new(),
        }
    }

    /// One line of text for the presets file: name, then every setting.
    pub fn to_line(&self) -> String {
        let name: String = self.name.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        let f = [
            self.size, self.opacity, self.flow, self.hardness, self.spacing, self.roundness, self.angle,
            self.size_pressure, self.flow_pressure, self.grain, self.grain_scale, self.scatter, self.size_jitter,
            self.angle_jitter, self.smoothing, self.opacity_pressure, self.hue_jitter, self.sat_jitter, self.val_jitter,
            self.bg_jitter, self.paint_load, self.grain_mode as f32, self.grain_invert as u8 as f32,
        ];
        let nums: Vec<String> = f.iter().chain(&self.dual.to_nums()).map(|v| format!("{v}")).collect();
        let mode = match self.angle_mode {
            AngleMode::Fixed => 0,
            AngleMode::Direction => 1,
            AngleMode::Tilt => 2,
        };
        let d = &self.dual;
        format!("{name}\t{}\t{mode}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", nums.join(","), self.smudge as u8, self.tip, self.texture, self.tip_file, self.texture_file, d.tip, d.tip_file)
    }

    /// Reads a line written by `to_line`; None for a broken line.
    pub fn from_line(line: &str) -> Option<Brush> {
        let p: Vec<&str> = line.split('\t').collect();
        if p.len() < 4 {
            return None;
        }
        let f: Vec<f32> = p[1].split(',').filter_map(|s| s.parse().ok()).filter(|v: &f32| v.is_finite()).collect();
        if f.len() < 15 {
            return None;
        }
        let num = |k: usize| p.get(k).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let txt = |k: usize| p.get(k).map(|s| s.to_string()).unwrap_or_default();
        Some(Brush {
            name: p[0].to_string(),
            size: f[0].clamp(1.0, 2000.0),
            opacity: f[1].clamp(0.0, 1.0),
            flow: f[2].clamp(0.0, 1.0),
            hardness: f[3].clamp(0.0, 1.0),
            spacing: f[4].clamp(0.01, 2.0),
            roundness: f[5].clamp(0.05, 1.0),
            angle: f[6],
            size_pressure: f[7].clamp(0.0, 1.0),
            flow_pressure: f[8].clamp(0.0, 1.0),
            grain: f[9].clamp(0.0, 1.0),
            grain_scale: f[10].clamp(0.5, 20.0),
            scatter: f[11].clamp(0.0, 10.0),
            size_jitter: f[12].clamp(0.0, 1.0),
            angle_jitter: f[13].clamp(0.0, 1.0),
            smoothing: f[14].clamp(0.0, 1.0),
            opacity_pressure: f.get(15).copied().unwrap_or(0.0).clamp(0.0, 1.0),
            hue_jitter: f.get(16).copied().unwrap_or(0.0).clamp(0.0, 1.0),
            sat_jitter: f.get(17).copied().unwrap_or(0.0).clamp(0.0, 1.0),
            val_jitter: f.get(18).copied().unwrap_or(0.0).clamp(0.0, 1.0),
            bg_jitter: f.get(19).copied().unwrap_or(0.0).clamp(0.0, 1.0),
            paint_load: f.get(20).copied().unwrap_or(0.0).clamp(0.0, 1.0),
            grain_mode: (f.get(21).copied().unwrap_or(0.0).max(0.0) as u32).min(crate::dual::MODES.len() as u32 - 1),
            grain_invert: f.get(22).is_some_and(|v| *v > 0.5),
            dual: f.get(23..).and_then(|f| crate::dual::Dual::from_nums(f, num(8), txt(9))).unwrap_or_default(),
            angle_mode: match num(2) {
                1 => AngleMode::Direction,
                2 => AngleMode::Tilt,
                _ => AngleMode::Fixed,
            },
            smudge: num(3) == 1,
            tip: num(4),
            texture: num(5),
            tip_file: txt(6),
            texture_file: txt(7),
        })
    }
}

/// Saved preset lists: `brushes` then `erasers`, None when there is no file yet.
pub fn load_presets() -> Option<(Vec<Brush>, Vec<Brush>)> {
    let text = std::fs::read_to_string(presets_path()).ok()?;
    let (mut b, mut e) = (Vec::new(), Vec::new());
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("B\t") {
            b.extend(Brush::from_line(rest));
        } else if let Some(rest) = line.strip_prefix("E\t") {
            e.extend(Brush::from_line(rest));
        }
    }
    (!b.is_empty() && !e.is_empty()).then_some((b, e))
}

pub fn save_presets(brushes: &[Brush], erasers: &[Brush]) -> Result<(), String> {
    let mut text = String::new();
    for b in brushes {
        text.push_str("B\t");
        text.push_str(&b.to_line());
        text.push('\n');
    }
    for b in erasers {
        text.push_str("E\t");
        text.push_str(&b.to_line());
        text.push('\n');
    }
    let p = presets_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(p, text).map_err(|e| e.to_string())
}

fn presets_path() -> std::path::PathBuf {
    crate::settings::dir("APPDATA").join("brushes.txt")
}

pub fn presets() -> Vec<Brush> {
    vec![
        Brush { size: 6.0, hardness: 0.85, grain: 0.75, grain_scale: 1.6, size_pressure: 0.45, flow_pressure: 0.85, opacity: 0.95, smoothing: 0.15, spacing: 0.06, angle_mode: AngleMode::Tilt, roundness: 0.85, ..Brush::base("Pencil") },
        Brush { size: 8.0, hardness: 0.95, size_pressure: 0.92, smoothing: 0.45, spacing: 0.05, ..Brush::base("Ink Pen") },
        Brush { size: 5.0, hardness: 1.0, size_pressure: 1.0, smoothing: 0.6, spacing: 0.04, ..Brush::base("Fine Liner") },
        Brush { size: 24.0, hardness: 0.9, size_pressure: 0.3, flow_pressure: 0.6, spacing: 0.1, smoothing: 0.25, ..Brush::base("Hard Round") },
        Brush { size: 60.0, hardness: 0.0, size_pressure: 0.2, flow_pressure: 0.9, flow: 0.35, spacing: 0.08, smoothing: 0.2, ..Brush::base("Soft Round") },
        Brush { size: 120.0, hardness: 0.0, size_pressure: 0.0, flow_pressure: 1.0, flow: 0.06, spacing: 0.05, smoothing: 0.1, ..Brush::base("Airbrush") },
        Brush { size: 28.0, hardness: 0.8, opacity: 0.6, size_pressure: 0.15, spacing: 0.06, smoothing: 0.3, ..Brush::base("Marker") },
        Brush { size: 22.0, hardness: 0.95, roundness: 0.22, angle: 40.0, size_pressure: 0.6, spacing: 0.03, smoothing: 0.4, ..Brush::base("Calligraphy") },
        Brush { size: 40.0, hardness: 0.55, grain: 0.9, grain_scale: 3.0, flow: 0.8, flow_pressure: 0.7, size_pressure: 0.3, scatter: 0.12, size_jitter: 0.2, angle_jitter: 1.0, spacing: 0.12, smoothing: 0.1, ..Brush::base("Chalk") },
        Brush { size: 70.0, hardness: 0.2, opacity: 0.55, flow: 0.25, flow_pressure: 0.8, size_pressure: 0.4, grain: 0.45, grain_scale: 6.0, spacing: 0.06, smoothing: 0.2, ..Brush::base("Watercolor") },
        Brush { size: 36.0, hardness: 0.7, roundness: 0.55, angle_mode: AngleMode::Direction, flow: 0.7, flow_pressure: 0.6, size_pressure: 0.5, grain: 0.35, grain_scale: 1.2, spacing: 0.04, smoothing: 0.25, ..Brush::base("Bristle Paint") },
        Brush { size: 5.0, hardness: 0.7, flow: 0.7, flow_pressure: 0.8, size_pressure: 0.2, scatter: 6.0, size_jitter: 0.7, spacing: 0.05, smoothing: 0.0, ..Brush::base("Spray") },
        Brush { size: 40.0, hardness: 0.3, opacity: 0.85, flow_pressure: 0.8, size_pressure: 0.3, spacing: 0.06, smoothing: 0.2, smudge: true, ..Brush::base("Smudge") },
        Brush { size: 60.0, hardness: 0.0, opacity: 0.45, flow_pressure: 0.9, size_pressure: 0.2, spacing: 0.05, smoothing: 0.2, smudge: true, ..Brush::base("Blender") },
        Brush { size: 36.0, hardness: 0.6, opacity: 0.9, flow_pressure: 0.6, size_pressure: 0.4, spacing: 0.04, smoothing: 0.2, smudge: true, paint_load: 0.5, ..Brush::base("Wet Mix") },
        Brush {
            size: 48.0, hardness: 0.7, flow_pressure: 0.9, size_pressure: 0.2, spacing: 0.05, smoothing: 0.2, texture: 3, grain: 0.9, grain_scale: 1.0, grain_mode: 8,
            dual: crate::dual::Dual { on: true, tip: 2, size: 1.1, spacing: 0.06, scatter: 0.02, ..Default::default() },
            ..Brush::base("Dry Paint")
        },
    ]
}

pub fn eraser_presets() -> Vec<Brush> {
    vec![
        Brush { size: 30.0, hardness: 0.95, size_pressure: 0.4, spacing: 0.06, smoothing: 0.15, ..Brush::base("Hard Eraser") },
        Brush { size: 80.0, hardness: 0.0, size_pressure: 0.2, flow: 0.4, flow_pressure: 0.9, spacing: 0.08, smoothing: 0.1, ..Brush::base("Soft Eraser") },
        Brush { size: 8.0, hardness: 0.85, size_pressure: 0.6, grain: 0.7, grain_scale: 1.6, flow_pressure: 0.7, spacing: 0.06, smoothing: 0.1, ..Brush::base("Kneaded Eraser") },
    ]
}

/// Pressure response: a cubic bezier from (0,0) to (1,1), baked into a lookup table.
#[derive(Clone)]
pub struct PressureCurve {
    pub p1: [f32; 2],
    pub p2: [f32; 2],
    lut: [f32; 257],
}

impl PressureCurve {
    pub fn new(p1: [f32; 2], p2: [f32; 2]) -> Self {
        let mut c = Self { p1, p2, lut: [0.0; 257] };
        c.rebuild();
        c
    }

    pub fn point(&self, t: f32) -> [f32; 2] {
        let u = 1.0 - t;
        let b1 = 3.0 * u * u * t;
        let b2 = 3.0 * u * t * t;
        let b3 = t * t * t;
        [b1 * self.p1[0] + b2 * self.p2[0] + b3, b1 * self.p1[1] + b2 * self.p2[1] + b3]
    }

    pub fn rebuild(&mut self) {
        let n = 1024;
        let pts: Vec<[f32; 2]> = (0..=n).map(|i| self.point(i as f32 / n as f32)).collect();
        let mut j = 0;
        for i in 0..=256 {
            let x = i as f32 / 256.0;
            while j + 1 < pts.len() - 1 && pts[j + 1][0] < x {
                j += 1;
            }
            let (a, b) = (pts[j], pts[(j + 1).min(n)]);
            let t = if b[0] > a[0] { ((x - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0) } else { 0.0 };
            self.lut[i] = (a[1] + (b[1] - a[1]) * t).clamp(0.0, 1.0);
        }
    }

    pub fn eval(&self, x: f32) -> f32 {
        let f = x.clamp(0.0, 1.0) * 256.0;
        let i = (f as usize).min(255);
        let t = f - i as f32;
        self.lut[i] + (self.lut[i + 1] - self.lut[i]) * t
    }
}

impl Default for PressureCurve {
    fn default() -> Self {
        // Slightly soft start: light touches still draw, full pressure is easy to reach.
        Self::new([0.25, 0.35], [0.65, 0.95])
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt: [f32; 2],
}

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
    /// Whole pixels instead of soft dabs.
    pub pixel: Option<crate::pixelart::Line>,
}

impl Default for StrokeEngine {
    fn default() -> Self {
        Self { prev: None, smooth: None, raw_last: None, to_next: 0.0, rng: 0x9e37_79b9, dir: 0.0, mirror_x: None, mirror_y: None, string: 0.0, nozzle: None, second: None, second_out: Vec::new(), pixel: None }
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
        let moved = Sample { x: n.x + dx * t, y: n.y + dy * t, pressure: s.pressure, tilt: s.tilt };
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
        if let Some(mut l) = self.pixel.take() {
            let mut dabs = Vec::new();
            l.end(&mut |p, n| dabs.push((p, n)));
            self.pixel_dabs(&l, &dabs, out);
        }
    }

    /// The stroke goes on to `s` in whole pixels.
    fn pixel_to(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        let Some(mut l) = self.pixel.take() else { return };
        let mut dabs = Vec::new();
        l.to(s.x, s.y, Self::radius(s.pressure, b) * 2.0, &mut |p, n| dabs.push((p, n)));
        self.pixel_dabs(&l, &dabs, out);
        self.pixel = Some(l);
    }

    fn pixel_dabs(&self, l: &crate::pixelart::Line, dabs: &[([f32; 2], f32)], out: &mut Vec<StampInstance>) {
        let flip = |a: Option<f32>, v: f32| a.map(|a| 2.0 * a - v);
        for &([x, y], n) in dabs {
            let (mx, my) = (flip(self.mirror_x, x), flip(self.mirror_y, y));
            let all = [Some([x, y]), mx.map(|x| [x, y]), my.map(|y| [x, y]), mx.zip(my).map(|(x, y)| [x, y])];
            out.extend(all.into_iter().flatten().map(|p| l.stamp(p, n)));
        }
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
        if self.pixel.is_some() {
            self.prev = Some(s);
            self.pixel_to(s, b, out);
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
            };
            self.stamp(p, b, out);
            self.to_next += self.step(p.pressure, b);
        }
        self.to_next -= len;
        self.prev = Some(s);
    }

    fn stamp(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        if self.pixel.is_some() {
            self.pixel_to(s, b, out);
            return;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_survive_the_file_format() {
        for b in presets().into_iter().chain(eraser_presets()) {
            let back = Brush::from_line(&b.to_line()).expect("line reads back");
            assert_eq!(back.to_line(), b.to_line(), "{}", b.name);
        }
        let mut b = presets()[0].clone();
        b.tip = TIP_IMAGE;
        b.tip_file = "tip-1.png".into();
        b.texture = 2;
        b.name = "With\ttab".into();
        let back = Brush::from_line(&b.to_line()).unwrap();
        assert_eq!((back.tip, back.tip_file.as_str(), back.texture, back.name.as_str()), (TIP_IMAGE, "tip-1.png", 2, "Withtab"));
        assert!(Brush::from_line("broken").is_none());
    }

    /// A line as fude 0.2 wrote it reads as the same brush: no dual tip, texture as before.
    #[test]
    fn presets_from_before_dual_brushes_stay_as_they_were() {
        let old = "Chalk\t40,1,0.8,0.55,0.12,1,0,0.3,0.7,0.9,3,0.12,0.2,1,0.1\t0\t0\t0\t2\t\t";
        let b = Brush::from_line(old).unwrap();
        assert_eq!((b.size, b.grain, b.grain_scale, b.scatter, b.texture), (40.0, 0.9, 3.0, 0.12, 2));
        assert_eq!((b.grain_mode, b.grain_invert, b.dual.on), (0, false, false));
        assert_eq!(b.dual, crate::dual::Dual::default());
        assert_eq!(Brush::from_line(&b.to_line()).unwrap().to_line(), b.to_line());
    }

    #[test]
    fn the_second_tip_follows_the_same_line_with_its_own_spacing() {
        let dual = crate::dual::Dual { on: true, size: 0.5, spacing: 1.0, scatter: 0.0, ..Default::default() };
        let b = Brush { size: 20.0, size_pressure: 0.0, spacing: 0.1, smoothing: 0.4, dual, ..Brush::base("Test") };
        let mut e = StrokeEngine::default();
        let mut out = Vec::new();
        let mut second = Vec::new();
        let at = |x: f32| Sample { x, y: 0.5 * x, pressure: 1.0, tilt: [0.0, 0.0] };
        e.begin(at(0.0), &b, &mut out);
        second.append(e.second_dabs());
        for k in 1..=20 {
            e.add(at(k as f32 * 10.0), &b, &mut out);
            second.append(e.second_dabs());
        }
        e.end(&b, &mut out);
        second.append(e.second_dabs());
        assert!(second.len() * 4 < out.len() && second.len() > 15, "{} {}", second.len(), out.len());
        assert!(second.iter().all(|d| d.radius == 5.0 && (d.pos[1] - 0.5 * d.pos[0]).abs() < 0.01));
        assert!((second.last().unwrap().pos[0] - out.last().unwrap().pos[0]).abs() < 11.0);
        e.begin(at(0.0), &Brush { dual: Default::default(), ..b.clone() }, &mut out);
        assert!(e.second_dabs().is_empty());
    }

    #[test]
    fn pulled_string_ignores_wobbles_shorter_than_the_string() {
        let b = Brush { smoothing: 0.0, spacing: 0.1, ..presets()[3].clone() };
        let at = |x: f32, y: f32| Sample { x, y, pressure: 1.0, tilt: [0.0, 0.0] };
        let mut e = StrokeEngine { string: 20.0, ..Default::default() };
        let mut out = Vec::new();
        e.begin(at(0.0, 0.0), &b, &mut out);
        let first = out.len();
        // Shaking within the string's length paints nothing.
        for k in 0..40 {
            let a = k as f32 * 0.7;
            e.add(at(15.0 * a.cos(), 15.0 * a.sin()), &b, &mut out);
        }
        assert_eq!(out.len(), first, "no dabs while the pen stays inside the string");
        // Pulling right: the brush trails 20 px behind the pen.
        for k in 1..=10 {
            e.add(at(k as f32 * 10.0, 0.0), &b, &mut out);
        }
        let (n, p) = e.string_ends().expect("string in use");
        assert!(((p[0] - n[0]).hypot(p[1] - n[1]) - 20.0).abs() < 0.01, "the string stays taut: {n:?} {p:?}");
        assert!(out.iter().all(|d| d.pos[0] <= 80.5), "nothing painted past the brush end");
        // Lifting the pen finishes the line to where the pen was.
        e.end(&b, &mut out);
        let last = out.last().unwrap().pos;
        assert!(last[0] > 95.0, "the line ends at the pen ({last:?})");
        assert!(e.string_ends().is_none());
    }

    #[test]
    fn no_string_means_the_brush_follows_the_pen() {
        let b = Brush { smoothing: 0.0, ..presets()[3].clone() };
        let at = |x: f32| Sample { x, y: 0.0, pressure: 1.0, tilt: [0.0, 0.0] };
        let mut e = StrokeEngine::default();
        let mut out = Vec::new();
        e.begin(at(0.0), &b, &mut out);
        e.add(at(5.0), &b, &mut out);
        assert!(out.len() > 1 && e.string_ends().is_none());
    }
}
