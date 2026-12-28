//! The layer effects beyond the first six: satin, gradient and pattern overlay, bevel and
//! emboss, a gradient or pattern in the stroke, and more than one effect of a kind. They
//! are a list next to the six, empty for most styles.

use crate::fill::{Fill, Pattern, Tile};
use crate::style::{self, Fx, Style, MAX_DIST, MAX_SIZE};

pub const SATIN: usize = 6;
pub const GRADIENT: usize = 7;
pub const PATTERN: usize = 8;
pub const BEVEL: usize = 9;
/// All kinds of effects, in drawing order from bottom to top (as in Photoshop).
pub const ORDER: [usize; 10] = [style::SHADOW, style::GLOW, PATTERN, GRADIENT, style::OVERLAY, SATIN, style::INNER_GLOW, style::INNER_SHADOW, style::STROKE, BEVEL];
/// Kinds a layer can have several of.
pub const REPEATS: [usize; 5] = [style::SHADOW, style::INNER_SHADOW, style::OVERLAY, GRADIENT, style::STROKE];
/// Most effects in the list, so a damaged file cannot ask for more.
pub const MAX_MORE: usize = 32;

/// Kinds of bevel.
pub const OUTER: u8 = 0;
pub const INNER: u8 = 1;
#[cfg(test)]
pub const EMBOSS: u8 = 2;
pub const PILLOW: u8 = 3;
pub const BEVELS: [&str; 4] = ["Outer bevel", "Inner bevel", "Emboss", "Pillow emboss"];

pub fn name(k: usize) -> &'static str {
    match k {
        SATIN => "Satin",
        GRADIENT => "Gradient overlay",
        PATTERN => "Pattern overlay",
        BEVEL => "Bevel and emboss",
        k => style::NAMES[k.min(style::COUNT - 1)],
    }
}

/// A gradient or pattern in an effect.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    pub fill: Fill,
    /// Placed by the layer's paint instead of the whole picture.
    pub align: bool,
}

impl Paint {
    pub fn gradient(from: [f32; 3], to: [f32; 3]) -> Self {
        Self { fill: Fill::new(1, from, to), align: true }
    }
    pub fn pattern(fg: [f32; 3], bg: [f32; 3]) -> Self {
        let mut fill = Fill::new(2, fg, bg);
        if let Fill::Pattern(p) = &mut fill {
            p.bg[3] = 1.0;
        }
        Self { fill, align: true }
    }
}

/// What a bevel has besides an effect's usual settings. The highlight's colour, blend mode
/// and opacity, the light's angle and the size are in its `Fx`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bevel {
    pub kind: u8,
    /// Chiselled edges instead of rounded ones.
    pub hard: bool,
    /// Pressed in instead of raised.
    pub down: bool,
    /// 1.0 is a slope of 45 degrees.
    pub depth: f32,
    /// How high the light stands, in degrees: 90 is straight above.
    pub altitude: f32,
    pub soften: f32,
    pub dark: [f32; 3],
    pub dark_blend: u32,
    pub dark_opacity: f32,
}

impl Default for Bevel {
    fn default() -> Self {
        Self { kind: INNER, hard: false, down: false, depth: 1.0, altitude: 30.0, soften: 0.0, dark: [0.0; 3], dark_blend: 1, dark_opacity: 0.75 }
    }
}

/// One effect of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct More {
    pub kind: usize,
    pub fx: Fx,
    pub paint: Option<Box<Paint>>,
    pub bevel: Option<Bevel>,
}

impl More {
    /// A new effect of kind `k`, switched on, with Photoshop's starting values.
    pub fn new(k: usize) -> Self {
        let base = Fx { on: true, blend: 0, color: [0.0; 3], opacity: 1.0, size: 0.0, spread: 0.0, angle: 0.0, dist: 0.0, pos: 0 };
        let mut m = More { kind: k, fx: base, paint: None, bevel: None };
        match k {
            SATIN => m.fx = Fx { blend: 1, opacity: 0.5, size: 14.0, angle: 19.0, dist: 11.0, pos: 1, ..base },
            GRADIENT => m.paint = Some(Box::new(Paint::gradient([0.0; 3], [1.0; 3]))),
            PATTERN => m.paint = Some(Box::new(Paint::pattern([0.2; 3], [0.9; 3]))),
            BEVEL => {
                m.fx = Fx { blend: 2, color: [1.0; 3], opacity: 0.75, size: 7.0, angle: 120.0, ..base };
                m.bevel = Some(Bevel::default());
            }
            _ => m.fx = Fx { on: true, ..Style::default().fx[k.min(style::COUNT - 1)] },
        }
        m
    }
}

