//! Krita's brushes: a preset (.kpp) is a PNG whose "preset" text holds the settings as
//! XML, a bundle is a ZIP with presets, tips and patterns. What fude has too is taken over:
//! the pixel brush and the colour smudge brush with size, opacity, flow, rotation, ratio,
//! scatter, softness, colour and mirror following any sensor through any curve, the
//! texture, the masked brush, airbrush and tags. The other engines (sketch, spray, hatching
//! and so on) paint in ways of their own and are left out.
//!
//! The files come from anywhere: every length is checked, pictures have a largest size, and
//! what cannot be read is left out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::brush::{AngleMode, Brush, TEX_IMAGE, TIP_HAIRS, TIP_IMAGE};
use crate::dual::Dual;
use crate::sensors::{Curve, Link, Param, Sensor};
use crate::zip::{unescape, ZipReader};

/// The XML of a preset with a pattern inside is half a megabyte.
const MAX_XML: usize = 16 << 20;
const MAX_FILE: u64 = 32 << 20;
/// Largest side of a tip or pattern.
const MAX_SIDE: u32 = 4096;
const MAX_PRESETS: usize = 2000;

/// A preset as far as the settings go; its pictures still have Krita's names.
pub struct Preset {
    pub brush: Brush,
    pub eraser: bool,
    pub tip: String,
    /// The tip's own scale: Krita says how much the picture is enlarged, not how large it
    /// is.
    pub scale: f32,
    pub dual_tip: String,
    pub dual_scale: f32,
    pub pattern: String,
    /// The pattern when the preset carries it itself.
    pub pattern_png: Vec<u8>,
    pub pattern_scale: f32,
    /// Brightness added to the pattern and contrast around its middle.
    pub pattern_light: [f32; 2],
}

/// Why a preset is not there.
#[derive(Debug, PartialEq)]
pub enum No {
    /// It belongs to an engine fude does not have, or paints with a blend mode.
    Engine,
    Damaged,
}

fn be32(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize)
}

/// The settings inside the PNG.
fn xml(png: &[u8]) -> Option<String> {
    if !png.starts_with(b"\x89PNG") {
        return None;
    }
    let mut p = 8;
    loop {
        let n = be32(png, p)?;
        let kind = png.get(p + 4..p + 8)?;
        let d = png.get(p + 8..p.checked_add(8)?.checked_add(n)?)?;
        p += 12 + n;
        let Some(d) = d.strip_prefix(b"preset\0") else { continue };
        let unzip = |d: &[u8]| miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(d, MAX_XML).ok();
        let text = match kind {
            b"zTXt" => unzip(d.get(1..)?)?,
            b"tEXt" => d.iter().map(|c| *c as char).collect::<String>().into_bytes(),
            b"iTXt" => {
                // Packed or not, the method, then a language and a translated name.
                let (packed, rest) = (*d.first()? != 0, d.get(2..)?);
                let mut parts = rest.splitn(3, |c| *c == 0);
                let body = parts.nth(2)?;
                if packed { unzip(body)? } else { body.to_vec() }
            }
            _ => continue,
        };
        return Some(String::from_utf8_lossy(&text).into_owned());
    }
}

/// An attribute of the first element in `tag`.
fn attr(tag: &str, k: &str) -> Option<String> {
    let mut from = 0;
    loop {
        let i = from + tag.get(from..)?.find(k)?;
        from = i + k.len();
        let before = tag[..i].chars().next_back();
        let Some(rest) = tag[from..].strip_prefix("=\"") else { continue };
        if before.is_some_and(char::is_whitespace) {
            return Some(unescape(&rest[..rest.find('"')?]));
        }
    }
}

/// The settings by name.
struct Set(HashMap<String, String>);

impl Set {
    fn read(xml: &str) -> Self {
        let mut m = HashMap::new();
        let mut rest = xml;
        while let Some(i) = rest.find("<param ") {
            rest = &rest[i..];
            let Some(end) = rest.find('>') else { break };
            let head = &rest[..end];
            rest = &rest[end + 1..];
            if head.ends_with('/') {
                continue;
            }
            let Some(name) = attr(head, "name") else { continue };
            // The value holds XML of its own, in a CDATA section or with its signs escaped.
            let (value, used) = match rest.strip_prefix("<![CDATA[") {
                Some(r) => {
                    let Some(e) = r.find("]]>") else { break };
                    (r[..e].to_string(), e + 12)
                }
                None => {
                    let Some(e) = rest.find("</param>") else { break };
                    (unescape(&rest[..e]), e)
                }
            };
            rest = &rest[used..];
            m.insert(name, value);
        }
        Set(m)
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(|s| s.trim())
    }
    fn num(&self, k: &str) -> Option<f32> {
        number(self.get(k)?)
    }
    fn on(&self, k: &str) -> bool {
        self.get(k) == Some("true")
    }
    fn part(&self, k: &str) -> Option<f32> {
        self.num(k).map(|v| v.clamp(0.0, 1.0))
    }

