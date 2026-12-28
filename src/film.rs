//! Films: pictures to and from the brightness and colour difference planes video codecs
//! work on (NV12, BT.709), and an animation or a time lapse as an MP4 file (mf.rs).

use std::path::Path;

use crate::mf::{FilmSpec, FilmWriter, MAX_AREA, MAX_SIDE, MIN_SIDE};

/// Picture sizes the encoder takes: even, not too small, not too large. The shape stays
/// as close as that allows. Says whether the film got smaller than asked for.
pub fn film_size(w: u32, h: u32) -> (u32, u32, bool) {
    let (fw, fh) = (w.max(1) as f64, h.max(1) as f64);
    let most = (MAX_SIDE as f64 / fw.max(fh)).min((MAX_AREA as f64 / (fw * fh)).sqrt());
    let least = MIN_SIDE as f64 / fw.min(fh);
    // A very long picture cannot have both: the upper limit wins, the short side is filled.
    let k = 1f64.max(least).min(most);
    let even = |v: f64| ((v / 2.0 + 1e-6).floor() as u32 * 2).clamp(MIN_SIDE, MAX_SIDE);
    (even(fw * k), even(fh * k), most < 1.0)
}

/// Straight RGBA pixels as NV12 on an opaque `back`. `w` and `h` are even.
pub fn nv12_of(px: &[u8], w: usize, h: usize, back: [u8; 3], out: &mut [u8]) {
    let (luma, chroma) = out.split_at_mut(w * h);
    // Sixteen bit fixed point: 0.2126, 0.7152 and 0.0722, scaled to 16..235 and 16..240.
    let over = |p: &[u8]| -> [i32; 3] {
        let a = p[3] as i32;
        std::array::from_fn(|k| if a == 255 { p[k] as i32 } else { (p[k] as i32 * a + back[k] as i32 * (255 - a) + 127) / 255 })
    };
    let rows = px.chunks_exact(w * 8).zip(luma.chunks_exact_mut(w * 2)).zip(chroma.chunks_exact_mut(w));
    for ((two, y2), c) in rows {
        let (top, low) = two.split_at(w * 4);
        let (y0, y1) = y2.split_at_mut(w);
        for x in 0..w / 2 {
            let mut sum = [0i32; 3];
            for (row, y) in [(top, &mut *y0), (low, &mut *y1)] {
                for i in [x * 2, x * 2 + 1] {
                    let [r, g, b] = over(&row[i * 4..i * 4 + 4]);
                    y[i] = ((11966 * r + 40254 * g + 4064 * b + (16 << 16) + 32768) >> 16) as u8;
                    sum = [sum[0] + r, sum[1] + g, sum[2] + b];
                }
            }
            let [r, g, b] = sum;
            // Four pixels at once, so two more bits.
            c[x * 2] = ((-6596 * r - 22189 * g + 28785 * b + (128 << 18) + (1 << 17)) >> 18).clamp(16, 240) as u8;
            c[x * 2 + 1] = ((28785 * r - 26145 * g - 2640 * b + (128 << 18) + (1 << 17)) >> 18).clamp(16, 240) as u8;
        }
    }
}

/// NV12 as opaque RGBA. `stride` bytes a line, `lines` of them before the colour plane.
pub fn rgba_of(b: &[u8], stride: usize, lines: usize, w: u32, h: u32, full: bool, old: bool) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let (kr, kb) = if old { (0.299f32, 0.114f32) } else { (0.2126, 0.0722) };
    let (y0, ys, cs) = if full { (0.0, 1.0, 1.0) } else { (16.0, 255.0 / 219.0, 255.0 / 224.0) };
    let kg = 1.0 - kr - kb;
    let (rv, bu) = (2.0 * (1.0 - kr) * cs, 2.0 * (1.0 - kb) * cs);
    let (gu, gv) = (-bu * kb / kg, -rv * kr / kg);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let line = &b[y * stride..];
        let col = &b[(lines + y / 2) * stride..];
        for x in 0..w {
            let l = (line[x] as f32 - y0) * ys + 0.5;
            let (u, v) = (col[x / 2 * 2] as f32 - 128.0, col[x / 2 * 2 + 1] as f32 - 128.0);
            out.extend_from_slice(&[(l + rv * v) as u8, (l + gu * u + gv * v) as u8, (l + bu * u) as u8, 255]);
        }
    }
    out
}

/// What a film looks like apart from its pictures.
pub struct Look<'a> {
    pub spec: FilmSpec,
    /// Shows through where a picture is see-through.
    pub back: [u8; 3],
    pub sound: Option<&'a crate::sound::Clip>,
}

