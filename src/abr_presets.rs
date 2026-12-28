//! The brush presets inside Photoshop's .abr files (version 6 and up): shape, dynamics,
//! texture, dual brush and colour settings from the "desc" section, and the patterns the
//! textures use from "patt". Presets are read one after the other, so only one is ever
//! unpacked. The pen's wheel counts as its turn, bristle tips become fude's own hair tip,
//! and what fude has no setting for (erodible tips, brush pose, texture per dab) is left
//! out.

use std::collections::HashMap;
use std::path::Path;

use crate::abr::{self, R};
use crate::app::{App, Tool};
use crate::brush::{AngleMode, Brush, TEX_IMAGE, TIP_HAIRS, TIP_IMAGE};
use crate::dual::Dual;
use crate::sensors::{Link, Param, Sensor};

/// One preset, its pictures still named by their ids.
pub struct Preset {
    pub brush: Brush,
    /// Empty for a computed round tip.
    pub tip: String,
    pub dual_tip: String,
    /// The texture's pattern and its size in percent.
    pub pattern: Option<(String, f32)>,
}

/// A value of a descriptor; what no brush setting needs is only stepped over.
enum Val {
    Obj(Vec<(Vec<u8>, Val)>),
    Num(f64),
    Bool(bool),
    Text(String),
    Enum(Vec<u8>),
    Other,
}

const MAX_DEPTH: u32 = 12;
const MAX_ITEMS: u32 = 4096;
const MAX_PRESETS: u32 = 4000;

/// Text with its length in front, two bytes a letter.
fn unicode(r: &mut R) -> Option<String> {
    let n = r.u32()? as usize;
    let units: Vec<u16> = r.take(n.checked_mul(2)?)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
}

/// A key: four letters, or its length first when it is longer.
fn key<'a>(r: &mut R<'a>) -> Option<&'a [u8]> {
    let n = r.u32()? as usize;
    r.take(if n == 0 { 4 } else { n })
}

fn count(r: &mut R) -> Option<u32> {
    r.u32().filter(|n| *n <= MAX_ITEMS)
}

fn object(r: &mut R, depth: u32) -> Option<Val> {
    unicode(r)?;
    key(r)?;
    let n = count(r)?;
    let mut items = Vec::new();
    for _ in 0..n {
        let k = key(r)?.to_vec();
        let kind = r.take(4)?;
        items.push((k, value(r, kind, depth + 1)?));
    }
    Some(Val::Obj(items))
}

fn value(r: &mut R, kind: &[u8], depth: u32) -> Option<Val> {
    if depth > MAX_DEPTH {
        return None;
    }
    let double = |r: &mut R| Some(f64::from_be_bytes(r.take(8)?.try_into().ok()?)).filter(|v| v.is_finite());
    Some(match kind {
        b"Objc" | b"GlbO" => object(r, depth)?,
        b"VlLs" => {
            for _ in 0..count(r)? {
                let kind = r.take(4)?;
                value(r, kind, depth + 1)?;
            }
            Val::Other
        }
        b"doub" => Val::Num(double(r)?),
        b"UntF" => {
            r.skip(4)?;
            Val::Num(double(r)?)
        }
        b"UnFl" => {
            r.skip(4)?;
            let n = r.u32()? as usize;
            r.skip(n.checked_mul(8)?)?;
            Val::Other
        }
        b"TEXT" => Val::Text(unicode(r)?),
        b"enum" => {
            key(r)?;
            Val::Enum(key(r)?.to_vec())
        }
        b"long" => Val::Num(r.i32()? as f64),
        b"comp" => {
            r.skip(8)?;
            Val::Other
        }
        b"bool" => Val::Bool(r.u8()? != 0),
        b"type" | b"GlbC" | b"Clss" => {
            unicode(r)?;
            key(r)?;
            Val::Other
        }
        b"tdta" | b"alis" | b"Pth " => {
            let n = r.u32()? as usize;
            r.skip(n)?;
            Val::Other
        }
        _ => return None,
    })
}