/// One effect of a style, wherever it is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item<'a> {
    pub kind: usize,
    /// 0..6 the first of the six, then the list.
    pub id: usize,
    pub fx: &'a Fx,
    pub paint: Option<&'a Paint>,
    pub bevel: Option<&'a Bevel>,
}

impl Item<'_> {
    /// Draws behind the layer.
    pub fn behind(&self) -> bool {
        match self.kind {
            style::SHADOW | style::GLOW => true,
            style::STROKE => self.fx.pos != style::INSIDE,
            BEVEL => self.bevel.is_some_and(|b| b.kind != INNER),
            _ => false,
        }
    }

    /// Changes the layer's own pixels.
    pub fn inside(&self) -> bool {
        match self.kind {
            style::SHADOW | style::GLOW => false,
            style::STROKE => self.fx.pos != style::OUTSIDE,
            BEVEL => self.bevel.is_some_and(|b| b.kind != OUTER),
            _ => true,
        }
    }

    /// Something of it shows.
    pub fn live(&self) -> bool {
        self.fx.on && (self.fx.opacity > 0.0 || self.bevel.is_some_and(|b| b.dark_opacity > 0.0))
    }

    /// Same shape: only colours, opacities or blend modes may differ. A gradient or
    /// pattern behind the layer is part of its picture.
    pub fn same_shape(&self, o: &Item) -> bool {
        let form = |i: &Item| i.bevel.map(|b| (b.kind, b.hard, b.down, b.depth.to_bits(), b.altitude.to_bits(), b.soften.to_bits(), i.fx.angle.to_bits()));
        self.kind == o.kind && self.live() == o.live() && self.fx.same_shape(o.fx) && form(self) == form(o) && self.paint == o.paint
    }
}

impl Style {
    pub fn item(&self, id: usize) -> Option<Item<'_>> {
        if id < style::COUNT {
            let paint = if id == style::STROKE { self.paint.as_deref() } else { None };
            return Some(Item { kind: id, id, fx: &self.fx[id], paint, bevel: None });
        }
        self.more.get(id - style::COUNT).map(|m| Item { kind: m.kind, id, fx: &m.fx, paint: m.paint.as_deref(), bevel: m.bevel.as_ref() })
    }

    /// Every effect from bottom to top. Of several of a kind the first one lies on top.
    pub fn items(&self) -> impl Iterator<Item = Item<'_>> {
        ORDER.into_iter().flat_map(move |k| {
            let more = (0..self.more.len()).rev().filter(move |&i| self.more[i].kind == k).map(|i| i + style::COUNT);
            more.chain((k < style::COUNT).then_some(k)).filter_map(|id| self.item(id))
        })
    }

    /// The effects that show.
    pub fn shown(&self) -> impl Iterator<Item = Item<'_>> {
        self.items().filter(|i| self.on && i.live())
    }

    /// A gradient or pattern of it is placed by the layer's paint.
    pub fn aligned(&self) -> bool {
        self.shown().any(|i| i.paint.is_some_and(|p| p.align))
    }

    /// Every gradient and pattern in it, to change them.
    pub fn paints_mut(&mut self) -> impl Iterator<Item = &mut Paint> {
        self.paint.as_deref_mut().into_iter().chain(self.more.iter_mut().filter_map(|m| m.paint.as_deref_mut()))
    }

    /// Memory the settings hold.
    pub fn size(&self) -> u64 {
        let p = |p: &Paint| p.fill.bytes();
        256 + self.paint.as_deref().map_or(0, p) + self.more.iter().map(|m| 128 + m.paint.as_deref().map_or(0, p)).sum::<u64>()
    }
}