    /// The links of the option `name`, None when it is off. `pre` is where the settings of
    /// a masked brush begin.
    fn links(&self, pre: &str, name: &str, param: Param, amount: f32) -> Option<Vec<Link>> {
        // Opacity and flow have no switch in older files.
        let on = self.get(&format!("{pre}Pressure{name}")).map_or(matches!(name, "Opacity" | "Flow"), |v| v == "true");
        if !on {
            return None;
        }
        if self.get(&format!("{pre}{name}UseCurve")) == Some("false") {
            return Some(Vec::new());
        }
        let common = self.on(&format!("{pre}{name}UseSameCurve")).then(|| self.get(&format!("{pre}{name}commonCurve"))).flatten();
        let xml = self.get(&format!("{pre}{name}Sensor")).unwrap_or("<params id=\"pressure\"/>");
        let mut out = Vec::new();
        let mut rest = xml;
        while let Some(i) = rest.find("id=\"") {
            // The element around it, and what follows until the next sensor.
            let start = rest[..i].rfind('<').unwrap_or(0);
            let next = rest[i + 4..].find(" id=\"").map_or(rest.len(), |k| i + 4 + k);
            let next = rest[i..next].rfind('<').filter(|_| next < rest.len()).map_or(next, |k| i + k).max(i + 4);
            let el = &rest[start..next];
            rest = &rest[next..];
            out.extend(sensor(el, common, param, amount));
        }
        Some(out)
    }
}

