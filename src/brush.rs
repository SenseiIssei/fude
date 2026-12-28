//! Brush settings, presets, the pressure curve and the stroke engine that turns pen
//! samples into evenly spaced stamps.

use std::collections::VecDeque;

use crate::gpu::StampInstance;
use crate::sensors::{self, Dynamics, Param, Run};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AngleMode {
    Fixed,
    Direction,
    Tilt,
}

#[derive(Clone, Debug, PartialEq)]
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
    /// What follows the pen, the stroke and chance beyond the settings above, and the
    /// special ways to put paint down.
    pub dy: Dynamics,
    /// Words to find the brush by, separated by commas.
    pub tags: String,
    pub fav: bool,
}

/// Built-in tip shapes, drawn in the stamp shader.
pub const TIPS: [&str; 6] = ["Round", "Square", "Bristles", "Splatter", "Rake", "Hairs"];
/// Single hairs that touch the paper or not, how many and how thick is in `Dynamics::hair`.
pub const TIP_HAIRS: u32 = 5;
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
        (self.hue_jitter + self.sat_jitter + self.val_jitter + self.bg_jitter > 0.0 || self.dy.colours()) && !self.smudge
    }

    /// True when the dabs differ in the most they may leave.
    pub fn opacity_dynamics(&self) -> bool {
        self.opacity_pressure > 0.0 || self.dy.has(Param::Opacity)
    }

    /// The dabs of a hair tip carry how low the brush is held as a hardness from 2 to 3.
    fn hairs(&self) -> f32 {
        if self.tip == TIP_HAIRS && !self.smudge { 2.0 } else { 0.0 }
    }

    /// The name of the tip's picture: a file, or for hairs what they are like.
    pub fn tip_picture(&self) -> String {
        match self.tip {
            TIP_HAIRS => format!("hairs {} {}", self.dy.hair[0], self.dy.hair[1]),
            _ => self.tip_file.clone(),
        }
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.split(',').any(|t| t.trim().eq_ignore_ascii_case(tag))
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
            dy: Dynamics::default(),
            tags: String::new(),
            fav: false,
        }
    }

    /// One line of text for the presets file: name, then every setting.
    pub fn to_line(&self) -> String {
        let plain = |s: &str| -> String { s.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect() };
        let name = plain(&self.name);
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
        let mut line = format!("{name}\t{}\t{mode}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", nums.join(","), self.smudge as u8, self.tip, self.texture, self.tip_file, self.texture_file, d.tip, d.tip_file);
        let dy = self.dy.write();
        if self.fav || !dy.is_empty() || !self.tags.is_empty() {
            line += &format!("\t{dy}\t{}\t{}", plain(&self.tags), self.fav as u8);
        }
        line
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
            dy: p.get(10).map(|s| Dynamics::read(s)).unwrap_or_default(),
            tags: txt(11),
            fav: num(12) == 1,
        })
    }
}

/// Saved preset lists: `brushes` then `erasers`, None when there is no file yet.
pub fn load_presets() -> Option<(Vec<Brush>, Vec<Brush>)> {
    let text = std::fs::read_to_string(presets_path()).ok()?;
    let (b, e) = read_presets(&text);
    (!b.is_empty() && !e.is_empty()).then_some((b, e))
}

/// Presets stored before there were new built-in ones get those once, at the end. A line
/// "V" says it is done, so deleted ones stay away; older versions of fude skip it.
fn read_presets(text: &str) -> (Vec<Brush>, Vec<Brush>) {
    let (mut b, mut e) = (Vec::new(), Vec::new());
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("B\t") {
            b.extend(Brush::from_line(rest));
        } else if let Some(rest) = line.strip_prefix("E\t") {
            e.extend(Brush::from_line(rest));
        }
    }
    if !b.is_empty() && !text.lines().any(|l| l.starts_with("V\t")) {
        crate::brushlib::add_missing(&mut b, presets().split_off(OLD_PRESETS));
        b.iter_mut().filter(|b| b.tags.is_empty()).for_each(|b| b.tags = built_in_tags(&b.name).into());
    }
    (b, e)
}

