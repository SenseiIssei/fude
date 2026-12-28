//! Shapes from SVG files and to them: paths, basic shapes, groups, transforms, colours,
//! lines with dashes and ends. What has no counterpart here is named, not dropped silently.

use std::fmt::Write as _;
use std::path::Path as File;

use crate::app::App;
use crate::canvas::Op;
use crate::source::Source;
use crate::vector::{Anchor, Path, Vector};
use crate::zip::{Node, escape, parse_xml};

type P = [f32; 2];
type M = [f32; 6];

const ONE: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
/// Layers made of one file.
const MOST: usize = 500;
/// Largest file read, 32 MB.
const LARGEST: u64 = 32 << 20;

fn mul(a: &M, b: &M) -> M {
    [a[0] * b[0] + a[2] * b[1], a[1] * b[0] + a[3] * b[1], a[0] * b[2] + a[2] * b[3], a[1] * b[2] + a[3] * b[3], a[0] * b[4] + a[2] * b[5] + a[4], a[1] * b[4] + a[3] * b[5] + a[5]]
}

fn on(m: &M, p: P) -> P {
    [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]]
}

/// Numbers one after the other, however they are parted.
struct Nums<'a>(&'a str);

impl Nums<'_> {
    fn gap(&mut self) {
        self.0 = self.0.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
    }

    fn num(&mut self) -> Option<f32> {
        self.gap();
        let b = self.0.as_bytes();
        let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
        let (mut dot, mut digits) = (false, 0);
        while let Some(c) = b.get(i) {
            match c {
                b'0'..=b'9' => digits += 1,
                b'.' if !dot => dot = true,
                _ => break,
            }
            i += 1;
        }
        if digits == 0 {
            return None;
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            let s = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
            let n = b[s.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count();
            if n > 0 {
                i = s + n;
            }
        }
        let (now, rest) = self.0.split_at(i);
        self.0 = rest;
        now.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(-1e7, 1e7))
    }

    /// The flags of an arc need no gap after them.
    fn flag(&mut self) -> Option<bool> {
        self.gap();
        let f = self.0.strip_prefix(['0', '1'])?;
        let v = self.0.starts_with('1');
        self.0 = f;
        Some(v)
    }

    fn point(&mut self) -> Option<P> {
        Some([self.num()?, self.num()?])
    }
}

/// An arc from `a` to `b` as curves, the way the format describes it.
fn arc(p: &mut Path, a: P, r: P, turn: f32, large: bool, sweep: bool, b: P) {
    let (mut rx, mut ry) = (r[0].abs(), r[1].abs());
    if rx < 1e-6 || ry < 1e-6 || a == b {
        p.pts.push(Anchor::corner(b));
        return;
    }
    let (sn, cs) = turn.to_radians().sin_cos();
    let (dx, dy) = ((a[0] - b[0]) * 0.5, (a[1] - b[1]) * 0.5);
    let (x, y) = (cs * dx + sn * dy, cs * dy - sn * dx);
    let l = (x / rx).powi(2) + (y / ry).powi(2);
    if l > 1.0 {
        (rx, ry) = (rx * l.sqrt(), ry * l.sqrt());
    }
    let q = ((rx * ry).powi(2) / ((rx * y).powi(2) + (ry * x).powi(2)).max(1e-20) - 1.0).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx, cy) = (q * rx * y / ry, -q * ry * x / rx);
    let (mx, my) = (cs * cx - sn * cy + (a[0] + b[0]) * 0.5, sn * cx + cs * cy + (a[1] + b[1]) * 0.5);
    let t0 = ((y - cy) / ry).atan2((x - cx) / rx);
    let mut d = ((-y - cy) / ry).atan2((-x - cx) / rx) - t0;
    if sweep && d < 0.0 {
        d += std::f32::consts::TAU;
    } else if !sweep && d > 0.0 {
        d -= std::f32::consts::TAU;
    }
    let n = (d.abs() / std::f32::consts::FRAC_PI_2 - 1e-3).ceil().max(1.0) as usize;
    let step = d / n as f32;
    let k = 4.0 / 3.0 * (step * 0.25).tan();
    let at = |t: f32| {
        let (s, c) = t.sin_cos();
        let place = |u: f32, v: f32| [mx + cs * rx * u - sn * ry * v, my + sn * rx * u + cs * ry * v];
        (place(c, s), place(c - k * s, s + k * c), place(c + k * s, s - k * c))
    };
    for i in 0..n {
        let (_, out, _) = at(t0 + step * i as f32);
        let (q, _, back) = at(t0 + step * (i + 1) as f32);
        if let Some(l) = p.pts.last_mut() {
            l.b = out;
        }
        let q = if i + 1 == n { b } else { q };
        p.pts.push(Anchor::curve(q, back, q));
    }
}

