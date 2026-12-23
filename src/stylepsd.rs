//! Layer styles in Photoshop files: the "lfx2" block (a descriptor, Photoshop 6 and
//! later) is read and written, "lmfx" (several effects of a kind) and the old "lrFX" are
//! read. Effects fude does not have are named, so the user knows what is missing.

use crate::extras::Extras;
use crate::style::{self, Fx, Style};

/// Blend mode names in descriptors, by fude's blend index.
const MODES: [&str; 27] = [
    "Nrml", "Mltp", "Scrn", "Ovrl", "Drkn", "Lghn", "CDdg", "CBrn", "HrdL", "SftL", "Dfrn", "Xclu", "linearDodge", "blendSubtraction",
    "H   ", "Strt", "Clr ", "Lmns", "linearBurn", "linearLight", "vividLight", "pinLight", "hardMix", "blendDivide", "darkerColor", "lighterColor", "Dslv",
];
const KEYS: [&str; style::COUNT] = ["DrSh", "OrGl", "SoFi", "IrGl", "IrSh", "FrFX"];
const STROKE_POS: [&str; 3] = ["OutF", "InsF", "CtrF"];

// ---------- writing ----------

/// Builds a descriptor's bytes.
struct W(Vec<u8>);

impl W {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    /// A key: four character codes are written with length 0.
    fn key(&mut self, k: &str) {
        self.u32(if k.len() == 4 { 0 } else { k.len() as u32 });
        self.0.extend_from_slice(k.as_bytes());
    }
    fn head(&mut self, class: &str, items: u32) {
        // An empty name: one zero character.
        self.u32(1);
        self.0.extend_from_slice(&[0, 0]);
        self.key(class);
        self.u32(items);
    }
    fn item(&mut self, k: &str, ty: &[u8; 4]) {
        self.key(k);
        self.0.extend_from_slice(ty);
    }
    fn flag(&mut self, k: &str, v: bool) {
        self.item(k, b"bool");
        self.0.push(v as u8);
    }
    fn unit(&mut self, k: &str, unit: &[u8; 4], v: f32) {
        self.item(k, b"UntF");
        self.0.extend_from_slice(unit);
        self.0.extend_from_slice(&(v as f64).to_be_bytes());
    }
    fn choice(&mut self, k: &str, ty: &str, v: &str) {
        self.item(k, b"enum");
        self.key(ty);
        self.key(v);
    }
    fn number(&mut self, k: &str, v: f64) {
        self.item(k, b"doub");
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn color(&mut self, c: [f32; 3]) {
        self.item("Clr ", b"Objc");
        self.head("RGBC", 3);
        for (k, v) in ["Rd  ", "Grn ", "Bl  "].iter().zip(c) {
            self.number(k, (v * 255.0).round() as f64);
        }
    }
    /// The straight contour every shadow and glow carries.
    fn contour(&mut self) {
        self.item("TrnS", b"Objc");
        self.head("ShpC", 2);
        self.item("Nm  ", b"TEXT");
        let name: Vec<u16> = "Linear\0".encode_utf16().collect();
        self.u32(name.len() as u32);
        name.iter().for_each(|c| self.0.extend_from_slice(&c.to_be_bytes()));
        self.item("Crv ", b"VlLs");
        self.u32(2);
        for v in [0.0, 255.0] {
            self.0.extend_from_slice(b"Objc");
            self.head("CrPt", 2);
            self.number("Hrzn", v);
            self.number("Vrtc", v);
        }
    }
}

fn write_fx(w: &mut W, k: usize, f: &Fx) {
    let mode = MODES[(f.blend as usize).min(MODES.len() - 1)];
    let common = |w: &mut W| {
        w.flag("enab", f.on);
        w.choice("Md  ", "BlnM", mode);
    };
    w.item(KEYS[k], b"Objc");
    let choke = f.spread * 100.0;
    match k {
        style::SHADOW | style::INNER_SHADOW => {
            w.head(KEYS[k], if k == style::SHADOW { 13 } else { 12 });
            common(w);
            w.color(f.color);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            w.flag("uglg", false);
            w.unit("lagl", b"#Ang", f.angle);
            w.unit("Dstn", b"#Pxl", f.dist);
            w.unit("Ckmt", b"#Pxl", choke);
            w.unit("blur", b"#Pxl", f.size);
            w.unit("Nose", b"#Prc", 0.0);
            w.flag("AntA", false);
            w.contour();
            if k == style::SHADOW {
                w.flag("layerConceals", false);
            }
        }
        style::GLOW | style::INNER_GLOW => {
            w.head(KEYS[k], if k == style::GLOW { 12 } else { 13 });
            common(w);
            w.color(f.color);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            w.choice("GlwT", "BETE", "SfBL");
            w.unit("Ckmt", b"#Pxl", choke);
            w.unit("blur", b"#Pxl", f.size);
            w.unit("Nose", b"#Prc", 0.0);
            w.unit("ShdN", b"#Prc", 0.0);
            w.flag("AntA", false);
            if k == style::INNER_GLOW {
                w.choice("glwS", "IGSr", "SrcE");
            }
            w.contour();
            w.unit("Inpr", b"#Prc", 50.0);
        }
        style::OVERLAY => {
            w.head(KEYS[k], 4);
            common(w);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            w.color(f.color);
        }
        _ => {
            w.head(KEYS[k], 7);
            w.flag("enab", f.on);
            w.choice("Styl", "FStl", STROKE_POS[f.pos.min(2) as usize]);
            w.choice("PntT", "FrFl", "SClr");
            w.choice("Md  ", "BlnM", mode);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            w.unit("Sz  ", b"#Pxl", f.size);
            w.color(f.color);
        }
    }
}

/// The tagged "lfx2" block for a layer record; empty for a layer without a style.
pub fn block(style: Option<&Style>) -> Vec<u8> {
    let Some(s) = style.filter(|s| s.any()) else { return Vec::new() };
    let mut w = W(Vec::with_capacity(1024));
    w.u32(0);
    w.u32(16);
    let on: Vec<usize> = (0..style::COUNT).filter(|&k| s.fx[k].on).collect();
    w.head("null", 2 + on.len() as u32);
    w.unit("Scl ", b"#Prc", 100.0);
    w.flag("masterFXSwitch", s.on);
    for k in on {
        write_fx(&mut w, k, &s.fx[k]);
    }
    let mut d = w.0;
    d.resize(d.len().next_multiple_of(4), 0);
    let mut out = b"8BIMlfx2".to_vec();
    out.extend_from_slice(&(d.len() as u32).to_be_bytes());
    out.extend_from_slice(&d);
    out
}

// ---------- reading ----------

#[derive(Debug)]
enum Val {
    Obj(Vec<(String, Val)>),
    List(Vec<Val>),
    Num(f64),
    Flag(bool),
    Choice(String),
    Other,
}

impl Val {
    fn get(&self, k: &str) -> Option<&Val> {
        match self {
            Val::Obj(v) => v.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }
    fn num(&self, k: &str) -> Option<f32> {
        match self.get(k)? {
            Val::Num(v) if v.is_finite() => Some(*v as f32),
            _ => None,
        }
    }
    fn flag(&self, k: &str) -> Option<bool> {
        match self.get(k)? {
            Val::Flag(v) => Some(*v),
            _ => None,
        }
    }
    fn choice(&self, k: &str) -> Option<&str> {
        match self.get(k)? {
            Val::Choice(v) => Some(v),
            _ => None,
        }
    }
}

struct R<'a>(&'a [u8]);

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }
    fn key(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        Some(self.take(if n == 0 { 4 } else { n })?.iter().map(|&b| b as char).collect())
    }
    fn text(&mut self) -> Option<()> {
        let n = self.u32()? as usize;
        self.take(n.checked_mul(2)?)?;
        Some(())
    }
    fn object(&mut self, depth: u8) -> Option<Val> {
        self.text()?;
        self.key()?;
        let n = self.u32()?;
        let mut v = Vec::new();
        for _ in 0..n {
            let k = self.key()?;
            v.push((k, self.value(depth)?));
        }
        Some(Val::Obj(v))
    }
    fn value(&mut self, depth: u8) -> Option<Val> {
        if depth > 16 {
            return None;
        }
        Some(match self.take(4)? {
            b"Objc" | b"GlbO" => self.object(depth + 1)?,
            b"VlLs" => {
                let n = self.u32()?;
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.value(depth + 1)?);
                }
                Val::List(v)
            }
            b"doub" => Val::Num(self.f64()?),
            b"UntF" => {
                self.take(4)?;
                Val::Num(self.f64()?)
            }
            b"long" => Val::Num(self.u32()? as i32 as f64),
            b"comp" => {
                self.take(8)?;
                Val::Other
            }
            b"bool" => Val::Flag(self.u8()? != 0),
            b"enum" => {
                self.key()?;
                Val::Choice(self.key()?)
            }
            b"TEXT" => {
                self.text()?;
                Val::Other
            }
            b"type" | b"GlbC" => {
                self.text()?;
                self.key()?;
                Val::Other
            }
            b"alis" | b"tdta" => {
                let n = self.u32()? as usize;
                self.take(n)?;
                Val::Other
            }
            _ => return None,
        })
    }
}

