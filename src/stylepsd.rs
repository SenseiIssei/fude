//! Layer styles in Photoshop files: "lfx2" (a descriptor, Photoshop 6 and later) and
//! "lmfx" (several effects of a kind) are read and written, the old "lrFX" is read. What
//! fude does not have is named, so the user knows what is missing.

use crate::descriptor::{color, color_of, Val, R, W};
use crate::extras::Extras;
use crate::fill::{Fill, Pattern, Tile};
use crate::style::{self, Fx, Style};
use crate::stylemore::{self as more, Bevel, Item, More, Paint};

/// Blend mode names in descriptors, by fude's blend index.
const MODES: [&str; 27] = [
    "Nrml", "Mltp", "Scrn", "Ovrl", "Drkn", "Lghn", "CDdg", "CBrn", "HrdL", "SftL", "Dfrn", "Xclu", "linearDodge", "blendSubtraction",
    "H   ", "Strt", "Clr ", "Lmns", "linearBurn", "linearLight", "vividLight", "pinLight", "hardMix", "blendDivide", "darkerColor", "lighterColor", "Dslv",
];
/// By kind of effect, and the names of the lists in "lmfx".
const KEYS: [&str; 10] = ["DrSh", "OrGl", "SoFi", "IrGl", "IrSh", "FrFX", "ChFX", "GrFl", "patternFill", "ebbl"];
const LISTS: [&str; 10] = ["dropShadowMulti", "", "solidFillMulti", "", "innerShadowMulti", "frameFXMulti", "", "gradientFillMulti", "", ""];
const BEVELS: [&str; 4] = ["OtrB", "InrB", "Embs", "PlEb"];
/// Patterns drawn by fude have this many texels per pixel; in a file they are pictures.
const DRAWN: f32 = 4.0;
const STROKE_POS: [&str; 3] = ["OutF", "InsF", "CtrF"];

// ---------- writing ----------

fn mode_name(m: u32) -> &'static str {
    MODES[crate::canvas::standin(m, 1.0).0 as usize]
}

/// How many items `write_paint` writes.
fn paint_items(p: &Paint) -> u32 {
    if matches!(p.fill, Fill::Gradient(_)) { 7 } else { 5 }
}

fn write_paint(w: &mut W, p: &Paint) {
    match &p.fill {
        Fill::Gradient(g) => {
            crate::fillpsd::write_stops(w, g);
            w.unit("Angl", b"#Ang", g.angle);
            crate::fillpsd::write_shape(w, g);
            w.flag("Rvrs", g.reverse);
            w.unit("Scl ", b"#Prc", g.scale * 100.0);
            w.flag("Algn", p.align);
            crate::fillpsd::write_offset(w, g);
        }
        Fill::Pattern(t) => {
            w.item("Ptrn", b"Objc");
            w.head("Ptrn", 2);
            w.text("Nm  ", crate::patt::name(t));
            w.text("Idnt", &crate::patt::id(t));
            let drawn = matches!(t.tile, Tile::Drawn(k) if (k as usize) < crate::fill::PAPERS);
            w.unit("Scl ", b"#Prc", t.scale * if drawn { 100.0 / DRAWN } else { 100.0 });
            w.unit("Angl", b"#Ang", t.angle);
            w.flag("Algn", p.align);
            w.item("phase", b"Objc");
            w.head("Pnt ", 2);
            w.number("Hrzn", t.offset[0] as f64);
            w.number("Vrtc", t.offset[1] as f64);
        }
        Fill::Color(_) => {}
    }
}