/// Reads path data. Stops at the first mistake and keeps what came before, as browsers do.
pub fn path_data(d: &str) -> Vec<Path> {
    let mut out: Vec<Path> = Vec::new();
    let mut n = Nums(d);
    let (mut cmd, mut at, mut start) = (' ', [0.0f32; 2], [0.0f32; 2]);
    // The last handle, for the smooth commands: where, and of a cubic or a quadratic curve.
    let mut last: (P, char) = ([0.0; 2], ' ');
    loop {
        n.gap();
        let Some(c) = n.0.chars().next() else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            n.0 = &n.0[1..];
        } else if matches!(cmd, 'Z' | 'z' | ' ') {
            break;
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { at } else { [0.0; 2] };
        let to = |p: P| [p[0] + base[0], p[1] + base[1]];
        let up = cmd.to_ascii_uppercase();
        if up == 'Z' {
            if let Some(p) = out.last_mut() {
                // Back at the start by a line of its own: that point is the first one.
                if p.pts.len() > 1 && near(p.pts[0].p, p.pts[p.pts.len() - 1].p) {
                    if let Some(l) = p.pts.pop() {
                        p.pts[0].a = l.a;
                    }
                }
                p.closed = true;
            }
            (at, last) = (start, (start, ' '));
            continue;
        }
        if up == 'M' {
            let Some(p) = n.point() else { break };
            (at, start) = (to(p), to(p));
            out.push(Path { pts: vec![Anchor::corner(at)], closed: false });
            // More points after a move are lines.
            cmd = if rel { 'l' } else { 'L' };
            last = (at, ' ');
            continue;
        }
        if out.last().is_none_or(|p| p.closed) {
            if out.is_empty() {
                break;
            }
            out.push(Path { pts: vec![Anchor::corner(start)], closed: false });
        }
        let Some(p) = out.last_mut() else { break };
        let mirror = |kind: char| if last.1 == kind { [2.0 * at[0] - last.0[0], 2.0 * at[1] - last.0[1]] } else { at };
        let curve = |p: &mut Path, a: P, b: P, e: P| {
            if let Some(l) = p.pts.last_mut() {
                l.b = a;
            }
            p.pts.push(Anchor::curve(e, b, e));
        };
        let quad = |p: &mut Path, c: P, e: P| {
            let part = |q: P| [q[0] + (c[0] - q[0]) * 2.0 / 3.0, q[1] + (c[1] - q[1]) * 2.0 / 3.0];
            curve(p, part(at), part(e), e);
        };
        let next = match up {
            'L' => n.point().map(|q| {
                p.pts.push(Anchor::corner(to(q)));
                (to(q), (to(q), ' '))
            }),
            'H' => n.num().map(|x| {
                let q = [x + base[0], at[1]];
                p.pts.push(Anchor::corner(q));
                (q, (q, ' '))
            }),
            'V' => n.num().map(|y| {
                let q = [at[0], y + base[1]];
                p.pts.push(Anchor::corner(q));
                (q, (q, ' '))
            }),
            'C' => (|| Some((n.point()?, n.point()?, n.point()?)))().map(|(a, b, e)| {
                curve(p, to(a), to(b), to(e));
                (to(e), (to(b), 'C'))
            }),
            'S' => (|| Some((n.point()?, n.point()?)))().map(|(b, e)| {
                curve(p, mirror('C'), to(b), to(e));
                (to(e), (to(b), 'C'))
            }),
            'Q' => (|| Some((n.point()?, n.point()?)))().map(|(c, e)| {
                quad(p, to(c), to(e));
                (to(e), (to(c), 'Q'))
            }),
            'T' => n.point().map(|e| {
                let c = mirror('Q');
                quad(p, c, to(e));
                (to(e), (c, 'Q'))
            }),
            'A' => (|| Some((n.point()?, n.num()?, n.flag()?, n.flag()?, n.point()?)))().map(|(r, t, l, s, e)| {
                arc(p, at, r, t, l, s, to(e));
                (to(e), (to(e), ' '))
            }),
            _ => None,
        };
        match next {
            Some((q, l)) => (at, last) = (q, l),
            None => break,
        }
    }
    out.retain(|p| p.pts.len() > 1);
    out
}

