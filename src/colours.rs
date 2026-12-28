//! Colour arithmetic for the colour panel: colour models, harmonies, gamut masks, shades
//! and picking a few typical colours out of a picture. Nothing here touches the window.

use crate::app::{hsv_to_rgb, rgb_to_hsv};

const TAU: f32 = std::f32::consts::TAU;

// ---------- models ----------

/// The rows of sliders: name and the letters in front of them.
pub const MODELS: [(&str, &[&str]); 5] = [("HSV", &["H", "S", "V"]), ("HSL", &["H", "S", "L"]), ("OKLCH", &["L", "C", "H"]), ("RGB", &["R", "G", "B"]), ("CMYK", &["C", "M", "Y", "K"])];
/// Most chroma the OKLCH slider reaches; sRGB ends at about 0.32.
pub const MAX_CHROMA: f32 = 0.33;

pub fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let [h, _, mx] = rgb_to_hsv(c);
    let mn = c[0].min(c[1]).min(c[2]);
    let l = (mx + mn) * 0.5;
    let room = 1.0 - (2.0 * l - 1.0).abs();
    [h, if room <= 1e-6 { 0.0 } else { ((mx - mn) / room).min(1.0) }, l]
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let v = l + s * l.min(1.0 - l);
    hsv_to_rgb(h, if v <= 0.0 { 0.0 } else { 2.0 * (1.0 - l / v) }, v)
}

/// The sRGB curve, either way.
pub fn linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Lightness, chroma and hue (0..1, 0.. about 0.32, 0..1).
pub fn rgb_to_oklch(c: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = c.map(linear);
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_993 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_55 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let bb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    let chroma = a.hypot(bb);
    let hue = if chroma < 1e-4 { 0.0 } else { (bb.atan2(a) / TAU).rem_euclid(1.0) };
    [0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, chroma, hue]
}

fn oklch_open(l: f32, c: f32, h: f32) -> [f32; 3] {
    let (s, k) = (h * TAU).sin_cos();
    let (a, b) = (c * k, c * s);
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l, m, s) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s, -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s, -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s]
}

/// The colour, with only as much chroma as the screen can show at that lightness and hue.
pub fn oklch_to_rgb(l: f32, c: f32, h: f32) -> [f32; 3] {
    let l = l.clamp(0.0, 1.0);
    let fits = |v: [f32; 3]| v.iter().all(|x| (-0.0005..=1.0005).contains(x));
    let mut v = oklch_open(l, c, h);
    if !fits(v) {
        let (mut lo, mut hi) = (0.0, c);
        for _ in 0..14 {
            let mid = (lo + hi) * 0.5;
            if fits(oklch_open(l, mid, h)) { lo = mid } else { hi = mid }
        }
        v = oklch_open(l, lo, h);
    }
    v.map(|x| encode(x.clamp(0.0, 1.0)))
}

/// Plain CMYK without a printer's profile: as much black as fits.
pub fn rgb_to_cmyk(c: [f32; 3]) -> [f32; 4] {
    let k = 1.0 - c[0].max(c[1]).max(c[2]);
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let v = c.map(|x| ((1.0 - x - k) / (1.0 - k)).clamp(0.0, 1.0));
    [v[0], v[1], v[2], k]
}

pub fn cmyk_to_rgb(c: [f32; 4]) -> [f32; 3] {
    std::array::from_fn(|i| ((1.0 - c[i]) * (1.0 - c[3])).clamp(0.0, 1.0))
}

/// CIE Lab as Photoshop's files have it (white point D50).
pub fn lab_to_rgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let f = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * 3.0 * (6.0f32 / 29.0).powi(2) };
    let (x, y, z) = (0.964_22 * f(fy + a / 500.0), f(fy), 0.825_21 * f(fy - b / 200.0));
    // D50 to linear sRGB, Bradford adapted.
    let v = [3.133_856 * x - 1.616_867 * y - 0.490_615 * z, -0.978_768 * x + 1.916_142 * y + 0.033_454 * z, 0.071_945 * x - 0.228_991 * y + 1.405_243 * z];
    v.map(|v| encode(v.clamp(0.0, 1.0)))
}