impl Val {
    fn get(&self, k: &str) -> Option<&Val> {
        match self {
            Val::Obj(v) => v.iter().find(|(n, _)| n == k.as_bytes()).map(|(_, v)| v),
            _ => None,
        }
    }
    fn num(&self, k: &str) -> Option<f32> {
        match self.get(k)? {
            // The file has more digits than fit here, and a damaged one far bigger numbers.
            Val::Num(v) => Some(*v as f32).filter(|v| v.is_finite()),
            _ => None,
        }
    }
    /// A percentage as a fraction.
    fn pct(&self, k: &str) -> Option<f32> {
        self.num(k).map(|v| v / 100.0)
    }
    fn flag(&self, k: &str) -> Option<bool> {
        match self.get(k)? {
            Val::Bool(b) => Some(*b),
            _ => None,
        }
    }
    fn text(&self, k: &str) -> Option<&str> {
        match self.get(k)? {
            Val::Text(s) => Some(s),
            _ => None,
        }
    }
    fn is_enum(&self, k: &str) -> Option<&[u8]> {
        match self.get(k)? {
            Val::Enum(e) => Some(e),
            _ => None,
        }
    }
}

/// Photoshop's modes for textures and second tips, as an index into `dual::MODES`.
fn mode(v: Option<&[u8]>) -> u32 {
    match v.unwrap_or_default() {
        b"Sbtr" | b"blendSubtraction" => 1,
        b"Drkn" => 2,
        b"Ovrl" => 3,
        b"CDdg" => 4,
        b"CBrn" => 5,
        b"linearBurn" => 6,
        b"hardMix" => 7,
        b"Hght" | b"linearHeight" => 8,
        _ => 0,
    }
}

/// What drives a dynamic (`bVTy`): 1 fades out over some steps, 2 is the pen pressure, 3 the
/// tilt, 4 the wheel, 5 and 6 the direction, 7 and 8 how the pen is turned.
fn control(v: Option<&Val>) -> i32 {
    v.and_then(|v| v.num("bVTy")).unwrap_or(0.0) as i32
}

fn jitter(v: Option<&Val>) -> f32 {
    v.and_then(|v| v.pct("jitter")).unwrap_or(0.0).clamp(0.0, 10.0)
}

/// How far light pressure lowers a setting: all the way down to its minimum.
fn pressure(v: Option<&Val>, minimum: Option<f32>) -> f32 {
    if control(v) != 2 {
        return 0.0;
    }
    (1.0 - minimum.or_else(|| v.and_then(|v| v.pct("Mnm "))).unwrap_or(0.0)).clamp(0.0, 1.0)
}

/// The links for what the plain settings cannot do: every control but the pressure (`all`:
/// that as well), and the jitter where `loose`.
fn links(p: Param, v: Option<&Val>, minimum: Option<f32>, all: bool, loose: bool, out: &mut Vec<Link>) {
    let down = 1.0 - minimum.or_else(|| v.and_then(|v| v.pct("Mnm "))).unwrap_or(0.0).clamp(0.0, 1.0);
    let steps = v.and_then(|v| v.num("fStp")).unwrap_or(25.0).clamp(1.0, 9999.0);
    out.extend(match control(v) {
        1 => Some(Link::new(p, Sensor::Fade, down).falling().over(steps)),
        2 if all => Some(Link::new(p, Sensor::Pressure, down)),
        3 => Some(Link::new(p, Sensor::Tilt, down)),
        4 | 7 | 8 => Some(Link::new(p, Sensor::Rotation, down)),
        _ => None,
    });
    let j = jitter(v).min(1.0);
    if loose && j > 0.0 {
        out.push(Link::new(p, Sensor::RandomDab, j));
    }
}

fn tip_id(shape: &Val) -> String {
    shape.text("sampledData").unwrap_or_default().trim_start_matches('$').to_string()
}

/// Several dabs per step are laid as single dabs closer together.
fn dab_spacing(spacing: f32, scatter: bool, v: &Val) -> f32 {
    let n = if scatter { v.num("Cnt ").unwrap_or(1.0).clamp(1.0, 16.0) } else { 1.0 };
    spacing / n
}

/// Names may carry a key for translations in front: "$$$/Presets/Name=Name".
fn plain_name(s: &str) -> &str {
    s.strip_prefix("$$$").and_then(|r| r.split_once('=')).map_or(s, |(_, n)| n).trim()
}