/// One effect as an object without its key, for the item of its kind or a list.
fn write_fx(w: &mut W, it: &Item) {
    let (k, f) = (it.kind, it.fx);
    let mode = mode_name(f.blend);
    let common = |w: &mut W| {
        w.flag("enab", f.on);
        w.choice("Md  ", "BlnM", mode);
    };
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
        more::SATIN => {
            w.head(KEYS[k], 10);
            common(w);
            w.color(f.color);
            w.flag("AntA", false);
            w.flag("Invr", f.pos == 1);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            w.unit("lagl", b"#Ang", f.angle);
            w.unit("Dstn", b"#Pxl", f.dist);
            w.unit("blur", b"#Pxl", f.size);
            w.contour_as("MpgS");
        }
        more::GRADIENT | more::PATTERN => {
            let Some(p) = it.paint else { return w.head(KEYS[k], 0) };
            w.head(KEYS[k], 3 + paint_items(p));
            common(w);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            write_paint(w, p);
        }
        more::BEVEL => {
            let b = it.bevel.copied().unwrap_or_default();
            w.head(KEYS[k], 21);
            w.flag("enab", f.on);
            w.choice("hglM", "BlnM", mode);
            w.color_as("hglC", f.color);
            w.unit("hglO", b"#Prc", f.opacity * 100.0);
            w.choice("sdwM", "BlnM", mode_name(b.dark_blend));
            w.color_as("sdwC", b.dark);
            w.unit("sdwO", b"#Prc", b.dark_opacity * 100.0);
            w.choice("bvlT", "bvlT", if b.hard { "PrBL" } else { "SfBL" });
            w.choice("bvlS", "BESl", BEVELS[b.kind.min(3) as usize]);
            w.flag("uglg", false);
            w.unit("lagl", b"#Ang", f.angle);
            w.unit("Lald", b"#Ang", b.altitude);
            w.unit("srgR", b"#Prc", b.depth * 100.0);
            w.unit("blur", b"#Pxl", f.size);
            w.choice("bvlD", "BESs", if b.down { "Out " } else { "In  " });
            w.contour();
            w.flag("antialiasGloss", false);
            w.unit("Sftn", b"#Pxl", b.soften);
            w.flag("useShape", false);
            w.flag("useTexture", false);
            w.contour_as("MpgS");
        }
        _ => {
            w.head(KEYS[k], if let Some(p) = it.paint { 6 + paint_items(p) } else { 7 });
            w.flag("enab", f.on);
            w.choice("Styl", "FStl", STROKE_POS[f.pos.min(2) as usize]);
            w.choice("PntT", "FrFl", match it.paint.map(|p| &p.fill) {
                Some(Fill::Gradient(_)) => "GrFl",
                Some(Fill::Pattern(_)) => "Ptrn",
                _ => "SClr",
            });
            w.choice("Md  ", "BlnM", mode);
            w.unit("Opct", b"#Prc", f.opacity * 100.0);
            w.unit("Sz  ", b"#Pxl", f.size);
            match it.paint {
                Some(p) => write_paint(w, p),
                None => w.color(f.color),
            }
        }
    }
}

/// The effects of kind `k` that are on, the one on top first.
fn of_kind(s: &Style, k: usize) -> Vec<Item<'_>> {
    let mut v: Vec<Item> = s.items().filter(|i| i.kind == k && i.fx.on).collect();
    v.reverse();
    v
}

fn effects(s: &Style, lists: bool) -> W {
    let mut w = W::default();
    w.u32(0);
    w.u32(16);
    let kinds: Vec<(usize, Vec<Item>)> = (0..KEYS.len()).map(|k| (k, of_kind(s, k))).filter(|k| !k.1.is_empty()).collect();
    w.head("null", 2 + kinds.len() as u32);
    w.unit("Scl ", b"#Prc", 100.0);
    w.flag("masterFXSwitch", s.on);
    for (k, v) in kinds {
        if lists && !LISTS[k].is_empty() {
            w.item(LISTS[k], b"VlLs");
            w.u32(v.len() as u32);
            for it in &v {
                w.0.extend_from_slice(b"Objc");
                write_fx(&mut w, it);
            }
        } else {
            w.item(KEYS[k], b"Objc");
            write_fx(&mut w, &v[0]);
        }
    }
    w
}

/// The tagged blocks for a layer record; empty for a layer without a style. Several
/// effects of a kind need a newer block, older programs find the topmost ones.
pub fn block(style: Option<&Style>) -> Vec<u8> {
    let Some(s) = style.filter(|s| s.any()) else { return Vec::new() };
    let mut out = effects(s, false).block(b"lfx2");
    if (0..KEYS.len()).any(|k| of_kind(s, k).len() > 1) {
        out.extend(effects(s, true).block(b"lmfx"));
    }
    out
}

// ---------- reading ----------

fn mode_of(v: &Val, key: &str) -> u32 {
    v.choice(key).and_then(|m| MODES.iter().position(|x| *x == m)).unwrap_or(0) as u32
}

fn shown(v: &Val) -> bool {
    v.flag("enab").unwrap_or(true) && v.flag("present").unwrap_or(true)
}

fn part(v: &Val, key: &str) -> Option<f32> {
    v.num(key).map(|v| (v / 100.0).clamp(0.0, 1.0))
}

/// The gradient or pattern of an effect. A pattern has only its id until the pictures are
/// read (patt.rs).
fn read_paint(v: &Val) -> Option<Paint> {
    let align = v.flag("Algn").or(v.flag("Lnkd")).unwrap_or(true);
    if let Some(p) = v.get("Ptrn") {
        let at = |k: &str| v.get("phase").and_then(|p| p.num(k)).unwrap_or(0.0).clamp(-1e6, 1e6);
        let fill = Fill::Pattern(Pattern {
            tile: crate::patt::named(p.text("Idnt")?),
            fg: [0.0, 0.0, 0.0, 1.0],
            bg: [1.0; 4],
            scale: (v.num("Scl ").unwrap_or(100.0) / 100.0).clamp(0.01, 100.0),
            angle: v.num("Angl").unwrap_or(0.0).clamp(-360.0, 360.0),
            offset: [at("Hrzn"), at("Vrtc")],
        });
        return Some(Paint { fill, align });
    }
    // A gradient that follows the outline is something else.
    if v.choice("Type") == Some("shapeburst") {
        return None;
    }
    Some(Paint { fill: Fill::Gradient(crate::fillpsd::gradient(v)?), align })
}

