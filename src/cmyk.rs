//! CMYK, for files that go to a printer or come from one. A document always stays RGB: on
//! export the flat picture becomes ink inside the buffer it is already in, and a CMYK file
//! becomes sRGB the same way when it is opened.

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use crate::depth::Depth;
use crate::icc::{self, in_parallel, DocProfile, Intent, Profile, Space, Transform};

/// Turns premultiplied RGBA into ink amounts (0 none, 255 full) in place, on white paper.
pub fn to_ink(px: &mut [u8], t: &Transform) {
    in_parallel(px, 4, |px| {
        let mut last = None;
        for p in px.chunks_exact_mut(4) {
            let c = [p[0], p[1], p[2]].map(|v| v.saturating_add(255 - p[3]));
            let ink = match last {
                Some((d, ink)) if d == c => ink,
                _ => t.rgb8(c).map(|v| (v * 255.0 + 0.5) as u8),
            };
            last = Some((c, ink));
            p.copy_from_slice(&ink);
        }
    });
}

/// How a file's ink amounts become sRGB.
pub struct Ink {
    t: Option<Transform>,
    /// Photoshop's own files store 255 for no ink.
    inverted: bool,
}

impl Ink {
    /// With the file's profile, or by a plain formula when it has none that works.
    pub fn new(profile: Option<Vec<u8>>, inverted: bool) -> Ink {
        let p = profile.and_then(|b| Profile::parse(b).ok()).filter(|p| p.space == Space::Cmyk);
        Ink { t: p.and_then(|p| Transform::new(&p, &icc::srgb(), Intent::Relative, true).ok()), inverted }
    }

    pub fn note(&self) -> &'static str {
        if self.t.is_some() {
            "its CMYK colours became sRGB"
        } else {
            "its CMYK colours became sRGB without a colour profile, so they are not exact"
        }
    }

    /// Four ink amounts become RGB with `alpha` (1 is full), in place.
    pub fn to_rgb(&self, d: Depth, px: &mut [u8], alpha: f32) {
        if d != Depth::U8 {
            return d.map(px, |c| {
                let c = if self.inverted { c.map(|v| 1.0 - v) } else { c }.map(|v| v.clamp(0.0, 1.0));
                let o = match &self.t {
                    Some(t) => t.color(c),
                    None => [0, 1, 2, 3].map(|k| (1.0 - c[k]) * (1.0 - c[3])),
                };
                [o[0], o[1], o[2], alpha]
            });
        }
        let alpha = (alpha * 255.0 + 0.5) as u8;
        in_parallel(px, 4, |px| {
            let mut last = None;
            for p in px.chunks_exact_mut(4) {
                let c = [p[0], p[1], p[2], p[3]];
                let rgb = match last {
                    Some((d, rgb)) if d == c => rgb,
                    _ => self.one(c),
                };
                last = Some((c, rgb));
                p.copy_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
            }
        });
    }

    fn one(&self, c: [u8; 4]) -> [u8; 3] {
        let c = if self.inverted { c.map(|v| 255 - v) } else { c };
        match &self.t {
            Some(t) => {
                let o = t.color(c.map(|v| v as f32 / 255.0));
                [o[0], o[1], o[2]].map(|v| (v * 255.0 + 0.5) as u8)
            }
            None => {
                let k = 255 - c[3] as u32;
                [c[0], c[1], c[2]].map(|v| (((255 - v as u32) * k + 127) / 255) as u8)
            }
        }
    }
}

/// Which press the picture is for.
pub struct Press {
    pub profile: Arc<Profile>,
    pub intent: Intent,
    pub bpc: bool,
}

/// Writes the flat picture (premultiplied RGBA in the document's colours) as a CMYK TIFF or
/// Photoshop file with the press' profile inside.
pub fn export(path: &Path, mut px: Vec<u8>, w: u32, h: u32, doc: &DocProfile, press: &Press, psd: bool) -> Result<(), String> {
    if press.profile.space != Space::Cmyk {
        return Err("the profile is not for CMYK".into());
    }
    if psd && (w > 30000 || h > 30000) {
        return Err("PSD files can be at most 30000 x 30000 pixels".into());
    }
    let t = Transform::new(&icc::or_srgb(doc), &press.profile, press.intent, press.bpc)?;
    to_ink(&mut px, &t);
    if psd {
        px.iter_mut().for_each(|v| *v = 255 - *v);
        return crate::io::write_atomic_with(path, |f| write_psd(f, &px, w, h, &press.profile.bytes));
    }
    use crate::tiff::{Alpha, Color, Spec};
    let spec = Spec { w, h, color: Color::Cmyk, alpha: Alpha::None, bits: 8, icc: Some(&press.profile.bytes), dpi: 72.0 };
    let stride = w as usize * 4;
    crate::io::write_atomic_with(path, |f| crate::tiff::write(f, &spec, |y, line| line.copy_from_slice(&px[y as usize * stride..][..stride])))
}

