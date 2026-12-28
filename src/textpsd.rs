//! Text layers of Photoshop files: the text, its fonts, sizes and colours become a text
//! layer. The pixels in the file stay as they are until the text is changed.

use std::ops::Range;

use crate::descriptor::{R, Val};
use crate::fonts::{Family, Open};
use crate::text::{Look, Run, Text};

/// A value of the text engine's own notation.
#[derive(Debug, PartialEq)]
enum E {
    Dict(Vec<(String, E)>),
    List(Vec<E>),
    Text(String),
    Num(f32),
    Flag(bool),
    Other,
}

impl E {
    fn get(&self, path: &str) -> Option<&E> {
        path.split('/').try_fold(self, |e, k| match e {
            E::Dict(v) => v.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            E::List(v) => v.get(k.parse::<usize>().ok()?),
            _ => None,
        })
    }
    fn num(&self, path: &str) -> Option<f32> {
        if let Some(E::Num(v)) = self.get(path) { Some(*v) } else { None }
    }
    fn flag(&self, path: &str) -> bool {
        matches!(self.get(path), Some(E::Flag(true)))
    }
    fn list(&self, path: &str) -> &[E] {
        if let Some(E::List(v)) = self.get(path) { v } else { &[] }
    }
}

struct Engine<'a>(&'a [u8]);

impl Engine<'_> {
    fn gap(&mut self) {
        let n = self.0.iter().take_while(|c| c.is_ascii_whitespace() || **c == 0).count();
        self.0 = &self.0[n..];
    }

    fn word(&mut self) -> String {
        let n = self.0.iter().take_while(|c| !c.is_ascii_whitespace() && !b"/<>[]()".contains(c)).count();
        let (w, rest) = self.0.split_at(n);
        self.0 = rest;
        String::from_utf8_lossy(w).into_owned()
    }

    fn eat(&mut self, s: &[u8]) -> bool {
        let r = self.0.strip_prefix(s);
        self.0 = r.unwrap_or(self.0);
        r.is_some()
    }

    fn value(&mut self, depth: u8) -> Option<E> {
        if depth > 40 {
            return None;
        }
        self.gap();
        if self.eat(b"<<") {
            let mut v = Vec::new();
            loop {
                self.gap();
                if self.eat(b">>") {
                    return Some(E::Dict(v));
                }
                if !self.eat(b"/") {
                    return None;
                }
                let k = self.word();
                v.push((k, self.value(depth + 1)?));
            }
        }
        if self.eat(b"[") {
            let mut v = Vec::new();
            loop {
                self.gap();
                if self.eat(b"]") {
                    return Some(E::List(v));
                }
                v.push(self.value(depth + 1)?);
            }
        }
        if self.eat(b"(") {
            let mut b = Vec::new();
            loop {
                let (&c, rest) = self.0.split_first()?;
                self.0 = rest;
                match c {
                    b')' => break,
                    b'\\' => {
                        let (&c, rest) = self.0.split_first()?;
                        self.0 = rest;
                        b.push(c);
                    }
                    c => b.push(c),
                }
            }
            return Some(E::Text(match b.strip_prefix(b"\xfe\xff") {
                Some(u) => String::from_utf16_lossy(&u.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
                None => b.iter().map(|&c| c as char).collect(),
            }));
        }
        if self.eat(b"/") {
            self.word();
            return Some(E::Other);
        }
        let w = self.word();
        match w.as_str() {
            "" => None,
            "true" => Some(E::Flag(true)),
            "false" => Some(E::Flag(false)),
            w => Some(w.parse().ok().filter(|v: &f32| v.is_finite()).map_or(E::Other, E::Num)),
        }
    }
}