/// A contour that is not the straight one.
fn bent(v: &Val, key: &str) -> bool {
    matches!(v.get(key).and_then(|c| c.get("Crv ")), Some(Val::List(l)) if l.len() > 2)
}

/// An effect of the kinds beyond the first six.
fn read_more(k: usize, v: &Val, e: &mut Extras) -> Option<More> {
    let mut m = More::new(k);
    m.fx.on = shown(v);
    m.fx.blend = mode_of(v, "Md  ");
    m.fx.opacity = part(v, "Opct").unwrap_or(1.0);
    let len = |key: &str, max: f32| v.num(key).unwrap_or(0.0).clamp(0.0, max);
    match k {
        more::SATIN => {
            m.fx.color = color(v)?;
            m.fx.angle = v.num("lagl").unwrap_or(0.0).clamp(-360.0, 360.0);
            m.fx.dist = len("Dstn", style::MAX_SIZE);
            m.fx.size = len("blur", style::MAX_SIZE);
            m.fx.pos = v.flag("Invr").unwrap_or(false) as u8;
        }
        more::BEVEL => {
            let kind = v.choice("bvlS").unwrap_or("InrB");
            let Some(kind) = BEVELS.iter().position(|b| *b == kind) else {
                if m.fx.on {
                    e.lost.push("stroke emboss");
                }
                return None;
            };
            m.fx.blend = mode_of(v, "hglM");
            m.fx.color = color_of(v, "hglC")?;
            m.fx.opacity = part(v, "hglO").unwrap_or(0.75);
            m.fx.angle = v.num("lagl").unwrap_or(120.0).clamp(-360.0, 360.0);
            m.fx.size = len("blur", style::MAX_SIZE);
            m.bevel = Some(Bevel {
                kind: kind as u8,
                hard: v.choice("bvlT").is_some_and(|t| t != "SfBL"),
                down: v.choice("bvlD") == Some("Out "),
                depth: (v.num("srgR").unwrap_or(100.0) / 100.0).clamp(0.0, 10.0),
                altitude: v.num("Lald").unwrap_or(30.0).clamp(0.0, 90.0),
                soften: len("Sftn", 16.0),
                dark: color_of(v, "sdwC")?,
                dark_blend: mode_of(v, "sdwM"),
                dark_opacity: part(v, "sdwO").unwrap_or(0.75),
            });
            if m.fx.on && (v.flag("useShape") == Some(true) || v.flag("useTexture") == Some(true)) {
                e.lost.push("contour and texture of a bevel");
            }
        }
        _ => m.paint = Some(Box::new(read_paint(v)?)),
    }
    if m.fx.on && bent(v, "MpgS") {
        e.lost.push("contours of layer effects");
    }
    Some(m)
}

