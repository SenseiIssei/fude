//! Draws the app icon (a tapered ink stroke on a dark tile) into an .ico and embeds it
//! with version info in the Windows exe. Nothing of this runs at app start.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("fude.ico");
    std::fs::write(&ico, make_ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id(ico.to_str().unwrap(), "1");
    res.set("FileDescription", "Fude");
    res.set("ProductName", "Fude");
    if let Err(e) = res.compile() {
        // No resource compiler: the app still builds, just with the default icon.
        println!("cargo:warning=icon not embedded: {e}");
    }
}

fn curve(t: f32) -> (f32, f32) {
    let (p0, p1, p2, p3) = ((0.24, 0.74), (0.30, 0.22), (0.70, 0.80), (0.76, 0.26));
    let u = 1.0 - t;
    (
        u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0,
        u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1,
    )
}

fn width(t: f32) -> f32 {
    0.015 + 0.075 * (t * std::f32::consts::PI).sin().powf(0.8) * (1.0 - 0.35 * t)
}

/// Straight RGBA, `n` x `n`.
fn render(n: u32) -> Vec<u8> {
    let s = n as f32;
    // Stroke as a chain of discs, sampled densely enough for the largest size.
    let discs: Vec<(f32, f32, f32, f32)> = (0..=300)
        .map(|i| {
            let t = i as f32 / 300.0;
            let (x, y) = curve(t);
            // Small icons get a slightly bolder stroke so it stays readable.
            let bold = if n <= 24 { 1.35 } else if n <= 48 { 1.15 } else { 1.0 };
            (x * s, y * s, width(t) * s * bold, t)
        })
        .collect();
    let radius = s * 0.24;
    let mut px = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded tile coverage
            let qx = (fx - s * 0.5).abs() - (s * 0.5 - radius);
            let qy = (fy - s * 0.5).abs() - (s * 0.5 - radius);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
            let tile = (0.5 - outside).clamp(0.0, 1.0);
            if tile <= 0.0 {
                continue;
            }
            // Tile colour: a soft vertical gradient
            let g = fy / s;
            let mut c = [34.0 + 10.0 * (1.0 - g), 35.0 + 10.0 * (1.0 - g), 40.0 + 12.0 * (1.0 - g)];
            // Stroke coverage and where along the stroke it is
            let mut cov = 0.0f32;
            let mut tt = 0.0;
            for &(cx, cy, r, t) in &discs {
                let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                if a > cov {
                    cov = a;
                    tt = t;
                }
            }
            let ink = [240.0 + 10.0 * tt, 110.0 + 80.0 * tt, 80.0 + 30.0 * tt];
            for k in 0..3 {
                c[k] = c[k] * (1.0 - cov) + ink[k] * cov;
            }
            let i = ((y * n + x) * 4) as usize;
            px[i] = c[0] as u8;
            px[i + 1] = c[1] as u8;
            px[i + 2] = c[2] as u8;
            px[i + 3] = (tile * 255.0) as u8;
        }
    }
    px
}

/// ICO with 32-bit BMP entries (no extra crates needed).
fn make_ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&n| {
            let rgba = render(n);
            let mask_row = (n.div_ceil(32) * 4) as usize;
            let mut b = Vec::new();
            // BITMAPINFOHEADER, height doubled for the AND mask
            b.extend_from_slice(&40u32.to_le_bytes());
            b.extend_from_slice(&(n as i32).to_le_bytes());
            b.extend_from_slice(&((n * 2) as i32).to_le_bytes());
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&32u16.to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
            b.extend_from_slice(&((n * n * 4) as u32).to_le_bytes());
            b.extend_from_slice(&[0u8; 16]);
            // Pixels bottom-up, BGRA
            for y in (0..n).rev() {
                for x in 0..n {
                    let i = ((y * n + x) * 4) as usize;
                    b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
                }
            }
            b.extend(std::iter::repeat_n(0u8, mask_row * n as usize));
            b
        })
        .collect();
    let mut f = Vec::new();
    f.extend_from_slice(&0u16.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&n, img) in sizes.iter().zip(&images) {
        let d = if n >= 256 { 0 } else { n as u8 };
        f.extend_from_slice(&[d, d, 0, 0]);
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&32u16.to_le_bytes());
        f.extend_from_slice(&(img.len() as u32).to_le_bytes());
        f.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        f.extend_from_slice(&img);
    }
    f
}
