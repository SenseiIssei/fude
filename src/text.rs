//! Text that stays text: what is written, how every part of it looks, and where it goes.
//! Setting it gives places for glyphs and for the caret; the glyphs' outlines are drawn
//! like shapes (vector.rs). Letters are chosen and placed by the shaper of the interface.

use std::ops::Range;
use std::sync::Arc;

use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use harfrust::{Buffer, Direction, Feature, Font, GlyphId, ShapeOptions, ShaperFont, Tag, shape};

use crate::balloon::Balloon;
use crate::canvas::IRect;
use crate::fonts::Open;
use crate::source::Bytes;
use crate::vector::{Anchor, Path, Vector, render_all};

pub type P = [f32; 2];

/// How a part of a text looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Family and style by name: the text finds its font again on any machine.
    pub font: Arc<str>,
    pub face: Arc<str>,
    /// Pixels per em.
    pub size: f32,
    pub color: [f32; 3],
    /// Extra room after every letter, in thousandths of an em.
    pub track: f32,
    /// The same after the last letter only: kerning set by hand.
    pub gap: f32,
    /// The pairs the font brings itself.
    pub kern: bool,
    /// Above the line, in pixels.
    pub rise: f32,
    /// Made from the plain style, for fonts that have no bold or italic.
    pub bold: bool,
    pub slant: bool,
    pub under: bool,
    pub strike: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { font: crate::fonts::DEFAULT.into(), face: "Regular".into(), size: 48.0, color: [0.0; 3], track: 0.0, gap: 0.0, kern: true, rise: 0.0, bold: false, slant: false, under: false, strike: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Bytes of the text it covers.
    pub len: usize,
    pub look: Look,
}

/// A path the text runs along, in the text's own coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub path: Path,
    /// Where the text begins, in parts of the length.
    pub start: f32,
    /// On the other side, from the other end.
    pub flip: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub text: String,
    /// One after the other they cover the whole text. Never empty.
    pub runs: Vec<Run>,
    /// 0 left (or top), 1 centre, 2 right, 3 justified.
    pub align: u8,
    /// Distance of the lines, 1 is what the font wants.
    pub leading: f32,
    /// Columns from right to left.
    pub vertical: bool,
    /// Lines break inside this box. Without one the text starts at a point.
    pub frame: Option<P>,
    /// From the text's coordinates to the document's: x' = ax + cy + e, y' = bx + dy + f.
    pub m: [f32; 6],
    /// Width and colour of an outline around the letters, behind them.
    pub edge: f32,
    pub edge_color: [f32; 3],
    pub track: Option<Track>,
    pub balloon: Option<Balloon>,
}

impl Default for Text {
    fn default() -> Self {
        Self { text: String::new(), runs: vec![Run { len: 0, look: Look::default() }], align: 0, leading: 1.0, vertical: false, frame: None, m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], edge: 0.0, edge_color: [1.0; 3], track: None, balloon: None }
    }
}

// ---------- changing it ----------

impl Text {
    /// The run that holds byte `at`, or the one that ends there with `before`.
    fn run_at(&self, at: usize, before: bool) -> usize {
        let mut end = 0;
        for (k, r) in self.runs.iter().enumerate() {
            end += r.len;
            if at < end || (before && at == end && r.len > 0) {
                return k;
            }
        }
        self.runs.len() - 1
    }

    /// How something typed at `at` looks: like what is before it.
    pub fn look_at(&self, at: usize) -> &Look {
        &self.runs[self.run_at(at, at > 0)].look
    }

    /// Makes a run begin at `at`, returns which.
    fn cut(&mut self, at: usize) -> usize {
        let mut end = 0;
        for k in 0..self.runs.len() {
            if at == end {
                return k;
            }
            end += self.runs[k].len;
            if at < end {
                let look = self.runs[k].look.clone();
                self.runs.insert(k + 1, Run { len: end - at, look });
                self.runs[k].len -= end - at;
                return k + 1;
            }
        }
        self.runs.len()
    }

    /// Joins runs that look the same.
    fn tidy(&mut self) {
        let keep = self.runs[0].look.clone();
        self.runs.retain(|r| r.len > 0);
        self.runs.dedup_by(|b, a| {
            let same = a.look == b.look;
            if same {
                a.len += b.len;
            }
            same
        });
        if self.runs.is_empty() {
            self.runs.push(Run { len: 0, look: keep });
        }
    }

    pub fn insert(&mut self, at: usize, s: &str, look: &Look) {
        let k = self.cut(at);
        self.runs.insert(k, Run { len: s.len(), look: look.clone() });
        self.text.insert_str(at, s);
        self.tidy();
    }

    pub fn delete(&mut self, r: Range<usize>) {
        let (a, b) = (self.cut(r.start), self.cut(r.end));
        // What is typed next looks like what was there.
        let look = self.runs[a.min(self.runs.len() - 1)].look.clone();
        self.runs.drain(a..b);
        self.text.replace_range(r, "");
        if self.runs.is_empty() {
            self.runs.push(Run { len: 0, look });
        }
        self.tidy();
    }

    /// Changes how a part looks.
    pub fn apply(&mut self, r: Range<usize>, f: &dyn Fn(&mut Look)) {
        if self.text.is_empty() {
            f(&mut self.runs[0].look);
        }
        let (a, b) = (self.cut(r.start), self.cut(r.end));
        self.runs[a..b.max(a)].iter_mut().for_each(|r| f(&mut r.look));
        self.tidy();
    }

    pub fn to_doc(&self, p: P) -> P {
        let m = &self.m;
        [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]]
    }

    pub fn to_text(&self, p: P) -> P {
        let m = &self.m;
        let det = m[0] * m[3] - m[1] * m[2];
        let det = if det.abs() < 1e-12 { 1e-12 } else { det };
        let (x, y) = (p[0] - m[4], p[1] - m[5]);
        [(m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det]
    }

    /// How many document pixels one pixel of the text is.
    pub fn scale(&self) -> f32 {
        (self.m[0] * self.m[3] - self.m[1] * self.m[2]).abs().sqrt()
    }

    /// Moves the text through `f` (which keeps straight lines straight and parallel).
    pub fn map(&mut self, f: &dyn Fn(P) -> P) {
        // Far apart, so that rounding makes no difference.
        const L: f32 = 1000.0;
        let (o, x, y) = (f(self.to_doc([0.0, 0.0])), f(self.to_doc([L, 0.0])), f(self.to_doc([0.0, L])));
        self.m = [(x[0] - o[0]) / L, (x[1] - o[1]) / L, (y[0] - o[0]) / L, (y[1] - o[1]) / L, o[0], o[1]];
    }

    /// Puts size and place into the numbers where only those differ, so that a scaled text
    /// says the size it is seen at.
    pub fn settle(&mut self) {
        let k = self.scale();
        let turned = self.m[1].abs() + self.m[2].abs() > 1e-4 * k || (self.m[0] - self.m[3]).abs() > 1e-4 * k || self.m[0] <= 0.0;
        if turned || (k - 1.0).abs() < 1e-5 || !(1e-3..1e3).contains(&k) {
            return;
        }
        for r in &mut self.runs {
            r.look.size *= k;
            r.look.rise *= k;
        }
        self.edge *= k;
        self.frame = self.frame.map(|f| f.map(|v| v * k));
        if let Some(t) = &mut self.track {
            t.path.pts.iter_mut().for_each(|a| [&mut a.p, &mut a.a, &mut a.b].into_iter().for_each(|p| *p = p.map(|v| v * k)));
        }
        if let Some(b) = &mut self.balloon {
            b.scale(k);
        }
        (self.m[0], self.m[1], self.m[2], self.m[3]) = (1.0, 0.0, 0.0, 1.0);
    }
}