/// Built-in brushes there were before the sensors.
pub const OLD_PRESETS: usize = 16;

pub fn save_presets(brushes: &[Brush], erasers: &[Brush]) -> Result<(), String> {
    let mut text = String::from("V\t2\n");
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
    use crate::sensors::{Dynamics, Link, Param::*, Sensor::*};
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
        // From here on brushes that follow the pen and the stroke in more than pressure.
        Brush {
            // Upright a thin line, lying a broad soft side.
            size: 70.0, hardness: 0.5, roundness: 0.75, angle_mode: AngleMode::Tilt, grain: 0.85, grain_scale: 2.0, size_pressure: 0.1, flow_pressure: 0.9, spacing: 0.05, smoothing: 0.1,
            dy: Dynamics::links([Link::new(Size, Tilt, 0.92), Link::new(Flow, Tilt, 0.55).falling(), Link::new(Hardness, Tilt, 0.6).falling()]),
            ..Brush::base("Tilt Shader")
        },
        Brush {
            size: 16.0, hardness: 0.95, size_pressure: 0.6, spacing: 0.04, smoothing: 0.35,
            dy: Dynamics::links([Link::new(Size, Speed, 0.8).falling().over(2500.0)]),
            ..Brush::base("Speed Ink")
        },
        Brush {
            size: 14.0, hardness: 0.95, size_pressure: 0.3, spacing: 0.04, smoothing: 0.35,
            dy: Dynamics::links([Link::new(Size, Fade, 1.0).falling().over(600.0)]),
            ..Brush::base("Fade Out Ink")
        },
        Brush {
            // Its paint runs out, and light pressure lets fewer hairs touch.
            size: 56.0, hardness: 0.7, tip: TIP_HAIRS, flow: 0.8, size_pressure: 0.15, spacing: 0.03, smoothing: 0.2,
            dy: Dynamics { hair: [0.55, 0.3], ..Dynamics::links([Link::new(Hardness, Pressure, 0.75), Link::new(Flow, Distance, 0.85).falling().over(2500.0)]) },
            ..Brush::base("Dry Bristles")
        },
        Brush {
            size: 80.0, hardness: 0.75, opacity: 0.5, flow: 0.5, flow_pressure: 0.5, size_pressure: 0.4, grain: 0.25, grain_scale: 5.0, spacing: 0.05, smoothing: 0.2,
            dy: Dynamics { wet: 0.8, ..Default::default() },
            ..Brush::base("Wet Wash")
        },
        Brush {
            size: 90.0, hardness: 0.2, flow: 0.12, flow_pressure: 0.9, size_pressure: 0.0, spacing: 0.08, smoothing: 0.1,
            dy: Dynamics { noise: 0.7, air: 60.0, ..Default::default() },
            ..Brush::base("Spray Can")
        },
        Brush {
            size: 34.0, hardness: 0.9, roundness: 0.4, scatter: 1.2, size_jitter: 0.5, size_pressure: 0.3, spacing: 0.35, smoothing: 0.1,
            dy: Dynamics::links([Link::new(Angle, RandomDab, 1.0), Link::new(Hue, RandomDab, 0.06), Link::new(Brightness, RandomDab, 0.3), Link::new(Mix, RandomStroke, 0.3)]),
            ..Brush::base("Foliage")
        },
        Brush {
            // The two colours change places with the direction, like a folded ribbon.
            size: 36.0, hardness: 0.95, roundness: 0.15, angle: 40.0, size_pressure: 0.3, spacing: 0.02, smoothing: 0.4,
            dy: Dynamics::links([Link { repeat: false, ..Link::new(Mix, Direction, 0.9).curve(&[[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]]) }]),
            ..Brush::base("Ribbon")
        },
    ]
    .into_iter()
    .map(|b| Brush { tags: built_in_tags(&b.name).into(), ..b })
    .collect()
}

