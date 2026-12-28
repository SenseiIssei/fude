//! Palette and gradient files of other programs: `.aco` and `.ase` swatches both ways,
//! gradients from `.grd` (Photoshop 6 and later) and `.ggr` (GIMP, Krita).

use crate::colours::{cmyk_to_rgb, lab_to_rgb};
use crate::app::{Palette, hsv_to_rgb};
use crate::descriptor::{R, Val};
use crate::fill::Stops;

/// Most colours or gradients taken from one file.
const MOST: usize = 4096;

fn unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

// ---------- palettes ----------

/// Photoshop swatches, version 1 or 2.
pub fn read_aco(d: &[u8], name: &str) -> Option<Palette> {
    let mut r = R(d);
    let version = r.u16()?;
    if !(1..=2).contains(&version) {
        return None;
    }
    let mut colors = Vec::new();
    for _ in 0..(r.u16()? as usize).min(MOST) {
        let space = r.u16()?;
        let v = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
        if version == 2 {
            r.text()?;
        }
        let f = v.map(|x| x as f32 / 65535.0);
        colors.push(match space {
            0 => [f[0], f[1], f[2]],
            1 => hsv_to_rgb(f[0], f[1], f[2]),
            // Ink counts down from full.
            2 => cmyk_to_rgb(f.map(|x| 1.0 - x)),
            7 => lab_to_rgb(v[0] as f32 / 100.0, v[1] as i16 as f32 / 100.0, v[2] as i16 as f32 / 100.0),
            8 => [1.0 - unit(v[0] as f32 / 10000.0); 3],
            // Colour books only have numbers fude does not know.
            _ => continue,
        });
    }
    (!colors.is_empty()).then(|| Palette { name: name.into(), colors })
}

/// Version 1 for old programs, version 2 with names after it, as Photoshop writes both.
pub fn write_aco(p: &Palette) -> Vec<u8> {
    let mut out = Vec::new();
    let n = p.colors.len().min(u16::MAX as usize);
    for version in 1..=2u16 {
        out.extend(version.to_be_bytes());
        out.extend((n as u16).to_be_bytes());
        for c in &p.colors[..n] {
            out.extend([0, 0]);
            for v in [c[0], c[1], c[2], 0.0] {
                out.extend(((unit(v) * 65535.0).round() as u16).to_be_bytes());
            }
            if version == 2 {
                let name: Vec<u16> = crate::app::hex(*c).encode_utf16().chain([0]).collect();
                out.extend((name.len() as u32).to_be_bytes());
                name.iter().for_each(|u| out.extend(u.to_be_bytes()));
            }
        }
    }
    out
}

/// Adobe Swatch Exchange. Groups are put into one palette, named after the first group.
pub fn read_ase(d: &[u8], name: &str) -> Option<Palette> {
    let mut r = R(d);
    if r.take(4)? != b"ASEF" {
        return None;
    }
    r.u32()?;
    let blocks = r.u32()?;
    let (mut colors, mut group) = (Vec::new(), None);
    for _ in 0..blocks {
        let (Some(kind), Some(len)) = (r.u16(), r.u32()) else { break };
        let Some(body) = r.take(len as usize) else { break };
        let mut b = R(body);
        let mut text = || -> Option<String> {
            let n = b.u16()? as usize;
            let raw = b.take(n * 2)?;
            let u: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
            Some(String::from_utf16_lossy(&u))
        };
        match kind {
            0xc001 => group = group.or(text().filter(|t| !t.is_empty())),
            1 if colors.len() < MOST => {
                let _ = text();
                let mut color = || -> Option<[f32; 3]> {
                    let model = b.take(4)?;
                    let mut f = || b.u32().map(f32::from_bits).map(|v| if v.is_finite() { v } else { 0.0 });
                    Some(match model {
                        b"RGB " => [unit(f()?), unit(f()?), unit(f()?)],
                        b"CMYK" => cmyk_to_rgb([unit(f()?), unit(f()?), unit(f()?), unit(f()?)]),
                        b"Gray" => [unit(f()?); 3],
                        b"LAB " | b"Lab " => {
                            let l = f()?;
                            lab_to_rgb(l * 100.0, f()?, f()?)
                        }
                        _ => return None,
                    })
                };
                colors.extend(color());
            }
            _ => {}
        }
    }
    (!colors.is_empty()).then(|| Palette { name: group.unwrap_or_else(|| name.into()), colors })
}