// ---------- setting it ----------

/// A glyph where it goes, in the text's coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub font: usize,
    pub id: u32,
    /// Pixels per font unit.
    k: f32,
    pub at: P,
    /// Where its own "right" goes.
    dir: P,
    run: usize,
}

/// A letter's part of a line: the caret before it stands at `a`, after it at `b`.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub start: usize,
    pub end: usize,
    pub a: P,
    pub b: P,
    pub dir: P,
    run: usize,
}

#[derive(Clone, Debug)]
pub struct Line {
    /// Bytes of the text, without the line break.
    pub start: usize,
    pub end: usize,
    pub spots: Vec<Spot>,
    /// Where it begins (the caret of an empty line).
    pub at: P,
    pub dir: P,
    /// How far it reaches above and below its base line.
    pub up: f32,
    pub down: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Laid {
    pub glyphs: Vec<Glyph>,
    pub lines: Vec<Line>,
    /// A font that is not installed was asked for.
    pub missing: Option<Arc<str>>,
    /// Not everything fits the frame or the path.
    pub cut: bool,
}

pub fn above(dir: P) -> P {
    [dir[1], -dir[0]]
}

fn mix(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn go(p: P, d: P, k: f32) -> P {
    [p[0] + d[0] * k, p[1] + d[1] * k]
}

/// Letters as wide as they are high, which lines may break between.
fn wide(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x312F | 0x3190..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFF)
}

/// Stands upright in a column; everything else is turned.
fn upright(c: char) -> bool {
    wide(c) || matches!(c as u32, 0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F | 0x2014..=0x2015 | 0x2025..=0x2026 | 0x203B..=0x203C | 0x2047..=0x2049 | 0x2150..=0x218B | 0x2460..=0x27BF | 0x1F000..=0x1FAFF)
}

fn right_to_left(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFC)
}

/// Must not begin a line.
fn no_start(c: char) -> bool {
    "、。，．・：；？！゛゜ヽヾゝゞ々ー）］｝〕〉》」』】ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ!?,.:;)]}%…‥’”".contains(c)
}

/// Must not end a line.
fn no_end(c: char) -> bool {
    "（［｛〔〈《「『【([{‘“".contains(c)
}

fn breaks(a: char, b: char) -> bool {
    if a == ' ' || a == '\t' || a == '\u{3000}' {
        return true;
    }
    if no_start(b) || no_end(a) {
        return false;
    }
    wide(a) || wide(b) || (matches!(a, '-' | '\u{2013}' | '\u{2014}' | '/') && b.is_alphanumeric())
}

/// How a piece of text runs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// Along the line. In a column that is turned by a quarter.
    Along,
    /// Upright in a column.
    Down,
    /// A few signs side by side in one place of a column.
    Aside,
}

/// Text with one look, font and direction.
struct Item {
    range: Range<usize>,
    run: usize,
    font: usize,
    rtl: bool,
    way: Way,
}

/// What moves as one: usually a letter.
#[derive(Clone)]
struct Cluster {
    range: Range<usize>,
    glyphs: Range<usize>,
    adv: f32,
    run: usize,
    rtl: bool,
    first: char,
    last: char,
}

/// A glyph of a cluster, `x` along the line and `y` above it from where that begins.
struct Shaped {
    font: usize,
    id: u32,
    k: f32,
    x: f32,
    y: f32,
    turned: bool,
    run: usize,
}

struct Setter<'a> {
    t: &'a Text,
    fonts: &'a mut Open,
    /// The font of every run, and how high its lines are: above, below, between, per em.
    base: Vec<(usize, [f32; 3])>,
    shaped: Vec<Shaped>,
    buffer: Option<Buffer>,
}

fn line_box(f: &Font) -> [f32; 3] {
    let k = 1.0 / f.units_per_em().max(1) as f32;
    match f.metrics().h_line() {
        Some(l) => [l.ascender.to_f32() * k, -l.descender.to_f32() * k, l.line_gap.to_f32() * k],
        None => [0.8, 0.2, 0.0],
    }
}