/// Writes a film next to `path` first and puts it in place when it is whole. `pictures`
/// hands every picture, straight RGBA in the film's size, with the number of film frames
/// it stays to the function it is given.
pub fn write(path: &Path, look: &Look, pictures: impl FnOnce(&mut dyn FnMut(&[u8], u32) -> Result<(), String>) -> Result<(), String>) -> Result<(), String> {
    let tmp = path.with_extension("tmp-save");
    let done = (|| {
        let s = look.spec;
        let mut sound = look.sound.map(|c| c.mix(0.0)).transpose()?;
        let mut film = FilmWriter::new(&tmp, &s)?;
        let mut shown = 0u64;
        let mut wave = Vec::new();
        pictures(&mut |px, n| {
            crate::io::whole(px, s.w, s.h, 4)?;
            for _ in 0..n {
                film.picture(|out| nv12_of(px, s.w as usize, s.h as usize, look.back, out))?;
                shown += 1;
                if let Some(m) = &mut sound {
                    // As much sound as there is picture, so neither waits for the other.
                    let want = shown * crate::mf::RATE as u64 / s.fps as u64;
                    m.until(want, &mut wave)?;
                    film.sound(&wave)?;
                }
            }
            Ok(())
        })?;
        if shown == 0 {
            return Err("The film has no pictures".into());
        }
        film.finish()?;
        std::fs::File::options().write(true).open(&tmp).and_then(|f| f.sync_all()).map_err(|e| e.to_string())
    })();
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_the_planes() {
        let colours = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255], [200, 100, 50], [128, 128, 128], [13, 200, 240]];
        for c in colours {
            let px: Vec<u8> = [c[0], c[1], c[2], 255].repeat(8);
            let mut b = vec![0u8; 12];
            nv12_of(&px, 4, 2, [0; 3], &mut b);
            let back = rgba_of(&b, 4, 2, 4, 2, false, false);
            let off = back.iter().zip(&px).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(off <= Some(2), "{c:?} came back as {:?}", &back[..4]);
        }
        // See-through pixels show the paper.
        let mut b = vec![0u8; 12];
        nv12_of(&[0; 32], 4, 2, [255; 3], &mut b);
        assert_eq!(b, [[235u8; 8].as_slice(), &[128; 4]].concat());
    }

    #[test]
    fn sizes_the_encoder_takes() {
        assert_eq!(film_size(1920, 1080), (1920, 1080, false));
        assert_eq!(film_size(257, 193), (256, 192, false));
        assert_eq!(film_size(32, 16), (128, 64, false));
        for (w, h) in [(8000, 4000), (10000, 9000), (300, 9000), (5000, 20), (1, 1), (4096, 4096)] {
            let (a, b, _) = film_size(w, h);
            assert!(a % 2 == 0 && b % 2 == 0 && a.max(b) <= MAX_SIDE && a.min(b) >= MIN_SIDE && a as u64 * b as u64 <= MAX_AREA, "{w} x {h} gives {a} x {b}");
        }
        assert!(film_size(8000, 4000).2 && film_size(4096, 4096).2);
    }

    /// Writes a film and reads it again, like the check in the self test but without a
    /// window. Machines without the codecs say so instead.
    #[cfg(windows)]
    #[test]
    fn a_film_comes_back() {
        let path = std::env::temp_dir().join(format!("fude-film-{}.mp4", std::process::id()));
        let spec = FilmSpec { w: 128, h: 96, fps: 24, quality: 80, sound: false };
        let picture = |n: usize| (0..96 * 128).flat_map(|i| if i % 128 / 16 == n { [220, 60, 40, 255] } else { [240, 240, 235, 255] }).collect::<Vec<u8>>();
        let r = write(&path, &Look { spec, back: [255; 3], sound: None }, |put| (0..8).try_for_each(|n| put(&picture(n), 3)));
        if let Err(e) = r {
            assert!(e.contains("Media Feature Pack"), "{e}");
            return;
        }
        let mut film = crate::mf::FilmReader::open(&path).unwrap();
        assert_eq!((film.size, film.fps.round()), ([128, 96], 24.0));
        let mut n = 0;
        while let Some((t, px)) = film.next().unwrap() {
            assert!((t - n as f64 / 24.0).abs() < 0.001, "picture {n} at {t}");
            let want = picture(n / 3);
            let off = px.iter().zip(&want).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / px.len() as f64;
            assert!(off < 4.0, "picture {n} is off by {off}");
            n += 1;
        }
        assert_eq!(n, 24);
        drop(film);
        std::fs::remove_file(&path).unwrap();
    }
}