pub fn write_ase(p: &Palette) -> Vec<u8> {
    let text = |s: &str| {
        let u: Vec<u16> = s.encode_utf16().take(u16::MAX as usize - 1).chain([0]).collect();
        let mut o = (u.len() as u16).to_be_bytes().to_vec();
        u.iter().for_each(|c| o.extend(c.to_be_bytes()));
        o
    };
    let mut out = b"ASEF\0\x01\0\0".to_vec();
    out.extend((p.colors.len() as u32 + 2).to_be_bytes());
    let mut block = |kind: u16, body: &[u8]| {
        out.extend(kind.to_be_bytes());
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    };
    block(0xc001, &text(&p.name));
    for c in &p.colors {
        let mut b = text(&crate::app::hex(*c));
        b.extend(b"RGB ");
        c.iter().for_each(|v| b.extend(unit(*v).to_be_bytes()));
        // A process colour that is used everywhere.
        b.extend([0, 2]);
        block(1, &b);
    }
    block(0xc002, &[]);
    out
}

pub fn write_gpl(p: &Palette) -> Vec<u8> {
    let mut s = format!("GIMP Palette\nName: {}\n#\n", p.name.replace(['\n', '\r'], " "));
    for c in &p.colors {
        let b = c.map(|v| (unit(v) * 255.0).round() as u8);
        s += &format!("{:3} {:3} {:3}\t{}\n", b[0], b[1], b[2], crate::app::hex(*c));
    }
    s.into_bytes()
}

// ---------- gradients ----------

/// A colour in any of Photoshop's descriptor models.
fn any_color(v: &Val) -> Option<[f32; 3]> {
    let c = v.get("Clr ")?;
    let n = |k: &str| c.num(k);
    if let (Some(r), Some(g), Some(b)) = (n("Rd  "), n("Grn "), n("Bl  ")) {
        return Some([r, g, b].map(|v| unit(v / 255.0)));
    }
    if let (Some(h), Some(s), Some(b)) = (n("H   "), n("Strt"), n("Brgh")) {
        return Some(hsv_to_rgb(h / 360.0, unit(s / 100.0), unit(b / 100.0)));
    }
    if let (Some(c), Some(m), Some(y), Some(k)) = (n("Cyn "), n("Mgnt"), n("Ylw "), n("Blck")) {
        return Some(cmyk_to_rgb([c, m, y, k].map(|v| unit(v / 100.0))));
    }
    if let (Some(l), Some(a), Some(b)) = (n("Lmnc"), n("A   "), n("B   ")) {
        return Some(lab_to_rgb(l, a, b));
    }
    n("Gry ").map(|g| [1.0 - unit(g / 100.0); 3])
}