impl Setter<'_> {
    fn items(&mut self, para: Range<usize>) -> Vec<Item> {
        let mut out: Vec<Item> = Vec::new();
        let mut run = self.t.run_at(para.start, false);
        let mut end = self.t.runs[..=run].iter().map(|r| r.len).sum::<usize>();
        let text = &self.t.text[para.clone()];
        let mut last = ' ';
        for (i, c) in text.char_indices() {
            let at = para.start + i;
            while at >= end && run + 1 < self.t.runs.len() {
                run += 1;
                end += self.t.runs[run].len;
            }
            let next = at + c.len_utf8();
            // Marks and joiners belong to the letter before them.
            let stuck = matches!(c as u32, 0x0300..=0x036F | 0x200C..=0x200D | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x1F3FB..=0x1F3FF) || last == '\u{200d}';
            last = c;
            if stuck {
                if let Some(o) = out.last_mut().filter(|o| o.run == run) {
                    o.range.end = next;
                    continue;
                }
            }
            let own = self.base[run].0;
            let has = |f: &Font| f.charmap().map_unicode(c as u32).is_some_and(|g| g.to_u32() != 0);
            let font = if c.is_whitespace() || c.is_control() || has(&self.fonts.fonts[own].1) { own } else { self.fonts.spare(c).unwrap_or(own) };
            let way = if !self.t.vertical || self.t.track.is_some() {
                Way::Along
            } else if upright(c) || c == '\u{3000}' {
                Way::Down
            } else if c.is_ascii_digit() || c == '!' || c == '?' {
                Way::Aside
            } else {
                Way::Along
            };
            let neutral = !c.is_alphanumeric() && !right_to_left(c);
            match out.last_mut() {
                Some(o) if o.run == run && o.font == font && o.way == way && (neutral || o.rtl == right_to_left(c)) && !(neutral && o.rtl && c == ' ') => o.range.end = next,
                _ => out.push(Item { range: at..next, run, font, rtl: right_to_left(c), way }),
            }
        }
        // Side by side only one or two digits, or marks like !?. More of them, or next to
        // letters, run on turned.
        for k in 0..out.len() {
            if out[k].way == Way::Aside {
                let s = &self.t.text[out[k].range.clone()];
                let one_kind = s.bytes().all(|b| b.is_ascii_digit()) || s.bytes().all(|b| !b.is_ascii_digit());
                let beside = |j: Option<usize>| j.and_then(|j| out.get(j)).is_some_and(|o| o.way == Way::Along && !self.t.text[o.range.clone()].trim().is_empty());
                if s.len() > 2 || !one_kind || beside(k.checked_sub(1)) || beside(Some(k + 1)) {
                    out[k].way = Way::Along;
                }
            }
        }
        out
    }

    /// Chooses and places the glyphs of one item, clusters in the order they are read.
    fn shape(&mut self, it: &Item, out: &mut Vec<Cluster>) {
        let look = &self.t.runs[it.run].look;
        let font = &self.fonts.fonts[it.font].1;
        let k = look.size / font.units_per_em().max(1) as f32;
        let text = &self.t.text[it.range.clone()];
        let mut b = self.buffer.take().unwrap_or_default();
        b.reset();
        for (i, c) in text.char_indices() {
            b.push(if c == '\t' { ' ' } else { c } as u32, i as u32);
        }
        b.guess_segment_properties();
        b.set_direction(match (it.way, it.rtl) {
            (Way::Down, _) => Direction::TopToBottom,
            (_, true) => Direction::RightToLeft,
            _ => Direction::LeftToRight,
        });
        let off = |t: &[u8; 4]| Feature::new(Tag::new(t), 0, ..);
        let mut feats = Vec::new();
        if !look.kern {
            feats.extend([off(b"kern"), off(b"vkrn")]);
        }
        if look.track != 0.0 {
            feats.extend([off(b"liga"), off(b"clig")]);
        }
        let ok = shape(&ShaperFont::new(font), &mut b, ShapeOptions::new().features(&feats)).is_ok();
        let from = out.len();
        if ok {
            let [up, down, _] = line_box(font);
            // A turned line has its middle on the middle of the column.
            let drop = if self.t.vertical && self.t.track.is_none() { (up - down) * 0.5 * look.size } else { 0.0 };
            let mut pen = 0.0;
            for (g, p) in b.glyph_infos().iter().zip(b.glyph_positions()) {
                let start = it.range.start + g.cluster as usize;
                let (x, y, adv) = if it.way == Way::Down { (-p.y_offset as f32 * k, p.x_offset as f32 * k, -p.y_advance as f32 * k) } else { (p.x_offset as f32 * k, p.y_offset as f32 * k - drop, p.x_advance as f32 * k) };
                let s = Shaped { font: it.font, id: g.glyph_id, k, x, y: y + look.rise, turned: it.way != Way::Along, run: it.run };
                match out.last_mut().filter(|c| out_from(from, c, start)) {
                    Some(c) => {
                        self.shaped.push(Shaped { x: s.x + c.adv, ..s });
                        c.glyphs.end += 1;
                        c.adv += adv;
                    }
                    None => {
                        let n = self.shaped.len();
                        self.shaped.push(s);
                        out.push(Cluster { range: start..start, glyphs: n..n + 1, adv, run: it.run, rtl: it.rtl, first: ' ', last: ' ' });
                    }
                }
                pen += adv;
            }
            if it.way == Way::Aside && out.len() > from {
                // All of it in one place, as high and as wide as a letter at most.
                let f = (look.size / pen.max(1e-3)).min(1.0);
                let first = out[from].glyphs.start;
                let mut x = 0.0;
                let cap = font.metrics().cap_height.map_or(0.7, |v| v.to_f32() / font.units_per_em().max(1) as f32) * look.size * f;
                for c in &out[from..] {
                    for s in &mut self.shaped[c.glyphs.clone()] {
                        let along = x + s.x;
                        (s.k, s.y, s.x) = (k * f, along * f - pen * f * 0.5 + look.rise, look.size * 0.5 + cap * 0.5);
                    }
                    x += c.adv;
                }
                out.truncate(from);
                out.push(Cluster { range: it.range.clone(), glyphs: first..self.shaped.len(), adv: look.size, run: it.run, rtl: false, first: ' ', last: ' ' });
            }
        }
        self.buffer = Some(b);
        // Clusters know where they start; they reach up to the next one.
        out[from..].sort_by_key(|c| c.range.start);
        let n = out.len();
        for i in from..n {
            let end = if i + 1 < n { out[i + 1].range.start } else { it.range.end };
            let c = &mut out[i];
            c.range.end = end;
            let s = &self.t.text[c.range.clone()];
            (c.first, c.last) = (s.chars().next().unwrap_or(' '), s.chars().next_back().unwrap_or(' '));
            if c.first == '\t' {
                c.adv *= 4.0;
            }
            c.adv += look.track * 0.001 * look.size;
        }
        // Kerning by hand: after the last letter of the run.
        if self.t.runs[..=it.run].iter().map(|r| r.len).sum::<usize>() == it.range.end {
            if let Some(c) = out[from..].last_mut() {
                c.adv += look.gap * 0.001 * look.size;
            }
        }
    }
}

fn out_from(_: usize, c: &Cluster, start: usize) -> bool {
    c.range.start == start
}

/// The order clusters are seen in, from left to right.
fn seen(c: &[Cluster], base: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..c.len()).collect();
    if !base && !c.iter().any(|c| c.rtl) {
        return order;
    }
    let low = base as u8;
    let strong = |c: &Cluster| if c.rtl { Some(1) } else { c.first.is_alphanumeric().then_some(low * 2) };
    let mut level: Vec<Option<u8>> = c.iter().map(strong).collect();
    let mut before = None;
    for (l, c) in level.iter_mut().zip(c) {
        // Numbers inside text from right to left keep their own order.
        if *l == Some(0) && c.first.is_numeric() && before == Some(1) {
            *l = Some(2);
        } else if l.is_some() {
            before = *l;
        }
    }
    let mut i = 0;
    while i < level.len() {
        if level[i].is_some() {
            i += 1;
            continue;
        }
        let end = (i..level.len()).find(|&j| level[j].is_some()).unwrap_or(level.len());
        let l = if i > 0 { level[i - 1] } else { None }.unwrap_or(low);
        let r = level.get(end).copied().flatten().unwrap_or(low);
        let between = if l > 0 && r > 0 { 1 } else { low };
        level[i..end].fill(Some(between));
        i = end;
    }
    let level: Vec<u8> = level.into_iter().map(|l| l.unwrap_or(low)).collect();
    for l in [2, 1] {
        let mut i = 0;
        while i < order.len() {
            if level[order[i]] < l {
                i += 1;
                continue;
            }
            let end = (i..order.len()).find(|&j| level[order[j]] < l).unwrap_or(order.len());
            order[i..end].reverse();
            i = end;
        }
    }
    order
}

/// A path to walk along: places and how far they are.
struct Way2 {
    p: Vec<(P, f32)>,
    closed: bool,
}

