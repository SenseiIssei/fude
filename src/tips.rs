//! Brush tips and paper textures: built-in shapes drawn on the CPU once, and pictures
//! made from a selection. Both end up as small one-byte textures the stamp shader reads
//! (128 x 128 for the tip, 256 x 256 for the paper), so they cost 80 KB of video memory
//! in total whatever the brush.

use crate::brush::{tips_dir, TEX_IMAGE, TIP_HAIRS, TIP_IMAGE};
use crate::gpu::{PAPER_SIZE, TIP_SIZE};

/// Small deterministic random numbers, the same pattern every time.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// Adds a soft dot (centre and radius in pixels) to a coverage buffer.
fn dot(buf: &mut [f32], size: u32, cx: f32, cy: f32, r: f32, v: f32) {
    let s = size as i32;
    let (x0, x1) = (((cx - r - 1.0).floor() as i32).max(0), ((cx + r + 1.0).ceil() as i32).min(s - 1));
    let (y0, y1) = (((cy - r - 1.0).floor() as i32).max(0), ((cy + r + 1.0).ceil() as i32).min(s - 1));
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let a = (r + 0.5 - d).clamp(0.0, 1.0) * v;
            let p = &mut buf[(y * s + x) as usize];
            *p = (*p + a - *p * a).min(1.0);
        }
    }
}

fn to_bytes(buf: &[f32]) -> Vec<u8> {
    buf.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect()
}

/// The tip texture for a brush, None for the plain round tip (drawn from the hardness).
pub fn tip_pixels(kind: u32, file: &str) -> Option<Vec<u8>> {
    let n = TIP_SIZE;
    let c = n as f32 * 0.5;
    let mut buf = vec![0f32; (n * n) as usize];
    let mut rng = Rng(0x9e37_79b9 ^ kind);
    match kind {
        1 => {
            // Square with a one pixel soft edge.
            let e = c - 2.0;
            for y in 0..n {
                for x in 0..n {
                    let d = (x as f32 + 0.5 - c).abs().max((y as f32 + 0.5 - c).abs());
                    buf[(y * n + x) as usize] = (e + 0.5 - d).clamp(0.0, 1.0);
                }
            }
        }
        2 => {
            // Bristles: many thin hairs of different strength inside the circle.
            for _ in 0..70 {
                let a = rng.next() * std::f32::consts::TAU;
                let r = rng.next().sqrt() * (c - 8.0);
                dot(&mut buf, n, c + a.cos() * r, c + a.sin() * r, 2.0 + rng.next() * 4.0, 0.45 + rng.next() * 0.55);
            }
        }
        3 => {
            // Splatter: drops of every size, denser towards the middle.
            for _ in 0..45 {
                let a = rng.next() * std::f32::consts::TAU;
                let r = rng.next().powf(0.8) * (c - 10.0);
                dot(&mut buf, n, c + a.cos() * r, c + a.sin() * r, 1.5 + rng.next().powi(3) * 12.0, 1.0);
            }
        }
        4 => {
            // Rake: a row of seven round teeth.
            for k in 0..7 {
                let x = 10.0 + k as f32 * (n as f32 - 20.0) / 6.0;
                dot(&mut buf, n, x, c, 7.0, 1.0);
            }
        }
        TIP_HAIRS => return Some(hairs(file)),
        TIP_IMAGE => return load_gray(file, n, true),
        _ => return None,
    }
    Some(to_bytes(&buf))
}

/// Hairs seen from below: each a little dome as high as the hair is long, so the lower the
/// brush is held the more of them touch and the wider each one gets. `spec` is what
/// `Brush::tip_picture` made: how many there are and how thick, both 0..1.
fn hairs(spec: &str) -> Vec<u8> {
    let mut f = spec.split(' ').skip(1).map(|v| v.parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0));
    let (many, thick) = match (f.next().unwrap_or(0.0), f.next().unwrap_or(0.0)) {
        (0.0, 0.0) => (0.4, 0.4),
        v => v,
    };
    let n = TIP_SIZE as i32;
    let c = n as f32 * 0.5;
    let mut buf = vec![0f32; (n * n) as usize];
    let mut rng = Rng(0x2545_f491);
    let count = (14.0 + many * many * 280.0) as usize;
    let size = 1.6 + thick * 6.0;
    for _ in 0..count {
        let a = rng.next() * std::f32::consts::TAU;
        let out = rng.next().sqrt();
        let r = size * (0.6 + rng.next() * 0.8);
        // The hairs in the middle are a bit longer.
        let long = (0.35 + 0.65 * rng.next()) * (1.0 - 0.25 * out);
        let (x, y) = (c + a.cos() * out * (c - r - 2.0), c + a.sin() * out * (c - r - 2.0));
        for py in ((y - r).floor() as i32).max(0)..=((y + r).ceil() as i32).min(n - 1) {
            for px in ((x - r).floor() as i32).max(0)..=((x + r).ceil() as i32).min(n - 1) {
                let d = (px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y) / r;
                let p = &mut buf[(py * n + px) as usize];
                *p = p.max(long * (1.0 - d * d));
            }
        }
    }
    // The longest hair touches first, at the lightest touch.
    let top = buf.iter().cloned().fold(1e-3, f32::max);
    buf.iter_mut().for_each(|v| *v /= top);
    to_bytes(&buf)
}