fn preset(v: &Val, k: usize) -> Option<Preset> {
    let shape = v.get("Brsh")?;
    let tip = tip_id(shape);
    let name = plain_name(v.text("Nm  ").unwrap_or_default());
    let size = shape.num("Dmtr").unwrap_or(30.0).clamp(1.0, 2000.0);
    let mut b = Brush {
        size,
        hardness: if tip.is_empty() { shape.pct("Hrdn").unwrap_or(1.0).clamp(0.0, 1.0) } else { 1.0 },
        roundness: shape.pct("Rndn").unwrap_or(1.0).clamp(0.05, 1.0),
        // Photoshop turns the other way round.
        angle: -shape.num("Angl").unwrap_or(0.0),
        size_pressure: 0.5,
        flow_pressure: 0.6,
        smoothing: 0.2,
        ..Brush::base(&if name.is_empty() { format!("Brush {k}") } else { name.to_string() })
    };
    let spacing = shape.pct("Spcn").filter(|s| *s > 0.0).unwrap_or(0.25);
    if !tip.is_empty() {
        b.tip = TIP_IMAGE;
    } else if shape.num("Hrdn").is_none() {
        // Neither a picture nor a round tip: one of the bristle tips.
        (b.tip, b.angle_mode, b.dy.hair) = (TIP_HAIRS, AngleMode::Direction, [0.5, 0.35]);
        b.dy.links.push(Link::new(Param::Hardness, Sensor::Pressure, 0.6));
    }
    let on = |v: &Val, k| v.flag(k) == Some(true);
    b.dy.flip = [on(shape, "flipX"), on(shape, "flipY")];
    if on(v, "Nose") {
        b.dy.noise = 0.6;
    }
    if on(v, "Wtdg") {
        b.dy.wet = 0.7;
    }
    if on(v, "Rpt ") {
        b.dy.air = 30.0;
    }

    if let Some(on) = v.flag("useTipDynamics") {
        b.size_pressure = 0.0;
        if on {
            let s = v.get("szVr");
            b.size_jitter = jitter(s).min(1.0);
            b.size_pressure = pressure(s, v.pct("minimumDiameter"));
            links(Param::Size, s, v.pct("minimumDiameter"), false, false, &mut b.dy.links);
            links(Param::Roundness, v.get("roundnessDynamics"), v.pct("minimumRoundness"), true, true, &mut b.dy.links);
            for (k, p) in [("flipX", Param::FlipX), ("flipY", Param::FlipY)] {
                if v.flag(k) == Some(true) {
                    b.dy.links.push(Link::new(p, Sensor::RandomDab, 1.0));
                }
            }
            let a = v.get("angleDynamics");
            if control(a) != 3 {
                links(Param::Angle, a, Some(0.0), true, false, &mut b.dy.links);
            }
            b.angle_jitter = jitter(a).min(1.0);
            b.angle_mode = match control(a) {
                5 | 6 => AngleMode::Direction,
                3 => AngleMode::Tilt,
                _ => AngleMode::Fixed,
            };
        }
    }
    let scatter = v.flag("useScatter") == Some(true);
    if scatter {
        b.scatter = jitter(v.get("scatterDynamics"));
        links(Param::Scatter, v.get("scatterDynamics"), None, true, false, &mut b.dy.links);
    }
    b.spacing = dab_spacing(spacing, scatter, v).clamp(0.01, 2.0);
    if let Some(on) = v.flag("usePaintDynamics") {
        b.flow_pressure = if on { pressure(v.get("prVr"), None) } else { 0.0 };
        b.opacity_pressure = if on { pressure(v.get("opVr"), None) } else { 0.0 };
        if on {
            links(Param::Flow, v.get("prVr"), None, false, true, &mut b.dy.links);
            links(Param::Opacity, v.get("opVr"), None, false, true, &mut b.dy.links);
        }
    }
    if v.flag("useColorDynamics") == Some(true) {
        let of = |k| v.pct(k).unwrap_or(0.0).clamp(0.0, 1.0);
        (b.hue_jitter, b.sat_jitter, b.val_jitter) = (of("H   "), of("Strt"), of("Brgh"));
        b.bg_jitter = jitter(v.get("clVr")).min(1.0);
        // From the brush colour to the background colour: with the way, or at a light touch.
        let c = v.get("clVr");
        let from = b.dy.links.len();
        links(Param::Mix, c, Some(0.0), true, false, &mut b.dy.links);
        b.dy.links[from..].iter_mut().for_each(|l| l.curve = l.curve.flipped());
    }

    let mut pattern = None;
    if v.flag("useTexture") == Some(true) {
        if let Some(id) = v.get("Txtr").and_then(|t| t.text("Idnt")) {
            pattern = Some((id.to_string(), v.num("textureScale").unwrap_or(100.0)));
            b.grain = v.pct("textureDepth").unwrap_or(1.0).clamp(0.0, 1.0);
            b.grain_mode = mode(v.is_enum("textureBlendMode"));
            b.grain_invert = v.flag("InvT") == Some(true);
        }
    }

    let mut dual_tip = String::new();
    let dual = v.get("dualBrush").filter(|d| d.flag("useDualBrush") == Some(true));
    if let Some((d, shape)) = dual.and_then(|d| Some((d, d.get("Brsh")?))) {
        dual_tip = tip_id(shape);
        let scatter = d.flag("useScatter") == Some(true);
        let spacing = d.pct("Spcn").or_else(|| shape.pct("Spcn")).filter(|s| *s > 0.0).unwrap_or(0.25);
        b.dual = Dual {
            on: true,
            tip: if dual_tip.is_empty() { 0 } else { TIP_IMAGE },
            tip_file: String::new(),
            size: (shape.num("Dmtr").unwrap_or(size) / size).clamp(0.02, 4.0),
            hardness: shape.pct("Hrdn").unwrap_or(1.0).clamp(0.0, 1.0),
            roundness: shape.pct("Rndn").unwrap_or(1.0).clamp(0.05, 1.0),
            angle: -shape.num("Angl").unwrap_or(0.0),
            spacing: dab_spacing(spacing, scatter, d).clamp(0.01, 5.0),
            scatter: if scatter { jitter(d.get("scatterDynamics")) } else { 0.0 },
            mode: mode(d.is_enum("BlnM")),
        };
    }
    Some(Preset { brush: b, tip, dual_tip, pattern })
}