// ---------- files ----------

/// One effect's record of 36 bytes, the same in every version.
pub(crate) fn put_fx(out: &mut Vec<u8>, f: &Fx) {
    out.extend_from_slice(&[f.on as u8, f.blend as u8, f.pos, 0]);
    for v in [f.color[0], f.color[1], f.color[2], f.opacity, f.size, f.spread, f.angle, f.dist] {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn mode(b: u8) -> u32 {
    (b as u32).min(crate::canvas::BLEND_NAMES.len() as u32 - 1)
}

fn floats<const N: usize>(b: &mut &[u8]) -> Option<[f32; N]> {
    let (now, rest) = b.split_at_checked(N * 4)?;
    *b = rest;
    let v: [f32; N] = std::array::from_fn(|i| f32::from_le_bytes([now[i * 4], now[i * 4 + 1], now[i * 4 + 2], now[i * 4 + 3]]));
    v.iter().all(|x| x.is_finite()).then_some(v)
}

fn bytes<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (now, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(now)
}

pub(crate) fn take_fx(b: &mut &[u8]) -> Option<Fx> {
    let r = bytes(b, 4)?;
    let v: [f32; 8] = floats(b)?;
    Some(Fx {
        on: r[0] != 0,
        blend: mode(r[1]),
        pos: r[2].min(style::CENTER),
        color: [v[0], v[1], v[2]].map(|c| c.clamp(0.0, 1.0)),
        opacity: v[3].clamp(0.0, 1.0),
        size: v[4].clamp(0.0, MAX_SIZE),
        spread: v[5].clamp(0.0, 1.0),
        angle: v[6].clamp(-360.0, 360.0),
        dist: v[7].clamp(0.0, MAX_DIST),
    })
}

fn put_paint(out: &mut Vec<u8>, p: Option<&Paint>) {
    let data = p.map(|p| p.fill.encode()).unwrap_or_default();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    if let Some(p) = p {
        out.push(p.align as u8);
        out.extend_from_slice(&data);
    }
}

fn take_paint(b: &mut &[u8]) -> Option<Option<Box<Paint>>> {
    let n = u32::from_le_bytes(bytes(b, 4)?.try_into().ok()?) as usize;
    if n == 0 {
        return Some(None);
    }
    let align = bytes(b, 1)?[0] != 0;
    let fill = Fill::decode(bytes(b, n)?)?;
    Some((fill.kind() > 0).then(|| Box::new(Paint { fill, align })))
}

/// What follows the six records of a style: versions before it read only those.
pub(crate) fn put_more(out: &mut Vec<u8>, s: &Style) {
    if s.paint.is_none() && s.more.is_empty() {
        return;
    }
    put_paint(out, s.paint.as_deref());
    let more = &s.more[..s.more.len().min(MAX_MORE)];
    out.push(more.len() as u8);
    for m in more {
        out.push(m.kind as u8);
        put_fx(out, &m.fx);
        put_paint(out, m.paint.as_deref());
        out.push(m.bevel.is_some() as u8);
        if let Some(b) = &m.bevel {
            out.extend_from_slice(&[b.kind, b.hard as u8, b.down as u8, b.dark_blend as u8]);
            for v in [b.depth, b.altitude, b.soften, b.dark[0], b.dark[1], b.dark[2], b.dark_opacity] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
}

pub(crate) fn take_more(b: &mut &[u8], s: &mut Style) -> Option<()> {
    if b.is_empty() {
        return Some(());
    }
    s.paint = take_paint(b)?;
    let n = bytes(b, 1)?[0] as usize;
    for _ in 0..n.min(MAX_MORE) {
        let kind = bytes(b, 1)?[0] as usize;
        let fx = take_fx(b)?;
        let paint = take_paint(b)?;
        let bevel = if bytes(b, 1)?[0] != 0 {
            let r = bytes(b, 4)?;
            let v: [f32; 7] = floats(b)?;
            Some(Bevel {
                kind: r[0].min(PILLOW),
                hard: r[1] != 0,
                down: r[2] != 0,
                dark_blend: mode(r[3]),
                depth: v[0].clamp(0.0, 10.0),
                altitude: v[1].clamp(0.0, 90.0),
                soften: v[2].clamp(0.0, 16.0),
                dark: [v[3], v[4], v[5]].map(|c| c.clamp(0.0, 1.0)),
                dark_opacity: v[6].clamp(0.0, 1.0),
            })
        } else {
            None
        };
        // A kind a later version knows is left out, and so is one without its settings.
        let whole = match kind {
            GRADIENT | PATTERN => paint.is_some(),
            BEVEL => bevel.is_some(),
            k => k <= SATIN,
        };
        if whole {
            s.more.push(More { kind, fx, paint, bevel });
        }
    }
    Some(())
}

/// Scales the lengths in a style's list and paints with the picture.
pub(crate) fn scale_more(s: &mut Style, k: f32) {
    for m in &mut s.more {
        m.fx.size = (m.fx.size * k).clamp(0.0, MAX_SIZE);
        m.fx.dist = (m.fx.dist * k).clamp(0.0, MAX_DIST);
        if let Some(b) = &mut m.bevel {
            b.soften = (b.soften * k).clamp(0.0, 16.0);
        }
    }
    for p in s.paints_mut() {
        if let Fill::Pattern(p) = &mut p.fill {
            p.scale = (p.scale * k).clamp(0.01, 100.0);
            p.offset = p.offset.map(|v| v * k);
        }
    }
}

/// The picture of a paint that repeats one.
pub fn tile(p: Option<&Paint>) -> Option<(&Pattern, Option<&std::sync::Arc<[u8]>>)> {
    match p.map(|p| &p.fill) {
        Some(Fill::Pattern(p)) => Some((p, if let Tile::Image(i) = &p.tile { Some(i) } else { None })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn rich() -> Style {
        let mut s = Style::default();
        s.fx[style::STROKE].on = true;
        s.paint = Some(Box::new(Paint::gradient([1.0, 0.0, 0.0], [0.0, 0.0, 1.0])));
        for k in [SATIN, GRADIENT, PATTERN, BEVEL, style::SHADOW, style::STROKE] {
            s.more.push(More::new(k));
        }
        if let Some(b) = &mut s.more[3].bevel {
            (b.kind, b.depth, b.soften, b.dark) = (EMBOSS, 2.5, 3.0, [0.2, 0.4, 0.6]);
        }
        s
    }

    #[test]
    fn the_list_survives_saving() {
        let s = rich();
        let b = s.encode();
        assert_eq!(Style::decode(&b), Some(s.clone()));
        // Older versions read only the six records in front.
        let six = 2 + 36 * style::COUNT;
        assert_eq!(Style::decode(&b[..six]).map(|o| o.fx), Some(s.fx));
        for n in six + 1..b.len() {
            assert_eq!(Style::decode(&b[..n]), None, "cut at {n}");
        }
        // A plain style takes no more room than before.
        assert_eq!(Style::default().encode().len(), six);
    }

    #[test]
    fn effects_lie_in_photoshops_order() {
        let kinds: Vec<usize> = rich().items().map(|i| i.kind).collect();
        let mut at = 0;
        for k in kinds {
            let p = ORDER.iter().position(|&o| o == k).unwrap();
            assert!(p >= at);
            at = p;
        }
        let ids: Vec<usize> = rich().items().filter(|i| i.kind == style::STROKE).map(|i| i.id).collect();
        assert_eq!(ids, [style::COUNT + 5, style::STROKE]);
    }

    #[test]
    fn bevels_know_their_side() {
        let mut m = More::new(BEVEL);
        for (k, behind, inside) in [(OUTER, true, false), (INNER, false, true), (EMBOSS, true, true), (PILLOW, true, true)] {
            m.bevel = Some(Bevel { kind: k, ..Default::default() });
            let mut s = Style::default();
            s.more = vec![m.clone()];
            let i = s.item(style::COUNT).unwrap();
            assert_eq!((i.behind(), i.inside()), (behind, inside));
        }
    }
}