fn built_in_tags(name: &str) -> &'static str {
    match name {
        "Pencil" | "Chalk" | "Tilt Shader" | "Dry Paint" => "Dry",
        "Ink Pen" | "Fine Liner" | "Calligraphy" | "Marker" | "Speed Ink" | "Fade Out Ink" | "Ribbon" => "Ink",
        "Hard Round" | "Soft Round" | "Airbrush" => "Basic",
        "Watercolor" | "Wet Wash" => "Wet",
        "Bristle Paint" | "Dry Bristles" => "Paint",
        "Smudge" | "Blender" | "Wet Mix" => "Mixing",
        "Spray" | "Spray Can" | "Foliage" => "Effects",
        _ => "",
    }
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

#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt: [f32; 2],
    /// Degrees the pen is turned around its own axis.
    pub twist: f32,
    /// Seconds, from any start.
    pub time: f64,
}

/// The averaging stabiliser goes over at most this many points.
pub const MAX_AVERAGE: usize = 200;
/// While the pen rests the stabiliser takes this many points a second, about what pens send.
const REST_RATE: f32 = 200.0;
/// Most airbrush dabs for one frame, however late it is.
const AIR_BURST: u32 = 40;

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
    /// What the brush's dynamics have counted so far; None for a brush without.
    run: Option<Box<Run>>,
    /// Brush and background colour, for dabs that work out their own.
    pub ink: [[f32; 3]; 2],
    /// Screen points per document pixel, so the speed is the hand's, not the zoom's.
    pub screen: f32,
    /// Averaging stabiliser: over how many points, 0 for off.
    pub average: usize,
    last: VecDeque<Sample>,
    /// Part of a point owed to the stabiliser while the pen rests.
    owed: f32,
    /// Seconds since the last dab, for the airbrush.
    idle: f32,
}

impl Default for StrokeEngine {
    fn default() -> Self {
        Self { prev: None, smooth: None, raw_last: None, to_next: 0.0, rng: 0x9e37_79b9, dir: 0.0, mirror_x: None, mirror_y: None, string: 0.0, nozzle: None, second: None, second_out: Vec::new(), pixel: None, run: None, ink: [[0.0; 3], [1.0; 3]], screen: 1.0, average: 0, last: VecDeque::new(), owed: 0.0, idle: 0.0 }
    }
}