/// Every preset in the file. Empty when there is no readable list (old versions, damage);
/// what came before a damaged place is kept.
pub fn presets(file: &[u8]) -> Vec<Preset> {
    let mut out = Vec::new();
    if let Some(d) = abr::section(file, b"desc") {
        list(&mut R { b: d, pos: 0 }, &mut out);
    }
    out
}

fn list(r: &mut R, out: &mut Vec<Preset>) -> Option<()> {
    if r.u32()? != 16 {
        return None;
    }
    unicode(r)?;
    key(r)?;
    for _ in 0..count(r)? {
        let k = key(r)?;
        let kind = r.take(4)?;
        if k != b"Brsh" || kind != b"VlLs" {
            value(r, kind, 0)?;
            continue;
        }
        for _ in 0..r.u32()?.min(MAX_PRESETS) {
            let kind = r.take(4)?;
            let v = value(r, kind, 0)?;
            out.extend(preset(&v, out.len() + 1));
        }
        return Some(());
    }
    None
}

/// A pattern as one byte per pixel.
pub struct Pattern {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// The pattern with this id, None when the file does not carry it.
pub fn pattern(file: &[u8], id: &str) -> Option<Pattern> {
    let d = abr::section(file, b"patt")?;
    let mut r = R { b: d, pos: 0 };
    loop {
        let len = r.u32()? as usize;
        let next = r.pos.checked_add(len.next_multiple_of(4))?;
        let mut p = R { b: d.get(..r.pos.checked_add(len)?.min(d.len()))?, pos: r.pos };
        if let Some(found) = one_pattern(&mut p, id) {
            return found;
        }
        r.pos = next;
    }
}

/// None when it is another pattern, Some(None) when it cannot be read.
fn one_pattern(r: &mut R, id: &str) -> Option<Option<Pattern>> {
    r.u32()?;
    let kind = r.u32()?;
    r.skip(4)?;
    unicode(r)?;
    let n = r.u8()? as usize;
    if r.take(n)? != id.as_bytes() {
        return None;
    }
    Some(pattern_pixels(r, kind))
}

fn pattern_pixels(r: &mut R, kind: u32) -> Option<Pattern> {
    let palette = if kind == 2 {
        let p = r.take(768)?;
        r.skip(4)?;
        Some(p)
    } else {
        None
    };
    r.skip(8)?;
    let (top, left, bottom, right) = (r.i32()?, r.i32()?, r.i32()?, r.i32()?);
    let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    if w <= 0 || h <= 0 || w as u32 > abr::MAX_SIDE || h as u32 > abr::MAX_SIDE {
        return None;
    }
    let (w, h) = (w as u32, h as u32);
    r.skip(4)?;
    let luma = |c: [u8; 3]| (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32).round() as u8;
    if kind != 3 {
        let mut px = channel(r, w, h)?;
        if let Some(p) = palette {
            px.iter_mut().for_each(|v| *v = luma([0, 1, 2].map(|c| p[*v as usize * 3 + c])));
        }
        return Some(Pattern { w, h, px });
    }
    let mut px = channel(r, w, h)?;
    let (g, b) = (channel(r, w, h)?, channel(r, w, h)?);
    for (v, (g, b)) in px.iter_mut().zip(g.iter().zip(&b)) {
        *v = luma([*v, *g, *b]);
    }
    Some(Pattern { w, h, px })
}

/// The next channel that has pixels, which must fill the whole pattern.
fn channel(r: &mut R, w: u32, h: u32) -> Option<Vec<u8>> {
    while r.u32()? == 0 {}
    let len = r.u32()? as usize;
    let next = r.pos.checked_add(len)?;
    r.skip(4)?;
    let t = abr::sample(r, String::new(), None)?;
    r.pos = next;
    (t.w == w && t.h == h).then_some(t.px)
}

/// How often the shorter side repeats in the square texture, and that square's side.
pub fn square(w: u32, h: u32) -> (u32, u32, u32) {
    let side = w.max(h);
    let times = |n: u32| ((side as f32 / n as f32).round() as u32).max(1);
    (side, times(w), times(h))
}

impl App {
    /// Adds the brushes in an .abr file as presets and picks the first. Returns how many
    /// came in.
    pub(crate) fn import_abr(&mut self, path: &Path) -> usize {
        let bytes = match std::fs::metadata(path) {
            Ok(m) if m.len() > 512 << 20 => Err("the file is larger than 512 MB".to_string()),
            Ok(_) => std::fs::read(path).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let first = self.brushes.len();
        let mut failed = None;
        let read = bytes.and_then(|b| {
            let found = presets(&b);
            // Pictures go to the tips folder one at a time as they are read.
            let mut files: HashMap<String, String> = HashMap::new();
            let mut loose = Vec::new();
            let mut k = 0;
            let read = abr::parse(&b, &mut |t| {
                k += 1;
                let file = match crate::tips::save_tip_gray(&t.px, t.w, t.h, k) {
                    Ok(f) => f,
                    Err(e) => return failed = Some(e),
                };
                if found.iter().any(|p| p.tip == t.id || p.dual_tip == t.id) {
                    files.insert(t.id, file);
                    return;
                }
                // A tip without settings of its own.
                loose.push(Brush {
                    size: t.w.max(t.h).clamp(1, 1000) as f32,
                    hardness: 1.0,
                    spacing: t.spacing.unwrap_or(0.25),
                    size_pressure: 0.5,
                    flow_pressure: 0.6,
                    smoothing: 0.2,
                    tip: TIP_IMAGE,
                    tip_file: file,
                    ..Brush::base(&t.name)
                });
            });
            let mut patterns: HashMap<String, Option<(String, u32)>> = HashMap::new();
            for p in found {
                let mut brush = p.brush;
                if !p.tip.is_empty() {
                    // Without its picture it would be another brush.
                    let Some(f) = files.get(&p.tip) else { continue };
                    brush.tip_file = f.clone();
                }
                match files.get(&p.dual_tip) {
                    Some(f) => brush.dual.tip_file = f.clone(),
                    None if !p.dual_tip.is_empty() => brush.dual = Dual::default(),
                    None => {}
                }
                if let Some((id, scale)) = p.pattern {
                    let saved = patterns.entry(id).or_insert_with_key(|id| {
                        k += 1;
                        let t = pattern(&b, id)?;
                        let (side, nx, ny) = square(t.w, t.h);
                        let file = crate::tips::save_texture_gray(&t.px, t.w, t.h, [nx, ny], k).ok()?;
                        Some((file, side))
                    });
                    match saved {
                        Some((file, side)) => {
                            brush.texture = TEX_IMAGE;
                            brush.texture_file = file.clone();
                            brush.grain_scale = (*side as f32 * scale / 100.0 / 48.0).clamp(0.5, 20.0);
                        }
                        // The pattern is not in the file: no texture rather than a wrong one.
                        None => brush.grain = 0.0,
                    }
                }
                self.brushes.push(brush);
            }
            self.brushes.append(&mut loose);
            // A file of round brushes only has no pictures to read.
            if self.brushes.len() > first { Ok(()) } else { read.map(|_| ()) }
        });
        let n = self.brushes.len() - first;
        if n > 0 {
            self.brush_idx = first;
            self.brush = self.brushes[first].clone();
            self.tool = Tool::Brush;
            self.store_presets();
        }
        match (read, failed) {
            (Err(e), _) => self.say(format!("Could not read the brushes: {e}")),
            (_, Some(e)) if n == 0 => self.say(format!("Could not save the brush tips: {e}")),
            _ => self.say(format!("Imported {n} brush{} from {}", if n == 1 { "" } else { "es" }, crate::io::file_stem(path))),
        }
        n
    }
}

/// A complete version 10 file with every kind of setting, for the unit test and the self test.
pub mod fixtures {
    use crate::abr::fixtures::{be16, be32, disc, sample_bytes, utf16};

