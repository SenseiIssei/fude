//! Fill layers in Photoshop files: "SoCo" (colour) and "GdFl" (gradient) are read and
//! written. The pixels go along for programs that do not know them. A pattern's picture
//! lives elsewhere in the file, so those layers stay pixels.

use crate::descriptor::{color, Val, R, W};
use crate::fill::{Fill, Gradient, Stops, thin};

const SHAPES: [&str; 5] = ["Lnr ", "Rdl ", "Angl", "Rflc", "Dmnd"];
/// Positions in a gradient count from 0 to this.
const SPAN: f32 = 4096.0;

/// The kind of a gradient as a "Type" item.
pub fn write_shape(w: &mut W, g: &Gradient) {
    w.choice("Type", "GrdT", SHAPES[g.shape.min(4) as usize]);
}

/// A gradient's place as an "Ofst" item.
pub fn write_offset(w: &mut W, g: &Gradient) {
    w.item("Ofst", b"Objc");
    w.head("Pnt ", 2);
    w.unit("Hrzn", b"#Prc", g.offset[0] * 100.0);
    w.unit("Vrtc", b"#Prc", g.offset[1] * 100.0);
}

/// A gradient's colours as a "Grad" item.
pub fn write_stops(w: &mut W, g: &Gradient) {
    w.item("Grad", b"Objc");
    w.head("Grdn", 5);
    w.text("Nm  ", "Custom");
    w.choice("GrdF", "GrdF", "CstS");
    w.number("Intr", SPAN as f64);
    let mut stops = g.stops.clone();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    w.item("Clrs", b"VlLs");
    w.u32(stops.len() as u32);
    for (t, c) in &stops {
        w.0.extend_from_slice(b"Objc");
        w.head("Clrt", 4);
        w.color([c[0], c[1], c[2]]);
        w.choice("Type", "Clry", "UsrS");
        w.long("Lctn", (t * SPAN).round() as i32);
        w.long("Mdpn", 50);
    }
    w.item("Trns", b"VlLs");
    w.u32(stops.len() as u32);
    for (t, c) in &stops {
        w.0.extend_from_slice(b"Objc");
        w.head("TrnS", 3);
        w.unit("Opct", b"#Prc", c[3] * 100.0);
        w.long("Lctn", (t * SPAN).round() as i32);
        w.long("Mdpn", 50);
    }
}

/// The tagged block for a layer record; empty when Photoshop cannot rebuild the fill.
pub fn block(fill: Option<&Fill>) -> Vec<u8> {
    let mut w = W::default();
    w.u32(16);
    match fill {
        Some(Fill::Color(c)) => {
            w.head("null", 1);
            w.color(*c);
            w.block(b"SoCo")
        }
        Some(Fill::Gradient(g)) => {
            w.head("null", 8);
            w.flag("Dthr", true);
            w.flag("Rvrs", g.reverse);
            w.unit("Angl", b"#Ang", g.angle);
            write_shape(&mut w, g);
            w.flag("Algn", true);
            w.unit("Scl ", b"#Prc", g.scale * 100.0);
            write_offset(&mut w, g);
            write_stops(&mut w, g);
            w.block(b"GdFl")
        }
        _ => Vec::new(),
    }
}

/// Value at `t` between the points of `v`, sorted by position.
fn between<const N: usize>(v: &[(f32, [f32; N])], t: f32) -> [f32; N] {
    match v.iter().position(|p| p.0 >= t) {
        None => v[v.len() - 1].1,
        Some(0) => v[0].1,
        Some(k) => {
            let (a, b) = (v[k - 1], v[k]);
            let f = (t - a.0) / (b.0 - a.0).max(1e-6);
            std::array::from_fn(|c| a.1[c] + (b.1[c] - a.1[c]) * f)
        }
    }
}

fn points<const N: usize>(v: Option<&Val>, get: impl Fn(&Val) -> Option<[f32; N]>) -> Option<Vec<(f32, [f32; N])>> {
    let Some(Val::List(list)) = v else { return None };
    let mut out = Vec::new();
    for p in list {
        out.push(((p.num("Lctn")? / SPAN).clamp(0.0, 1.0), get(p)?));
    }
    out.sort_by(|a: &(f32, _), b| a.0.total_cmp(&b.0));
    (!out.is_empty()).then_some(out)
}

/// The colours of a "Grad" item, None when it is made of noise.
pub fn stops(g: &Val, color: fn(&Val) -> Option<[f32; 3]>) -> Option<Stops> {
    if g.choice("GrdF").is_some_and(|k| k != "CstS") {
        return None;
    }
    let colors = points(g.get("Clrs"), color)?;
    let alphas = points(g.get("Trns"), |p| Some([(p.num("Opct")? / 100.0).clamp(0.0, 1.0)])).unwrap_or_else(|| vec![(0.0, [1.0])]);
    // Photoshop keeps colours and opacities apart: one stop wherever either has one.
    let mut at: Vec<f32> = colors.iter().map(|p| p.0).chain(alphas.iter().map(|p| p.0)).collect();
    at.sort_by(f32::total_cmp);
    at.dedup();
    let mut out: Stops = at
        .into_iter()
        .map(|t| {
            let c = between(&colors, t);
            (t, [c[0], c[1], c[2], between(&alphas, t)[0]])
        })
        .collect();
    thin(&mut out);
    Some(out)
}

/// Reads a "SoCo" or "GdFl" block; None when it holds something fude cannot show.
pub fn read(key: &[u8; 4], d: &[u8]) -> Option<Fill> {
    let mut r = R(d);
    r.u32()?;
    let v = r.object(0)?;
    if key == b"SoCo" {
        return Some(Fill::Color(color(&v)?));
    }
    gradient(&v).map(Fill::Gradient)
}

/// The gradient with all its settings in `v`; None when fude cannot show it.
pub fn gradient(v: &Val) -> Option<Gradient> {
    let stops = stops(v.get("Grad")?, color)?;
    let part = |k: &str| v.get("Ofst").and_then(|o| o.num(k)).unwrap_or(0.0) / 100.0;
    Some(Gradient {
        stops,
        shape: v.choice("Type").and_then(|t| SHAPES.iter().position(|s| *s == t)).unwrap_or(0) as u8,
        angle: v.num("Angl").unwrap_or(90.0).clamp(-360.0, 360.0),
        scale: (v.num("Scl ").unwrap_or(100.0) / 100.0).clamp(0.01, 100.0),
        offset: [part("Hrzn").clamp(-10.0, 10.0), part("Vrtc").clamp(-10.0, 10.0)],
        reverse: v.flag("Rvrs").unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_survive_the_photoshop_blocks() {
        let c = Fill::Color([51.0 / 255.0, 1.0, 0.0]);
        let b = block(Some(&c));
        assert_eq!((&b[..8], b.len() % 4), (&b"8BIMSoCo"[..], 0));
        assert_eq!(read(b"SoCo", &b[12..]), Some(c));
        let g = Fill::Gradient(Gradient {
            stops: vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (0.5, [0.0, 0.0, 0.0, 0.5]), (1.0, [0.0, 0.0, 1.0, 0.0])],
            shape: 1,
            angle: 45.0,
            scale: 1.5,
            offset: [0.25, -0.5],
            reverse: true,
        });
        let b = block(Some(&g));
        assert_eq!(read(b"GdFl", &b[12..]), Some(g));
        for n in 0..b.len() - 12 {
            let _ = read(b"GdFl", &b[12..12 + n]);
        }
        assert!(block(None).is_empty() && block(Some(&Fill::new(2, [0.0; 3], [1.0; 3]))).is_empty());
    }
}