/// Photoshop gradients. Those made of noise are left out.
pub fn read_grd(d: &[u8]) -> Option<Vec<(String, Stops)>> {
    let mut r = R(d);
    if r.take(4)? != b"8BGR" || r.u16()? != 5 || r.u32()? != 16 {
        return None;
    }
    let v = r.object(0)?;
    let Some(Val::List(list)) = v.get("GrdL") else { return None };
    let out: Vec<_> = list
        .iter()
        .take(MOST)
        .filter_map(|g| {
            let g = g.get("Grad")?;
            let name = match g.get("Nm  ") {
                // Photoshop's own ones are named "$$$/Defaults/...=Name".
                Some(Val::Text(t)) => t.rsplit('=').next().unwrap_or_default().trim().to_string(),
                _ => String::new(),
            };
            Some((name, crate::fillpsd::stops(g, any_color)?))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// A GIMP gradient: segments, each with a middle and a way to blend.
pub fn read_ggr(t: &str) -> Option<(String, Stops)> {
    let mut lines = t.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next()? != "GIMP Gradient" {
        return None;
    }
    let mut line = lines.next()?;
    let mut name = String::new();
    if let Some(n) = line.strip_prefix("Name:") {
        name = n.trim().to_string();
        line = lines.next()?;
    }
    let count: usize = line.parse().ok()?;
    let mut stops: Stops = Vec::new();
    for line in lines.take(count.min(MOST)) {
        let v: Vec<f32> = line.split_whitespace().map_while(|x| x.parse().ok()).filter(|x: &f32| x.is_finite()).collect();
        if v.len() < 11 {
            return None;
        }
        let (a, m, b) = (unit(v[0]), unit(v[1]), unit(v[2]));
        let (ca, cb) = ([v[3], v[4], v[5], v[6]].map(unit), [v[7], v[8], v[9], v[10]].map(unit));
        let (kind, model) = (v.get(11).map_or(0, |v| *v as i32), v.get(12).map_or(0, |v| *v as i32));
        let mid = if b > a { ((m - a) / (b - a)).clamp(0.0, 1.0) } else { 0.5 };
        // A straight blend needs its ends and the middle, a curve some more points.
        let at: Vec<f32> = match (kind, model) {
            (0, 0) if (mid - 0.5).abs() < 1e-3 => vec![0.0, 1.0],
            (0, 0) => vec![0.0, mid, 1.0],
            (5, _) => vec![0.0, mid, mid, 1.0],
            _ => (0..=8).map(|i| i as f32 / 8.0).collect(),
        };
        let steps = at.len();
        for (i, x) in at.into_iter().enumerate() {
            let even = if mid <= 0.0 { 0.5 + 0.5 * x } else if x <= mid { 0.5 * x / mid } else { 0.5 + 0.5 * (x - mid) / (1.0 - mid).max(1e-6) };
            let f = match kind {
                1 => x.max(1e-6).powf(0.5f32.ln() / mid.clamp(1e-3, 0.999).ln()),
                2 => (1.0 - (std::f32::consts::PI * even).cos()) * 0.5,
                3 => (1.0 - (even - 1.0).powi(2)).max(0.0).sqrt(),
                4 => 1.0 - (1.0 - even * even).max(0.0).sqrt(),
                5 => (i * 2 / steps) as f32,
                _ => even,
            };
            let mut c: [f32; 4] = std::array::from_fn(|k| ca[k] + (cb[k] - ca[k]) * f);
            if model != 0 {
                // Around the colour wheel, against the clock or with it.
                let (p, q) = (crate::app::rgb_to_hsv([ca[0], ca[1], ca[2]]), crate::app::rgb_to_hsv([cb[0], cb[1], cb[2]]));
                let dh = if model == 1 { (q[0] - p[0]).rem_euclid(1.0) } else { -(p[0] - q[0]).rem_euclid(1.0) };
                let rgb = hsv_to_rgb(p[0] + dh * f, p[1] + (q[1] - p[1]) * f, p[2] + (q[2] - p[2]) * f);
                c[..3].copy_from_slice(&rgb);
            }
            let s = (a + (b - a) * x, c);
            if stops.last() != Some(&s) {
                stops.push(s);
            }
        }
    }
    if stops.len() < 2 {
        return None;
    }
    crate::fill::thin(&mut stops);
    Some((name, stops))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::W;

    fn near(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.004)
    }

    #[test]
    fn palettes_survive_their_files() {
        let p = Palette { name: "Sea and \u{df}and".into(), colors: vec![[1.0, 0.5, 0.0], [0.0, 0.2, 0.8], [0.0; 3]] };
        let (aco, ase, gpl) = (write_aco(&p), write_ase(&p), write_gpl(&p));
        for q in [read_aco(&aco, "x").unwrap(), read_ase(&ase, "x").unwrap(), crate::app::parse_gpl(std::str::from_utf8(&gpl).unwrap(), "x").unwrap()] {
            assert!(q.colors.len() == 3 && q.colors.iter().zip(&p.colors).all(|(a, b)| near(a, b)), "{q:?}");
        }
        assert_eq!(read_ase(&ase, "x").unwrap().name, p.name);
        for d in [&aco, &ase] {
            for n in 0..d.len() {
                let _ = (read_aco(&d[..n], ""), read_ase(&d[..n], ""));
            }
        }
        assert!(read_aco(b"\0\x01\xff\xff", "").is_none() && read_ase(b"ASEF\0\x01\0\0\xff\xff\xff\xff\0\x01\xff\xff\xff\xff", "").is_none());
    }

    #[test]
    fn swatches_in_other_colour_models_are_understood() {
        let mut d = vec![0, 1, 0, 4];
        for v in [[1u16, 0, 65535, 65535, 0], [2, 65535, 0, 0, 65535], [8, 5000, 0, 0, 0], [7, 10000, 0, 0, 0]] {
            v.iter().for_each(|x| d.extend(x.to_be_bytes()));
        }
        let c = read_aco(&d, "").unwrap().colors;
        assert!(near(&c[0], &[1.0, 0.0, 0.0]) && near(&c[1], &[1.0, 0.0, 0.0]) && near(&c[2], &[0.5; 3]) && near(&c[3], &[1.0; 3]), "{c:?}");
    }

    #[test]
    fn photoshop_gradients_are_read() {
        let mut w = W::default();
        w.0.extend(b"8BGR\0\x05");
        w.u32(16);
        w.head("null", 1);
        w.item("GrdL", b"VlLs");
        w.u32(1);
        w.0.extend_from_slice(b"Objc");
        w.head("Grdn", 1);
        w.item("Grad", b"Objc");
        w.head("Grdn", 5);
        w.text("Nm  ", "$$$/Defaults/Gradients/Fire=Fire");
        w.choice("GrdF", "GrdF", "CstS");
        w.number("Intr", 4096.0);
        w.item("Clrs", b"VlLs");
        w.u32(3);
        for (i, at) in [0, 1024, 4096].into_iter().enumerate() {
            w.0.extend_from_slice(b"Objc");
            w.head("Clrt", 4);
            if i == 1 {
                w.item("Clr ", b"Objc");
                w.head("CMYC", 4);
                for (k, v) in [("Cyn ", 0.0), ("Mgnt", 100.0), ("Ylw ", 100.0), ("Blck", 0.0)] {
                    w.number(k, v);
                }
            } else {
                w.color([i as f32 / 2.0, 0.0, 1.0]);
            }
            w.choice("Type", "Clry", "UsrS");
            w.long("Lctn", at);
            w.long("Mdpn", 50);
        }
        w.item("Trns", b"VlLs");
        w.u32(2);
        for (at, o) in [(0, 100.0), (4096, 0.0)] {
            w.0.extend_from_slice(b"Objc");
            w.head("TrnS", 3);
            w.unit("Opct", b"#Prc", o);
            w.long("Lctn", at);
            w.long("Mdpn", 50);
        }
        let v = read_grd(&w.0).unwrap();
        assert!(v.len() == 1 && v[0].0 == "Fire" && v[0].1.len() == 3, "{v:?}");
        assert!(near(&v[0].1[1].1, &[1.0, 0.0, 0.0, 0.75]) && v[0].1[1].0 == 0.25 && v[0].1[2].1[3] == 0.0, "{v:?}");
        for n in 0..w.0.len() {
            let _ = read_grd(&w.0[..n]);
        }
    }

    #[test]
    fn gimp_gradients_are_read() {
        let t = "GIMP Gradient\nName: Test\n3\n0.0 0.25 0.5 1 0 0 1 0 1 0 1 0 0\n0.5 0.6 0.7 0 1 0 1 0 0 1 0 0 0\n0.7 0.85 1.0 0 0 1 0 1 1 1 1 2 0 0 0";
        let (name, s) = read_ggr(t).unwrap();
        assert_eq!(name, "Test");
        assert!(s.windows(2).all(|w| w[0].0 <= w[1].0) && near(&s[0].1, &[1.0, 0.0, 0.0, 1.0]), "{s:?}");
        // The curved last part is half way in its middle.
        let mid = s.iter().find(|p| (p.0 - 0.85).abs() < 0.001).unwrap();
        assert!(near(&mid.1, &[0.5, 0.5, 1.0, 0.5]), "{mid:?}");
        for bad in ["", "GIMP Gradient", "GIMP Gradient\nName: a\n9999999\n", "GIMP Gradient\n1\n0 0 0", "GIMP Gradient\n1\nnan nan nan 0 0 0 0 0 0 0 0"] {
            assert!(read_ggr(bad).is_none(), "{bad}");
        }
    }
}
