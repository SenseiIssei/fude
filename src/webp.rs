//! WebP: opens lossy and lossless files, exports lossless ones.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use image::ImageEncoder;
use image::codecs::webp::{WebPDecoder, WebPEncoder};

use crate::icc::{self, DocProfile};

/// The format has 14 bits for each side.
const MAX_SIDE: u32 = 16384;

/// The flat picture (premultiplied RGBA) as a lossless WebP, with alpha only where it is
/// needed and the document's colour profile.
pub fn export(path: &Path, mut rgba: Vec<u8>, w: u32, h: u32, profile: &DocProfile) -> Result<(), String> {
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("WebP pictures can be at most {MAX_SIDE} pixels on a side"));
    }
    crate::io::whole(&rgba, w, h, 4)?;
    let color = if rgba.chunks_exact(4).all(|p| p[3] == 255) {
        // Close up the gaps in place instead of a second buffer.
        for i in 0..rgba.len() / 4 {
            rgba.copy_within(i * 4..i * 4 + 3, i * 3);
        }
        rgba.truncate(rgba.len() / 4 * 3);
        image::ExtendedColorType::Rgb8
    } else {
        crate::io::unpremultiply(&mut rgba);
        image::ExtendedColorType::Rgba8
    };
    crate::io::write_atomic_with(path, |f| {
        let mut enc = WebPEncoder::new_lossless(f);
        enc.set_icc_profile(icc::or_srgb(profile).bytes.clone()).map_err(std::io::Error::other)?;
        enc.encode(&rgba, w, h, color).map_err(std::io::Error::other)
    })
}

/// What opening left aside, for the status line (None for other files).
pub fn note(path: &Path) -> Option<&'static str> {
    if !path.extension()?.eq_ignore_ascii_case("webp") {
        return None;
    }
    let animated = WebPDecoder::new(BufReader::new(File::open(path).ok()?)).ok()?.has_animation();
    animated.then_some("it is animated, this is the first frame")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("fude-webp-{name}-{}.webp", std::process::id()))
    }

    #[test]
    fn export_is_lossless() {
        let (w, h) = (131u32, 57u32);
        for alpha in [false, true] {
            // Display P3 with alpha, sRGB (None) without.
            let profile = if alpha { icc::builtin(1) } else { None };
            let mut px: Vec<u8> = (0..w * h).flat_map(|i| [i as u8, (i / 3) as u8, (i * 7) as u8, if alpha { (i / 9) as u8 } else { 255 }]).collect();
            crate::io::premultiply(&mut px);
            let p = temp(if alpha { "alpha" } else { "solid" });
            export(&p, px.clone(), w, h, &profile).unwrap();
            let back = crate::io::import_image(&p);
            let _ = std::fs::remove_file(&p);
            let back = back.unwrap();
            assert_eq!((back.w, back.h), (w, h));
            assert_eq!(back.color.profile, profile);
            assert!(px.iter().zip(&back.rgba).all(|(a, b)| a.abs_diff(*b) <= alpha as u8));
        }
        assert!(export(&temp("big"), vec![255; 16385 * 4], 16385, 1, &None).unwrap_err().contains("16384"));
    }

    /// Files written by libwebp, next to what libwebp reads from them.
    #[test]
    fn libwebp_files_read() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/webp");
        for (name, most) in [("lossy", 2u8), ("lossy-alpha", 2), ("lossless-alpha", 0), ("animated", 0)] {
            let f = dir.join(name).with_extension("webp");
            let got = crate::io::import_image(&f).unwrap();
            let want = crate::io::import_image(&f.with_extension("png")).unwrap();
            assert_eq!((got.w, got.h), (want.w, want.h), "{name}");
            let off = got.rgba.iter().zip(&want.rgba).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(off <= most, "{name} is off by {off}");
            assert_eq!(note(&f).is_some(), name == "animated");
        }
    }

    #[test]
    fn damaged_files_say_so() {
        let whole = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/webp/animated.webp")).unwrap();
        let p = temp("cut");
        for n in (0..whole.len() - 1).step_by(whole.len() / 40 + 1) {
            std::fs::write(&p, &whole[..n]).unwrap();
            let _ = (crate::io::import_image(&p), note(&p));
        }
        std::fs::write(&p, &whole[..20]).unwrap();
        assert!(crate::io::import_image(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