/// Model `m`'s values of a colour, as they stand on its sliders (0..1 each).
pub fn to_model(m: usize, c: [f32; 3]) -> [f32; 4] {
    let three = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
    match m {
        0 => three(rgb_to_hsv(c)),
        1 => three(rgb_to_hsl(c)),
        2 => {
            let [l, k, h] = rgb_to_oklch(c);
            [l, k / MAX_CHROMA, h, 0.0]
        }
        3 => three(c),
        _ => rgb_to_cmyk(c),
    }
}

pub fn from_model(m: usize, v: [f32; 4]) -> [f32; 3] {
    match m {
        0 => hsv_to_rgb(v[0], v[1], v[2]),
        1 => hsl_to_rgb(v[0], v[1], v[2]),
        2 => oklch_to_rgb(v[0], v[1] * MAX_CHROMA, v[2]),
        3 => [v[0], v[1], v[2]],
        _ => cmyk_to_rgb(v),
    }
}

/// The largest number a slider shows.
pub fn span(m: usize, i: usize) -> f32 {
    match (m, i) {
        (0 | 1, 0) | (2, 2) => 360.0,
        (3, _) => 255.0,
        (2, 1) => MAX_CHROMA * 100.0,
        _ => 100.0,
    }
}

/// What the sliders show. A grey has no hue and black no saturation, so what was last set
/// there stays until the colour changes from somewhere else.
#[derive(Clone, Default)]
pub struct Sliders {
    pub vals: [[f32; 4]; 5],
    seen: Option<[f32; 3]>,
}

impl Sliders {
    /// The colour is `c` now. `from`: the model whose slider made it.
    pub fn follow(&mut self, c: [f32; 3], from: Option<usize>) {
        if self.seen == Some(c) && from.is_none() {
            return;
        }
        self.seen = Some(c);
        for m in 0..MODELS.len() {
            if Some(m) == from {
                continue;
            }
            let old = self.vals[m];
            let mut v = to_model(m, c);
            let grey = c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]) < 1e-4;
            match m {
                0 | 1 if grey => {
                    v[0] = old[0];
                    if v[2] <= 0.0 {
                        v[1] = old[1];
                    }
                }
                2 if v[1] * MAX_CHROMA < 1e-3 => v[2] = old[2],
                _ => {}
            }
            self.vals[m] = v;
        }
    }
}

// ---------- harmonies ----------

/// Name and the other hues, in degrees from the colour itself.
pub const HARMONIES: [(&str, &[f32]); 7] = [
    ("No harmony", &[]),
    ("Complementary", &[180.0]),
    ("Analogous", &[-30.0, 30.0]),
    ("Triad", &[120.0, 240.0]),
    ("Split complementary", &[150.0, 210.0]),
    ("Square", &[90.0, 180.0, 270.0]),
    ("Rectangle", &[60.0, 180.0, 240.0]),
];

/// The colours that go with `hsv` in harmony `k`, without the colour itself.
pub fn harmony(k: usize, hsv: [f32; 3]) -> Vec<[f32; 3]> {
    HARMONIES[k.min(HARMONIES.len() - 1)].1.iter().map(|d| [(hsv[0] + d / 360.0).rem_euclid(1.0), hsv[1], hsv[2]]).collect()
}

// ---------- gamut masks ----------

pub type Point = [f32; 2];

/// Shapes on the hue and saturation disc (radius 1, hue 0 at the top, clockwise): only
/// colours inside them can be picked.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub shapes: Vec<Vec<Point>>,
    /// Degrees the shapes are turned by.
    pub turn: f32,
}

pub const MASKS: [&str; 6] = ["Triad", "Mood", "Complementary", "Split complementary", "Accent", "Square"];

fn polar(r: f32, deg: f32) -> Point {
    let (s, c) = deg.to_radians().sin_cos();
    [r * s, -r * c]
}