fn near(a: P, b: P) -> bool {
    (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1e-4
}

fn transform(s: &str) -> M {
    let mut m = ONE;
    let mut rest = s;
    while let Some((name, r)) = rest.split_once('(') {
        let Some((args, r)) = r.split_once(')') else { break };
        rest = r;
        let mut n = Nums(args);
        let v: Vec<f32> = std::iter::from_fn(|| n.num()).take(6).collect();
        let g = |k: usize, or: f32| v.get(k).copied().unwrap_or(or);
        let t = match name.trim_matches(|c: char| c.is_whitespace() || c == ',') {
            "matrix" if v.len() == 6 => [v[0], v[1], v[2], v[3], v[4], v[5]],
            "translate" => [1.0, 0.0, 0.0, 1.0, g(0, 0.0), g(1, 0.0)],
            "scale" => [g(0, 1.0), 0.0, 0.0, g(1, g(0, 1.0)), 0.0, 0.0],
            "rotate" => {
                let (s, c) = g(0, 0.0).to_radians().sin_cos();
                let (x, y) = (g(1, 0.0), g(2, 0.0));
                [c, s, -s, c, x - c * x + s * y, y - s * x - c * y]
            }
            "skewX" => [1.0, 0.0, g(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, g(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => ONE,
        };
        m = mul(&m, &t);
    }
    m
}

const NAMES: [(&str, u32); 40] = [
    ("black", 0), ("white", 0xffffff), ("red", 0xff0000), ("lime", 0x00ff00), ("blue", 0x0000ff), ("yellow", 0xffff00), ("cyan", 0x00ffff), ("aqua", 0x00ffff), ("magenta", 0xff00ff), ("fuchsia", 0xff00ff),
    ("silver", 0xc0c0c0), ("gray", 0x808080), ("grey", 0x808080), ("maroon", 0x800000), ("olive", 0x808000), ("green", 0x008000), ("purple", 0x800080), ("teal", 0x008080), ("navy", 0x000080), ("orange", 0xffa500),
    ("pink", 0xffc0cb), ("brown", 0xa52a2a), ("gold", 0xffd700), ("beige", 0xf5f5dc), ("ivory", 0xfffff0), ("tan", 0xd2b48c), ("coral", 0xff7f50), ("salmon", 0xfa8072), ("crimson", 0xdc143c), ("indigo", 0x4b0082),
    ("violet", 0xee82ee), ("khaki", 0xf0e68c), ("lightgray", 0xd3d3d3), ("lightgrey", 0xd3d3d3), ("darkgray", 0xa9a9a9), ("darkgrey", 0xa9a9a9), ("steelblue", 0x4682b4), ("tomato", 0xff6347), ("skyblue", 0x87ceeb), ("darkred", 0x8b0000),
];

/// Colour and opacity. None for what is no plain colour.
fn color(s: &str) -> Option<([f32; 3], f32)> {
    let s = s.trim();
    let hex = |v: u32| [(v >> 16) & 255, (v >> 8) & 255, v & 255].map(|c| c as f32 / 255.0);
    if let Some(h) = s.strip_prefix('#') {
        let v = u32::from_str_radix(h, 16).ok()?;
        let wide = |k: u32| ((v >> k) & 15) as f32 / 15.0;
        return match h.len() {
            3 => Some(([wide(8), wide(4), wide(0)], 1.0)),
            4 => Some(([wide(12), wide(8), wide(4)], wide(0))),
            6 => Some((hex(v), 1.0)),
            8 => Some((hex(v >> 8), (v & 255) as f32 / 255.0)),
            _ => None,
        };
    }
    if let Some(a) = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb(")) {
        let v: Vec<f32> = a.trim_end_matches(')').split([',', ' ', '/']).filter(|t| !t.is_empty()).enumerate().filter_map(|(k, t)| {
            let pct = t.strip_suffix('%');
            let v: f32 = pct.unwrap_or(t).parse().ok()?;
            Some(if pct.is_some() { v / 100.0 } else if k < 3 { v / 255.0 } else { v }.clamp(0.0, 1.0))
        }).collect();
        return (v.len() >= 3).then(|| ([v[0], v[1], v[2]], v.get(3).copied().unwrap_or(1.0)));
    }
    NAMES.iter().find(|n| n.0.eq_ignore_ascii_case(s)).map(|n| (hex(n.1), 1.0))
}

/// What an element takes over from the ones around it.
#[derive(Clone)]
struct Style {
    fill: Option<([f32; 3], f32)>,
    line: Option<([f32; 3], f32)>,
    color: [f32; 3],
    width: f32,
    cap: u8,
    sharp: bool,
    dash: P,
    holes: bool,
    opacity: f32,
    hidden: bool,
}

/// One shape of a file, its place in it already worked in.
pub struct Item {
    pub name: String,
    pub v: Vector,
    pub opacity: f32,
}

struct Reader<'a> {
    out: Vec<Item>,
    left: Vec<&'static str>,
    /// Elements by their id, for `use`.
    ids: Vec<(&'a str, &'a Node)>,
    /// Rules of style sheets: selector and settings.
    rules: Vec<(String, String)>,
}

fn walk<'a>(n: &'a Node, out: &mut Vec<(&'a str, &'a Node)>) {
    if let Some(id) = n.attr("id") {
        out.push((id, n));
    }
    n.children.iter().for_each(|c| walk(c, out));
}

fn number(s: &str) -> Option<f32> {
    let mut n = Nums(s);
    let v = n.num()?;
    Some(v * match n.0.trim() {
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "mm" => 96.0 / 25.4,
        "cm" => 96.0 / 2.54,
        "in" => 96.0,
        _ => 1.0,
    })
}

impl<'a> Reader<'a> {
    fn miss(&mut self, what: &'static str) {
        if !self.left.contains(&what) {
            self.left.push(what);
        }
    }

    fn set(&mut self, s: &mut Style, k: &str, v: &str) {
        let v = v.trim().trim_end_matches("!important").trim();
        if v == "inherit" {
            return;
        }
        let num = |or: f32| if let Some(p) = v.strip_suffix('%') { p.trim().parse().map_or(or, |v: f32| v / 100.0) } else { number(v).unwrap_or(or) };
        match k {
            "fill" | "stroke" => {
                let c = if v == "none" || v == "transparent" {
                    None
                } else if v.eq_ignore_ascii_case("currentcolor") {
                    Some((s.color, 1.0))
                } else if let Some(r) = v.strip_prefix("url(") {
                    self.miss("gradients and patterns (their first colour is used)");
                    let id = r.split(')').next().unwrap_or("").trim_matches(['#', '"', '\'']);
                    let c = self.first_color(id, 0);
                    Some((c.unwrap_or([0.5; 3]), 1.0))
                } else {
                    let c = color(v);
                    if c.is_none() {
                        self.miss("some colour names (shown black)");
                    }
                    Some(c.unwrap_or(([0.0; 3], 1.0)))
                };
                if k == "fill" { s.fill = c } else { s.line = c }
            }
            "color" => s.color = color(v).map_or(s.color, |c| c.0),
            "fill-opacity" => s.fill = s.fill.map(|f| (f.0, num(1.0).clamp(0.0, 1.0))),
            "stroke-opacity" => s.line = s.line.map(|f| (f.0, num(1.0).clamp(0.0, 1.0))),
            "opacity" => s.opacity *= num(1.0).clamp(0.0, 1.0),
            "stroke-width" => s.width = num(1.0).max(0.0),
            "stroke-linecap" => s.cap = match v { "round" => 1, "square" => 3, _ => 2 },
            "stroke-linejoin" => s.sharp = v == "miter" || v.starts_with("miter-") || v == "arcs",
            "stroke-dasharray" => {
                let mut n = Nums(v);
                let d: Vec<f32> = std::iter::from_fn(|| n.num()).take(8).collect();
                if d.len() > 2 {
                    self.miss("dashes of more than two lengths");
                }
                s.dash = [d.first().copied().unwrap_or(0.0), d.get(1).or(d.first()).copied().unwrap_or(0.0)].map(|v| v.max(0.0));
            }
            "fill-rule" => s.holes = v == "evenodd",
            "display" => s.hidden |= v == "none",
            "visibility" => s.hidden = v == "hidden" || v == "collapse",
            "clip-path" if v != "none" => self.miss("clipping paths"),
            "mask" if v != "none" => self.miss("masks"),
            "filter" if v != "none" => self.miss("filters"),
            "mix-blend-mode" if v != "normal" => self.miss("blend modes"),
            "marker" | "marker-start" | "marker-end" | "marker-mid" if v != "none" => self.miss("markers"),
            _ => {}
        }
    }

    fn first_color(&self, id: &str, depth: u8) -> Option<[f32; 3]> {
        let n = self.ids.iter().find(|n| n.0 == id)?.1;
        let stop = n.children.iter().find(|c| c.name == "stop" || c.name.ends_with(":stop"));
        if let Some(s) = stop {
            let v = s.attr("stop-color").map(str::to_string).or_else(|| s.attr("style")?.split(';').find_map(|d| d.trim().strip_prefix("stop-color").map(|v| v.trim_start_matches([' ', ':']).to_string())))?;
            return color(&v).map(|c| c.0);
        }
        let next = n.attr("href").or(n.attr("xlink:href"))?.strip_prefix('#')?;
        (depth < 8).then(|| self.first_color(next, depth + 1)).flatten()
    }

    fn style(&mut self, n: &Node, old: &Style) -> Style {
        let mut s = old.clone();
        // Attributes are the weakest, then style sheets, then the element's own style.
        for (k, v) in &n.attrs {
            self.set(&mut s, k, v);
        }
        let class = n.attr("class").unwrap_or("");
        let id = n.attr("id").unwrap_or("");
        let hits: Vec<String> = self.rules.iter().filter(|(sel, _)| match sel.split_at_checked(1) {
            Some((".", c)) => class.split_whitespace().any(|k| k == c),
            Some(("#", i)) => i == id,
            _ => *sel == n.name || sel == "*",
        }).map(|r| r.1.clone()).collect();
        for d in hits.iter().map(String::as_str).chain(n.attr("style")).flat_map(|t| t.split(';')) {
            if let Some((k, v)) = d.split_once(':') {
                self.set(&mut s, k.trim(), v);
            }
        }
        s
    }

    fn node(&mut self, n: &'a Node, m: &M, old: &Style, depth: u8) {
        if depth > 64 || self.out.len() >= MOST {
            self.miss(if depth > 64 { "very deep groups" } else { "shapes after the first 500" });
            return;
        }
        let name = n.name.rsplit(':').next().unwrap_or("");
        match name {
            "defs" | "symbol" | "title" | "desc" | "metadata" | "style" | "linearGradient" | "radialGradient" | "pattern" | "clipPath" | "mask" | "filter" | "marker" | "namedview" if depth > 0 => return,
            "text" | "flowRoot" => return self.miss("text (turn it into paths first)"),
            "image" => return self.miss("pictures"),
            "script" => return self.miss("scripts"),
            "foreignObject" => return self.miss("foreign objects"),
            "animate" | "animateTransform" | "animateMotion" | "set" => return self.miss("animation"),
            _ => {}
        }
        let s = self.style(n, old);
        if s.hidden && n.attr("display") == Some("none") {
            return;
        }
        let mut m = mul(m, &n.attr("transform").map_or(ONE, transform));
        let v = |k: &str| n.attr(k).and_then(number).unwrap_or(0.0);
        let paths = match name {
            "path" => path_data(n.attr("d").unwrap_or("")),
            "rect" => {
                let (x, y, w, h) = (v("x"), v("y"), v("width"), v("height"));
                if w <= 0.0 || h <= 0.0 {
                    return;
                }
                let r = |a: &str, b: &str| n.attr(a).or(n.attr(b)).and_then(number).unwrap_or(0.0);
                let (rx, ry) = (r("rx", "ry").clamp(0.0, w * 0.5), r("ry", "rx").clamp(0.0, h * 0.5));
                if rx > 0.0 && ry > 0.0 {
                    let d = format!("M{} {}h{}a{rx} {ry} 0 0 1 {rx} {ry}v{}a{rx} {ry} 0 0 1 -{rx} {ry}h{}a{rx} {ry} 0 0 1 -{rx} -{ry}v{}a{rx} {ry} 0 0 1 {rx} -{ry}z", x + rx, y, w - 2.0 * rx, h - 2.0 * ry, 2.0 * rx - w, 2.0 * ry - h);
                    path_data(&d)
                } else {
                    vec![Path::rect([x, y], [x + w, y + h])]
                }
            }
            "circle" | "ellipse" => {
                let r = if name == "circle" { [v("r"); 2] } else { [v("rx"), v("ry")] };
                if r[0] <= 0.0 || r[1] <= 0.0 {
                    return;
                }
                vec![Path::ellipse([v("cx") - r[0], v("cy") - r[1]], [v("cx") + r[0], v("cy") + r[1]])]
            }
            "line" => vec![Path::line([v("x1"), v("y1")], [v("x2"), v("y2")])],
            "polyline" | "polygon" => {
                let mut p = Nums(n.attr("points").unwrap_or(""));
                let pts: Vec<Anchor> = std::iter::from_fn(|| p.point()).map(Anchor::corner).collect();
                if pts.len() < 2 { Vec::new() } else { vec![Path { pts, closed: name == "polygon" }] }
            }
            "use" => {
                let id = n.attr("href").or(n.attr("xlink:href")).and_then(|h| h.strip_prefix('#')).unwrap_or("");
                if let Some((_, to)) = self.ids.iter().find(|i| i.0 == id).copied() {
                    m = mul(&m, &[1.0, 0.0, 0.0, 1.0, v("x"), v("y")]);
                    if to.name.ends_with("symbol") {
                        to.children.iter().for_each(|c| self.node(c, &m, &s, depth + 8));
                    } else {
                        self.node(to, &m, &s, depth + 8);
                    }
                }
                return;
            }
            _ => {
                if name == "svg" && depth > 0 {
                    m = mul(&m, &[1.0, 0.0, 0.0, 1.0, v("x"), v("y")]);
                }
                n.children.iter().for_each(|c| self.node(c, &m, &s, depth + 1));
                return;
            }
        };
        if paths.is_empty() || s.hidden || (s.fill.is_none() && s.line.is_none()) {
            return;
        }
        // Without a fill the line says how see-through the layer is.
        let (f, l) = (s.fill.map_or(1.0, |f| f.1), s.line.filter(|_| s.width > 0.0).map_or(1.0, |l| l.1));
        let both = s.fill.is_some() && s.line.is_some_and(|_| s.width > 0.0);
        if both && (f - l).abs() > 1e-3 {
            self.miss("fill and line of different opacity in one shape");
        }
        let k = (m[0] * m[3] - m[1] * m[2]).abs().sqrt();
        let mut v = Vector {
            paths,
            fill_on: s.fill.is_some(),
            fill: s.fill.map_or([0.0; 3], |f| f.0),
            line_on: s.line.is_some() && s.width > 0.0,
            line: s.line.map_or([0.0; 3], |l| l.0),
            width: s.width,
            sharp: s.sharp,
            holes: true,
            wind: !s.holes,
            cap: s.cap,
            dash: if s.dash[1] > 0.0 && s.width > 0.0 { s.dash.map(|d| d / s.width) } else { [0.0; 2] },
            ..Default::default()
        };
        v.map(&|p| on(&m, p), k);
        let label = n.attr("inkscape:label").or(n.attr("id")).unwrap_or(name);
        self.out.push(Item { name: label.chars().take(60).collect(), v, opacity: (s.opacity * if both || s.fill.is_some() { f } else { l }).clamp(0.0, 1.0) });
    }
}

/// The rules of the style sheets inside a file. Only simple selectors.
fn sheets(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find("<style") {
        let Some(a) = rest[i..].find('>') else { break };
        let body = &rest[i + a + 1..];
        let end = body.find("</style").unwrap_or(body.len());
        for rule in body[..end].split('}') {
            if let Some((sel, set)) = rule.split_once('{') {
                let sel = sel.replace("<![CDATA[", "");
                out.extend(sel.split(',').map(|s| (s.trim().to_string(), set.to_string())));
            }
        }
        rest = &body[end..];
    }
    out
}

/// The size of a drawing, its shapes from bottom to top, and what could not be read.
pub fn read(s: &str) -> Result<(P, Vec<Item>, Vec<&'static str>), String> {
    let root = parse_xml(s.trim_start_matches('\u{feff}'))?;
    if root.name.rsplit(':').next() != Some("svg") {
        return Err("no SVG drawing".into());
    }
    let mut ids = Vec::new();
    walk(&root, &mut ids);
    let mut r = Reader { out: Vec::new(), left: Vec::new(), ids, rules: sheets(s) };
    let view: Vec<f32> = root.attr("viewBox").map(|v| {
        let mut n = Nums(v);
        std::iter::from_fn(|| n.num()).take(4).collect()
    }).unwrap_or_default();
    let view = <[f32; 4]>::try_from(view).ok().filter(|v| v[2] > 0.0 && v[3] > 0.0);
    let side = |k: &str, i: usize| root.attr(k).filter(|v| !v.trim_end().ends_with('%')).and_then(number).filter(|v| *v > 0.0).or(view.map(|v| v[i])).unwrap_or([300.0, 150.0][i - 2]);
    let size = [side("width", 2), side("height", 3)];
    let m = view.map_or(ONE, |v| {
        let k = (size[0] / v[2]).min(size[1] / v[3]);
        [k, 0.0, 0.0, k, (size[0] - v[2] * k) * 0.5 - v[0] * k, (size[1] - v[3] * k) * 0.5 - v[1] * k]
    });
    let s = Style { fill: Some(([0.0; 3], 1.0)), line: None, color: [0.0; 3], width: 1.0, cap: 2, sharp: true, dash: [0.0; 2], holes: false, opacity: 1.0, hidden: false };
    r.node(&root, &m, &s, 0);
    Ok((size, r.out, r.left))
}

// ---------- writing ----------

fn num(out: &mut String, v: f32) {
    let v = (v as f64 * 1000.0).round() / 1000.0;
    let _ = write!(out, "{}", if v == 0.0 { 0.0 } else { v });
}

fn point(out: &mut String, c: char, p: P) {
    out.push(c);
    num(out, p[0]);
    out.push(' ');
    num(out, p[1]);
}

fn data(paths: &[Path]) -> String {
    let mut d = String::new();
    for p in paths.iter().filter(|p| !p.pts.is_empty()) {
        point(&mut d, 'M', p.pts[0].p);
        for i in 0..p.segs() {
            let c = p.seg(i);
            if c[0] == c[1] && c[2] == c[3] {
                if !(p.closed && i + 1 == p.segs()) {
                    point(&mut d, 'L', c[3]);
                }
            } else {
                point(&mut d, 'C', c[1]);
                point(&mut d, ' ', c[2]);
                point(&mut d, ' ', c[3]);
            }
        }
        if p.closed {
            d.push('Z');
        }
    }
    d
}

fn hex(c: [f32; 3]) -> String {
    let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The area of a line whose width changes, which the format has no line for.
fn swelling(p: &Path, width: f32) -> Path {
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let mut pts: Vec<(P, f32)> = Vec::new();
    p.walk(width * 0.5, &mut |i, t, q| {
        let (a, b) = (p.pts[i].w, p.pts[(i + 1) % p.pts.len()].w);
        if pts.last().is_none_or(|l| !near(l.0, q)) {
            pts.push((q, a + (b - a) * t));
        }
    });
    for k in 0..pts.len() {
        let (a, b) = (pts[k.saturating_sub(1)].0, pts[(k + 1).min(pts.len() - 1)].0);
        let n = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
        let h = pts[k].1 * width * 0.5 / n;
        let o = [-(b[1] - a[1]) * h, (b[0] - a[0]) * h];
        l.push(Anchor::corner([pts[k].0[0] + o[0], pts[k].0[1] + o[1]]));
        r.push(Anchor::corner([pts[k].0[0] - o[0], pts[k].0[1] - o[1]]));
    }
    r.reverse();
    l.extend(r);
    Path { pts: l, closed: true }
}

/// Writes shapes, each with a name and an opacity. Returns what the format cannot say.
pub fn write(size: [u32; 2], items: &[(String, f32, Vec<Vector>)]) -> (String, Vec<&'static str>) {
    let mut left = Vec::new();
    let mut o = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0}\" height=\"{1}\" viewBox=\"0 0 {0} {1}\">\n", size[0], size[1]);
    for (name, opacity, parts) in items {
        let _ = write!(o, "<g><title>{}</title>\n", escape(name));
        if *opacity < 1.0 {
            o.truncate(o.rfind("<g>").unwrap_or(o.len()));
            let _ = write!(o, "<g opacity=\"{:.3}\"><title>{}</title>\n", opacity, escape(name));
        }
        for v in parts {
            let varied = v.line_on && v.paths.iter().any(|p| p.pts.iter().any(|a| a.w != 1.0));
            let open = v.line_on && v.paths.iter().any(|p| !p.closed);
            if v.tips != [false; 2] && open {
                left.push("arrow heads");
            }
            if v.fill_on || (v.line_on && !varied) {
                let _ = write!(o, "<path d=\"{}\" fill=\"{}\"", data(&v.paths), if v.fill_on { hex(v.fill) } else { "none".into() });
                if v.fill_on && v.holes && !v.wind {
                    o.push_str(" fill-rule=\"evenodd\"");
                }
                if v.line_on && !varied {
                    let _ = write!(o, " stroke=\"{}\" stroke-width=\"", hex(v.line));
                    num(&mut o, v.width);
                    let cap = match v.cap { 1 => "round", 2 => "butt", 3 => "square", _ => if v.sharp { "butt" } else { "round" } };
                    let _ = write!(o, "\" stroke-linecap=\"{cap}\" stroke-linejoin=\"{}\"", if v.sharp { "miter" } else { "round" });
                    if v.dash[1] > 0.0 {
                        o.push_str(" stroke-dasharray=\"");
                        num(&mut o, v.dash[0] * v.width);
                        o.push(' ');
                        num(&mut o, v.dash[1] * v.width);
                        o.push('"');
                    }
                }
                o.push_str("/>\n");
            }
            if varied {
                if v.dash[1] > 0.0 {
                    left.push("dashes of lines whose width changes");
                }
                let p: Vec<Path> = v.paths.iter().map(|p| swelling(p, v.width)).collect();
                let _ = write!(o, "<path d=\"{}\" fill=\"{}\"/>\n", data(&p), hex(v.line));
            }
        }
        o.push_str("</g>\n");
    }
    o.push_str("</svg>\n");
    left.sort_unstable();
    left.dedup();
    (o, left)
}

impl App {
    pub(crate) fn svg_open(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("SVG", &["svg"]).pick_file() {
            self.place_svg(&p);
        }
    }

    /// Puts the shapes of a file into a group of shape layers, as one step.
    pub(crate) fn place_svg(&mut self, p: &File) {
        let text = match std::fs::metadata(p) {
            Ok(m) if m.len() > LARGEST => Err("the file is larger than 32 MB".to_string()),
            Ok(_) => std::fs::read_to_string(p).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let (size, items, mut left) = match text.and_then(|t| read(&t)) {
            Ok(r) => r,
            Err(e) => {
                self.say(format!("This SVG file could not be read: {e}"));
                return;
            }
        };
        if items.is_empty() {
            self.say(format!("There are no shapes in this file{}", list(". Left out", &left)));
            return;
        }
        // Larger than the picture: made to fit. Otherwise its own size, in the middle.
        let doc = [self.canvas.w as f32, self.canvas.h as f32];
        let k = (doc[0] / size[0]).min(doc[1] / size[1]).min(1.0);
        let o = [((doc[0] - size[0] * k) * 0.5).round(), ((doc[1] - size[1] * k) * 0.5).round()];
        let g = self.canvas.create_group(&self.gpu, &crate::io::file_stem(p));
        let gid = g.id;
        let (at, parent) = self.canvas.slot();
        let mut g = g;
        g.parent = parent;
        self.canvas.layers.insert(at, g);
        let mut ops = vec![Op::Remove { id: gid }];
        let n = items.len();
        for it in items {
            let mut v = it.v;
            v.map(&|p| [p[0] * k + o[0], p[1] * k + o[1]], k);
            self.canvas.active = self.canvas.index_of(gid).unwrap_or(0);
            let id = self.canvas.place_source(&self.gpu, &it.name, Source::Vector(v));
            if let Some(i) = self.canvas.index_of(id) {
                self.canvas.layers[i].opacity = it.opacity;
            }
            ops.push(Op::Remove { id });
        }
        self.canvas.active = self.canvas.index_of(gid).unwrap_or(0);
        self.canvas.mark_all_dirty();
        self.canvas.push_history("Place SVG", ops);
        left.sort_unstable();
        self.say(format!("{n} shapes placed{}", list(". Left out", &left)));
    }

    /// The document as SVG and what it leaves out.
    pub(crate) fn svg_text(&self) -> (String, Vec<&'static str>) {
        let c = &self.canvas;
        let (mut items, mut left) = (Vec::new(), Vec::new());
        for (i, l) in c.layers.iter().enumerate().filter(|(i, l)| c.shows(*i) && !l.group) {
            let Some(parts) = l.source.as_deref().and_then(|s| s.parts()) else {
                left.push(if l.adjust.is_some() { "adjustment layers" } else if l.fill.is_some() { "fill layers" } else { "painted and file layers" });
                continue;
            };
            if c.clip_base(i).is_some() {
                left.push("clipping");
            }
            if l.mask.is_some() && l.mask_on {
                left.push("masks");
            }
            if l.blend != 0 {
                left.push("blend modes");
            }
            if l.style.is_some() {
                left.push("layer styles");
            }
            items.push((l.name.clone(), l.opacity, parts));
        }
        let (s, more) = write([c.w, c.h], &items);
        left.extend(more);
        left.sort_unstable();
        left.dedup();
        (s, left)
    }

    pub(crate) fn svg_save(&mut self) {
        let (s, left) = self.svg_text();
        if !s.contains("<path") {
            self.say("There are no shape or text layers to write as SVG");
            return;
        }
        let name = self.path.as_deref().map_or_else(|| "Untitled".into(), crate::io::file_stem);
        if let Some(p) = rfd::FileDialog::new().add_filter("SVG", &["svg"]).set_file_name(format!("{name}.svg")).save_file() {
            match std::fs::write(&p, s) {
                Ok(()) => self.say(format!("Exported {}{}", p.display(), list(". Left out", &left))),
                Err(e) => self.say(format!("Export failed: {e}")),
            }
        }
    }
}

fn list(before: &str, v: &[&str]) -> String {
    if v.is_empty() { String::new() } else { format!("{before}: {}", v.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::IRect;

    const ALL: IRect = IRect { x0: 0, y0: 0, x1: 100, y1: 100 };

    fn pixels(items: &[Item]) -> Vec<u8> {
        let v: Vec<Vector> = items.iter().map(|i| i.v.clone()).collect();
        let mut out = vec![0; 100 * 100 * 4];
        if let Some((r, px)) = crate::vector::render_all(&v, ALL) {
            for (y, row) in px.chunks_exact(r.w() as usize * 4).enumerate() {
                let at = ((r.y0 as usize + y) * 100 + r.x0 as usize) * 4;
                out[at..at + row.len()].copy_from_slice(row);
            }
        }
        out
    }

    fn at(px: &[u8], x: usize, y: usize) -> [u8; 4] {
        px[(y * 100 + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn reads_shapes_styles_and_transforms() {
        let s = r##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50" width="100" height="100">
            <style>.a{fill:#00f} .b, .c { stroke: rgb(255,0,0); stroke-width: 2px }</style>
            <defs><rect id="r" width="5" height="5"/></defs>
            <rect class="a" x="5" y="5" width="10" height="10"/>
            <g transform="translate(20 0) scale(2)" fill="lime"><rect x="2.5" y="2.5" width="5" height="5"/></g>
            <path d="M5 30h10v10H5zM7 32v6h6v-6z" fill="red" fill-rule="nonzero"/>
            <path class="b" style="fill:none" d="M25 35L45 35"/>
            <use href="#r" x="40" y="40" fill="#ff0"/>
            <text>hello</text></svg>"##;
        let (size, items, left) = read(s).unwrap();
        assert_eq!((size, items.len()), ([100.0, 100.0], 5));
        assert_eq!(left, ["text (turn it into paths first)"]);
        let px = pixels(&items);
        assert_eq!(at(&px, 20, 20), [0, 0, 255, 255]);
        assert_eq!(at(&px, 55, 15), [0, 255, 0, 255]);
        assert_eq!((at(&px, 12, 62), at(&px, 20, 70)), ([255, 0, 0, 255], [0; 4]), "the inner path runs the other way: a hole");
        assert_eq!((at(&px, 70, 69), at(&px, 70, 73)), ([255, 0, 0, 255], [0; 4]));
        assert_eq!(at(&px, 85, 85), [255, 255, 0, 255]);
    }

    #[test]
    fn every_path_command() {
        // The same circle by four ways.
        let ways = ["M10 50A40 40 0 0 1 90 50A40 40 0 0 1 10 50z", "M10,50a40,40,0,1,1,80,0a40 40 0 11-80 0z", "M50 10C72.1 10 90 27.9 90 50S72.1 90 50 90 10 72.1 10 50 27.9 10 50 10z"];
        for w in ways {
            let p = path_data(w);
            assert_eq!(p.len(), 1, "{w}");
            for q in p[0].flat(0.0) {
                assert!(((q[0] - 50.0).hypot(q[1] - 50.0) - 40.0).abs() < 0.05, "{w}: {q:?}");
            }
        }
        let p = path_data("M0 0Q10 10 20 0T40 0m5 5l1-1.5.5.5");
        assert_eq!((p.len(), p[0].pts.len(), p[1].pts.len()), (2, 3, 3));
        assert_eq!(p[1].pts[2].p, [46.5, 4.0]);
        // Mistakes keep what came before and never panic.
        for s in ["", "z", "L1 1", "M1", "M0 0L5 5 x", "M0 0C1 1 2 2", "M0 0A1 1 0 2 0 5 5", "M1e999 0L-1e40 3", "M0 0zL5 5"] {
            let _ = path_data(s);
        }
        assert_eq!(path_data("M0 0L5 5L9 q")[0].pts.len(), 2);
    }

    #[test]
    fn what_is_written_reads_the_same() {
        let look = |v: Vector| Item { name: "a & b <c>".into(), v, opacity: 1.0 };
        let items = vec![
            look(Vector { paths: vec![Path::ellipse([10.0, 10.0], [60.0, 50.0]), Path::rect([20.0, 20.0], [40.0, 40.0])], fill_on: true, fill: [1.0, 0.0, 0.0], line_on: true, line: [0.0, 0.0, 1.0], width: 3.0, holes: true, ..Default::default() }),
            look(Vector { paths: vec![Path::line([10.0, 80.0], [90.0, 70.0])], fill_on: false, line_on: true, width: 4.0, dash: [2.0, 1.5], cap: 2, ..Default::default() }),
        ];
        let out: Vec<_> = items.iter().map(|i| (i.name.clone(), i.opacity, vec![i.v.clone()])).collect();
        let (s, left) = write([100, 100], &out);
        assert!(left.is_empty());
        let (_, back, left) = read(&s).unwrap();
        assert!(left.is_empty() && back.len() == 2, "{left:?}");
        let (a, b) = (pixels(&items), pixels(&back));
        let worst = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "off by {worst}");
        // A line that swells becomes an area of the same look.
        let mut p = Path::line([10.0, 50.0], [90.0, 50.0]);
        (p.pts[0].w, p.pts[1].w) = (0.2, 1.0);
        let v = Vector { paths: vec![p], fill_on: false, line_on: true, width: 20.0, cap: 2, ..Default::default() };
        let (s, _) = write([100, 100], &[("x".into(), 0.5, vec![v.clone()])]);
        let (_, back, _) = read(&s).unwrap();
        assert_eq!(back[0].opacity, 0.5);
        let (a, b) = (pixels(&[look(v)]), pixels(&back));
        let sum = |p: &[u8]| p.chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum::<f32>();
        assert!((sum(&a) - sum(&b)).abs() < 20.0, "{} {}", sum(&a), sum(&b));
    }

    #[test]
    fn damaged_files_do_not_crash() {
        let s = r##"<svg viewBox="0 0 10 10"><g transform="rotate(30 5 5)"><use href="#a"/><g id="a"><use href="#a"/><path d="M0 0L5 5"/></g></g><path fill="url(#g)" d="M0 0h5v5z"/><linearGradient id="g" href="#g"/></svg>"##;
        assert!(read(s).is_ok(), "a loop of references ends");
        for k in 0..s.len() {
            let _ = read(&s[..k]);
            let mut b = s.as_bytes().to_vec();
            b[k] ^= 9;
            if let Ok(t) = std::str::from_utf8(&b) {
                let _ = read(t);
            }
        }
        assert!(read("<html/>").is_err());
    }
}