fn read_fx(k: usize, v: &Val, base: Fx) -> Option<(Fx, Option<Paint>)> {
    let paint = if k == style::STROKE && v.choice("PntT").is_some_and(|t| t != "SClr") { Some(read_paint(v)?) } else { None };
    let mut f = Fx {
        on: shown(v),
        blend: mode_of(v, "Md  "),
        color: if paint.is_some() { base.color } else { color(v)? },
        opacity: (v.num("Opct").unwrap_or(100.0) / 100.0).clamp(0.0, 1.0),
        ..base
    };
    match k {
        style::OVERLAY => {}
        style::STROKE => {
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
    Some((f, paint))
}

fn read_descriptor(d: &[u8], e: &mut Extras) -> Option<()> {
    let mut r = R(d);
    r.u32()?;
    r.u32()?;
    let root = r.object(0)?;
    let mut s = Style { on: root.flag("masterFXSwitch").unwrap_or(true), ..Default::default() };
    for (k, name) in KEYS.iter().enumerate() {
        // "lmfx" holds a list for the kinds there can be several of, the one on top first.
        let list = match root.get(LISTS[k]) {
            Some(Val::List(v)) => v.as_slice(),
            _ => root.get(name).map(std::slice::from_ref).unwrap_or_default(),
        };
        let mut first = true;
        for v in list.iter().take(more::MAX_MORE) {
            if s.more.len() >= more::MAX_MORE {
                break;
            }
            let id = if k >= style::COUNT {
                read_more(k, v, e).map(|m| {
                    s.more.push(m);
                    style::COUNT + s.more.len() - 1
                })
            } else {
                read_fx(k, v, Style::default().fx[k]).map(|(fx, paint)| {
                    let paint = paint.map(Box::new);
                    if std::mem::take(&mut first) {
                        s.fx[k] = fx;
                        if k == style::STROKE {
                            s.paint = paint;
                        }
                        k
                    } else {
                        s.more.push(More { kind: k, fx, paint, bevel: None });
                        style::COUNT + s.more.len() - 1
                    }
                })
            };
            match id {
                Some(id) => {
                    if v.flag("uglg") == Some(true) {
                        e.light.push(id);
                    }
                    if k == style::INNER_GLOW && shown(v) && v.choice("glwS") == Some("SrcC") {
                        e.lost.push("inner glow from the center");
                    }
                }
                None if shown(v) && k != more::BEVEL => e.lost.push("gradient or pattern layer effects"),
                None => {}
            }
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
                    e.light.push(k);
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
        b"lfx2" => 2,
        b"lmfx" => 3,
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
    let angle = resource(resources, 1037).unwrap_or(120.0).clamp(-360.0, 360.0);
    let altitude = resource(resources, 1049).unwrap_or(30.0).clamp(0.0, 90.0);
    for l in layers {
        let ids = std::mem::take(&mut l.extra.light);
        if let Some(s) = &mut l.extra.style {
            for id in ids {
                if let Some(f) = s.fx.get_mut(id) {
                    f.angle = angle;
                } else if let Some(m) = s.more.get_mut(id - style::COUNT) {
                    m.fx.angle = angle;
                    if let Some(b) = &mut m.bevel {
                        b.altitude = altitude;
                    }
                }
            }
        }
    }
}

/// An image resource that holds one number: 1037 is the light's angle, 1049 its height.
fn resource(res: &[u8], want: u16) -> Option<f32> {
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
        if id == want {
            return Some(R(d).u32()? as i32 as f32);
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
        assert_eq!((e.style.as_ref(), e.lost.len(), best), (Some(&s), 0, 2));
        // The older block does not replace the newer one.
        take_block(b"lrFX", &[0, 0, 0, 0], &mut best, &mut e);
        assert_eq!(e.style, Some(s));
        assert!(block(None).is_empty() && block(Some(&Style::default())).is_empty());
    }

    /// Bevel, satin, overlays with a gradient or pattern, and several of a kind.
    #[test]
    fn the_other_effects_survive_too() {
        let mut s = full();
        s.paint = Some(Box::new(Paint::gradient([1.0, 0.0, 0.0], [0.0, 0.0, 1.0])));
        for k in [more::SATIN, more::GRADIENT, more::BEVEL, style::SHADOW, style::STROKE, more::GRADIENT] {
            s.more.push(More::new(k));
        }
        (s.more[0].fx.dist, s.more[0].fx.pos) = (20.0, 1);
        // A gradient takes the place of the stroke's colour, which is not kept.
        s.fx[style::STROKE].color = [0.0; 3];
        s.more[2].bevel = Some(Bevel { kind: more::PILLOW, hard: true, down: true, depth: 2.5, altitude: 45.0, soften: 3.0, dark: [0.2, 0.4, 0.6], dark_blend: 7, dark_opacity: 0.5 });
        let b = block(Some(&s));
        let n = u32::from_be_bytes(b[8..12].try_into().unwrap()) as usize;
        let (old, new) = b.split_at(12 + n);
        assert_eq!((&old[4..8], &new[4..8]), (&b"lfx2"[..], &b"lmfx"[..]));
        for blocks in [[old, new], [new, old]] {
            let mut e = Extras::default();
            let mut best = 0;
            for x in blocks {
                take_block(x[4..8].try_into().unwrap(), &x[12..], &mut best, &mut e);
            }
            assert!(e.lost.is_empty(), "{:?}", e.lost);
            let got = e.style.unwrap();
            let list = |s: &Style| s.items().map(|i| (i.kind, *i.fx, i.paint.cloned(), i.bevel.copied())).collect::<Vec<_>>();
            assert_eq!(list(&got), list(&s));
        }
        for n in 0..new.len() - 12 {
            take_block(b"lmfx", &new[12..12 + n], &mut 0, &mut Extras::default());
        }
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
        assert_eq!(e.light, [style::SHADOW]);
        let mut res = b"8BIM\x04\x0d\0\0\0\0\0\x04".to_vec();
        res.extend_from_slice(&135u32.to_be_bytes());
        assert_eq!((resource(&res, 1037), resource(&res, 1049)), (Some(135.0), None));
        assert_eq!(resource(b"8BIM\x04", 1037), None);
    }
}