/// Where a hue (0..1) and saturation sit on the disc, and back.
pub fn on_disc(h: f32, s: f32) -> Point {
    polar(s, h * 360.0)
}

pub fn from_disc(p: Point) -> [f32; 2] {
    let r = p[0].hypot(p[1]);
    [if r < 1e-6 { 0.0 } else { (p[0].atan2(-p[1]) / TAU).rem_euclid(1.0) }, r.min(1.0)]
}

fn inside(poly: &[Point], p: Point) -> bool {
    let mut hit = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            hit = !hit;
        }
    }
    hit
}

fn on_edge(a: Point, b: Point, p: Point) -> Point {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l <= 1e-12 { 0.0 } else { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l).clamp(0.0, 1.0) };
    [a[0] + d[0] * t, a[1] + d[1] * t]
}

impl Mask {
    pub fn preset(k: usize) -> Self {
        let p = |v: &[(f32, f32)]| v.iter().map(|&(r, d)| polar(r, d)).collect::<Vec<_>>();
        let shapes = match k {
            0 => vec![p(&[(0.9, 0.0), (0.9, 120.0), (0.9, 240.0)])],
            1 => vec![p(&[(0.95, 0.0), (0.45, 110.0), (0.45, 250.0)])],
            2 => vec![p(&[(0.95, 0.0), (0.22, 90.0), (0.95, 180.0), (0.22, 270.0)])],
            3 => vec![p(&[(0.95, 0.0), (0.9, 150.0), (0.9, 210.0)])],
            4 => vec![p(&[(0.95, -28.0), (0.95, 28.0), (0.12, 180.0)]), p(&[(0.95, 170.0), (0.95, 190.0), (0.7, 187.0), (0.7, 173.0)])],
            _ => vec![p(&[(0.9, 0.0), (0.9, 90.0), (0.9, 180.0), (0.9, 270.0)])],
        };
        Self { shapes, turn: 0.0 }
    }

    /// The shapes as they lie on the disc.
    pub fn turned(&self) -> Vec<Vec<Point>> {
        self.shapes.iter().map(|s| s.iter().map(|p| turn(*p, self.turn)).collect()).collect()
    }

    /// Moves corner `i` of shape `s` to `p` on the disc.
    pub fn pull(&mut self, s: usize, i: usize, p: Point) {
        let r = p[0].hypot(p[1]).max(1.0);
        if let Some(q) = self.shapes.get_mut(s).and_then(|v| v.get_mut(i)) {
            *q = turn([p[0] / r, p[1] / r], -self.turn);
        }
    }

    pub fn allows(&self, p: Point) -> bool {
        self.turned().iter().any(|s| inside(s, p))
    }

    /// The nearest point that may be picked.
    pub fn clamp(&self, p: Point) -> Point {
        if self.allows(p) {
            return p;
        }
        let shapes = self.turned();
        let far = |q: &Point| (q[0] - p[0]).hypot(q[1] - p[1]);
        shapes.iter().flat_map(|s| (0..s.len()).map(|i| on_edge(s[i], s[(i + 1) % s.len()], p))).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(p)
    }

    pub fn to_text(&self) -> String {
        let shapes: Vec<String> = self.shapes.iter().map(|s| s.iter().map(|p| format!("{:.4} {:.4}", p[0], p[1])).collect::<Vec<_>>().join(" ")).collect();
        format!("{:.1};{}", self.turn, shapes.join("|"))
    }

    pub fn from_text(t: &str) -> Option<Self> {
        let (turn, rest) = t.split_once(';')?;
        let shapes: Vec<Vec<Point>> = rest
            .split('|')
            .take(8)
            .map(|s| {
                let v: Vec<f32> = s.split(' ').filter_map(|x| x.parse().ok()).filter(|x: &f32| x.is_finite()).map(|x| x.clamp(-1.0, 1.0)).collect();
                v.chunks_exact(2).take(16).map(|c| [c[0], c[1]]).collect()
            })
            .filter(|s: &Vec<Point>| s.len() >= 3)
            .collect();
        let turn = turn.parse().ok().filter(|v: &f32| v.is_finite())?;
        (!shapes.is_empty()).then_some(Self { shapes, turn })
    }
}