    fn item(o: &mut Vec<u8>, k: &str, kind: &[u8; 4]) {
        // Four letters stand alone, longer keys carry their length.
        be32(o, if k.len() == 4 { 0 } else { k.len() as u32 });
        o.extend_from_slice(k.as_bytes());
        o.extend_from_slice(kind);
    }
    fn unit(k: &str, v: f64) -> Vec<u8> {
        let mut o = Vec::new();
        item(&mut o, k, b"UntF");
        o.extend_from_slice(b"#Prc");
        o.extend_from_slice(&v.to_be_bytes());
        o
    }
    fn long(k: &str, v: i32) -> Vec<u8> {
        let mut o = Vec::new();
        item(&mut o, k, b"long");
        o.extend_from_slice(&v.to_be_bytes());
        o
    }
    fn flag(k: &str, v: bool) -> Vec<u8> {
        let mut o = Vec::new();
        item(&mut o, k, b"bool");
        o.push(v as u8);
        o
    }
    fn text(k: &str, s: &str) -> Vec<u8> {
        let mut o = Vec::new();
        item(&mut o, k, b"TEXT");
        utf16(&mut o, s);
        o
    }
    fn pick(k: &str, v: &str) -> Vec<u8> {
        let mut o = Vec::new();
        item(&mut o, k, b"enum");
        be32(&mut o, 0);
        o.extend_from_slice(b"BlnM");
        be32(&mut o, if v.len() == 4 { 0 } else { v.len() as u32 });
        o.extend_from_slice(v.as_bytes());
        o
    }
    fn body(class: &str, items: &[Vec<u8>]) -> Vec<u8> {
        let mut o = Vec::new();
        utf16(&mut o, "");
        be32(&mut o, class.len() as u32);
        o.extend_from_slice(class.as_bytes());
        be32(&mut o, items.len() as u32);
        items.iter().for_each(|i| o.extend_from_slice(i));
        o
    }
    fn obj(k: &str, class: &str, items: &[Vec<u8>]) -> Vec<u8> {
        let mut o = Vec::new();
        item(&mut o, k, b"Objc");
        o.extend(body(class, items));
        o
    }
    fn vary(k: &str, control: i32, jitter: f64, min: f64) -> Vec<u8> {
        obj(k, "brVr", &[long("bVTy", control), long("fStp", 25), unit("jitter", jitter), unit("Mnm ", min)])
    }
    fn shape(size: f64, spacing: f64, tip: Option<&str>) -> Vec<u8> {
        let mut v = vec![unit("Dmtr", size), unit("Angl", 30.0), unit("Rndn", 50.0), unit("Spcn", spacing), flag("Intr", true), flag("flipX", tip.is_some())];
        match tip {
            Some(id) => v.push(text("sampledData", &format!("${id}"))),
            None => v.push(unit("Hrdn", 40.0)),
        }
        obj("Brsh", if tip.is_some() { "sampledBrush" } else { "computedBrush" }, &v)
    }