impl Way2 {
    fn new(t: &Track) -> Self {
        let mut path = t.path.clone();
        if t.flip {
            path.reverse();
        }
        let mut p: Vec<(P, f32)> = Vec::new();
        for q in path.flat(20.0) {
            let s = p.last().map_or(0.0, |l: &(P, f32)| l.1 + (q[0] - l.0[0]).hypot(q[1] - l.0[1]));
            if p.last().is_none_or(|l| s > l.1) {
                p.push((q, s));
            }
        }
        if p.len() < 2 {
            let o = p.first().map_or([0.0; 2], |p| p.0);
            p = vec![(o, 0.0), ([o[0] + 1.0, o[1]], 1.0)];
        }
        Self { p, closed: path.closed }
    }

    fn len(&self) -> f32 {
        self.p[self.p.len() - 1].1
    }

    /// The place `s` along, the direction there, and whether it is on the path at all.
    fn at(&self, s: f32) -> (P, P, bool) {
        let l = self.len();
        let (s, on) = if self.closed { (s.rem_euclid(l), true) } else { (s, (-0.01..=l + 0.01).contains(&s)) };
        let i = self.p.partition_point(|p| p.1 <= s).clamp(1, self.p.len() - 1);
        let ((a, x), (b, y)) = (self.p[i - 1], self.p[i]);
        let d = [(b[0] - a[0]) / (y - x), (b[1] - a[1]) / (y - x)];
        (go(a, d, s - x), d, on)
    }
}

/// Where on its path a text begins when it is taken to `p`, in parts of the length.
pub fn along(t: &Track, p: P) -> f32 {
    let w = Way2::new(t);
    let mut best = (f32::MAX, 0.0);
    for q in w.p.windows(2) {
        let ((a, x), (b, y)) = (q[0], q[1]);
        let d = [(b[0] - a[0]) / (y - x), (b[1] - a[1]) / (y - x)];
        let s = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]).clamp(0.0, y - x);
        let c = go(a, d, s);
        let far = (c[0] - p[0]).hypot(c[1] - p[1]);
        if far < best.0 {
            best = (far, x + s);
        }
    }
    best.1 / w.len()
}

impl Text {
    /// Sets the text: where every glyph and every place for the caret goes.
    pub fn lay(&self, fonts: &mut Open) -> Laid {
        let mut out = Laid::default();
        let mut base = Vec::with_capacity(self.runs.len());
        for r in &self.runs {
            let f = fonts.get(&r.look.font, &r.look.face).or_else(|| {
                out.missing.get_or_insert(r.look.font.clone());
                fonts.any()
            });
            // No font at all: nothing to draw.
            let Some(f) = f else { return out };
            base.push((f, line_box(&fonts.fonts[f].1)));
        }
        let mut s = Setter { t: self, fonts, base, shaped: Vec::new(), buffer: None };
        let column = self.vertical && self.track.is_none();
        let room = self.frame.filter(|_| self.track.is_none()).map(|f| if column { f[1] } else { f[0] });
        let dir = if column { [0.0, 1.0] } else { [1.0, 0.0] };
        // Lines as parts of the clusters: from, to, the bytes, the last of its paragraph.
        let mut clusters: Vec<Cluster> = Vec::new();
        let mut lines: Vec<(Range<usize>, Range<usize>, bool, bool)> = Vec::new();
        let mut start = 0;
        for para in self.text.split('\n') {
            let range = start..start + para.len();
            start = range.end + 1;
            let from = clusters.len();
            for it in s.items(range.clone()) {
                s.shape(&it, &mut clusters);
            }
            let rtl = para.chars().find(|c| c.is_alphabetic()).is_some_and(right_to_left);
            let n = clusters.len();
            let (mut a, mut bytes, mut len, mut good) = (from, range.start, 0.0, None);
            let mut i = from;
            while let Some(max) = room.filter(|_| i < n) {
                let c = &clusters[i];
                if len + c.adv - self.runs[c.run].look.track * 0.001 * self.runs[c.run].look.size > max + 0.01 && !c.first.is_whitespace() && i > a {
                    let end = good.filter(|&g| g > a).unwrap_or(i);
                    lines.push((a..end, bytes..clusters[end].range.start, false, rtl));
                    (a, bytes, len, good, i) = (end, clusters[end].range.start, 0.0, None, end);
                    continue;
                }
                len += c.adv;
                if i + 1 < n && breaks(c.last, clusters[i + 1].first) {
                    good = Some(i + 1);
                }
                i += 1;
            }
            lines.push((a..n, bytes..range.end, true, rtl));
        }
        let walk = self.track.as_ref().map(Way2::new);
        let mut across = 0.0;
        for (k, (cl, bytes, last, rtl)) in lines.into_iter().enumerate() {
            let cl = &clusters[cl];
            // The highest letters say how much room the line needs.
            let (mut up, mut down, mut pitch) = (0f32, 0f32, 0f32);
            let runs: Vec<usize> = if cl.is_empty() { vec![self.run_at(bytes.start, bytes.start > 0)] } else { cl.iter().map(|c| c.run).collect() };
            for r in runs {
                let ([a, d, g], size) = (s.base[r].1, self.runs[r].look.size);
                (up, down) = if column { (up.max(size * 0.5), down.max(size * 0.5)) } else { (up.max(a * size), down.max(d * size)) };
                pitch = pitch.max((a + d + g) * size);
            }
            across = match (k, self.frame.filter(|_| walk.is_none())) {
                (0, None) => 0.0,
                (0, Some(f)) if column => f[0] - pitch * 0.5,
                (0, Some(_)) => up,
                _ if column => across - pitch * self.leading,
                _ => across + pitch * self.leading,
            };
            let order = seen(cl, rtl);
            let tail = cl.iter().rev().take_while(|c| c.first.is_whitespace()).count();
            let inked = &cl[..cl.len() - tail];
            let track = |c: &Cluster| self.runs[c.run].look.track * 0.001 * self.runs[c.run].look.size;
            let len = inked.iter().map(|c| c.adv).sum::<f32>() - inked.last().map_or(0.0, track);
            let mut space = [0.0; 2];
            if let (3, Some(max), false) = (self.align, room, last) {
                let gaps = inked.iter().filter(|c| c.first.is_whitespace()).count();
                let rest = (max - len).max(0.0);
                if gaps > 0 {
                    space[0] = rest / gaps as f32;
                } else if inked.len() > 1 {
                    space[1] = rest / (inked.len() - 1) as f32;
                }
            }
            let whole = walk.as_ref().map(|w| w.len()).or(room);
            let mut x = match (self.align, whole) {
                (1, w) => (w.unwrap_or(0.0) - len) * 0.5,
                (2, w) => w.unwrap_or(0.0) - len,
                (3, Some(w)) if rtl && last => w - len,
                _ => 0.0,
            };
            if let (Some(t), Some(w)) = (&self.track, &walk) {
                x += t.start * w.len();
            }
            // Spaces at the end hang out where the line ends.
            if rtl {
                x -= cl[cl.len() - tail..].iter().map(|c| c.adv).sum::<f32>();
            }
            let hidden = walk.is_none() && self.frame.is_some_and(|f| if column { across - pitch * 0.5 < -0.5 } else { across + down > f[1] + 0.5 }) && k > 0;
            out.cut |= hidden && !cl.is_empty();
            let origin = |x: f32| if column { [across, x] } else { [x, across] };
            // Where something `x` along the line and in the middle of `half` to both sides is.
            let place = |x: f32, half: f32| match &walk {
                None => (go(origin(x), dir, half), dir, true),
                Some(w) => {
                    let (p, d, on) = w.at(x + half);
                    (go(p, above(d), -across), d, on)
                }
            };
            let (p0, d0, _) = place(x, 0.0);
            let mut line = Line { start: bytes.start, end: bytes.end, spots: Vec::with_capacity(cl.len()), at: p0, dir: d0, up, down };
            for i in order {
                let c = &cl[i];
                let adv = c.adv + if i < inked.len() { if c.first.is_whitespace() { space[0] } else if i + 1 < inked.len() { space[1] } else { 0.0 } } else { 0.0 };
                let half = c.adv * 0.5;
                let (mid, d, on) = place(x, half);
                out.cut |= !on && !c.first.is_whitespace();
                if on && !hidden {
                    for g in &s.shaped[c.glyphs.clone()] {
                        let at = go(go(mid, d, g.x - half), above(d), g.y);
                        out.glyphs.push(Glyph { font: g.font, id: g.id, k: g.k, at, dir: if g.turned { above(d) } else { d }, run: g.run });
                    }
                }
                let (l, r) = (go(mid, d, -half), go(mid, d, adv - half));
                // One glyph for several letters: the caret can still go between them.
                let s = &self.text[c.range.clone()];
                let parts: Vec<usize> = unicode_segmentation::UnicodeSegmentation::grapheme_indices(s, true).map(|g| g.0).chain([s.len()]).collect();
                let n = (parts.len() - 1).max(1) as f32;
                for (j, w) in parts.windows(2).enumerate() {
                    let (mut a, mut b) = (mix(l, r, j as f32 / n), mix(l, r, (j + 1) as f32 / n));
                    if c.rtl {
                        (a, b) = (mix(r, l, j as f32 / n), mix(r, l, (j + 1) as f32 / n));
                    }
                    line.spots.push(Spot { start: c.range.start + w[0], end: c.range.start + w[1], a, b, dir: d, run: c.run });
                }
                x += adv;
            }
            line.spots.sort_by_key(|s| s.start);
            out.lines.push(line);
        }
        out
    }
}

