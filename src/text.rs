//! Text tool: draws text with a system font into premultiplied RGBA pixels.
//! Font files are read only while rendering and dropped right after.

use std::path::PathBuf;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};

/// Fonts offered in the text tool: shown name and file name in the Windows fonts folder.
const KNOWN: [(&str, &str); 16] = [
    ("Segoe UI", "segoeui.ttf"),
    ("Segoe UI Bold", "segoeuib.ttf"),
    ("Segoe UI Light", "segoeuil.ttf"),
    ("Arial", "arial.ttf"),
    ("Arial Bold", "arialbd.ttf"),
    ("Times New Roman", "times.ttf"),
    ("Georgia", "georgia.ttf"),
    ("Verdana", "verdana.ttf"),
    ("Tahoma", "tahoma.ttf"),
    ("Consolas", "consola.ttf"),
    ("Comic Sans MS", "comic.ttf"),
    ("Impact", "impact.ttf"),
    ("Trebuchet MS", "trebuc.ttf"),
    ("Segoe Print", "segoepr.ttf"),
    ("Segoe Script", "segoesc.ttf"),
    ("Yu Gothic", "YuGothR.ttc"),
];

fn fonts_dir() -> PathBuf {
    let win = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    win.join("Fonts")
}

/// The fonts from the list that exist on this machine.
pub fn fonts() -> Vec<(&'static str, PathBuf)> {
    let dir = fonts_dir();
    KNOWN.iter().map(|(n, f)| (*n, dir.join(f))).filter(|(_, p)| p.exists()).collect()
}

pub struct Rendered {
    pub w: u32,
    pub h: u32,
    /// Premultiplied RGBA.
    pub rgba: Vec<u8>,
    /// Where the first line's baseline meets the alignment edge (left, middle or right),
    /// in image pixels: put this on the point that was clicked.
    pub origin: [f32; 2],
}

/// Fonts tried, in order, for characters the chosen font does not have (Japanese,
/// Chinese, Korean, symbols). Each is read only when a character needs it.
const FALLBACK: [&str; 4] = ["YuGothR.ttc", "msyh.ttc", "malgun.ttf", "seguisym.ttf"];

/// The chosen font plus whichever fallbacks the text needed so far.
struct Faces {
    fonts: Vec<FontVec>,
    /// Fallback files not tried yet.
    next: usize,
}

impl Faces {
    /// The font and glyph that draw `c`: the chosen font first, then the fallbacks.
    fn glyph(&mut self, c: char) -> (usize, ab_glyph::GlyphId) {
        if c.is_control() {
            return (0, self.fonts[0].glyph_id(c));
        }
        for (k, f) in self.fonts.iter().enumerate() {
            let id = f.glyph_id(c);
            if id.0 != 0 {
                return (k, id);
            }
        }
        while self.next < FALLBACK.len() {
            let file = fonts_dir().join(FALLBACK[self.next]);
            self.next += 1;
            let Some(f) = std::fs::read(file).ok().and_then(|b| FontVec::try_from_vec_and_index(b, 0).ok()) else { continue };
            let id = f.glyph_id(c);
            self.fonts.push(f);
            if id.0 != 0 {
                return (self.fonts.len() - 1, id);
            }
        }
        (0, self.fonts[0].glyph_id(c))
    }
}