fn turn(p: Point, deg: f32) -> Point {
    let (s, c) = deg.to_radians().sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c]
}

// ---------- shades ----------

pub const SHADES: [&str; 5] = ["Light", "Colour", "Hue", "Warmth", "Mix"];
/// Patches in a row; the colour itself is the middle one.
pub const PATCHES: usize = 9;

/// Two colours mixed the way light mixes.
pub fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| encode(linear(a[i]) + (linear(b[i]) - linear(a[i])) * t))
}

/// Patch `i` of row `row`: what `c` becomes. `other` is the colour the last row leads to.
pub fn shade(row: usize, i: usize, c: [f32; 3], other: [f32; 3]) -> [f32; 3] {
    let t = i as f32 / (PATCHES - 1) as f32 * 2.0 - 1.0;
    if t == 0.0 {
        return c;
    }
    let [l, k, h] = rgb_to_oklch(c);
    match row {
        0 => oklch_to_rgb(if t < 0.0 { l * (1.0 + t * 0.8) } else { l + (1.0 - l) * t * 0.9 }, k, h),
        1 => oklch_to_rgb(l, if t < 0.0 { k * (1.0 + t) } else { k + (MAX_CHROMA - k) * t * 0.8 }, h),
        2 => oklch_to_rgb(l, k, h + t / 6.0),
        3 => {
            // Towards the light of a lamp or of the sky, the lightness stays.
            let to = if t < 0.0 { [0.35, 0.6, 1.0] } else { [1.0, 0.6, 0.2] };
            let v = rgb_to_oklch(blend(c, to, t.abs() * 0.45));
            oklch_to_rgb(l, v[1], v[2])
        }
        _ => {
            // From the colour on the left to the other one on the right.
            blend(c, other, (t + 1.0) * 0.5)
        }
    }
}

// ---------- typical colours ----------