fn number(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// "0,0;0.5,0.2;1,1;"
fn curve(s: &str) -> Curve {
    Curve(s.split(';').take(64).filter_map(|p| p.split_once(',')).filter_map(|(x, y)| Some([number(x.trim())?, number(y.trim())?])).collect()).tidy()
}

fn sensor(el: &str, common: Option<&str>, param: Param, amount: f32) -> Option<Link> {
    let id = attr(el, "id")?;
    let sensor = match id.as_str() {
        "pressure" => Sensor::Pressure,
        "fuzzy" => Sensor::RandomDab,
        "fuzzystroke" => Sensor::RandomStroke,
        "drawingangle" => Sensor::Direction,
        "ascension" => Sensor::TiltDir,
        "declination" => Sensor::Tilt,
        "speed" => Sensor::Speed,
        "rotation" => Sensor::Rotation,
        "fade" => Sensor::Fade,
        "time" => Sensor::Time,
        "distance" => Sensor::Distance,
        _ => return None,
    };
    let own = el.split_once("<curve>").and_then(|(_, r)| r.split_once("</curve>")).map(|(c, _)| c);
    let mut c = common.or(own).map(curve).unwrap_or_default();
    if id == "declination" {
        // Krita counts from lying to upright.
        c = Curve(c.0.iter().rev().map(|p| [1.0 - p[0], p[1]]).collect()).tidy();
    }
    let mut l = Link::new(param, sensor, amount);
    let long = |k: &str| attr(el, k).and_then(|v| number(&v));
    if let Some((lo, hi, _)) = sensor.span() {
        let v = match sensor {
            Sensor::Time => long("duration").map(|v| v / 1000.0),
            _ => long("length"),
        };
        l.span = v.unwrap_or(l.span).clamp(lo, hi);
        l.repeat = attr(el, "periodic").is_some_and(|v| v == "1");
    }
    l.curve = c;
    Some(l)
}

/// In Krita the middle of a colour curve changes nothing and its ends go both ways. Ours do
/// that for chance only, so any other sensor takes the side where most of the curve lies.
fn centred(l: Link) -> Link {
    if l.sensor.random() {
        return l;
    }
    let t = l.curve.table();
    let side = if t.iter().sum::<f32>() * 2.0 < t.len() as f32 { -1.0 } else { 1.0 };
    let c = l.curve.0.iter().map(|p| [p[0], ((p[1] - 0.5) * 2.0 * side).clamp(0.0, 1.0)]).collect();
    Link { amount: l.amount * 0.5 * side, curve: Curve(c).tidy(), ..l }
}

/// Krita's tip as fude's settings.
struct Tip {
    size: f32,
    hardness: f32,
    roundness: f32,
    angle: f32,
    spacing: f32,
    flow: f32,
    noise: f32,
    kind: u32,
    file: String,
    scale: f32,
}

fn tip(def: &str) -> Option<Tip> {
    let i = def.find("<Brush")?;
    let head = &def[i..i + def[i..].find('>')?];
    let of = |k| attr(head, k).and_then(|v| number(&v));
    let mut t = Tip {
        size: 30.0,
        hardness: 1.0,
        roundness: 1.0,
        // Krita turns the other way, in radians.
        angle: 0.0 - of("angle").unwrap_or(0.0).to_degrees() % 360.0,
        spacing: of("spacing").unwrap_or(0.1).clamp(0.01, 2.0),
        flow: 1.0,
        noise: 0.0,
        kind: 0,
        file: String::new(),
        scale: of("scale").unwrap_or(1.0).clamp(0.01, 100.0),
    };
    match attr(head, "type")?.as_str() {
        "auto_brush" => {
            let m = &def[def.find("<MaskGenerator")?..];
            let m = &m[..m.find('>')?];
            let of = |k| attr(m, k).and_then(|v| number(&v));
            t.size = of("diameter").or_else(|| of("radius").map(|r| r * 2.0)).unwrap_or(30.0);
            t.roundness = of("ratio").unwrap_or(1.0).clamp(0.05, 1.0);
            t.hardness = (of("hfade").unwrap_or(1.0).min(of("vfade").unwrap_or(1.0))).clamp(0.0, 1.0);
            if attr(m, "type").as_deref() == Some("rect") {
                t.kind = 1;
            }
            if let Some(c) = attr(m, "softness_curve").filter(|_| attr(m, "id").as_deref() == Some("soft")) {
                // The curve goes from the middle to the edge: where it is down to a half is
                // where ours is as well, and its height is the flow.
                let c = curve(&c).table();
                let top = c.iter().cloned().fold(0.0, f32::max).max(0.01);
                let half = c.iter().rposition(|v| *v >= top * 0.5).unwrap_or(0) as f32 / (c.len() - 1) as f32;
                t.flow = top;
                t.hardness = (2.0 * half - 1.0).max(0.0);
                t.size *= (half * 2.0).clamp(0.1, 1.0);
            }
            // Dabs with holes in them.
            t.noise = (1.0 - of_brush(head, "density").unwrap_or(1.0)).max(of_brush(head, "randomness").unwrap_or(0.0)).clamp(0.0, 1.0);
        }
        "png_brush" | "gbr_brush" | "gih_brush" | "svg_brush" => {
            t.kind = TIP_IMAGE;
            t.file = attr(head, "filename")?;
        }
        _ => return None,
    }
    t.size = t.size.clamp(1.0, 2000.0);
    if attr(head, "useAutoSpacing").as_deref() == Some("1") {
        // Grows slower than the brush.
        t.spacing = (of("autoSpacingCoeff").unwrap_or(1.0) / t.size.sqrt()).clamp(0.02, 1.0);
    }
    Some(t)
}

fn of_brush(head: &str, k: &str) -> Option<f32> {
    attr(head, k).and_then(|v| number(&v))
}

/// Takes a link that is only plain pressure into the brush's own setting.
fn plain(links: &mut Vec<Link>, param: Param) -> f32 {
    let k = links.iter().position(|l| l.param == param && l.sensor == Sensor::Pressure && l.curve == Curve::default());
    k.map_or(0.0, |k| links.remove(k).amount)
}

/// Reads the settings of one preset.
pub fn preset(png: &[u8]) -> Result<Preset, No> {
    let x = xml(png).ok_or(No::Damaged)?;
    let i = x.find("<Preset").ok_or(No::Damaged)?;
    let head = &x[i..i + x[i..].find('>').ok_or(No::Damaged)?];
    let op = attr(head, "paintopid").unwrap_or_default();
    let smudge = match op.as_str() {
        "paintbrush" | "hairybrush" => false,
        "colorsmudge" => true,
        _ => return Err(No::Engine),
    };
    let s = Set::read(&x[i..]);
    if !matches!(s.get("CompositeOp"), None | Some("" | "normal" | "copy" | "erase" | "alphadarken")) {
        return Err(No::Engine);
    }
    let t = s.get("brush_definition").and_then(tip).ok_or(No::Damaged)?;
    let name = attr(head, "name").unwrap_or_default().replace('_', " ");
    let mut b = Brush {
        size: t.size,
        hardness: t.hardness,
        roundness: t.roundness,
        angle: t.angle,
        spacing: t.spacing,
        flow: t.flow,
        tip: t.kind,
        size_pressure: 0.0,
        smoothing: 0.2,
        smudge,
        ..Brush::base(name.trim())
    };
    b.dy.noise = if smudge { 0.0 } else { t.noise };
    let mut links = Vec::new();

    if let Some(l) = s.links("", "Size", Param::Size, 1.0) {
        b.size = (b.size * s.num("SizeValue").unwrap_or(1.0)).clamp(1.0, 2000.0);
        links.extend(l);
    }
    // Where every dab counts in full, the opacity is what a dab lays down.
    let builds = s.get("PaintOpAction") == Some("1") && !smudge;
    if let Some(l) = s.links("", "Opacity", if builds { Param::Flow } else { Param::Opacity }, 1.0) {
        let v = s.part("OpacityValue").unwrap_or(1.0);
        if builds { b.flow *= v } else { b.opacity = v }
        links.extend(l);
    }
    if let Some(l) = s.links("", "Flow", Param::Flow, 1.0) {
        b.flow *= s.part("FlowValue").unwrap_or(1.0);
        links.extend(l);
    }
    if let Some(l) = s.links("", "Rotation", Param::Angle, s.part("RotationValue").unwrap_or(1.0)) {
        for l in l {
            // Following the stroke or the pen as it is has a setting of its own.
            let mode = match l.sensor {
                Sensor::Direction => AngleMode::Direction,
                Sensor::TiltDir => AngleMode::Tilt,
                _ => AngleMode::Fixed,
            };
            if mode != AngleMode::Fixed && b.angle_mode == AngleMode::Fixed && l.curve == Curve::default() && l.amount == 1.0 {
                b.angle_mode = mode;
                if let Some(o) = s.get("RotationSensor").and_then(|x| attr(x, "angleOffset")).and_then(|v| number(&v)) {
                    b.angle -= o;
                }
            } else {
                links.push(l);
            }
        }
    }
    for (name, param) in [("Ratio", Param::Roundness), ("Softness", Param::Hardness)] {
        if let Some(l) = s.links("", name, param, 1.0) {
            let v = s.part(&format!("{name}Value")).unwrap_or(1.0);
            if param == Param::Roundness { b.roundness = (b.roundness * v).max(0.05) } else { b.hardness *= v }
            links.extend(l);
        }
    }
    if let Some(l) = s.links("", "Scatter", Param::Scatter, 1.0) {
        b.scatter = s.num("ScatterValue").unwrap_or(1.0).clamp(0.0, 10.0);
        links.extend(l);
    }
    if s.on("PressureSharpness") && t.kind == 0 {
        b.hardness = 1.0;
    }
    if !smudge {
        for (name, param) in [("h", Param::Hue), ("s", Param::Saturation), ("v", Param::Brightness)] {
            let l = s.links("", name, param, s.part(&format!("{name}Value")).unwrap_or(1.0)).unwrap_or_default();
            links.extend(l.into_iter().map(centred));
        }
        if let Some(l) = s.links("", "Darken", Param::Brightness, -s.part("DarkenValue").unwrap_or(1.0)) {
            links.extend(l.into_iter().map(|l| Link { curve: l.curve.flipped(), ..l }));
        }
        match s.get("ColorSource/Type") {
            Some("gradient") => links.extend(s.links("", "Mix", Param::Mix, s.part("MixValue").unwrap_or(1.0)).unwrap_or_default()),
            Some("uniform_random" | "total_random") => (b.hue_jitter, b.sat_jitter, b.val_jitter) = (1.0, 1.0, 1.0),
            _ => {}
        }
    }
    for (k, param) in [("Horizontal", Param::FlipX), ("Vertical", Param::FlipY)] {
        if s.on(&format!("{k}MirrorEnabled")) {
            links.extend(s.links("", "Mirror", param, 1.0).unwrap_or_default());
        }
    }
    if ["PaintOpSettings", "AirbrushOption"].iter().any(|k| s.on(&format!("{k}/isAirbrushing"))) {
        let rate = s.num("AirbrushOption/rate").or(s.num("PaintOpSettings/rate")).unwrap_or(20.0);
        b.dy.air = rate.clamp(1.0, 200.0);
    }
    if smudge {
        b.opacity *= s.part("SmudgeRateValue").unwrap_or(1.0);
        b.paint_load = if s.on("PressureColorRate") { s.part("ColorRateValue").unwrap_or(0.5) } else { 0.0 };
    }
    if op == "hairybrush" {
        // Krita's hairs come from the picture; ours from their number.
        (b.tip, b.dy.hair) = (TIP_HAIRS, [(s.num("HairyBristle/density").unwrap_or(50.0) / 100.0).clamp(0.1, 1.0), 0.2]);
        (b.hardness, b.size) = (0.8, b.size.max(20.0));
    }
    b.size_pressure = plain(&mut links, Param::Size);
    b.flow_pressure = plain(&mut links, Param::Flow);
    b.opacity_pressure = plain(&mut links, Param::Opacity);
    links.truncate(crate::sensors::MAX_LINKS);
    b.dy.links = links;

    let mut p = Preset {
        eraser: s.on("EraserMode") || s.get("CompositeOp") == Some("erase"),
        tip: if b.tip == TIP_IMAGE { t.file } else { String::new() },
        scale: t.scale * s.links("", "Size", Param::Size, 1.0).and(s.num("SizeValue")).unwrap_or(1.0).clamp(0.01, 10.0),
        dual_tip: String::new(),
        dual_scale: 1.0,
        pattern: String::new(),
        pattern_png: Vec::new(),
        pattern_scale: 1.0,
        pattern_light: [0.0, 1.0],
        brush: b,
    };
    texture(&s, &mut p);
    masked(&s, &mut p);
    Ok(p)
}

fn texture(s: &Set, p: &mut Preset) {
    if !s.on("Texture/Pattern/Enabled") || p.brush.smudge {
        return;
    }
    let file = |k| s.get(k).map(|n| n.rsplit(['/', '\\']).next().unwrap_or(n).to_string()).filter(|n| !n.is_empty());
    p.pattern = file("Texture/Pattern/PatternFileName").or_else(|| file("Texture/Pattern/Name")).unwrap_or_default();
    // Krita writes it as text, and the text as text again.
    let twice = |b: Vec<u8>| if b.starts_with(b"\x89PNG") { Some(b) } else { base64(std::str::from_utf8(&b).ok()?) };
    p.pattern_png = s.get("Texture/Pattern/Pattern").and_then(base64).and_then(twice).unwrap_or_default();
    p.pattern_scale = s.num("Texture/Pattern/Scale").unwrap_or(1.0).clamp(0.01, 20.0);
    p.brush.grain = s.part("Texture/Strength/Value").unwrap_or(1.0);
    p.brush.grain_invert = s.on("Texture/Pattern/Invert");
    p.brush.grain_mode = match s.num("Texture/Pattern/TexturingMode").unwrap_or(0.0) as i32 {
        1 => 1,
        4 => 2,
        5 => 3,
        6 | 8 => 4,
        7 => 5,
        9 => 6,
        10 | 11 => 7,
        12.. => 8,
        _ => 0,
    };
    // Krita takes the paper off the tip before the flow, fude after it: a thin flow would
    // vanish. Where the tip is solid, less by the paper is the same as times what is left.
    if p.brush.grain_mode == 1 && p.brush.flow < 0.9 {
        (p.brush.grain_mode, p.brush.grain_invert) = (0, !p.brush.grain_invert);
    }
    let light = |k, d: f32| s.num(k).unwrap_or(d).clamp(-10.0, 10.0);
    p.pattern_light = [light("Texture/Pattern/Brightness", 0.0), light("Texture/Pattern/Contrast", 1.0)];
}

/// Krita's masked brush is a dual brush.
fn masked(s: &Set, p: &mut Preset) {
    const PRE: &str = "MaskingBrush/Preset/";
    if !s.on("MaskingBrush/Enabled") || p.brush.smudge {
        return;
    }
    let Some(t) = s.get(&format!("{PRE}brush_definition")).and_then(tip) else { return };
    let mode = match s.get("MaskingBrush/MaskingCompositeOp").unwrap_or_default() {
        "subtract" => 1,
        "darken" => 2,
        "overlay" => 3,
        "dodge" | "linear_dodge" => 4,
        "burn" => 5,
        "linear_burn" => 6,
        m if m.starts_with("hard_mix") => 7,
        m if m.contains("height") => 8,
        _ => 0,
    };
    let scatter = s.links(PRE, "Scatter", Param::Scatter, 1.0).and(s.num(&format!("{PRE}ScatterValue"))).unwrap_or(0.0);
    p.dual_scale = t.scale;
    p.brush.dual = Dual {
        on: true,
        tip: t.kind,
        tip_file: String::new(),
        size: if s.on("MaskingBrush/UseMasterSize") { s.num("MaskingBrush/MasterSizeCoeff").unwrap_or(1.0) } else { t.size / p.brush.size }.clamp(0.02, 4.0),
        hardness: t.hardness,
        roundness: t.roundness,
        angle: t.angle,
        spacing: t.spacing,
        scatter: scatter.clamp(0.0, 10.0),
        mode,
    };
    p.dual_tip = if t.kind == TIP_IMAGE { t.file } else { String::new() };
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// One byte per pixel: how much a tip paints there, or how bright a pattern is.
pub struct Gray {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// A tip or pattern from Krita's folders: PNG, or GIMP's brush formats (from an animated one
/// the first picture).
pub fn picture(b: &[u8], tip: bool) -> Option<Gray> {
    if b.get(20..24) == Some(b"GIMP") {
        return gbr(b);
    }
    if !b.starts_with(b"\x89PNG") {
        // A name, a line with the number of pictures, then one .gbr after the other.
        let line = |from: usize| Some(from + b.get(from..)?.iter().take(4096).position(|c| *c == b'\n')? + 1);
        return gbr(b.get(line(line(0)?)?..)?);
    }
    let mut r = image::ImageReader::new(std::io::Cursor::new(b));
    r.set_format(image::ImageFormat::Png);
    let mut limit = image::Limits::default();
    (limit.max_image_width, limit.max_image_height) = (Some(MAX_SIDE), Some(MAX_SIDE));
    limit.max_alloc = Some(128 << 20);
    r.limits(limit);
    let img = r.decode().ok()?.to_rgba8();
    let px = img
        .chunks_exact(4)
        .map(|p| {
            let l = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            let a = p[3] as f32 / 255.0;
            // A tip paints where it is dark, paper lets paint through where it is bright.
            (if tip { (255.0 - l) * a } else { l * a + 255.0 * (1.0 - a) }).round() as u8
        })
        .collect();
    Some(Gray { w: img.width(), h: img.height(), px })
}

fn gbr(b: &[u8]) -> Option<Gray> {
    let (head, version, w, h, bytes) = (be32(b, 0)?, be32(b, 4)?, be32(b, 8)?, be32(b, 12)?, be32(b, 16)?);
    if !(1..=3).contains(&version) || w == 0 || h == 0 || w > MAX_SIDE as usize || h > MAX_SIDE as usize {
        return None;
    }
    let px = b.get(head..head.checked_add(w * h * bytes.min(4))?)?;
    let px = match bytes {
        1 => px.to_vec(),
        // A coloured stamp paints with its own colours in Krita; here its shape counts.
        4 => px.chunks_exact(4).map(|p| (p[3] as f32 * (1.0 - 0.5 * (p[0] as f32 + p[1] as f32 + p[2] as f32) / 765.0)).round() as u8).collect(),
        _ => return None,
    };
    Some(Gray { w: w as u32, h: h as u32, px })
}

/// Where the pictures of a preset are looked up: in its bundle, or in the folders next to
/// the one it lies in.
enum Shop {
    Bundle(Box<ZipReader>),
    Folder(PathBuf),
}

impl Shop {
    fn get(&mut self, folder: &str, name: &str) -> Option<Vec<u8>> {
        // The name comes from the file: only a name, never a way somewhere else.
        if name.is_empty() || name.contains(['/', '\\', ':']) {
            return None;
        }
        match self {
            Shop::Bundle(z) => z.read(&format!("{folder}/{name}"), MAX_FILE).ok(),
            Shop::Folder(d) => read_small(&d.join(folder).join(name)).ok(),
        }
    }
}

fn read_small(p: &Path) -> Result<Vec<u8>, String> {
    if std::fs::metadata(p).map_err(|e| e.to_string())?.len() > MAX_FILE {
        return Err("the file is too large".into());
    }
    std::fs::read(p).map_err(|e| e.to_string())
}

/// What came out of a file.
#[derive(Default)]
pub struct Import {
    pub brushes: Vec<Brush>,
    pub erasers: Vec<Brush>,
    /// Presets of engines fude does not have, damaged ones, and pictures not found.
    pub engines: usize,
    pub damaged: usize,
    pub missing: usize,
}

/// Reads a .kpp or a .bundle. Tips and patterns go to the folder of tips.
pub fn import(path: &Path) -> Result<Import, String> {
    let mut out = Import::default();
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("kpp")) {
        let b = read_small(path)?;
        let up = path.parent().and_then(|p| p.parent()).unwrap_or(Path::new("."));
        let mut take = Take { shop: Shop::Folder(up.to_path_buf()), files: HashMap::new(), k: 0 };
        take.one(preset(&b), "", &mut out);
        return Ok(out);
    }
    let mut z = ZipReader::open(path)?;
    let names: Vec<String> = z.entries.iter().map(|e| e.name.clone()).filter(|n| n.starts_with("paintoppresets/") && n.ends_with(".kpp")).take(MAX_PRESETS).collect();
    if names.is_empty() {
        return Err("there are no brush presets in it".into());
    }
    let tags = z.read("META-INF/manifest.xml", MAX_FILE).ok().map(|m| tags(&String::from_utf8_lossy(&m))).unwrap_or_default();
    // One preset at a time, so only one is ever unpacked.
    let mut take = Take { shop: Shop::Bundle(Box::new(z)), files: HashMap::new(), k: 0 };
    for n in names {
        let read = match &mut take.shop {
            Shop::Bundle(z) => z.read(&n, MAX_FILE).map_err(|_| No::Damaged).and_then(|b| preset(&b)),
            Shop::Folder(_) => Err(No::Damaged),
        };
        take.one(read, tags.get(&n).map_or("", |t| t), &mut out);
    }
    Ok(out)
}

/// The tags in a bundle's list of files, by file.
fn tags(manifest: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for e in manifest.split("<manifest:file-entry ").skip(1) {
        let e = e.split("</manifest:file-entry>").next().unwrap_or(e);
        let Some(path) = attr(&format!(" {e}"), "manifest:full-path") else { continue };
        let list: Vec<String> = e.split("<manifest:tag>").skip(1).filter_map(|t| t.split("</").next()).map(|t| unescape(t).replace(',', " ").trim().to_string()).filter(|t| !t.is_empty()).take(12).collect();
        if !list.is_empty() {
            m.insert(path, list.join(", "));
        }
    }
    m
}

struct Take {
    shop: Shop,
    /// Saved pictures by folder and name: the file and the larger side, None for one that
    /// is not there.
    files: HashMap<(bool, String), Option<(String, u32)>>,
    k: usize,
}

impl Take {
    /// `light` is brightness and contrast.
    fn file(&mut self, tip: bool, name: &str, own: &[u8], light: [f32; 2]) -> Option<(String, u32)> {
        let key = (tip, if light == [0.0, 1.0] { name.to_string() } else { format!("{name}/{light:?}") });
        if let Some(f) = self.files.get(&key) {
            return f.clone();
        }
        let bytes = if own.is_empty() { self.shop.get(if tip { "brushes" } else { "patterns" }, name) } else { Some(own.to_vec()) };
        self.k += 1;
        let k = self.k;
        let saved = bytes.and_then(|b| picture(&b, tip)).and_then(|mut g| {
            let side = g.w.max(g.h);
            if light != [0.0, 1.0] {
                g.px.iter_mut().for_each(|v| *v = ((*v as f32 / 255.0 - 0.5) * light[1] + 0.5 + light[0]).clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8);
            }
            let file = if tip {
                crate::tips::save_tip_gray(&g.px, g.w, g.h, k)
            } else {
                let (_, nx, ny) = crate::abr_presets::square(g.w, g.h);
                crate::tips::save_texture_gray(&g.px, g.w, g.h, [nx, ny], k)
            };
            Some((file.ok()?, side))
        });
        self.files.insert(key, saved.clone());
        saved
    }

    fn one(&mut self, p: Result<Preset, No>, tags: &str, out: &mut Import) {
        let p = match p {
            Ok(p) => p,
            Err(No::Engine) => return out.engines += 1,
            Err(No::Damaged) => return out.damaged += 1,
        };
        let mut b = p.brush;
        b.tags = tags.to_string();
        if !p.tip.is_empty() {
            match self.file(true, &p.tip, &[], [0.0, 1.0]) {
                Some((f, side)) => {
                    b.tip_file = f;
                    b.size = (side as f32 * p.scale).clamp(1.0, 2000.0);
                }
                // Without its picture it would be another brush.
                None => return out.missing += 1,
            }
        }
        if !p.dual_tip.is_empty() {
            match self.file(true, &p.dual_tip, &[], [0.0, 1.0]) {
                Some((f, side)) => {
                    b.dual.tip_file = f;
                    if b.dual.size <= 0.02 {
                        b.dual.size = (side as f32 * p.dual_scale / b.size).clamp(0.02, 4.0);
                    }
                }
                None => b.dual = Dual::default(),
            }
        }
        if b.grain > 0.0 {
            match self.file(false, &p.pattern, &p.pattern_png, p.pattern_light) {
                Some((f, side)) => {
                    (b.texture, b.texture_file) = (TEX_IMAGE, f);
                    b.grain_scale = (side as f32 * p.pattern_scale / 48.0).clamp(0.5, 20.0);
                }
                None => b.grain = 0.0,
            }
        }
        if p.eraser { out.erasers.push(b) } else { out.brushes.push(b) }
    }
}

/// A made up preset for the checks: every kind of setting, as Krita writes it.
pub mod fixtures {
    fn chunk(o: &mut Vec<u8>, kind: &[u8; 4], d: &[u8]) {
        o.extend((d.len() as u32).to_be_bytes());
        o.extend_from_slice(kind);
        o.extend_from_slice(d);
        let mut h = crc32fast::Hasher::new();
        h.update(kind);
        h.update(d);
        o.extend(h.finalize().to_be_bytes());
    }

    /// A small PNG with `xml` in it, packed or not.
    pub fn kpp(xml: &str, packed: bool) -> Vec<u8> {
        let mut png = Vec::new();
        let img = image::GrayImage::from_fn(4, 4, |x, _| image::Luma([if x < 2 { 0 } else { 255 }]));
        let _ = img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
        // Behind the header chunk.
        let mut o = png[..33].to_vec();
        let mut d = b"preset\0".to_vec();
        if packed {
            d.push(0);
            d.extend(miniz_oxide::deflate::compress_to_vec_zlib(xml.as_bytes(), 6));
            chunk(&mut o, b"zTXt", &d);
        } else {
            d.extend_from_slice(xml.as_bytes());
            chunk(&mut o, b"tEXt", &d);
        }
        o.extend_from_slice(&png[33..]);
        o
    }

    pub fn xml(op: &str, name: &str, params: &[(&str, &str)]) -> String {
        let mut o = format!("<Preset name=\"{name}\" paintopid=\"{op}\">");
        for (k, v) in params {
            o += &format!(" <param name=\"{k}\" type=\"string\"><![CDATA[{v}]]></param>");
        }
        o + " </Preset>"
    }

    pub const ROUND: &str = r#"<Brush type="auto_brush" useAutoSpacing="0" spacing="0.15" BrushVersion="2" randomness="0" density="1" angle="0.5235988"> <MaskGenerator type="circle" vfade="0.4" id="default" hfade="0.4" diameter="50" ratio="0.5"/> </Brush>"#;

    pub fn rich() -> String {
        xml("paintbrush", "a)_Test_Brush", &[
            ("brush_definition", ROUND),
            ("PressureSize", "true"),
            ("SizeUseCurve", "true"),
            ("SizeValue", "0.8"),
            ("SizeSensor", r#"<!DOCTYPE params> <params id="sensorslist"> <ChildSensor id="pressure"/> <ChildSensor id="fade" periodic="1" length="300"> <curve>0,1;1,0.2;</curve> </ChildSensor> </params>"#),
            ("OpacityValue", "0.7"),
            ("OpacityUseCurve", "true"),
            ("OpacityUseSameCurve", "true"),
            ("OpacitycommonCurve", "0,0.25;1,1;"),
            ("OpacitySensor", r#"<!DOCTYPE params> <params id="declination"/>"#),
            ("FlowValue", "0.5"),
            ("FlowUseCurve", "false"),
            ("PressureRotation", "true"),
            ("RotationValue", "1"),
            ("RotationSensor", r#"<!DOCTYPE params> <params id="drawingangle" angleOffset="0"/>"#),
            ("PressureScatter", "true"),
            ("ScatterValue", "1.5"),
            ("ScatterUseCurve", "false"),
            ("Pressureh", "true"),
            ("hValue", "0.3"),
            ("hSensor", r#"<params id="fuzzy"/>"#),
            ("PressureMirror", "true"),
            ("HorizontalMirrorEnabled", "true"),
            ("MirrorSensor", r#"<params id="fuzzystroke"/>"#),
            ("PaintOpAction", "2"),
            ("PaintOpSettings/isAirbrushing", "true"),
            ("PaintOpSettings/rate", "25"),
            ("Texture/Pattern/Enabled", "true"),
            ("Texture/Pattern/PatternFileName", "C:/somewhere/else/weave.png"),
            ("Texture/Pattern/Scale", "2"),
            ("Texture/Pattern/TexturingMode", "1"),
            ("Texture/Strength/Value", "0.6"),
            ("MaskingBrush/Enabled", "true"),
            ("MaskingBrush/MaskingCompositeOp", "burn"),
            ("MaskingBrush/UseMasterSize", "true"),
            ("MaskingBrush/MasterSizeCoeff", "0.4"),
            ("MaskingBrush/Preset/brush_definition", r#"<Brush type="png_brush" spacing="0.33" scale="1.5" angle="0" filename="splat.png"/>"#),
        ])
    }

    /// A bundle with that preset, an eraser, one of another engine and one that is damaged.
    pub fn bundle() -> Vec<u8> {
        let mut z = crate::zip::ZipWriter::new(Vec::new());
        let mut add = |n: &str, d: &[u8]| z.add(n, d, true).unwrap_or(());
        add("mimetype", b"application/x-krita-resourcebundle");
        add("paintoppresets/rich.kpp", &kpp(&rich(), true));
        add("paintoppresets/eraser.kpp", &kpp(&xml("paintbrush", "Rub out", &[("brush_definition", ROUND), ("EraserMode", "true")]), false));
        add("paintoppresets/hatch.kpp", &kpp(&xml("hatchingbrush", "Hatch", &[]), true));
        add("paintoppresets/bad.kpp", b"\x89PNG not really");
        let img = |w, h, f: &dyn Fn(u32, u32) -> u8| {
            let mut o = Vec::new();
            let _ = image::GrayImage::from_fn(w, h, |x, y| image::Luma([f(x, y)])).write_to(&mut std::io::Cursor::new(&mut o), image::ImageFormat::Png);
            o
        };
        add("brushes/splat.png", &img(32, 16, &|x, _| if x < 16 { 0 } else { 255 }));
        add("patterns/weave.png", &img(24, 24, &|x, y| if (x / 4 + y / 4) % 2 == 0 { 30 } else { 220 }));
        add("META-INF/manifest.xml", br#"<manifest:manifest> <manifest:file-entry manifest:media-type="paintoppresets" manifest:full-path="paintoppresets/rich.kpp" manifest:md5sum="0"> <manifest:tags> <manifest:tag>Ink</manifest:tag> <manifest:tag>Dry &amp; rough</manifest:tag> </manifest:tags> </manifest:file-entry> </manifest:manifest>"#);
        z.finish().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_becomes_the_same_brush() {
        for packed in [true, false] {
            let p = preset(&fixtures::kpp(&fixtures::rich(), packed)).unwrap();
            let b = &p.brush;
            assert_eq!((b.name.as_str(), b.size, b.hardness, b.roundness, b.spacing), ("a) Test Brush", 40.0, 0.4, 0.5, 0.15));
            assert!((b.angle + 30.0).abs() < 1e-3 && b.angle_mode == AngleMode::Direction);
            assert_eq!((b.size_pressure, b.opacity, b.flow, b.scatter, b.dy.air), (1.0, 0.7, 0.5, 1.5, 25.0));
            let l = &b.dy.links;
            assert_eq!(l.len(), 4, "{l:?}");
            assert_eq!(l[0], Link { repeat: true, ..Link::new(Param::Size, Sensor::Fade, 1.0).over(300.0).curve(&[[0.0, 1.0], [1.0, 0.2]]) });
            // Upright is the end of Krita's scale and the start of ours.
            assert_eq!(l[1], Link::new(Param::Opacity, Sensor::Tilt, 1.0).curve(&[[0.0, 1.0], [1.0, 0.25]]));
            assert_eq!((l[2].param, l[2].sensor, l[2].amount), (Param::Hue, Sensor::RandomDab, 0.3));
            assert_eq!((l[3].param, l[3].sensor), (Param::FlipX, Sensor::RandomStroke));
            assert_eq!((p.pattern.as_str(), p.pattern_scale, b.grain, b.grain_mode), ("weave.png", 2.0, 0.6, 0));
            assert!(b.grain_invert);
            assert_eq!((b.dual.on, b.dual.size, b.dual.mode, b.dual.spacing, p.dual_tip.as_str()), (true, 0.4, 5, 0.33, "splat.png"));
        }
        assert_eq!(preset(&fixtures::kpp(&fixtures::xml("sketchbrush", "x", &[]), true)).err(), Some(No::Engine));
    }

    #[test]
    fn soft_curves_and_gimp_brushes() {
        let def = r#"<Brush type="auto_brush" spacing="0.1"> <MaskGenerator type="circle" id="soft" softness_curve="0,0.4;0.4,0.2;1,0;" diameter="600" ratio="1"/> </Brush>"#;
        let t = tip(def).unwrap();
        assert!((t.flow - 0.4).abs() < 0.01 && t.hardness == 0.0 && t.size > 400.0 && t.size < 600.0, "{} {}", t.flow, t.size);
        let mut g = Vec::new();
        for v in [28u32, 2, 3, 2, 1] {
            g.extend(v.to_be_bytes());
        }
        g.extend_from_slice(b"GIMP");
        g.extend(10u32.to_be_bytes());
        g.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        let p = picture(&g, true).unwrap();
        assert_eq!((p.w, p.h, p.px), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        let gih = [b"Leaves\n2 ncells:2\n".as_slice(), &g, &g].concat();
        assert_eq!(picture(&gih, true).unwrap().w, 3);
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        // Colours around the middle of the curve.
        let down = centred(Link::new(Param::Brightness, Sensor::Pressure, 1.0).curve(&[[0.0, 0.5], [1.0, 0.25]]));
        assert_eq!((down.amount, down.curve.0), (-0.5, vec![[0.0, 0.0], [1.0, 0.5]]));
        let x = fixtures::xml("paintbrush", "Glow", &[("brush_definition", fixtures::ROUND), ("CompositeOp", "dodge")]);
        assert_eq!(preset(&fixtures::kpp(&x, true)).err(), Some(No::Engine));
    }

    #[test]
    fn damaged_presets_and_pictures_never_break() {
        let f = fixtures::kpp(&fixtures::rich(), false);
        for cut in (0..f.len()).step_by(3) {
            let _ = preset(&f[..cut]);
        }
        let mut g = f.clone();
        for k in (0..g.len()).step_by(2) {
            g[k] ^= 0x5f;
            let _ = preset(&g);
            g[k] ^= 0x5f;
        }
        for b in [&b""[..], b"\n\n", b"x\n2\n", &[0xff; 64], &[0; 64]] {
            assert!(picture(b, true).is_none());
        }
        assert!(Shop::Folder(".".into()).get("brushes", "../Cargo.toml").is_none());
        let many = format!("<params{}/>", " id=\"pressure\"".repeat(5000));
        let x = fixtures::xml("paintbrush", "Many", &[("brush_definition", fixtures::ROUND), ("PressureSize", "true"), ("SizeSensor", &many)]);
        assert!(preset(&fixtures::kpp(&x, true)).unwrap().brush.dy.links.len() <= crate::sensors::MAX_LINKS);
    }
}
