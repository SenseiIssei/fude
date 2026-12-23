//! What every reader checks before it asks for memory. A damaged file can claim any size,
//! and running out of memory ends the program, so sizes are held against the file itself
//! and against what the computer has left.

use image::ImageDecoder;

use crate::depth::Depth;

/// The largest side of a document: what graphics cards take as one texture.
pub const MAX_SIDE: u32 = 16384;

/// Deflate never packs tighter than this.
const DEFLATE: u64 = 1032;

/// Pictures up to this many bytes are opened whatever the file's length says.
const SMALL: u64 = 64 << 20;

const DAMAGED: &str = "the file is damaged: it is too short for the picture size it gives";

/// Checks a document's size. `file` is the length of the whole file, which in every
/// layered format also holds the flattened picture or full size layers, `d` is the depth
/// of its pixels.
pub fn document(w: u32, h: u32, d: Depth, file: u64) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err(format!("{w} x {h} is not a picture size"));
    }
    fits(w, h, MAX_SIDE)?;
    packed(w as u64 * h as u64 * d.bytes() as u64, file)
}

/// Whether a picture can be a document at all; `max` is the graphics card's limit.
pub fn fits(w: u32, h: u32, max: u32) -> Result<(), String> {
    let max = max.min(MAX_SIDE);
    if w > max || h > max {
        return Err(format!("{w} x {h} is too large, a side can have up to {max} pixels"));
    }
    Ok(())
}

/// Whether `bytes` of pixels can come out of `file` packed ones.
pub fn packed(bytes: u64, file: u64) -> Result<(), String> {
    if bytes > SMALL && bytes / DEFLATE > file { Err(DAMAGED.into()) } else { Ok(()) }
}

/// Checks that `bytes` more can be had, with some left for everything else.
pub fn room(bytes: u64) -> Result<(), String> {
    const SPARE: u64 = 256 << 20;
    // Small requests are not worth asking for.
    if bytes >= 1 << 20 && free().is_some_and(|f| f < bytes.saturating_add(SPARE)) {
        return Err("there is not enough memory left to open it".into());
    }
    Ok(())
}

/// Memory Windows would still hand out, the page file included.
#[cfg(windows)]
fn free() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure has its length set, as the call wants.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullAvailPageFile)
}

#[cfg(not(windows))]
fn free() -> Option<u64> {
    None
}

/// An opacity read from a file. "NaN" is a number to the parser but not to anyone else.
pub fn unit(v: f32) -> f32 {
    if v.is_nan() { 1.0 } else { v.clamp(0.0, 1.0) }
}

/// A PNG that must be exactly `w` x `h`: looked at before any pixel is unpacked.
pub fn png(b: &[u8], w: u32, h: u32) -> Result<image::DynamicImage, String> {
    image::DynamicImage::from_decoder(png_reader(b, w, h)?).map_err(|e| e.to_string())
}

/// The same, not unpacked yet.
pub fn png_reader(b: &[u8], w: u32, h: u32) -> Result<image::codecs::png::PngDecoder<std::io::Cursor<&[u8]>>, String> {
    checked(b, |pw, ph| if (pw, ph) == (w, h) { Ok(()) } else { Err("a layer's size does not match the document".into()) })
}

/// A PNG whose size `fine` accepts.
pub fn any_png(b: &[u8], fine: impl FnOnce(u32, u32) -> Result<(), String>) -> Result<image::DynamicImage, String> {
    image::DynamicImage::from_decoder(checked(b, fine)?).map_err(|e| e.to_string())
}

/// Bytes a picture takes while it becomes RGBA: as it comes out of the file and as a layer
/// of its depth, which is 16 bit for a finer file when `deep`.
pub fn unpacked(dec: &impl ImageDecoder, deep: bool) -> u64 {
    let (w, h) = dec.dimensions();
    let c = dec.color_type();
    let d = if deep && c.bytes_per_pixel() / c.channel_count() == 2 { Depth::U16 } else { Depth::U8 };
    dec.total_bytes() + w as u64 * h as u64 * d.bytes() as u64
}

fn checked(b: &[u8], fine: impl FnOnce(u32, u32) -> Result<(), String>) -> Result<image::codecs::png::PngDecoder<std::io::Cursor<&[u8]>>, String> {
    let dec = image::codecs::png::PngDecoder::with_limits(std::io::Cursor::new(b), image::Limits::no_limits()).map_err(|e| e.to_string())?;
    let (w, h) = dec.dimensions();
    fine(w, h)?;
    if dec.total_bytes() / DEFLATE > b.len() as u64 {
        return Err("a layer is damaged".into());
    }
    room(unpacked(&dec, true))?;
    Ok(dec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_held_against_the_file() {
        // A blank 16384 x 16384 picture still takes a megabyte packed.
        assert!(document(MAX_SIDE, MAX_SIDE, Depth::U8, 2 << 20).is_ok());
        assert!(document(MAX_SIDE, MAX_SIDE, Depth::U8, 100_000).unwrap_err().contains("damaged"));
        // With more bits the same picture needs a longer file.
        assert!(document(MAX_SIDE, MAX_SIDE, Depth::U16, 5 << 19).is_ok());
        assert!(document(MAX_SIDE, MAX_SIDE, Depth::U16, 3 << 19).is_err());
        assert!(document(MAX_SIDE, MAX_SIDE, Depth::F32, 5 << 20).is_ok());
        assert!(document(MAX_SIDE, MAX_SIDE, Depth::F32, 3 << 20).is_err());
        assert!(document(4000, 4000, Depth::U8, 500).is_ok());
        assert!(document(0, 5, Depth::U8, 1 << 30).is_err());
        assert!(document(MAX_SIDE + 1, 5, Depth::U8, 1 << 30).unwrap_err().contains("too large"));
        assert!(fits(9000, 10, 8192).is_err());
        assert!(room(1 << 20).is_ok());
        assert!(room(u64::MAX).is_err() || cfg!(not(windows)));
        assert_eq!((unit(f32::NAN), unit(-2.0), unit(f32::INFINITY)), (1.0, 0.0, 1.0));
    }
}