fn color(v: &Val) -> Option<[f32; 3]> {
    let c = v.get("Clr ")?;
    Some([c.num("Rd  ")?, c.num("Grn ")?, c.num("Bl  ")?].map(|v| (v / 255.0).clamp(0.0, 1.0)))
}

fn read_fx(k: usize, v: &Val, base: Fx) -> Option<Fx> {
    let mode = v.choice("Md  ").and_then(|m| MODES.iter().position(|x| *x == m)).unwrap_or(0);
    let mut f = Fx {
        on: v.flag("enab").unwrap_or(true) && v.flag("present").unwrap_or(true),
        blend: mode as u32,
        color: color(v)?,
        opacity: (v.num("Opct").unwrap_or(100.0) / 100.0).clamp(0.0, 1.0),
        ..base
    };
    match k {
        style::OVERLAY => {}
        style::STROKE => {
            if v.choice("PntT").is_some_and(|t| t != "SClr") {
                return None;
            }
            f.size = v.num("Sz  ")?.clamp(0.0, style::MAX_SIZE);
            f.pos = v.choice("Styl").and_then(|s| STROKE_POS.iter().position(|x| *x == s)).unwrap_or(0) as u8;
        }
        _ => {
            f.size = v.num("blur").unwrap_or(0.0).clamp(0.0, style::MAX_SIZE);
            f.spread = (v.num("Ckmt").unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
            f.angle = v.num("lagl").unwrap_or(base.angle).clamp(-360.0, 360.0);
            f.dist = v.num("Dstn").unwrap_or(0.0).clamp(0.0, style::MAX_DIST);
        }
    }
    Some(f)
}

fn read_descriptor(d: &[u8], e: &mut Extras) -> Option<()> {
    let mut r = R(d);
    r.u32()?;
    r.u32()?;
    let root = r.object(0)?;
    let mut s = Style { on: root.flag("masterFXSwitch").unwrap_or(true), ..Default::default() };
    for (k, name) in KEYS.iter().enumerate() {
        // "lmfx" holds a list per kind; the first one shown counts.
        let many = ["dropShadowMulti", "", "solidFillMulti", "", "innerShadowMulti", "frameFXMulti"][k];
        let list = match root.get(many) {
            Some(Val::List(v)) => v.as_slice(),
            _ => &[],
        };
        let shown = |v: &&Val| v.flag("enab").unwrap_or(true);
        if list.iter().filter(shown).count() > 1 {
            e.lost.push("repeated layer effects");
        }
        let Some(v) = root.get(name).or_else(|| list.iter().find(shown)).or_else(|| list.first()) else { continue };
        match read_fx(k, v, s.fx[k]) {
            Some(f) => {
                s.fx[k] = f;
                if v.flag("uglg") == Some(true) {
                    e.light |= 1 << k;
                }
                if k == style::INNER_GLOW && f.on && v.choice("glwS") == Some("SrcC") {
                    e.lost.push("inner glow from the center");
                }
            }
            None if v.flag("enab").unwrap_or(true) => e.lost.push("gradient or pattern layer effects"),
            None => {}
        }
    }
    let on = |k: &str| root.get(k).is_some_and(|v| v.flag("enab").unwrap_or(true) && v.flag("present").unwrap_or(true));
    for (k, name) in [("ebbl", "bevel and emboss"), ("ChFX", "satin"), ("GrFl", "gradient or pattern layer effects"), ("patternFill", "gradient or pattern layer effects")] {
        if on(k) {
            e.lost.push(name);
        }
    }
    e.style = Some(s).filter(|s| s.any());
    Some(())
}

/// The effects block of Photoshop 5: fixed records.
fn read_old(d: &[u8], e: &mut Extras) -> Option<()> {
    let mut r = R(d);
    r.u16()?;
    let n = r.u16()?;
    let mut s = Style::default();
    for _ in 0..n {
        r.take(4)?;
        let key: [u8; 4] = r.take(4)?.try_into().ok()?;
        let len = r.u32()? as usize;
        let mut b = R(r.take(len)?);
        let fixed = |b: &mut R| b.u32().map(|v| v as i32 as f32 / 65536.0);
        let rgb = |b: &mut R| {
            let space = b.u16()?;
            let c = [b.u16()?, b.u16()?, b.u16()?, b.u16()?];
            (space == 0).then(|| [c[0], c[1], c[2]].map(|v| v as f32 / 65535.0))
        };
        let mode = |b: &mut R| {
            b.take(4)?;
            let k: [u8; 4] = b.take(4)?.try_into().ok()?;
            Some(crate::io::blend_from_key(&k))
        };
        let k = match &key {
            b"dsdw" => style::SHADOW,
            b"isdw" => style::INNER_SHADOW,
            b"oglw" => style::GLOW,
            b"iglw" => style::INNER_GLOW,
            b"sofi" => style::OVERLAY,
            b"bevl" => {
                // Its switch sits before the last two bytes and the four colours.
                if len >= 58 && b.0[55] != 0 {
                    e.lost.push("bevel and emboss");
                }
                continue;
            }
            _ => continue,
        };
        let f = &mut s.fx[k];
        b.u32()?;
        match k {
            style::OVERLAY => {
                f.blend = mode(&mut b)?;
                f.color = rgb(&mut b)?;
                f.opacity = b.u8()? as f32 / 255.0;
                f.on = b.u8()? != 0;
            }
            style::GLOW | style::INNER_GLOW => {
                f.size = fixed(&mut b)?.clamp(0.0, style::MAX_SIZE);
                f.spread = (fixed(&mut b)? / 100.0).clamp(0.0, 1.0);
                f.color = rgb(&mut b)?;
                f.blend = mode(&mut b)?;
                f.on = b.u8()? != 0;
                f.opacity = b.u8()? as f32 / 255.0;
            }
            _ => {
                f.size = fixed(&mut b)?.clamp(0.0, style::MAX_SIZE);
                f.spread = (fixed(&mut b)? / 100.0).clamp(0.0, 1.0);
                f.angle = fixed(&mut b)?.clamp(-360.0, 360.0);
                f.dist = fixed(&mut b)?.clamp(0.0, style::MAX_DIST);
                f.color = rgb(&mut b)?;
                f.blend = mode(&mut b)?;
                f.on = b.u8()? != 0;
                if b.u8()? != 0 {
                    e.light |= 1 << k;
                }
                f.opacity = b.u8()? as f32 / 255.0;
            }
        }
    }
    e.style = Some(s).filter(|s| s.any());
    Some(())
}

/// Takes in one tagged block of a layer record when it holds effects. The newest format
/// wins, whatever order the blocks come in.
pub fn take_block(key: &[u8; 4], d: &[u8], best: &mut u8, e: &mut Extras) {
    let rank = match key {
        b"lrFX" => 1,
        b"lmfx" => 2,
        b"lfx2" => 3,
        _ => return,
    };
    if rank <= *best {
        return;
    }
    let mut new = Extras::default();
    let ok = if rank == 1 { read_old(d, &mut new) } else { read_descriptor(d, &mut new) };
    if ok.is_none() {
        if *best > 0 {
            return;
        }
        new = Extras { lost: vec!["layer styles fude could not read"], ..Default::default() };
    } else {
        *best = rank;
    }
    (e.style, e.light, e.lost) = (new.style, new.light, new.lost);
}

/// Turns effects that follow the document's light to its direction.
pub fn settle_light(layers: &mut [crate::io::LayerData], resources: &[u8]) {
    let angle = light_angle(resources).unwrap_or(120.0);
    for l in layers {
        let bits = std::mem::take(&mut l.extra.light);
        if let Some(s) = &mut l.extra.style {
            for k in (0..style::COUNT).filter(|k| bits & (1 << k) != 0) {
                s.fx[k].angle = angle;
            }
        }
    }
}

/// Image resource 1037: the global light angle.
fn light_angle(res: &[u8]) -> Option<f32> {
    let mut r = R(res);
    loop {
        if r.take(4)? != b"8BIM" {
            return None;
        }
        let id = r.u16()?;
        let n = r.u8()? as usize;
        r.take(n + (n + 1) % 2)?;
        let len = r.u32()? as usize;
        let d = r.take(len)?;
        if id == 1037 {
            return Some((R(d).u32()? as i32 as f32).clamp(-360.0, 360.0));
        }
        r.take((len % 2).min(r.0.len()))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Style {
        let mut s = Style::default();
        for (k, f) in s.fx.iter_mut().enumerate() {
            f.on = true;
            f.blend = k as u32 * 5;
            f.color = [k as f32 * 51.0 / 255.0, 0.2, 1.0];
            f.opacity = 0.5;
        }
        s.fx[style::SHADOW].dist = 17.0;
        s.fx[style::SHADOW].spread = 0.25;
        s.fx[style::STROKE].pos = style::CENTER;
        s.fx[style::STROKE].size = 9.0;
        s
    }

    #[test]
    fn a_style_survives_the_photoshop_block() {
        let s = full();
        let b = block(Some(&s));
        assert_eq!(&b[..8], b"8BIMlfx2");
        assert_eq!(b.len() % 4, 0);
        let mut e = Extras::default();
        let mut best = 0;
        take_block(b"lfx2", &b[12..], &mut best, &mut e);
        assert_eq!((e.style.as_ref(), e.lost.len(), best), (Some(&s), 0, 3));
        // The older block does not replace the newer one.
        take_block(b"lrFX", &[0, 0, 0, 0], &mut best, &mut e);
        assert_eq!(e.style, Some(s));
        assert!(block(None).is_empty() && block(Some(&Style::default())).is_empty());
    }

    #[test]
    fn every_blend_mode_has_its_own_name() {
        for m in 0..MODES.len() as u32 {
            let mut s = Style::default();
            s.fx[style::OVERLAY].on = true;
            s.fx[style::OVERLAY].blend = m;
            let mut e = Extras::default();
            take_block(b"lfx2", &block(Some(&s))[12..], &mut 0, &mut e);
            assert_eq!(e.style.map(|s| s.fx[style::OVERLAY].blend), Some(m));
        }
    }

    #[test]
    fn broken_blocks_never_panic() {
        let b = block(Some(&full()));
        for n in 0..b.len() - 12 {
            let mut e = Extras::default();
            take_block(b"lfx2", &b[12..12 + n], &mut 0, &mut e);
        }
        let mut e = Extras::default();
        take_block(b"lfx2", &b[12..200], &mut 0, &mut e);
        assert!(e.style.is_none() && !e.lost.is_empty());
    }

    #[test]
    fn the_old_block_is_read_and_follows_the_light() {
        let mut d = vec![0, 0, 0, 1];
        d.extend_from_slice(b"8BIMdsdw");
        d.extend_from_slice(&51u32.to_be_bytes());
        d.extend_from_slice(&2u32.to_be_bytes());
        for v in [8u32, 25, 30, 12] {
            d.extend_from_slice(&(v << 16).to_be_bytes());
        }
        d.extend_from_slice(&[0, 0, 0xff, 0xff, 0, 0, 0, 0, 0, 0]);
        d.extend_from_slice(b"8BIMmul ");
        d.extend_from_slice(&[1, 1, 128]);
        d.extend_from_slice(&[0; 10]);
        let mut e = Extras::default();
        take_block(b"lrFX", &d, &mut 0, &mut e);
        let f = e.style.as_ref().unwrap().fx[style::SHADOW];
        assert_eq!((f.on, f.blend, f.size, f.spread, f.angle, f.dist, f.color), (true, 1, 8.0, 0.25, 30.0, 12.0, [1.0, 0.0, 0.0]));
        assert_eq!(e.light, 1);
        let mut res = b"8BIM\x04\x0d\0\0\0\0\0\x04".to_vec();
        res.extend_from_slice(&135u32.to_be_bytes());
        assert_eq!(light_angle(&res), Some(135.0));
        assert_eq!(light_angle(b"8BIM\x04"), None);
    }
}