/// The paper texture for a brush, None for the built-in noise grain.
pub fn paper_pixels(kind: u32, file: &str) -> Option<Vec<u8>> {
    let n = PAPER_SIZE;
    let mut buf = vec![0f32; (n * n) as usize];
    let mut rng = Rng(0x85eb_ca6b ^ kind);
    let tau = std::f32::consts::TAU;
    match kind {
        1 => {
            // Canvas: a woven pattern of threads going over and under.
            let t = 16.0;
            for y in 0..n {
                for x in 0..n {
                    let (fx, fy) = (x as f32 / t, y as f32 / t);
                    let warp = (fx * tau).sin().abs();
                    let weft = (fy * tau).sin().abs();
                    let over = ((fx.floor() + fy.floor()) as i32 & 1) == 0;
                    let v = if over { 0.35 + 0.65 * warp * (0.6 + 0.4 * weft) } else { 0.35 + 0.65 * weft * (0.6 + 0.4 * warp) };
                    buf[(y * n + x) as usize] = v;
                }
            }
        }
        2 => {
            // Paper fibres: a bright base with many short dark strands, wrapped at the edges.
            buf.fill(0.95);
            for _ in 0..900 {
                let (mut x, mut y) = (rng.next() * n as f32, rng.next() * n as f32);
                let a = rng.next() * tau;
                let (dx, dy) = (a.cos(), a.sin());
                let len = 6.0 + rng.next() * 18.0;
                let v = 0.15 + rng.next() * 0.35;
                let mut s = 0.0;
                while s < len {
                    let (ix, iy) = ((x as i32).rem_euclid(n as i32) as u32, (y as i32).rem_euclid(n as i32) as u32);
                    let p = &mut buf[(iy * n + ix) as usize];
                    *p = (*p - v).max(0.1);
                    x += dx;
                    y += dy;
                    s += 1.0;
                }
            }
        }
        3 => {
            // Sponge: cells around scattered points (distance to the nearest), wrapped.
            let pts: Vec<[f32; 2]> = (0..60).map(|_| [rng.next() * n as f32, rng.next() * n as f32]).collect();
            for y in 0..n {
                for x in 0..n {
                    let mut best = f32::MAX;
                    for p in &pts {
                        let mut dx = (x as f32 - p[0]).abs();
                        let mut dy = (y as f32 - p[1]).abs();
                        dx = dx.min(n as f32 - dx);
                        dy = dy.min(n as f32 - dy);
                        best = best.min(dx * dx + dy * dy);
                    }
                    buf[(y * n + x) as usize] = (best.sqrt() / 18.0).clamp(0.0, 1.0);
                }
            }
        }
        TEX_IMAGE => return load_gray(file, n, false),
        _ => return None,
    }
    Some(to_bytes(&buf))
}

/// Reads a picture from the tips folder as one byte per pixel at `size` x `size`.
/// A tip keeps its proportions inside the square, a texture is stretched to fill it.
fn load_gray(file: &str, size: u32, keep_aspect: bool) -> Option<Vec<u8>> {
    // The name can come from a file of somebody else: nothing outside the folder of tips.
    if file.is_empty() || file.contains(['/', '\\', ':']) {
        return None;
    }
    let img = image::open(tips_dir().join(file)).ok()?.to_luma8();
    Some(fit_gray(img.as_raw(), img.width(), img.height(), size, keep_aspect))
}

/// Checks a tip or texture from somebody else's file and keeps it under a new name.
pub fn keep_picture(bytes: &[u8], k: usize) -> Result<String, String> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes));
    r.set_format(image::ImageFormat::Png);
    let mut limit = image::Limits::default();
    (limit.max_image_width, limit.max_image_height) = (Some(4096), Some(4096));
    limit.max_alloc = Some(64 << 20);
    r.limits(limit);
    let img = r.decode().map_err(|e| e.to_string())?.to_luma8();
    let dir = tips_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("set-{stamp}-{k}.png");
    img.save(dir.join(&name)).map_err(|e| e.to_string())?;
    Ok(name)
}