#[inline(always)]
fn rand(rng: &mut u32) -> f32 {
    let mut x = *rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *rng = x;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl StrokeEngine {
    #[inline(always)]
    fn rand(&mut self) -> f32 {
        rand(&mut self.rng)
    }

    /// The second tip's dabs of a dual brush, to be drained after every call.
    pub fn second_dabs(&mut self) -> &mut Vec<StampInstance> {
        &mut self.second_out
    }

    pub fn begin(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        let rng = &mut self.rng;
        let run = if self.pixel.is_some() { None } else { Run::new(&b.dy.links, &s, &mut || rand(rng)) };
        self.second_out.clear();
        self.second = (b.dual.on && !b.smudge).then(|| {
            // Other random numbers than the first tip, or both would scatter alike.
            let e = StrokeEngine { rng: self.rng.rotate_left(13) ^ 0x5bd1_e995, mirror_x: self.mirror_x, mirror_y: self.mirror_y, screen: self.screen, average: self.average, ..Default::default() };
            Box::new((crate::dual::Dual::brush(b), e))
        });
        if let Some(d) = self.second.as_mut() {
            // Both tips grow and shrink together.
            d.1.start(s, &d.0, run.as_ref().and_then(|r| r.of_size()), &mut self.second_out);
        }
        self.start(s, b, run, out);
    }

    fn start(&mut self, s: Sample, b: &Brush, run: Option<Box<Run>>, out: &mut Vec<StampInstance>) {
        self.run = run;
        self.last.clear();
        (self.owed, self.idle) = (0.0, 0.0);
        self.prev = Some(s);
        self.smooth = Some(s);
        self.raw_last = Some(s);
        self.nozzle = Some(s);
        self.to_next = 0.0;
        self.dir = 0.0;
        if self.linked(b) {
            self.stamp_linked(&s, b, out);
        } else {
            self.stamp(&s, b, out);
        }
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
        let moved = Sample { x: n.x + dx * t, y: n.y + dy * t, ..s };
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
            (d.1.string, d.1.average) = (self.string, self.average);
            d.1.add(s, &d.0, &mut self.second_out);
        }
        self.raw_last = Some(s);
        let Some(s) = self.pull(s) else { return };
        if self.average > 1 {
            return self.averaged(s, b, out);
        }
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

    /// The averaging stabiliser: the brush goes to the mean of the last points, which
    /// trails behind the pen and catches up with it when it rests.
    fn averaged(&mut self, s: Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        let n = self.average.min(MAX_AVERAGE);
        if self.last.is_empty() {
            // Before the first point the pen stood where the stroke began.
            let from = self.smooth.unwrap_or(s);
            self.last.extend(std::iter::repeat_n(from, n));
        }
        self.last.push_back(s);
        while self.last.len() > n {
            self.last.pop_front();
        }
        let mut sum = [0f64; 5];
        for p in &self.last {
            for (k, v) in [p.x, p.y, p.pressure, p.tilt[0], p.tilt[1]].into_iter().enumerate() {
                sum[k] += v as f64;
            }
        }
        let [x, y, pressure, tx, ty] = sum.map(|v| (v / self.last.len() as f64) as f32);
        let sm = Sample { x, y, pressure, tilt: [tx, ty], ..s };
        self.smooth = Some(sm);
        self.segment(sm, b, out);
    }

    /// Where the stabiliser is heading while the pen rests, None once it is there.
    fn behind(&self) -> Option<Sample> {
        let to = if self.string > 0.0 { self.nozzle } else { self.raw_last }?;
        let at = self.smooth?;
        (self.average > 1 && (at.x - to.x).abs() + (at.y - to.y).abs() > 0.05).then_some(to)
    }

    /// Whether something still happens while the pen is down and does not move.
    pub fn rests(&self, b: &Brush) -> bool {
        self.prev.is_some() && (b.dy.air > 0.0 && self.pixel.is_none() || self.behind().is_some())
    }

    /// `dt` seconds pass with the pen down: the stabilised line catches up and the
    /// airbrush goes on spraying.
    pub fn rest(&mut self, dt: f32, b: &Brush, out: &mut Vec<StampInstance>) {
        if let Some(d) = self.second.as_mut() {
            d.1.rest(dt, &d.0, &mut self.second_out);
        }
        let Some(at) = self.prev else { return };
        let mut from = at;
        if let Some(mut to) = self.behind() {
            self.owed += (dt * REST_RATE).min(MAX_AVERAGE as f32);
            to.time += dt as f64;
            while self.owed >= 1.0 {
                self.owed -= 1.0;
                self.averaged(to, b, out);
            }
            from = self.prev.unwrap_or(at);
        } else {
            self.owed = 0.0;
            if let Some(r) = self.run.as_mut() {
                r.rested(dt);
            }
        }
        if b.dy.air > 0.0 && self.pixel.is_none() {
            self.idle += dt;
            let gap = 1.0 / b.dy.air;
            for _ in 0..AIR_BURST {
                if self.idle < gap {
                    return;
                }
                let left = self.idle - gap;
                // Only an airbrush gets here.
                self.stamp_linked(&from, b, out);
                self.idle = left;
            }
            self.idle = 0.0;
        }
    }

    /// Lets the stabilised point catch up with the pen so the line ends where the pen left.
    pub fn end(&mut self, b: &Brush, out: &mut Vec<StampInstance>) {
        if let Some(mut d) = self.second.take() {
            (d.1.string, d.1.average) = (self.string, self.average);
            d.1.end(&d.0, &mut self.second_out);
        }
        if let Some(raw) = self.raw_last.filter(|_| !self.last.is_empty()) {
            for _ in 0..self.last.len() {
                self.averaged(raw, b, out);
            }
        } else if let Some(raw) = self.raw_last {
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
        self.run = None;
        // A long memory is not kept between strokes.
        self.last = VecDeque::new();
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
        let mut d = Self::radius(pressure, b) * 2.0;
        if let Some(r) = &self.run {
            d *= r.step_size;
        }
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
        if let Some(r) = self.run.as_mut() {
            r.moved(len * self.screen, s.time);
        }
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
        let linked = self.linked(b);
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
            if linked {
                if let Some(r) = self.run.as_mut() {
                    r.at(t, self.to_next);
                }
                self.stamp_linked(&p, b, out);
            } else {
                self.stamp(&p, b, out);
            }
            self.to_next += self.step(p.pressure, b);
        }
        self.to_next -= len;
        if let Some(r) = self.run.as_mut() {
            r.passed(len);
        }
        self.prev = Some(s);
    }

    /// Whether the brush needs more than the plain settings. Whole pixels never do.
    fn linked(&self, b: &Brush) -> bool {
        self.pixel.is_none() && (self.run.is_some() || b.dy.flip != [false; 2] || b.dy.air > 0.0)
    }

    #[inline(always)]
    fn stamp(&mut self, s: &Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        if self.pixel.is_some() {
            self.pixel_to(*s, b, out);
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
            hardness: b.hardness.clamp(0.0, 1.0) + b.hairs(),
            flow: flow.clamp(0.0, 1.0),
            opacity: (1.0 - b.opacity_pressure * (1.0 - s.pressure)).clamp(0.0, 1.0),
            seed: self.rand(),
        };
        self.place(base, out);
    }

    /// `stamp` for a brush with dynamics: the same settings, then what the links make of
    /// them.
    #[inline(never)]
    fn stamp_linked(&mut self, s: &Sample, b: &Brush, out: &mut Vec<StampInstance>) {
        use std::f32::consts::{PI, TAU};
        self.idle = 0.0;
        let rng = &mut self.rng;
        let m = self.run.as_mut().map_or(sensors::Mods::NONE, |r| r.dab(s, self.dir, &mut || rand(rng)));
        let mut radius = Self::radius(s.pressure, b) * m.size;
        if b.size_jitter > 0.0 {
            radius *= 1.0 - b.size_jitter * self.rand();
        }
        let flow = b.flow * (1.0 - b.flow_pressure * (1.0 - s.pressure)) * m.flow;
        let mut angle = b.angle.to_radians() + m.angle;
        match b.angle_mode {
            AngleMode::Fixed => {}
            AngleMode::Direction => angle += self.dir,
            AngleMode::Tilt if s.tilt[0].abs() + s.tilt[1].abs() > 2.0 => angle += s.tilt[1].atan2(s.tilt[0]),
            AngleMode::Tilt => {}
        }
        if b.angle_jitter > 0.0 {
            angle += (self.rand() - 0.5) * TAU * b.angle_jitter;
        }
        let (mut x, mut y) = (s.x, s.y);
        if b.scatter > 0.0 {
            let r = self.rand().sqrt() * b.scatter * m.scatter * radius * 2.0;
            let a = self.rand() * TAU;
            x += r * a.cos();
            y += r * a.sin();
        }
        let flip = [b.dy.flip[0] ^ m.flip[0], b.dy.flip[1] ^ m.flip[1]];
        // Upside down is sideways and half a turn. A mirrored tip has a negative roundness.
        if flip[1] {
            angle += PI;
        }
        let side = if flip[0] ^ flip[1] { -1.0 } else { 1.0 };
        let mut seed = self.rand();
        if self.run.as_ref().is_some_and(|r| r.tint) {
            seed = sensors::pack_colour(sensors::colour(&self.ink, [b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter], seed, &m));
        }
        let base = StampInstance {
            pos: [x, y],
            radius,
            angle,
            roundness: (b.roundness * m.roundness).clamp(0.05, 1.0) * side,
            hardness: (b.hardness * m.hardness).clamp(0.0, 1.0) + b.hairs(),
            flow: flow.clamp(0.0, 1.0),
            opacity: ((1.0 - b.opacity_pressure * (1.0 - s.pressure)) * m.opacity).clamp(0.0, 1.0),
            seed,
        };
        self.place(base, out);
    }

    /// Puts a dab down, and its twins across the symmetry axes.
    #[inline(always)]
    fn place(&self, base: StampInstance, out: &mut Vec<StampInstance>) {
        let ([x, y], angle) = (base.pos, base.angle);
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

    /// Stored presets get the new built-in ones once, behind their own; deleted ones stay
    /// away afterwards.
    #[test]
    fn new_built_in_brushes_come_once() {
        let line = |b: &Brush| format!("B\t{}\n", b.to_line());
        let mine = Brush { size: 33.0, ..Brush::base("Mine") };
        let mut chalk = presets()[8].clone();
        (chalk.tags, chalk.size) = (String::new(), 77.0);
        let old = line(&mine) + &line(&chalk) + "E\t" + &eraser_presets()[0].to_line();
        let (b, e) = read_presets(&old);
        assert_eq!((b.len(), e.len()), (2 + presets().len() - OLD_PRESETS, 1));
        assert!(b[0] == mine && b[1].size == 77.0 && b[1].tags == "Dry" && b[2].name == "Tilt Shader");
        assert_eq!(read_presets(&format!("V\t2\n{old}")).0.len(), 2);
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
        let at = |x: f32| Sample { x, y: 0.5 * x, pressure: 1.0, tilt: [0.0, 0.0], ..Default::default() };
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
        let at = |x: f32, y: f32| Sample { x, y, pressure: 1.0, tilt: [0.0, 0.0], ..Default::default() };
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
        let at = |x: f32| Sample { x, y: 0.0, pressure: 1.0, tilt: [0.0, 0.0], ..Default::default() };
        let mut e = StrokeEngine::default();
        let mut out = Vec::new();
        e.begin(at(0.0), &b, &mut out);
        e.add(at(5.0), &b, &mut out);
        assert!(out.len() > 1 && e.string_ends().is_none());
    }

    fn dabs(out: &[StampInstance]) -> &[u32] {
        bytemuck::cast_slice(out)
    }

    /// Brushes from before dynamics place the very same dabs as they did in 0.3.1, whatever
    /// else is set.
    #[test]
    fn old_brushes_paint_as_before_bit_for_bit() {
        let old = presets().into_iter().take(16).chain(eraser_presets());
        let mut n = 0;
        for b in old {
            for (mirror, string) in [(None, 0.0), (Some(200.0), 0.0), (None, 25.0)] {
                let mut was = crate::brush_ref::StrokeEngine::default();
                (was.mirror_x, was.mirror_y, was.string) = (mirror, mirror, string);
                let mut is = StrokeEngine { mirror_x: mirror, mirror_y: mirror, string, screen: 0.7, ink: [[0.3; 3]; 2], ..Default::default() };
                let (mut a, mut c) = (Vec::new(), Vec::new());
                for stroke in 0..3 {
                    let at = |k: usize| {
                        let t = k as f32 / 60.0;
                        Sample { x: 40.0 + t * 700.0, y: 200.0 + (t * 9.0 + stroke as f32).sin() * 120.0, pressure: (t * 3.0).sin().abs(), tilt: [t * 50.0 - 20.0, 15.0], twist: t * 300.0, time: t as f64 }
                    };
                    was.begin(at(0), &b, &mut a);
                    is.begin(at(0), &b, &mut c);
                    for k in 1..=60 {
                        was.add(at(k), &b, &mut a);
                        is.add(at(k), &b, &mut c);
                        assert!(!is.rests(&b));
                    }
                    was.end(&b, &mut a);
                    is.end(&b, &mut c);
                    a.append(was.second_dabs());
                    c.append(is.second_dabs());
                }
                assert!(a.len() > 100 && dabs(&a) == dabs(&c), "{} {mirror:?} {string}", b.name);
                n += a.len();
            }
        }
        assert!(n > 50_000, "{n}");
    }

    fn line(e: &mut StrokeEngine, b: &Brush, n: usize, to: f32) -> Vec<StampInstance> {
        let mut out = Vec::new();
        let at = |k: usize| Sample { x: to * k as f32 / n as f32, y: 0.0, pressure: 1.0, time: k as f64 * 0.005, ..Default::default() };
        e.begin(at(0), b, &mut out);
        (1..=n).for_each(|k| e.add(at(k), b, &mut out));
        out
    }

    fn plain(name: &str) -> Brush {
        Brush { size: 10.0, size_pressure: 0.0, smoothing: 0.0, spacing: 0.1, ..Brush::base(name) }
    }

    #[test]
    fn the_average_trails_behind_and_catches_up_when_the_pen_rests() {
        let b = plain("Average");
        let mut e = StrokeEngine { average: 40, ..Default::default() };
        let mut out = line(&mut e, &b, 100, 400.0);
        let x = |o: &[StampInstance]| o.last().map_or(0.0, |d| d.pos[0]);
        // The mean of the last forty points, four pixels apart.
        assert!((x(&out) - (400.0 - 78.0)).abs() < 1.5, "{}", x(&out));
        assert!(e.rests(&b));
        e.rest(0.1, &b, &mut out);
        let half = x(&out);
        assert!(half > 340.0 && half < 395.0, "{half}");
        e.rest(0.2, &b, &mut out);
        assert!((x(&out) - 400.0).abs() < 1.1 && !e.rests(&b), "{}", x(&out));
        e.end(&b, &mut out);
        // Lifting in the middle ends the line at the pen as well.
        let mut out = line(&mut e, &b, 100, 400.0);
        e.end(&b, &mut out);
        assert!((x(&out) - 400.0).abs() < 1.1 && out.windows(2).all(|w| w[1].pos[0] - w[0].pos[0] < 1.01));
        assert_eq!(e.last.capacity(), 0);
        // A shaking hand comes out nearly straight.
        let shake = |average: usize| {
            let mut e = StrokeEngine { average, ..Default::default() };
            let mut out = Vec::new();
            let at = |k: usize| Sample { x: k as f32 * 3.0, y: (k as f32 * 1.3).sin() * 6.0, pressure: 1.0, ..Default::default() };
            e.begin(at(0), &b, &mut out);
            (1..200).for_each(|k| e.add(at(k), &b, &mut out));
            out.iter().skip(200).map(|d| d.pos[1].abs()).fold(0.0, f32::max)
        };
        assert!(shake(0) > 5.0 && shake(30) < 0.6, "{} {}", shake(0), shake(30));
    }

    #[test]
    fn the_airbrush_sprays_on_while_the_pen_rests() {
        let b = Brush { dy: Dynamics { air: 50.0, ..Default::default() }, ..plain("Air") };
        let mut e = StrokeEngine::default();
        let mut out = line(&mut e, &b, 10, 50.0);
        let n = out.len();
        for _ in 0..60 {
            e.rest(1.0 / 60.0, &b, &mut out);
        }
        assert!((49..=51).contains(&(out.len() - n)), "{}", out.len() - n);
        assert!(out[n..].iter().all(|d| d.pos == [50.0, 0.0]));
        // A frame that took far too long does not empty the can.
        e.rest(100.0, &b, &mut out);
        assert!(out.len() < n + 51 + 41);
        e.end(&b, &mut out);
        assert!(!e.rests(&b));
        let n = out.len();
        e.rest(1.0, &b, &mut out);
        assert_eq!(out.len(), n);
    }

    #[test]
    fn links_reach_the_dabs() {
        use crate::sensors::{Link, Sensor};
        let with = |l: Link| Brush { dy: Dynamics::links([l]), ..plain("Links") };
        let run = |b: &Brush| line(&mut StrokeEngine::default(), b, 50, 300.0);
        // Thinner over the way, and the dabs get closer together with it.
        let o = run(&with(Link::new(Param::Size, Sensor::Distance, 1.0).falling().over(200.0)));
        let gap = |i: usize| o[i + 1].pos[0] - o[i].pos[0];
        assert!(o[0].radius == 5.0 && (o.iter().find(|d| d.pos[0] > 100.0).unwrap().radius - 2.5).abs() < 0.05);
        assert!(gap(0) > 0.9 && gap(120) < 0.7);
        assert!(o.iter().filter(|d| d.pos[0] > 201.0).all(|d| d.radius == 0.0));
        // Speed: 300 px in 0.25 s, at half the zoom 600 points a second.
        let b = with(Link::new(Param::Flow, Sensor::Speed, 1.0).over(1200.0));
        let o = line(&mut StrokeEngine { screen: 0.5, ..Default::default() }, &b, 50, 300.0);
        assert!((o.last().unwrap().flow - 0.5).abs() < 0.02, "{}", o.last().unwrap().flow);
        // Turned over: mirrored sideways, or mirrored and turned by half.
        for (flip, side, turn) in [([false, false], 1.0, 0.0), ([true, false], -1.0, 0.0), ([false, true], -1.0, std::f32::consts::PI), ([true, true], 1.0, std::f32::consts::PI)] {
            let o = run(&Brush { roundness: 0.5, dy: Dynamics { flip, ..Default::default() }, ..plain("Flip") });
            assert!(o.iter().all(|d| d.roundness == 0.5 * side && d.angle == turn), "{flip:?}");
        }
        let o = run(&with(Link::new(Param::FlipX, Sensor::RandomDab, 1.0)));
        let left = o.iter().filter(|d| d.roundness < 0.0).count();
        assert!(left > o.len() / 3 && left < o.len() * 2 / 3);
        // Colours travel in the seed.
        let b = with(Link::new(Param::Mix, Sensor::Distance, 1.0).over(300.0));
        let o = line(&mut StrokeEngine { ink: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], ..Default::default() }, &b, 50, 300.0);
        let c = sensors::unpack_colour(o.iter().find(|d| d.pos[0] >= 150.0).unwrap().seed);
        assert!((c[0] - 0.5).abs() < 0.01 && c[1] == 0.0 && (c[2] - 0.5).abs() < 0.01, "{c:?}");
        // The second tip shrinks with the first.
        let mut b = with(Link::new(Param::Size, Sensor::Distance, 1.0).falling().over(200.0));
        b.dual = crate::dual::Dual { on: true, size: 0.5, scatter: 0.0, ..Default::default() };
        let mut e = StrokeEngine::default();
        line(&mut e, &b, 50, 100.0);
        let s = std::mem::take(e.second_dabs());
        assert!(s[0].radius == 2.5 && s.last().unwrap().radius < 1.4);
    }

    #[test]
    fn dynamics_tags_and_favourites_are_kept_and_old_versions_skip_them() {
        use crate::sensors::{Link, Sensor};
        let b = Brush { tags: "Ink, my\tone".into(), fav: true, dy: Dynamics { wet: 0.5, ..Dynamics::links([Link::new(Param::Hue, Sensor::Speed, -0.2)]) }, ..plain("Kept") };
        let line = b.to_line();
        let back = Brush::from_line(&line).unwrap();
        assert_eq!(back, Brush { tags: "Ink, myone".into(), ..b.clone() });
        assert!(back.has_tag("ink") && back.has_tag("myone") && !back.has_tag("in"));
        // 0.3 reads the first ten columns.
        assert_eq!(line.split('\t').take(10).collect::<Vec<_>>().join("\t"), plain("Kept").to_line());
        assert_eq!(Brush { tags: String::new(), ..presets()[0].clone() }.to_line().split('\t').count(), 10);
    }
}
