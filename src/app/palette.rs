//! Colour conversions and palettes.

use std::path::PathBuf;

use crate::{io, settings};
use super::App;

/// A saved palette: a name and its colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub name: String,
    pub colors: Vec<[f32; 3]>,
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.rem_euclid(1.0)) * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn palettes_path() -> PathBuf {
    settings::dir("APPDATA").join("palettes.txt")
}

pub fn hex(c: [f32; 3]) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("{:02X}{:02X}{:02X}", b(c[0]), b(c[1]), b(c[2]))
}

pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0])
}

/// Palettes file: one palette per line, name and colours as hex.
pub fn load_palettes() -> Vec<Palette> {
    let Ok(text) = std::fs::read_to_string(palettes_path()) else { return Vec::new() };
    text.lines()
        .filter_map(|l| {
            let (name, cols) = l.split_once('\t')?;
            let colors: Vec<[f32; 3]> = cols.split(',').filter_map(parse_hex).collect();
            Some(Palette { name: name.to_string(), colors })
        })
        .collect()
}

pub fn save_palettes(p: &[Palette]) {
    let text: String = p
        .iter()
        .map(|p| {
            let name: String = p.name.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
            format!("{name}\t{}\n", p.colors.iter().map(|&c| hex(c)).collect::<Vec<_>>().join(","))
        })
        .collect();
    let path = palettes_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(path, text);
}

/// Reads a GIMP / Krita / Inkscape `.gpl` palette.
pub fn parse_gpl(text: &str, fallback: &str) -> Option<Palette> {
    let mut name = fallback.to_string();
    let mut colors = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(n) = l.strip_prefix("Name:") {
            name = n.trim().to_string();
            continue;
        }
        if l.is_empty() || l.starts_with('#') || l.starts_with("GIMP") || l.starts_with("Columns:") {
            continue;
        }
        let nums: Vec<u8> = l.split_whitespace().take(3).filter_map(|s| s.parse().ok()).collect();
        if nums.len() == 3 {
            colors.push([nums[0] as f32 / 255.0, nums[1] as f32 / 255.0, nums[2] as f32 / 255.0]);
        }
    }
    (!colors.is_empty()).then_some(Palette { name, colors })
}

pub fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let d = mx - mn;
    let h = if d <= 0.0 {
        0.0
    } else if mx == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0) / 6.0
    } else if mx == c[1] {
        ((c[2] - c[0]) / d + 2.0) / 6.0
    } else {
        ((c[0] - c[1]) / d + 4.0) / 6.0
    };
    let s = if mx <= 0.0 { 0.0 } else { d / mx };
    [h, s, mx]
}

impl App {

    /// Makes a palette of the colours used last.
    pub(super) fn save_recent_palette(&mut self) {
        if self.recent.is_empty() {
            self.say("Paint with a few colours first, they become the palette");
        } else {
            let name = format!("Palette {}", self.palettes.len() + 1);
            self.palettes.push(Palette { name: name.clone(), colors: self.recent.clone() });
            self.palette_sel = Some(self.palettes.len() - 1);
            if self.persist {
                save_palettes(&self.palettes);
                self.save_settings();
            }
            self.say(format!("Saved as {name}"));
        }
    }

    /// Asks for a GIMP or Krita palette and adds it.
    pub(super) fn import_palette(&mut self) {
        let file = rfd::FileDialog::new().add_filter("GIMP / Krita palette", &["gpl"]).pick_file();
        if let Some(f) = file {
            let stem = io::file_stem(&f);
            match std::fs::read_to_string(&f).ok().and_then(|t| parse_gpl(&t, &stem)) {
                Some(p) => {
                    let n = p.colors.len();
                    self.palettes.push(p);
                    self.palette_sel = Some(self.palettes.len() - 1);
                    if self.persist {
                        save_palettes(&self.palettes);
                        self.save_settings();
                    }
                    self.say(format!("Imported {n} colours"));
                }
                None => self.say("No colours found in that file"),
            }
        }
    }
}