fn fit_gray(px: &[u8], w: u32, h: u32, size: u32, keep_aspect: bool) -> Vec<u8> {
    let img = image::GrayImage::from_raw(w, h, px.to_vec()).unwrap_or_else(|| image::GrayImage::new(1, 1));
    if !keep_aspect {
        return image::imageops::resize(&img, size, size, image::imageops::FilterType::Triangle).into_raw();
    }
    let k = (size as f32 - 4.0) / w.max(h) as f32;
    let (dw, dh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    let small = image::imageops::resize(&img, dw, dh, image::imageops::FilterType::Triangle);
    let mut out = image::GrayImage::new(size, size);
    image::imageops::overlay(&mut out, &small, ((size - dw) / 2) as i64, ((size - dh) / 2) as i64);
    out.into_raw()
}

/// Turns picked pixels (straight RGBA, `w` x `h`) into a tip or texture and saves
/// it as a PNG in the tips folder. A tip paints where the picture is dark and opaque,
/// a texture lets paint through where the picture is bright. Returns the file name.
pub fn save_from_pixels(rgba: &[u8], w: u32, h: u32, tip: bool) -> Result<String, String> {
    let gray: Vec<u8> = rgba
        .chunks_exact(4)
        .map(|p| {
            let a = p[3] as f32 / 255.0;
            let l = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
            let v = if tip { (1.0 - l) * a } else { l * a + (1.0 - a) };
            (v * 255.0).round() as u8
        })
        .collect();
    let size = if tip { TIP_SIZE } else { PAPER_SIZE };
    let px = fit_gray(&gray, w, h, size, tip);
    let dir = tips_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("{}-{stamp}.png", if tip { "tip" } else { "texture" });
    image::GrayImage::from_raw(size, size, px).ok_or("bad size")?.save(dir.join(&name)).map_err(|e| e.to_string())?;
    Ok(name)
}

/// Saves an imported tip (one byte per pixel, 255 where it paints) as a picture tip
/// in the tips folder; `k` keeps names apart within one import. Returns the file name.
pub fn save_tip_gray(px: &[u8], w: u32, h: u32, k: usize) -> Result<String, String> {
    let fitted = fit_gray(px, w, h, TIP_SIZE, true);
    let dir = tips_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("abr-{stamp}-{k}.png");
    image::GrayImage::from_raw(TIP_SIZE, TIP_SIZE, fitted).ok_or("bad size")?.save(dir.join(&name)).map_err(|e| e.to_string())?;
    Ok(name)
}

/// Saves an imported pattern as a texture, repeated `times` across and down so that its
/// proportions and seams survive in the square.
pub fn save_texture_gray(px: &[u8], w: u32, h: u32, times: [u32; 2], k: usize) -> Result<String, String> {
    let mut wide = Vec::with_capacity(px.len() * (times[0] * times[1]) as usize);
    for _ in 0..times[1] {
        for row in px.chunks_exact(w as usize) {
            (0..times[0]).for_each(|_| wide.extend_from_slice(row));
        }
    }
    let fitted = fit_gray(&wide, w * times[0], h * times[1], PAPER_SIZE, false);
    let dir = tips_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("abr-{stamp}-{k}-texture.png");
    image::GrayImage::from_raw(PAPER_SIZE, PAPER_SIZE, fitted).ok_or("bad size")?.save(dir.join(&name)).map_err(|e| e.to_string())?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_tips_and_textures_have_content() {
        assert!(tip_pixels(0, "").is_none());
        for k in 1..5 {
            let t = tip_pixels(k, "").unwrap();
            assert_eq!(t.len(), (TIP_SIZE * TIP_SIZE) as usize);
            assert!(t.iter().any(|&v| v > 200), "tip {k}");
            assert!(t.iter().any(|&v| v == 0), "tip {k}");
        }
        assert!(paper_pixels(0, "").is_none());
        for k in 1..4 {
            let p = paper_pixels(k, "").unwrap();
            assert_eq!(p.len(), (PAPER_SIZE * PAPER_SIZE) as usize);
            let (lo, hi) = (*p.iter().min().unwrap(), *p.iter().max().unwrap());
            assert!(hi - lo > 80, "texture {k}");
        }
    }

    #[test]
    fn tip_from_pixels_is_dark_where_painted() {
        // Left half black and opaque, right half transparent.
        let (w, h) = (20u32, 10u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w / 2 {
                px[((y * w + x) * 4 + 3) as usize] = 255;
            }
        }
        let gray: Vec<u8> = px.chunks_exact(4).map(|p| if p[3] > 0 { 255 } else { 0 }).collect();
        let t = fit_gray(&gray, w, h, TIP_SIZE, true);
        let mid = TIP_SIZE / 2;
        assert!(t[(mid * TIP_SIZE + mid - 20) as usize] > 200);
        assert!(t[(mid * TIP_SIZE + mid + 20) as usize] < 50);
    }
}