/// Lays out `text` (lines split at newlines) and draws it. `align`: 0 left, 1 centre,
/// 2 right. None when the font cannot be read or the text is empty.
pub fn render(font: &std::path::Path, text: &str, size: f32, color: [f32; 3], align: u8) -> Option<Rendered> {
    if text.trim().is_empty() {
        return None;
    }
    let bytes = std::fs::read(font).ok()?;
    let mut faces = Faces { fonts: vec![FontVec::try_from_vec_and_index(bytes, 0).ok()?], next: 0 };
    let scale = PxScale::from(size.max(1.0));
    let lines: Vec<&str> = text.split('\n').collect();
    // Each line as (font, glyph, x) with kerning inside one font, plus its width.
    let mut laid: Vec<(Vec<(usize, ab_glyph::GlyphId, f32)>, f32)> = Vec::with_capacity(lines.len());
    for l in &lines {
        let mut x = 0.0;
        let mut prev: Option<(usize, ab_glyph::GlyphId)> = None;
        let mut glyphs = Vec::with_capacity(l.len());
        for c in l.chars() {
            let (k, id) = faces.glyph(c);
            let sf = faces.fonts[k].as_scaled(scale);
            if let Some((pk, p)) = prev {
                if pk == k {
                    x += sf.kern(p, id);
                }
            }
            glyphs.push((k, id, x));
            x += sf.h_advance(id);
            prev = Some((k, id));
        }
        laid.push((glyphs, x));
    }
    let sf = faces.fonts[0].as_scaled(scale);
    let line_h = (sf.height() + sf.line_gap()).ceil();
    let ascent = sf.ascent();
    let pad = (size * 0.25).ceil();
    let w = (laid.iter().map(|l| l.1).fold(0.0, f32::max) + pad * 2.0).ceil() as u32;
    let h = (line_h * lines.len() as f32 + pad * 2.0).ceil() as u32;
    let (w, h) = (w.clamp(1, 16384), h.clamp(1, 16384));
    let mut cov = vec![0f32; (w * h) as usize];
    for (row, (glyphs, lw)) in laid.iter().enumerate() {
        let x0 = pad
            + match align {
                1 => (w as f32 - pad * 2.0 - lw) * 0.5,
                2 => w as f32 - pad * 2.0 - lw,
                _ => 0.0,
            };
        let base = pad + row as f32 * line_h + ascent;
        for &(k, id, x) in glyphs {
            let g = id.with_scale_and_position(scale, ab_glyph::point(x0 + x, base));
            let Some(o) = faces.fonts[k].outline_glyph(g) else { continue };
            let b = o.px_bounds();
            o.draw(|gx, gy, v| {
                let px = b.min.x as i32 + gx as i32;
                let py = b.min.y as i32 + gy as i32;
                if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                    let c = &mut cov[(py as u32 * w + px as u32) as usize];
                    *c = (*c + v).min(1.0);
                }
            });
        }
    }
    // The font files go before the image is built.
    drop(laid);
    drop(faces);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for (i, &a) in cov.iter().enumerate() {
        if a > 0.0 {
            let p = &mut rgba[i * 4..i * 4 + 4];
            for k in 0..3 {
                p[k] = (color[k] * a * 255.0).round() as u8;
            }
            p[3] = (a * 255.0).round() as u8;
        }
    }
    let ox = match align {
        1 => w as f32 * 0.5,
        2 => w as f32 - pad,
        _ => pad,
    };
    Some(Rendered { w, h, rgba, origin: [ox, pad + ascent] })
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_with_a_system_font() {
        let Some((_, path)) = super::fonts().into_iter().next() else { return };
        let r = super::render(&path, "Fude\nAb", 40.0, [1.0, 0.0, 0.0], 0).expect("rendered");
        assert!(r.w > 40 && r.h > 80);
        assert!(r.rgba.chunks_exact(4).any(|p| p[3] == 255 && p[0] == 255));
    }

    #[test]
    fn missing_characters_come_from_a_fallback_font() {
        let Some((_, path)) = super::fonts().into_iter().find(|f| f.0 == "Segoe UI") else { return };
        if !super::fonts_dir().join("YuGothR.ttc").exists() {
            return;
        }
        // Segoe UI has no kanji: drawn from Yu Gothic it has far more ink than the empty
        // box a private-use character (in no font) gets.
        let ink = |t: &str| super::render(&path, t, 60.0, [1.0; 3], 0).expect("rendered").rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
        let (kanji, empty) = (ink("筆"), ink("\u{10fffd}"));
        assert!(kanji > empty * 2, "{kanji} vs {empty}");
    }
}