impl Laid {
    /// The line byte `at` is on. `early`: the end of a line, not the start of the next.
    pub fn line_of(&self, at: usize, early: bool) -> usize {
        let l = &self.lines;
        let k = l.partition_point(|l| l.start <= at).max(1) - 1;
        if early && k > 0 && l[k].start == at && l[k - 1].end == at { k - 1 } else { k.min(l.len().saturating_sub(1)) }
    }

    /// Where the caret stands: its foot on the base line, and the line's direction.
    pub fn caret(&self, at: usize, early: bool) -> Option<(P, P, usize)> {
        let k = self.line_of(at, early);
        let l = self.lines.get(k)?;
        let s = l.spots.iter().find(|s| s.start == at).map(|s| (s.a, s.dir));
        let e = || l.spots.iter().rev().find(|s| s.end <= at || (s.start < at && at < s.end)).map(|s| (s.b, s.dir));
        let (p, d) = s.or_else(e).unwrap_or((l.at, l.dir));
        Some((p, d, k))
    }

    /// The place for the caret nearest to a point, and whether it is a line's end that is
    /// also the start of the next one.
    pub fn nearest(&self, p: P) -> (usize, bool) {
        let mut best = (f32::MAX, 0, false);
        for (k, l) in self.lines.iter().enumerate() {
            let mut look = |q: P, d: P, at: usize| {
                let (x, y) = (p[0] - q[0], p[1] - q[1]);
                let (u, v) = (above(d), x * d[0] + y * d[1]);
                let h = x * u[0] + y * u[1];
                // The right line first, then the right place on it.
                let off = if h > l.up { h - l.up } else if h < -l.down { -l.down - h } else { 0.0 };
                let far = off * 8.0 + v.abs() + if off > 0.0 { 4.0 * l.up } else { 0.0 };
                if far < best.0 {
                    let early = at == l.end && self.lines.get(k + 1).is_some_and(|n| n.start == at);
                    best = (far, at, early);
                }
            };
            if l.spots.is_empty() {
                look(l.at, l.dir, l.start);
            }
            for s in &l.spots {
                look(s.a, s.dir, s.start);
                look(s.b, s.dir, s.end);
            }
        }
        (best.1, best.2)
    }

    /// The place on line `k` nearest to `p`, as in `nearest`.
    pub fn on_line(&self, k: usize, p: P) -> Option<(usize, bool)> {
        let l = self.lines.get(k)?;
        let far = |q: P, d: P| ((p[0] - q[0]) * d[0] + (p[1] - q[1]) * d[1]).abs();
        let ends = l.spots.iter().flat_map(|s| [(s.start, far(s.a, s.dir)), (s.end, far(s.b, s.dir))]);
        let at = ends.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(l.start, |e| e.0);
        Some((at, at == l.end && self.lines.get(k + 1).is_some_and(|n| n.start == at)))
    }

    /// The box around the lines, in the text's coordinates: corners.
    pub fn area(&self) -> Option<(P, P)> {
        let mut r: Option<(P, P)> = None;
        for l in &self.lines {
            let ends = l.spots.iter().flat_map(|s| [(s.a, s.dir), (s.b, s.dir)]).chain([(l.at, l.dir)]);
            for (p, d) in ends {
                for h in [l.up, -l.down] {
                    let q = go(p, above(d), h);
                    let (a, b) = r.get_or_insert((q, q));
                    (*a, *b) = ([a[0].min(q[0]), a[1].min(q[1])], [b[0].max(q[0]), b[1].max(q[1])]);
                }
            }
        }
        r
    }

    /// The boxes behind a selected part.
    pub fn marked(&self, r: &Range<usize>) -> Vec<[P; 4]> {
        let mut out = Vec::new();
        for l in &self.lines {
            let quad = |a: P, b: P, d: P| {
                let u = above(d);
                [go(a, u, l.up), go(b, u, l.up), go(b, u, -l.down), go(a, u, -l.down)]
            };
            for s in l.spots.iter().filter(|s| s.start < r.end && s.end > r.start) {
                out.push(quad(s.a, s.b, s.dir));
            }
            if r.start <= l.end && l.end < r.end {
                // The line break itself.
                let (p, d) = l.spots.last().map_or((l.at, l.dir), |s| (s.b, s.dir));
                out.push(quad(p, go(p, d, (l.up + l.down) * 0.2), d));
            }
        }
        out
    }
}

// ---------- drawing it ----------

/// Takes in a glyph's outline: places it and makes a path of it.
struct Pen {
    k: f32,
    at: P,
    dir: P,
    slant: f32,
    paths: Vec<Path>,
}

