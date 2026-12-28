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

    /// Asks for a palette file, or a picture to take colours from, and adds it.
    pub(super) fn import_palette(&mut self) {
        let kinds: Vec<&str> = ["gpl", "aco", "ase"].into_iter().chain(io::IMAGE_EXTS).collect();
        let file = rfd::FileDialog::new().add_filter("Palettes and pictures", &kinds).add_filter("Palettes", &kinds[..3]).pick_file();
        if let Some(f) = file {
            self.import_palette_file(&f);
        }
    }

    pub(crate) fn import_palette_file(&mut self, f: &std::path::Path) {
        let stem = io::file_stem(f);
        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let p = match ext.as_str() {
            "gpl" => std::fs::read(f).ok().and_then(|t| parse_gpl(&String::from_utf8_lossy(&t), &stem)),
            "aco" => std::fs::read(f).ok().and_then(|d| crate::colour_files::read_aco(&d, &stem)),
            "ase" => std::fs::read(f).ok().and_then(|d| crate::colour_files::read_ase(&d, &stem)),
            _ => io::import_image(f).ok().map(|p| Palette { name: stem, colors: crate::colours::typical(&p.fit(crate::depth::Depth::U8, &self.canvas.profile), TYPICAL) }),
        };
        match p.filter(|p| !p.colors.is_empty()) {
            Some(p) => {
                let n = p.colors.len();
                self.add_palette(p);
                self.say(format!("Imported {n} colours"));
            }
            None => self.say("No colours found in that file"),
        }
    }

    pub(crate) fn add_palette(&mut self, p: Palette) {
        self.palettes.push(p);
        self.palette_sel = Some(self.palettes.len() - 1);
        if self.persist {
            save_palettes(&self.palettes);
            self.save_settings();
        }
    }

    /// The palette shown, or the recent colours, as a file for another program.
    pub(super) fn export_palette(&mut self) {
        let p = match self.palette_sel.and_then(|i| self.palettes.get(i)) {
            Some(p) => p.clone(),
            None => Palette { name: "Recent colours".into(), colors: self.recent.clone() },
        };
        if p.colors.is_empty() {
            self.say("There are no colours to export");
            return;
        }
        let file = rfd::FileDialog::new()
            .add_filter("GIMP / Krita palette", &["gpl"])
            .add_filter("Photoshop swatches", &["aco"])
            .add_filter("Adobe Swatch Exchange", &["ase"])
            .set_file_name(format!("{}.gpl", p.name))
            .save_file();
        if let Some(f) = file {
            self.write_palette(&p, &f);
        }
    }

    pub(crate) fn write_palette(&mut self, p: &Palette, f: &std::path::Path) {
        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let d = match ext.as_str() {
            "aco" => crate::colour_files::write_aco(p),
            "ase" => crate::colour_files::write_ase(p),
            _ => crate::colour_files::write_gpl(p),
        };
        match std::fs::write(f, d) {
            Ok(()) => self.say(format!("Exported {} colours", p.colors.len())),
            Err(e) => self.say(format!("Could not write the palette: {e}")),
        }
    }

    /// Typical colours of the whole picture, or of what is selected, become a palette.
    pub(super) fn palette_from_picture(&mut self) {
        let mut px = self.canvas.read_composite(&mut self.gpu);
        if let Some(s) = &self.canvas.sel {
            for (p, m) in px.chunks_exact_mut(4).zip(&s.mask) {
                if *m < 128 {
                    p[3] = 0;
                }
            }
        }
        let colors = crate::colours::typical(&px, TYPICAL);
        if colors.is_empty() {
            self.say("There is nothing to take colours from");
            return;
        }
        let n = colors.len();
        self.add_palette(Palette { name: format!("Picture {}", self.palettes.len() + 1), colors });
        self.say(if n == 1 { "Took one colour from the picture".into() } else { format!("Took {n} colours from the picture") });
    }
}

/// How many colours a palette made from a picture gets at most.
const TYPICAL: usize = 24;