/// Up to `n` typical colours of `px` (premultiplied RGBA, 8 bit), by lightness. Boxes of
/// colours are split where they spread most, then every colour goes to its nearest one.
pub fn typical(px: &[u8], n: usize) -> Vec<[f32; 3]> {
    // Five bits a channel are plenty, and the table stays small whatever the picture.
    let mut bins = vec![[0u64; 4]; 1 << 15];
    for p in px.chunks_exact(4).filter(|p| p[3] >= 128) {
        let c = [0, 1, 2].map(|i| (p[i] as u32 * 255 / p[3] as u32).min(255));
        let b = &mut bins[((c[0] >> 3) << 10 | (c[1] >> 3) << 5 | c[2] >> 3) as usize];
        b[3] += 1;
        for i in 0..3 {
            b[i] += c[i] as u64;
        }
    }
    let mut all: Vec<([f32; 3], f32)> = bins.iter().filter(|b| b[3] > 0).map(|b| ([0, 1, 2].map(|i| b[i] as f32 / b[3] as f32 / 255.0), b[3] as f32)).collect();
    drop(bins);
    if all.is_empty() || n == 0 {
        return Vec::new();
    }
    let mean = |v: &[([f32; 3], f32)]| {
        let w: f32 = v.iter().map(|c| c.1).sum();
        [0, 1, 2].map(|i| v.iter().map(|c| c.0[i] * c.1).sum::<f32>() / w)
    };
    // Weighted spread along each channel, the widest one says where to cut.
    let spread = |v: &[([f32; 3], f32)]| {
        let m = mean(v);
        let s = [0, 1, 2].map(|i| v.iter().map(|c| (c.0[i] - m[i]).powi(2) * c.1.sqrt()).sum::<f32>());
        let k = (0..3).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap_or(0);
        (k, s[k], m[k])
    };
    let mut boxes = vec![(0, all.len(), spread(&all))];
    while boxes.len() < n {
        let Some(k) = (0..boxes.len()).filter(|&k| boxes[k].1 - boxes[k].0 > 1).max_by(|a, b| boxes[*a].2.1.total_cmp(&boxes[*b].2.1)) else { break };
        let (a, b, (axis, s, m)) = boxes[k];
        if s <= 1e-6 {
            break;
        }
        all[a..b].sort_by(|x, y| x.0[axis].total_cmp(&y.0[axis]));
        let cut = a + all[a..b].partition_point(|c| c.0[axis] <= m).clamp(1, b - a - 1);
        boxes[k] = (a, cut, spread(&all[a..cut]));
        boxes.push((cut, b, spread(&all[cut..b])));
    }
    let mut out: Vec<[f32; 3]> = boxes.iter().map(|b| mean(&all[b.0..b.1])).collect();
    for _ in 0..4 {
        let mut sum = vec![[0f32; 4]; out.len()];
        for (c, w) in &all {
            let d = |o: &[f32; 3]| (0..3).map(|i| (o[i] - c[i]).powi(2)).sum::<f32>();
            let k = (0..out.len()).min_by(|a, b| d(&out[*a]).total_cmp(&d(&out[*b]))).unwrap_or(0);
            for i in 0..3 {
                sum[k][i] += c[i] * w;
            }
            sum[k][3] += w;
        }
        for (o, s) in out.iter_mut().zip(&sum).filter(|(_, s)| s[3] > 0.0) {
            *o = [0, 1, 2].map(|i| s[i] / s[3]);
        }
    }
    out.sort_by(|a, b| rgb_to_oklch(*a)[0].total_cmp(&rgb_to_oklch(*b)[0]));
    out.dedup_by(|a, b| (0..3).all(|i| (a[i] - b[i]).abs() < 0.004));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3], e: f32) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < e)
    }

    #[test]
    fn every_model_leads_back_to_the_colour() {
        for r in 0..6 {
            for g in 0..6 {
                for b in 0..6 {
                    let c = [r, g, b].map(|v| v as f32 / 5.0);
                    for m in 0..MODELS.len() {
                        let v = to_model(m, c);
                        assert!(v.iter().all(|x| (-0.001..=1.001).contains(x)), "{m} {c:?} {v:?}");
                        assert!(near(from_model(m, v), c, 0.003), "{m} {c:?} {v:?} {:?}", from_model(m, v));
                    }
                }
            }
        }
        // Known values: OKLCH of pure red, HSL and CMYK of an orange, Lab of a middle grey.
        let red = rgb_to_oklch([1.0, 0.0, 0.0]);
        assert!((red[0] - 0.628).abs() < 0.001 && (red[1] - 0.2577).abs() < 0.001 && (red[2] * 360.0 - 29.23).abs() < 0.1, "{red:?}");
        assert!(near(rgb_to_hsl([1.0, 0.5, 0.0]), [30.0 / 360.0, 1.0, 0.5], 0.001));
        assert_eq!(rgb_to_cmyk([1.0, 0.5, 0.0]), [0.0, 0.5, 1.0, 0.0]);
        assert!(near(lab_to_rgb(53.585, 0.0, 0.0), [0.5; 3], 0.003) && near(lab_to_rgb(100.0, 0.0, 0.0), [1.0; 3], 0.003));
        // Too much chroma is taken back, the hue stays.
        let v = rgb_to_oklch(oklch_to_rgb(0.7, 0.33, 0.4));
        assert!((v[0] - 0.7).abs() < 0.01 && (v[2] - 0.4).abs() < 0.01 && v[1] < 0.3, "{v:?}");
    }

    #[test]
    fn sliders_keep_a_hue_that_grey_does_not_have() {
        let mut s = Sliders::default();
        s.follow(hsv_to_rgb(0.6, 0.8, 0.9), None);
        s.vals[0][1] = 0.0;
        s.follow(from_model(0, s.vals[0]), Some(0));
        assert!((s.vals[0][0] - 0.6).abs() < 0.001 && (s.vals[1][0] - 0.6).abs() < 0.001 && s.vals[3][0] == s.vals[3][1]);
        s.follow([0.0; 3], None);
        assert!((s.vals[0][0] - 0.6).abs() < 0.001 && s.vals[4] == [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn harmonies_turn_the_hue() {
        assert!(harmony(0, [0.2, 1.0, 1.0]).is_empty());
        let c = harmony(1, [0.75, 0.5, 0.6]);
        assert!(c.len() == 1 && near(c[0], [0.25, 0.5, 0.6], 1e-5));
        assert!(near(harmony(3, [0.9, 1.0, 1.0])[1], [0.9 + 240.0 / 360.0 - 1.0, 1.0, 1.0], 1e-5));
    }

    #[test]
    fn a_gamut_mask_holds_colours_back() {
        for (h, s) in [(0.0, 0.5), (0.3, 1.0), (0.77, 0.2)] {
            let b = from_disc(on_disc(h, s));
            assert!((b[0] - h).abs() < 1e-4 && (b[1] - s).abs() < 1e-4);
        }
        for k in 0..MASKS.len() {
            let m = Mask::preset(k);
            let back = Mask::from_text(&m.to_text()).unwrap();
            assert!(back.shapes.len() == m.shapes.len() && back.allows([0.0, -0.8]) == m.allows([0.0, -0.8]));
        }
        let mut m = Mask::preset(0);
        assert!(m.allows([0.0, 0.0]) && m.allows([0.0, -0.8]) && !m.allows([0.0, 0.8]));
        let p = m.clamp([0.0, 0.8]);
        assert!(p[0].abs() < 1e-4 && (p[1] - 0.45).abs() < 1e-3, "{p:?}");
        assert_eq!(m.clamp([0.1, 0.1]), [0.1, 0.1]);
        // Turned by 60 degrees the corner points the other way.
        m.turn = 60.0;
        assert!(m.allows([0.0, 0.8]) && !m.allows([0.0, -0.8]));
        m.pull(0, 0, [2.0, 0.0]);
        assert!((m.turned()[0][0][0] - 1.0).abs() < 1e-4);
        for t in ["", ";", "x;1 2 3", "0;1 2 3 4", "nan;0 0 1 0 1 1"] {
            assert_eq!(Mask::from_text(t), None, "{t}");
        }
    }

    #[test]
    fn shades_lead_away_from_the_colour_in_the_middle() {
        let c = [0.6, 0.3, 0.2];
        for row in 0..4 {
            assert_eq!(shade(row, PATCHES / 2, c, [0.0; 3]), c);
        }
        let l = |i| rgb_to_oklch(shade(0, i, c, [0.0; 3]))[0];
        assert!((1..PATCHES).all(|i| l(i) > l(i - 1)));
        let k = |i| rgb_to_oklch(shade(1, i, c, [0.0; 3]))[1];
        assert!(k(0) < 0.002 && k(8) > k(4));
        assert!(shade(3, 0, [0.5; 3], [0.0; 3])[2] > shade(3, 8, [0.5; 3], [0.0; 3])[2] + 0.1);
        assert!(near(shade(4, 0, c, [1.0; 3]), c, 1e-3) && near(shade(4, 8, c, [1.0; 3]), [1.0; 3], 1e-3));
    }

    #[test]
    fn a_picture_gives_its_typical_colours() {
        let mut px = Vec::new();
        for (c, n) in [([200u8, 30, 30, 255], 500), ([20, 40, 180, 255], 60), ([250, 250, 250, 255], 900), ([9, 9, 9, 20], 5000)] {
            (0..n).for_each(|_| px.extend_from_slice(&c));
        }
        let v = typical(&px, 8);
        assert_eq!(v.len(), 3, "{v:?}");
        assert!(near(v[0], [20.0 / 255.0, 40.0 / 255.0, 180.0 / 255.0], 0.01) && near(v[2], [250.0 / 255.0; 3], 0.01));
        assert!(typical(&[0; 16], 8).is_empty() && typical(&px, 2).len() == 2);
    }
}