    pub const LEAF: &str = "11111111-2222-3333-4444-555555555555";
    pub const SPECK: &str = "66666666-7777-8888-9999-000000000000";
    pub const LOOSE: &str = "99999999-aaaa-bbbb-cccc-dddddddddddd";
    pub const WEAVE: &str = "abcdefab-1234-5678-9abc-def012345678";

    /// Pattern rows: bright and dark stripes 4 px wide, 32 x 16.
    pub fn stripes() -> Vec<u8> {
        (0..32 * 16).map(|k| if (k % 32) / 4 % 2 == 0 { 230 } else { 20 }).collect()
    }

    pub fn v10_file() -> Vec<u8> {
        let mut samp = Vec::new();
        for (id, w) in [(LEAF, 32u32), (SPECK, 16), (LOOSE, 20)] {
            let mut b = vec![37];
            b.extend_from_slice(format!("${id}").as_bytes());
            b.extend_from_slice(&[0; 264]);
            sample_bytes(&mut b, w, w, &disc(w, w), true);
            be32(&mut samp, b.len() as u32);
            let n = b.len();
            samp.extend_from_slice(&b);
            samp.extend(std::iter::repeat_n(0, n.next_multiple_of(4) - n));
        }

        let mut p = Vec::new();
        be32(&mut p, 1);
        be32(&mut p, 1);
        be16(&mut p, 16);
        be16(&mut p, 32);
        utf16(&mut p, "Weave");
        p.push(36);
        p.extend_from_slice(WEAVE.as_bytes());
        be32(&mut p, 3);
        be32(&mut p, 0);
        for v in [0, 0, 16, 32, 24] {
            be32(&mut p, v);
        }
        let mut c = Vec::new();
        sample_bytes(&mut c, 32, 16, &stripes(), true);
        be32(&mut p, 0);
        be32(&mut p, 1);
        be32(&mut p, 4 + c.len() as u32);
        be32(&mut p, 8);
        p.extend_from_slice(&c);
        let mut patt = Vec::new();
        be32(&mut patt, p.len() as u32);
        let n = p.len();
        patt.extend_from_slice(&p);
        patt.extend(std::iter::repeat_n(0, n.next_multiple_of(4) - n));

        let presets = [
            body("brushPreset", &[
                text("Nm  ", "$$$/Presets/Brushes/DryLeaf=Dry leaf"),
                shape(40.0, 20.0, Some(LEAF)),
                flag("useTipDynamics", true),
                vary("szVr", 2, 30.0, 0.0),
                unit("minimumDiameter", 25.0),
                vary("angleDynamics", 6, 10.0, 0.0),
                vary("roundnessDynamics", 8, 40.0, 0.0),
                unit("minimumRoundness", 20.0),
                flag("flipX", false),
                flag("flipY", true),
                flag("Wtdg", true),
                flag("useScatter", true),
                long("Cnt ", 2),
                vary("scatterDynamics", 0, 80.0, 0.0),
                obj("dualBrush", "dualBrush", &[
                    flag("useDualBrush", true),
                    shape(20.0, 60.0, Some(SPECK)),
                    pick("BlnM", "Drkn"),
                    flag("useScatter", true),
                    unit("Spcn", 50.0),
                    long("Cnt ", 1),
                    vary("scatterDynamics", 0, 150.0, 0.0),
                ]),
                flag("useTexture", false),
                flag("usePaintDynamics", false),
                flag("useColorDynamics", true),
                vary("clVr", 1, 35.0, 0.0),
                unit("H   ", 15.0),
                unit("Strt", 20.0),
                unit("Brgh", 25.0),
            ]),
            body("brushPreset", &[
                text("Nm  ", "Weave round"),
                shape(30.0, 10.0, None),
                flag("useTipDynamics", false),
                flag("useScatter", false),
                obj("dualBrush", "dualBrush", &[flag("useDualBrush", false)]),
                flag("useTexture", true),
                obj("Txtr", "Ptrn", &[text("Nm  ", "Weave"), text("Idnt", WEAVE)]),
                pick("textureBlendMode", "linearHeight"),
                unit("textureDepth", 80.0),
                unit("textureScale", 300.0),
                flag("InvT", true),
                flag("usePaintDynamics", true),
                vary("prVr", 1, 0.0, 10.0),
                vary("opVr", 2, 30.0, 40.0),
                flag("useColorDynamics", false),
                flag("Nose", true),
                flag("Rpt ", true),
            ]),
        ];
        let mut list = Vec::new();
        item(&mut list, "Brsh", b"VlLs");
        be32(&mut list, presets.len() as u32);
        for p in presets {
            list.extend_from_slice(b"Objc");
            list.extend(p);
        }
        let mut desc = Vec::new();
        be32(&mut desc, 16);
        desc.extend(body("null", &[list]));

        let mut o = Vec::new();
        be16(&mut o, 10);
        be16(&mut o, 2);
        for (key, data) in [(b"samp", &samp), (b"patt", &patt), (b"desc", &desc)] {
            o.extend_from_slice(b"8BIM");
            o.extend_from_slice(key);
            be32(&mut o, data.len() as u32);
            o.extend_from_slice(data);
            // Sections start at multiples of four, which the length does not say.
            o.resize(o.len().next_multiple_of(4), 0);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamics_dual_brush_and_texture_come_from_the_file() {
        let f = fixtures::v10_file();
        let p = presets(&f);
        assert_eq!(p.len(), 2);
        let b = &p[0].brush;
        assert_eq!((b.name.as_str(), b.size, b.angle, b.roundness), ("Dry leaf", 40.0, -30.0, 0.5));
        assert_eq!((b.size_pressure, b.size_jitter, b.angle_jitter, b.angle_mode), (0.75, 0.3, 0.1, AngleMode::Direction));
        // Two dabs per step become one dab at half the spacing.
        assert_eq!((b.spacing, b.scatter), (0.1, 0.8));
        assert_eq!((b.flow_pressure, b.opacity_pressure, b.grain), (0.0, 0.0, 0.0));
        assert_eq!((b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter), (0.15, 0.2, 0.25, 0.35));
        assert_eq!((p[0].tip.as_str(), p[0].dual_tip.as_str()), (fixtures::LEAF, fixtures::SPECK));
        let d = &b.dual;
        assert_eq!((d.on, d.mode, d.size, d.spacing, d.scatter), (true, 2, 0.5, 0.5, 1.5));
        assert_eq!((b.dy.flip, b.dy.wet, b.dy.noise, b.dy.air), ([true, false], 0.7, 0.0, 0.0));
        assert_eq!(b.dy.links, [
            Link::new(Param::Roundness, Sensor::Rotation, 0.8),
            Link::new(Param::Roundness, Sensor::RandomDab, 0.4),
            Link::new(Param::FlipY, Sensor::RandomDab, 1.0),
            Link::new(Param::Mix, Sensor::Fade, 1.0).over(25.0),
        ]);

        let b = &p[1].brush;
        assert_eq!((b.name.as_str(), b.tip, b.hardness, b.size_pressure, b.dual.on), ("Weave round", 0, 0.4, 0.0, false));
        assert_eq!((b.grain, b.grain_mode, b.grain_invert), (0.8, 8, true));
        assert!((b.opacity_pressure - 0.6).abs() < 1e-6 && b.flow_pressure == 0.0);
        assert_eq!((b.dy.flip, b.dy.wet, b.dy.noise, b.dy.air), ([false; 2], 0.0, 0.6, 30.0));
        assert_eq!(b.dy.links, [Link::new(Param::Flow, Sensor::Fade, 0.9).falling().over(25.0), Link::new(Param::Opacity, Sensor::RandomDab, 0.3)]);
        assert_eq!(p[1].pattern, Some((fixtures::WEAVE.to_string(), 300.0)));
        let t = pattern(&f, fixtures::WEAVE).unwrap();
        assert_eq!((t.w, t.h, t.px), (32, 16, fixtures::stripes()));
        assert!(pattern(&f, "other").is_none());
        assert_eq!(square(32, 16), (32, 1, 2));
    }

    #[test]
    fn damaged_presets_never_read_past_the_end() {
        let f = fixtures::v10_file();
        for cut in 0..f.len() {
            let _ = presets(&f[..cut]);
        }
        // Every single byte wrong once.
        let mut g = f.clone();
        for k in 0..g.len() {
            g[k] ^= 0xff;
            let _ = presets(&g);
            if k % 7 == 0 {
                let _ = pattern(&g, fixtures::WEAVE);
            }
            g[k] ^= 0xff;
        }
        // The loose lists of older test files have no readable descriptor.
        assert!(presets(&crate::abr::fixtures::v6_file()).is_empty());
    }
}