impl Pen {
    fn put(&self, x: f32, y: f32) -> P {
        let (x, y) = ((x + y * self.slant) * self.k, y * self.k);
        go(go(self.at, self.dir, x), above(self.dir), y)
    }
    fn end(&mut self) {
        if let Some(p) = self.paths.last_mut() {
            // The last point is the first one again.
            if p.pts.len() > 1 && p.pts[0].p == p.pts[p.pts.len() - 1].p {
                if let Some(l) = p.pts.pop() {
                    p.pts[0].a = l.a;
                }
            }
        }
        if self.paths.last().is_some_and(|p| p.pts.len() < 2) {
            self.paths.pop();
        }
    }
}

impl PathSink for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.end();
        self.paths.push(Path { pts: vec![Anchor::corner(self.put(x, y))], closed: true });
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.put(x, y);
        if let Some(l) = self.paths.last_mut() {
            l.pts.push(Anchor::corner(p));
        }
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (c, p) = (self.put(cx, cy), self.put(x, y));
        if let Some(l) = self.paths.last_mut() {
            let n = l.pts.len() - 1;
            l.pts[n].b = mix(l.pts[n].p, c, 2.0 / 3.0);
            l.pts.push(Anchor::curve(p, mix(p, c, 2.0 / 3.0), p));
        }
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (a, b, p) = (self.put(ax, ay), self.put(bx, by), self.put(x, y));
        if let Some(l) = self.paths.last_mut() {
            let n = l.pts.len() - 1;
            l.pts[n].b = a;
            l.pts.push(Anchor::curve(p, b, p));
        }
    }
    fn close(&mut self) {}
}

impl Text {
    /// The text as shapes on top of each other, in document pixels.
    pub fn shapes(&self, fonts: &mut Open, laid: &Laid) -> Vec<Vector> {
        let mut out: Vec<Vector> = Vec::new();
        if let (Some(b), Some((a, z))) = (&self.balloon, laid.area()) {
            out.extend(b.shapes(a, z, laid));
        }
        // One shape for every colour, letters drawn bold apart.
        let mut parts: Vec<(([f32; 3], u32), Vector)> = Vec::new();
        for g in &laid.glyphs {
            let look = &self.runs[g.run].look;
            let mut pen = Pen { k: g.k, at: g.at, dir: g.dir, slant: if look.slant { 0.21 } else { 0.0 }, paths: Vec::new() };
            if let Some(o) = fonts.fonts[g.font].1.outline_glyphs().get(GlyphId::new(g.id)) {
                let _ = o.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut pen);
            }
            pen.end();
            if pen.paths.is_empty() {
                continue;
            }
            let fat = if look.bold { look.size * 0.035 } else { 0.0 };
            let key = (look.color, fat.to_bits());
            let k = parts.iter().position(|p| p.0 == key).unwrap_or_else(|| {
                parts.push((key, Vector { fill_on: true, fill: look.color, line_on: fat > 0.0, line: look.color, width: fat, holes: true, wind: true, ..Default::default() }));
                parts.len() - 1
            });
            parts[k].1.paths.append(&mut pen.paths);
        }
        // Lines under and through the text, along every stretch that looks the same.
        for l in &laid.lines {
            let mut i = 0;
            while i < l.spots.len() {
                let s = l.spots[i];
                let look = &self.runs[s.run].look;
                let mut end = i + 1;
                while self.track.is_none() && end < l.spots.len() && l.spots[end].run == s.run && !(l.spots[end].a[0] - l.spots[end - 1].b[0]).abs().max((l.spots[end].a[1] - l.spots[end - 1].b[1]).abs()).gt(&0.01) {
                    end += 1;
                }
                let (a, b) = (s.a, l.spots[end - 1].b);
                i = end;
                if !look.under && !look.strike {
                    continue;
                }
                let f = fonts.get(&look.font, &look.face).or_else(|| fonts.any());
                let m = f.map(|f| (*fonts.fonts[f].1.style_metrics(), fonts.fonts[f].1.units_per_em().max(1) as f32));
                let column = self.vertical && self.track.is_none();
                for (on, d, y, h) in [(look.under, m.and_then(|m| Some((m.0.underline?, m.1))), -0.12, 0.06), (look.strike, m.and_then(|m| Some((m.0.strike_through?, m.1))), 0.28, 0.06)] {
                    if !on {
                        continue;
                    }
                    let (y, h) = d.map_or((y, h), |(d, u)| (d.position.to_f32() / u, (d.thickness.to_f32() / u).max(0.02)));
                    // Beside a column, on its right.
                    let y = if !column { y } else if y < 0.0 { 0.56 } else { h * 0.5 };
                    let (u, y, h) = (above(s.dir), y * look.size + look.rise, h * look.size);
                    let quad = [go(a, u, y), go(b, u, y), go(b, u, y - h), go(a, u, y - h)];
                    let key = (look.color, u32::MAX);
                    let k = parts.iter().position(|p| p.0 == key).unwrap_or_else(|| {
                        parts.push((key, Vector { fill_on: true, fill: look.color, line_on: false, ..Default::default() }));
                        parts.len() - 1
                    });
                    parts[k].1.paths.push(Path { pts: quad.map(Anchor::corner).to_vec(), closed: true });
                }
            }
        }
        if self.edge > 0.0 {
            for (_, p) in &parts {
                let w = if p.line_on { p.width } else { 0.0 };
                out.push(Vector { fill: self.edge_color, line: self.edge_color, line_on: true, width: self.edge * 2.0 + w, ..p.clone() });
            }
        }
        out.extend(parts.into_iter().map(|p| p.1));
        let k = self.scale();
        out.iter_mut().for_each(|v| v.map(&|p| self.to_doc(p), k));
        out
    }

    /// The pixels of the text inside `clip` (premultiplied) and where they go.
    pub fn render(&self, fonts: &mut Open, clip: IRect) -> Option<(IRect, Vec<u8>)> {
        let laid = self.lay(fonts);
        render_all(&self.shapes(fonts, &laid), clip)
    }

    /// The box the text needs in the document, without setting it exactly: from the lines
    /// and what goes around them.
    pub fn bounds(&self) -> IRect {
        let mut fonts = Open::default();
        let laid = self.lay(&mut fonts);
        self.shapes(&mut fonts, &laid).iter().fold(IRect::EMPTY, |r, v| r.union(&v.bounds()))
    }
}

// ---------- saving it ----------