/// A Photoshop file with nothing but a background. One channel at a time is packed in memory.
fn write_psd<W: Write + Seek>(f: &mut W, px: &[u8], w: u32, h: u32, icc: &[u8]) -> std::io::Result<()> {
    f.write_all(b"8BPS\0\x01\0\0\0\0\0\0\0\x04")?;
    f.write_all(&h.to_be_bytes())?;
    f.write_all(&w.to_be_bytes())?;
    f.write_all(&[0, 8, 0, 4, 0, 0, 0, 0])?; // 8 bit, CMYK, no colour table
    let n = icc.len();
    f.write_all(&((12 + n + n % 2) as u32).to_be_bytes())?;
    f.write_all(b"8BIM")?;
    f.write_all(&crate::io::PSD_ICC.to_be_bytes())?;
    f.write_all(&[0, 0])?;
    f.write_all(&(n as u32).to_be_bytes())?;
    f.write_all(icc)?;
    f.write_all(&[0][..n % 2])?;
    // No layers. The picture is packed row by row, all row lengths come first.
    f.write_all(&[0, 0, 0, 0, 0, 1])?;
    let at = f.stream_position()?;
    let mut counts = Vec::with_capacity(h as usize * 8);
    f.write_all(&vec![0; h as usize * 8])?;
    let (mut row, mut data) = (Vec::new(), Vec::new());
    for ch in 0..4 {
        data.clear();
        crate::io::rle_rows(px, w as usize, ch, &mut row, &mut counts, &mut data);
        f.write_all(&data)?;
    }
    f.seek(SeekFrom::Start(at))?;
    f.write_all(&counts)?;
    f.seek(SeekFrom::End(0))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press() -> Press {
        Press { profile: Profile::parse(icc::tests::press_v2()).unwrap(), intent: Intent::Relative, bpc: true }
    }

    fn picture() -> Vec<u8> {
        // LittleCMS' colours for this press are known; the last pixel is empty paper.
        let c = [[200u8, 100, 50, 255], [128, 128, 128, 255], [230, 60, 40, 255], [0, 0, 0, 0]];
        (0..64 * 24).flat_map(|i| c[i % 64 / 16]).collect()
    }

    /// The same colours after the trip through this press, from LittleCMS.
    const BACK: [[f32; 3]; 4] = [[199.7, 100.4, 51.4], [128.5, 129.0, 128.8], [227.3, 66.8, 47.5], [254.0, 253.9, 253.9]];

    #[test]
    fn both_files_come_back_as_the_proof() {
        for (psd, name) in [(true, "psd"), (false, "tif")] {
            let path = std::env::temp_dir().join(format!("fude-cmyk-{}.{name}", std::process::id()));
            export(&path, picture(), 64, 24, &None, &press(), psd).unwrap();
            let px = if psd {
                let (doc, _) = crate::io::load_psd(&path).unwrap();
                assert_eq!((doc.w, doc.h, doc.layers.len()), (64, 24, 1));
                assert!(doc.profile.is_none() && doc.note.is_some_and(|n| !n.contains("without")));
                doc.layers.into_iter().next().unwrap().rgba
            } else {
                assert!(crate::tiff::note(&path).is_some_and(|n| n.contains("CMYK") && !n.contains("without")));
                crate::io::import_image(&path).unwrap().rgba
            };
            let _ = std::fs::remove_file(&path);
            assert_eq!(px.len(), 64 * 24 * 4);
            for (i, p) in px.chunks_exact(4).enumerate() {
                let want = BACK[i % 64 / 16];
                assert!((0..3).all(|k| (p[k] as f32 - want[k]).abs() < 2.6) && p[3] == 255, "{name} {i}: {p:?} {want:?}");
            }
        }
    }

    #[test]
    fn formula_without_a_profile() {
        let ink = Ink::new(None, true);
        let mut px = vec![255, 255, 255, 255, 0, 255, 255, 255, 255, 255, 255, 0, 255, 127, 0, 255];
        ink.to_rgb(Depth::U8, &mut px, 9.0 / 255.0);
        assert_eq!(px, [255, 255, 255, 9, 0, 255, 255, 9, 0, 0, 0, 9, 255, 127, 0, 9]);
        assert!(ink.note().contains("without"));
    }

    #[test]
    fn rgb_profiles_are_refused() {
        let p = Press { profile: icc::srgb(), intent: Intent::Relative, bpc: true };
        assert!(export(Path::new("never.tif"), vec![0; 4], 1, 1, &None, &p, false).is_err());
    }
}