/// Only letters and digits, small.
fn bare(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Family and style behind a PostScript name such as "Arial-BoldMT". The longest family
/// name it begins with wins. A font that is not here keeps its name.
fn font(ps: &str, all: &[Family]) -> (String, String) {
    let key = bare(ps);
    let best = all.iter().filter_map(|f| {
        let n = bare(&f.name);
        (!n.is_empty() && key.starts_with(&n)).then_some((n.len(), f))
    }).max_by_key(|b| b.0);
    match best {
        Some((n, f)) => (f.name.clone(), f.face(&key[n..]).style.clone()),
        None => {
            let (a, b) = ps.split_once('-').unwrap_or((ps, "Regular"));
            (a.to_string(), b.to_string())
        }
    }
}

/// Bytes of `text` for every count of UTF-16 units in `runs`.
fn lengths(text: &str, runs: &[E]) -> Vec<Range<usize>> {
    let mut units = text.char_indices().flat_map(|(i, c)| std::iter::repeat_n(i, c.len_utf16()));
    let mut at = 0;
    let mut out = Vec::new();
    for r in runs {
        let n = if let E::Num(n) = r { (*n).clamp(0.0, 1e9) as usize } else { 0 };
        if n == 0 {
            out.push(at..at);
            continue;
        }
        // The next unit after the run says where it ends.
        let from = at;
        if n > 1 && units.nth(n - 2).is_none() {
            at = text.len();
        } else if units.next().is_none() {
            at = text.len();
        } else {
            at = units.clone().next().unwrap_or(text.len());
        }
        out.push(from..at);
    }
    out
}

/// The block "TySh". `Err` names what makes this text one that stays pixels.
pub fn read(d: &[u8], all: &dyn Fn() -> &'static [Family]) -> Result<Text, &'static str> {
    const ODD: &str = "text fude cannot read (kept as pixels)";
    let mut r = R(d);
    let mut head = || -> Option<([f32; 6], Val, Val)> {
        r.u16()?;
        let mut m = [0.0; 6];
        for v in &mut m {
            *v = r.f64()? as f32;
        }
        r.u16()?;
        r.u32()?;
        let t = r.object(0)?;
        r.u16()?;
        r.u32()?;
        Some((m, t, r.object(0)?))
    };
    let (m, t, warp) = head().ok_or(ODD)?;
    if !m.iter().all(|v| v.is_finite() && v.abs() < 1e6) || (m[0] * m[3] - m[1] * m[2]).abs() < 1e-9 {
        return Err(ODD);
    }
    if warp.choice("warpStyle").is_some_and(|s| s != "warpNone") {
        return Err("bent text (kept as pixels)");
    }
    let Some(Val::Raw(raw)) = t.get("EngineData") else { return Err(ODD) };
    let e = Engine(raw).value(0).ok_or(ODD)?;
    let Some(E::Text(text)) = e.get("EngineDict/Editor/Text") else { return Err(ODD) };
    // Lines end in CR there, and the last one always has one.
    let text = text.replace('\u{3}', "\r");
    let shape = e.get("EngineDict/Rendered/Shapes/Children/0");
    match shape.and_then(|s| s.num("ShapeType")) {
        Some(2.0) => return Err("text on a path (kept as pixels)"),
        _ => {}
    }
    let mut out = Text { m, vertical: t.choice("Ornt") == Some("Vrtc"), ..Default::default() };
    if let [E::Num(x), E::Num(y), E::Num(z), E::Num(w)] = shape.map_or(&[][..], |s| s.list("Cookie/Photoshop/BoxBounds"))
        && z > x
        && w > y
    {
        out.frame = Some([z - x, w - y]);
        let p = out.to_doc([*x, *y]);
        (out.m[4], out.m[5]) = (p[0], p[1]);
    }
    out.align = match e.num("EngineDict/ParagraphRun/RunArray/0/ParagraphSheet/Properties/Justification").unwrap_or(0.0) as u8 {
        1 => 2,
        2 => 1,
        3..=6 => 3,
        _ => 0,
    };
    let names = e.list("ResourceDict/FontSet");
    let base = e.get("ResourceDict/StyleSheetSet/0/StyleSheetData");
    let all = all();
    let mut fonts: Vec<Option<(String, String)>> = names.iter().map(|_| None).collect();
    let mut leading = None;
    let runs = e.list("EngineDict/StyleRun/RunArray");
    let mut v: Vec<Run> = Vec::new();
    for (r, range) in runs.iter().zip(lengths(&text, e.list("EngineDict/StyleRun/RunLengthArray"))) {
        let r = r.get("StyleSheet/StyleSheetData");
        let num = |k: &str| r.and_then(|r| r.num(k)).or(base.and_then(|b| b.num(k)));
        let flag = |k: &str| r.filter(|r| r.get(k).is_some()).or(base).is_some_and(|s| s.flag(k));
        let mut look = Look { size: num("FontSize").unwrap_or(12.0).clamp(0.1, 5000.0), ..Default::default() };
        let k = num("Font").unwrap_or(0.0) as usize;
        if let Some(slot) = fonts.get_mut(k)
            && let Some(E::Text(ps)) = names[k].get("Name")
        {
            let (a, b) = slot.get_or_insert_with(|| font(ps, all));
            (look.font, look.face) = (a.as_str().into(), b.as_str().into());
        }
        let ink = r.map_or(&[][..], |r| r.list("FillColor/Values"));
        let c = if ink.is_empty() { base.map_or(&[][..], |b| b.list("FillColor/Values")) } else { ink };
        if let [_, E::Num(r), E::Num(g), E::Num(b)] = c {
            look.color = [*r, *g, *b].map(|v| v.clamp(0.0, 1.0));
        }
        look.track = num("Tracking").unwrap_or(0.0).clamp(-1000.0, 10000.0);
        look.rise = num("BaselineShift").unwrap_or(0.0).clamp(-5000.0, 5000.0);
        (look.bold, look.slant, look.under, look.strike) = (flag("FauxBold"), flag("FauxItalic"), flag("Underline"), flag("Strikethrough"));
        if leading.is_none() {
            let auto = r.is_none_or(|r| r.get("AutoLeading").is_none_or(|a| *a == E::Flag(true)));
            leading = Some(if auto { 1.2 * look.size } else { num("Leading").unwrap_or(1.2 * look.size) });
        }
        if !range.is_empty() || v.is_empty() {
            v.push(Run { len: range.len(), look });
        }
    }
    if v.is_empty() {
        return Err(ODD);
    }
    let sum: usize = v.iter().map(|r| r.len).sum();
    if let Some(l) = v.last_mut() {
        l.len += text.len() - sum.min(text.len());
    }
    out.runs = v;
    // CR and LF are one byte each.
    out.text = text.replace('\r', "\n");
    if out.text.ends_with('\n') {
        let n = out.text.len();
        out.delete(n - 1..n);
    }
    if let Some(want) = leading.filter(|_| out.text.contains('\n') || out.frame.is_some()) {
        // What the font itself wants between two lines, to say it as a part of that.
        let probe = Text { text: "x\nx".into(), runs: vec![Run { len: 3, look: out.runs[0].look.clone() }], ..Default::default() };
        let l = probe.lay(&mut Open::default());
        if let [a, b] = &l.lines[..] {
            out.leading = (want / (b.at[1] - a.at[1]).max(0.01)).clamp(0.2, 5.0);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::W;

    /// A block the way Photoshop writes it.
    fn block(engine: &str, text: &str, warp: &str) -> Vec<u8> {
        let mut e = engine.as_bytes().to_vec();
        let at = engine.find('@').unwrap();
        let mut t = b"\xfe\xff".to_vec();
        for c in text.encode_utf16().flat_map(u16::to_be_bytes) {
            if b"()\\".contains(&c) {
                t.push(b'\\');
            }
            t.push(c);
        }
        e.splice(at..at + 1, t);
        let mut w = W::default();
        w.0.extend_from_slice(&[0, 1]);
        for v in [2.0f64, 0.0, 0.0, 2.0, 30.0, 40.0] {
            w.0.extend_from_slice(&v.to_be_bytes());
        }
        w.0.extend_from_slice(&[0, 50]);
        w.u32(16);
        w.head("TxLr", 3);
        w.text("Txt ", text);
        w.choice("Ornt", "Ornt", "Hrzn");
        w.item("EngineData", b"tdta");
        w.u32(e.len() as u32);
        w.0.extend_from_slice(&e);
        w.0.extend_from_slice(&[0, 1]);
        w.u32(16);
        w.head("warp", 1);
        w.choice("warpStyle", "warpStyle", warp);
        w.0
    }

    const ENGINE: &str = "\n\n<<\n/EngineDict <</Editor <</Text (@)>>
        /ParagraphRun <</RunArray [<</ParagraphSheet <</Properties <</Justification 2>>>>>>]>>
        /StyleRun <</RunArray [<</StyleSheet <</StyleSheetData <</Font 1 /FontSize 20.0 /AutoLeading false /Leading 40.0 /FillColor <</Type 1 /Values [1.0 1.0 0.0 .5]>>>>>>>> <</StyleSheet <</StyleSheetData <</Font 0 /FontSize 10.0 /Tracking 50 /Underline true>>>>>>] /RunLengthArray [3 4]>>
        /Rendered <</Shapes <</Children [<</ShapeType 1 /Cookie <</Photoshop <</BoxBounds [5.0 0.0 205.0 100.0]>>>>>>]>>>>>>
        /ResourceDict <</FontSet [<</Name (\\376\\377)>> <</Name (Arial-BoldMT)>>] /StyleSheetSet [<</StyleSheetData <</FontSize 12>>>>]>>>>";

    fn fonts() -> &'static [Family] {
        let face = |s: &str, weight| crate::fonts::Face { file: std::path::Path::new("a").into(), index: 0, instance: None, style: s.into(), weight, italic: false, width: 100 };
        let fam = |n: &str| Family { name: n.into(), local: String::new(), faces: vec![face("Regular", 400), face("Bold", 700)] };
        Box::leak(Box::new([fam("Arial"), fam("Arial Narrow")]))
    }

    #[test]
    fn reads_text_looks_and_frame() {
        // The second letter takes two units, the bracket is escaped.
        let t = read(&block(ENGINE, "a\u{1f600}b(\rd\r", "warpNone"), &fonts).unwrap();
        assert_eq!(t.text, "a\u{1f600}b(\nd");
        assert_eq!(t.runs.iter().map(|r| r.len).collect::<Vec<_>>(), [5, 4]);
        let (a, b) = (&t.runs[0].look, &t.runs[1].look);
        assert_eq!((&*a.font, &*a.face, a.size, a.color), ("Arial", "Bold", 20.0, [1.0, 0.0, 0.5]));
        assert_eq!((b.size, b.track, b.under), (10.0, 50.0, true));
        assert_eq!((t.align, t.frame, t.m), (1, Some([200.0, 100.0]), [2.0, 0.0, 0.0, 2.0, 40.0, 40.0]));
        assert!((0.2..=5.0).contains(&t.leading) && t.leading != 1.0);
        assert!(read(&block(ENGINE, "abcdefg", "warpArc"), &fonts).unwrap_err().contains("bent"));
    }

    #[test]
    fn a_layer_record_gets_its_text() {
        let (mut e, mut rank) = (crate::extras::Extras::default(), 0);
        e.take_psd(b"TySh", &block(ENGINE, "abcdefg", "warpNone"), &mut rank);
        assert!(matches!(&e.settled().source, Some(crate::source::Source::Text(t)) if t.text == "abcdefg"));
        let mut e = crate::extras::Extras::default();
        e.take_psd(b"TySh", &block(ENGINE, "abcdefg", "warpFlag"), &mut rank);
        assert!(e.source.is_none() && e.lost.len() == 1);
    }

    #[test]
    fn damaged_blocks_do_not_crash() {
        let b = block(ENGINE, "a\u{1f600}b(\rd\r", "warpNone");
        for k in 0..b.len() {
            let _ = read(&b[..k], &fonts);
            let mut c = b.clone();
            c[k] ^= 0x15;
            if let Ok(t) = read(&c, &fonts) {
                assert_eq!(t.runs.iter().map(|r| r.len).sum::<usize>(), t.text.len());
            }
        }
    }

    #[test]
    fn finds_fonts_by_their_postscript_name() {
        let f = fonts();
        assert_eq!(font("ArialNarrow-Bold", f), ("Arial Narrow".into(), "Bold".into()));
        assert_eq!(font("ArialMT", f), ("Arial".into(), "Regular".into()));
        assert_eq!(font("Nowhere-Light", f), ("Nowhere".into(), "Light".into()));
    }
}