fn put(out: &mut Vec<u8>, v: &[f32]) {
    v.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn get_str(b: &mut Bytes) -> Option<String> {
    let n = b.u32()? as usize;
    std::str::from_utf8(b.take(n)?).ok().map(str::to_string)
}

pub(crate) fn put_path(out: &mut Vec<u8>, p: &Path) {
    out.push(p.closed as u8);
    out.extend_from_slice(&(p.pts.len() as u32).to_le_bytes());
    p.pts.iter().for_each(|a| put(out, &[a.p[0], a.p[1], a.a[0], a.a[1], a.b[0], a.b[1]]));
}

pub(crate) fn get_path(b: &mut Bytes) -> Option<Path> {
    let closed = b.u8()? != 0;
    let mut pts = Vec::new();
    for _ in 0..b.u32()? {
        pts.push(Anchor::curve(b.point()?, b.point()?, b.point()?));
    }
    Some(Path { pts, closed })
}

impl Text {
    pub fn encode(&self, out: &mut Vec<u8>) {
        // The version of what follows: a later one can add to the end.
        out.push(1);
        put_str(out, &self.text);
        out.extend_from_slice(&(self.runs.len() as u32).to_le_bytes());
        for r in &self.runs {
            let l = &r.look;
            out.extend_from_slice(&(r.len as u32).to_le_bytes());
            put_str(out, &l.font);
            put_str(out, &l.face);
            put(out, &[l.size, l.color[0], l.color[1], l.color[2], l.track, l.gap, l.rise]);
            out.push(l.kern as u8 | (l.bold as u8) << 1 | (l.slant as u8) << 2 | (l.under as u8) << 3 | (l.strike as u8) << 4);
        }
        out.extend_from_slice(&[self.align, self.vertical as u8 | (self.frame.is_some() as u8) << 1 | (self.track.is_some() as u8) << 2 | (self.balloon.is_some() as u8) << 3]);
        put(out, &[self.leading]);
        put(out, &self.m);
        put(out, &[self.edge]);
        put(out, &self.edge_color);
        if let Some(f) = self.frame {
            put(out, &f);
        }
        if let Some(t) = &self.track {
            put(out, &[t.start]);
            out.push(t.flip as u8);
            put_path(out, &t.path);
        }
        if let Some(b) = &self.balloon {
            b.encode(out);
        }
    }

    pub(crate) fn decode(b: &mut Bytes) -> Option<Self> {
        if b.u8()? == 0 {
            return None;
        }
        let text = get_str(b)?;
        let color = |b: &mut Bytes| Some([b.f32()?, b.f32()?, b.f32()?].map(|v| v.clamp(0.0, 1.0)));
        let mut runs = Vec::new();
        let mut at = 0usize;
        for _ in 0..b.u32()? {
            let len = b.u32()? as usize;
            let (font, face) = (get_str(b)?.into(), get_str(b)?.into());
            let size = b.f32()?.clamp(0.1, 20000.0);
            let color = color(b)?;
            let (track, gap, rise) = (b.f32()?.clamp(-10000.0, 10000.0), b.f32()?.clamp(-10000.0, 10000.0), b.f32()?);
            let f = b.u8()?;
            runs.push(Run { len, look: Look { font, face, size, color, track, gap, rise, kern: f & 1 != 0, bold: f & 2 != 0, slant: f & 4 != 0, under: f & 8 != 0, strike: f & 16 != 0 } });
            at = at.checked_add(len)?;
            if !text.is_char_boundary(at) {
                return None;
            }
        }
        if at != text.len() || runs.is_empty() {
            return None;
        }
        let align = b.u8()?.min(3);
        let on = b.u8()?;
        let leading = b.f32()?.clamp(0.0, 100.0);
        let m = [b.f32()?, b.f32()?, b.f32()?, b.f32()?, b.f32()?, b.f32()?];
        let edge = b.f32()?.clamp(0.0, 10000.0);
        let edge_color = color(b)?;
        let frame = if on & 2 != 0 { Some(b.point()?.map(|v| v.max(1.0))) } else { None };
        let track = if on & 4 != 0 { Some(Track { start: b.f32()?, flip: b.u8()? != 0, path: get_path(b)? }) } else { None };
        let balloon = if on & 8 != 0 { Some(Balloon::decode(b)?) } else { None };
        Some(Self { text, runs, align, leading, vertical: on & 1 != 0, frame, m, edge, edge_color, track, balloon })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts;
    use crate::source::Source;

    const ALL: IRect = IRect { x0: -2000, y0: -2000, x1: 2000, y1: 2000 };

    fn text(s: &str) -> Text {
        let mut t = Text::default();
        t.insert(0, s, &Look { font: "Arial".into(), size: 40.0, ..Default::default() });
        t
    }

    fn there() -> bool {
        fonts::family("Arial").is_some()
    }

    fn ink(t: &Text) -> (IRect, f32) {
        t.render(&mut Open::default(), ALL).map_or((IRect::EMPTY, 0.0), |(r, px)| (r, px.chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum()))
    }

    #[test]
    fn letters_have_their_size_and_place() {
        if !there() {
            return;
        }
        let (r, a) = ink(&text("H"));
        // An H of Arial is 0.716 em high and stands on the line.
        assert!((r.h() as f32 - 0.716 * 40.0).abs() < 2.0 && r.y1 == 0, "{r:?}");
        assert!(a > 100.0);
        // An o has a hole, two letters over each other in one path have none.
        let (r, a) = ink(&text("O"));
        assert!(a < r.w() as f32 * r.h() as f32 * 0.6, "the O is not filled");
    }

    #[test]
    fn runs_change_and_join() {
        let mut t = text("Hello world");
        t.apply(6..11, &|l| l.size = 80.0);
        assert_eq!(t.runs.iter().map(|r| r.len).collect::<Vec<_>>(), [6, 5]);
        assert_eq!(t.look_at(6).size, 40.0, "typed text looks like what is before it");
        let look = t.look_at(8).clone();
        t.insert(8, "XY", &look);
        assert_eq!((t.text.as_str(), t.runs.len()), ("Hello woXYrld", 2));
        t.delete(3..9);
        assert_eq!((t.text.as_str(), t.runs[0].len, t.runs[1].len), ("HelYrld", 3, 4));
        t.apply(0..7, &|l| l.size = 40.0);
        assert_eq!(t.runs.len(), 1);
        t.delete(0..7);
        assert_eq!((t.runs.len(), t.runs[0].len, t.runs[0].look.size), (1, 0, 40.0));
    }

    #[test]
    fn frames_break_lines_and_align() {
        if !there() {
            return;
        }
        let mut t = text("The quick brown fox jumps over the lazy dog");
        t.frame = Some([300.0, 400.0]);
        let mut f = Open::default();
        let l = t.lay(&mut f);
        assert!(l.lines.len() >= 3 && !l.cut);
        assert!(l.lines.iter().flat_map(|l| &l.spots).all(|s| s.b[0] <= 300.0 || t.text[s.start..s.end].trim().is_empty()));
        assert!(l.lines.iter().skip(1).all(|l| t.text.as_bytes()[l.start - 1] == b' '), "only between words");
        t.align = 2;
        let l = t.lay(&mut f);
        for l in &l.lines {
            let ink = l.spots.iter().filter(|s| &t.text[s.start..s.end] != " ").map(|s| s.b[0]).fold(0.0, f32::max);
            assert!((ink - 300.0).abs() < 0.1, "{ink}");
        }
        t.align = 3;
        let j = t.lay(&mut f);
        let (last, rest) = j.lines.split_last().unwrap();
        assert!(rest.iter().all(|l| (l.spots.iter().filter(|s| &t.text[s.start..s.end] != " ").map(|s| s.b[0]).fold(0.0, f32::max) - 300.0).abs() < 0.1));
        assert!(last.spots.last().unwrap().b[0] < 299.0, "the last line is not stretched");
        // Too low: the rest is cut off, and says so.
        t.frame = Some([300.0, 60.0]);
        assert!(t.lay(&mut f).cut);
        // A word longer than the frame breaks inside.
        let mut w = text("Donaudampfschifffahrt");
        w.frame = Some([120.0, 900.0]);
        assert!(w.lay(&mut f).lines.len() > 2);
    }

    #[test]
    fn japanese_lines_and_columns() {
        if fonts::family("Yu Gothic").is_none() {
            return;
        }
        let mut t = Text::default();
        t.insert(0, "春はあけぼの。やうやう白くなりゆく。", &Look { font: "Yu Gothic".into(), size: 40.0, ..Default::default() });
        t.frame = Some([240.0, 900.0]);
        let mut f = Open::default();
        let l = t.lay(&mut f);
        // Six fit, but the full stop must not begin the next line.
        assert!(l.lines.iter().all(|l| !t.text[l.start..].starts_with('。')));
        (t.frame, t.vertical) = (None, true);
        let l = t.lay(&mut f);
        assert_eq!(l.lines.len(), 1);
        let s = &l.lines[0].spots;
        assert!((s[1].a[1] - s[0].a[1] - 40.0).abs() < 0.5 && s[1].a[0] == s[0].a[0], "one below the other: {:?} {:?}", s[0], s[1]);
        let (r, _) = t.render(&mut f, ALL).unwrap();
        assert!(r.h() > r.w() * 10 && (r.x0 + r.x1).abs() < 12, "{r:?}");
        // The full stop sits top right in its place: the font's own form for columns.
        let dot = Text { runs: vec![Run { len: 3, look: t.runs[0].look.clone() }], text: "。".into(), ..t.clone() };
        let (r, _) = dot.render(&mut f, ALL).unwrap();
        assert!(r.x0 >= 0 && r.y1 < 24, "{r:?}");
        // Two digits side by side, five turned.
        let mut n = t.clone();
        n.delete(0..n.text.len());
        let look = n.runs[0].look.clone();
        n.insert(0, "第12回", &look);
        assert_eq!(n.lay(&mut f).lines[0].spots.len(), 4);
        let l = n.lay(&mut f);
        let ends = l.lines[0].spots.last().unwrap().b[1];
        assert!((ends - 120.0).abs() < 1.0, "three places: {ends}");
    }

    #[test]
    fn right_to_left_is_seen_so() {
        if !there() {
            return;
        }
        let t = text("ab שלום 12 cd");
        let l = t.lay(&mut Open::default());
        let x = |s: &str| {
            let at = t.text.find(s).unwrap();
            l.lines[0].spots.iter().find(|p| p.start == at).unwrap().a[0]
        };
        assert!(x("a") < x("ם") && x("ם") < x("ש") && x("ש") < x("c"), "{} {} {} {}", x("a"), x("ם"), x("ש"), x("c"));
        assert!(x("1") < x("2"));
    }

    #[test]
    fn carets_are_found_again() {
        if !there() {
            return;
        }
        let mut t = text("first line\n\nthird office line");
        for frame in [None, Some([150.0, 900.0])] {
            t.frame = frame;
            let l = t.lay(&mut Open::default());
            for (at, _) in t.text.char_indices().chain([(t.text.len(), ' ')]) {
                let (p, d, k) = l.caret(at, false).unwrap();
                let up = go(p, above(d), l.lines[k].up * 0.3);
                let (got, early) = l.nearest(up);
                assert!(got == at, "{at} came back as {got} {early} at {p:?}");
            }
        }
    }

    #[test]
    fn follows_a_path() {
        if !there() {
            return;
        }
        let mut t = text("round and round");
        t.track = Some(Track { path: Path::ellipse([-200.0, -200.0], [200.0, 200.0]), start: 0.0, flip: false });
        let l = t.lay(&mut Open::default());
        assert!(!l.cut);
        for s in &l.lines[0].spots {
            let m = mix(s.a, s.b, 0.5);
            assert!((m[0].hypot(m[1]) - 200.0).abs() < 1.0, "{m:?}");
        }
        // On a short open line not everything fits.
        t.track = Some(Track { path: Path::line([0.0, 0.0], [100.0, 0.0]), start: 0.0, flip: false });
        assert!(t.lay(&mut Open::default()).cut);
    }

    #[test]
    fn missing_letters_and_fonts() {
        if !there() || fonts::family("Yu Gothic").is_none() {
            return;
        }
        let mut f = Open::default();
        let l = text("A筆").lay(&mut f);
        assert!(l.glyphs.len() == 2 && l.glyphs[0].font != l.glyphs[1].font && l.glyphs[1].id != 0);
        let mut t = text("A");
        t.apply(0..1, &|l| l.font = "No such font".into());
        let l = t.lay(&mut f);
        assert_eq!(l.missing.as_deref(), Some("No such font"));
        assert_eq!(l.glyphs.len(), 1);
    }

    #[test]
    fn moving_and_scaling_loses_nothing() {
        let mut t = text("Ab");
        t.map(&|p| [p[0] * 2.0 + 30.0, p[1] * 2.0 - 10.0]);
        assert_eq!(t.to_doc([0.0, 0.0]), [30.0, -10.0]);
        let p = t.to_text(t.to_doc([12.0, 34.0]));
        assert!((p[0] - 12.0).abs() < 1e-3 && (p[1] - 34.0).abs() < 1e-3);
        t.settle();
        assert_eq!((t.runs[0].look.size, t.m), (80.0, [1.0, 0.0, 0.0, 1.0, 30.0, -10.0]));
        t.map(&|p| [-p[1], p[0]]);
        let m = t.m;
        t.settle();
        assert_eq!(t.m, m, "turned text keeps its matrix");
    }

    #[test]
    fn saving_survives_damage() {
        let mut t = text("Grüße 世界\nzwei");
        t.apply(2..8, &|l| (l.size, l.color, l.under, l.track) = (12.5, [0.2, 0.4, 0.6], true, -20.0));
        (t.frame, t.align, t.vertical, t.edge) = (Some([200.0, 100.0]), 3, true, 2.5);
        t.track = Some(Track { path: Path::ellipse([0.0, 0.0], [50.0, 40.0]), start: 0.25, flip: true });
        t.balloon = Some(Balloon::default());
        let b = Source::Text(t.clone()).encode();
        assert_eq!(Source::decode(&b), Some(Source::Text(t)));
        for k in 0..b.len() {
            assert_eq!(Source::decode(&b[..k]), None, "{k}");
        }
        for k in 0..b.len() {
            let mut c = b.clone();
            c[k] ^= 0x55;
            if let Some(Source::Text(t)) = Source::decode(&c) {
                let _ = t.runs.len();
            }
        }
    }
}
