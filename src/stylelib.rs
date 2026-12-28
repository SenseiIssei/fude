//! Layer styles kept as presets: a few that come with fude and those the user saves, in
//! one file next to the settings. The list is read when the style window opens and let go
//! when it closes.

use std::path::{Path, PathBuf};

use crate::fill::{Fill, Gradient};
use crate::style::{self, Fx, Style};
use crate::stylemore::{self as more, More, Paint};

const MAGIC: &[u8; 4] = b"FUDS";
pub const MAX: usize = 500;

/// What the style window needs besides the style itself.
#[derive(Default)]
pub struct Lib {
    /// Saved styles by name; None while the window is closed.
    pub list: Option<Vec<(String, Style)>>,
    /// The name being typed for a new one.
    pub name: String,
    /// Where the self test keeps them, away from the user's own.
    pub at: Option<PathBuf>,
}

impl Lib {
    fn path(&self) -> PathBuf {
        self.at.clone().unwrap_or_else(|| crate::settings::dir("APPDATA").join("styles.fudestyles"))
    }

    pub fn list(&mut self) -> &mut Vec<(String, Style)> {
        let path = self.path();
        self.list.get_or_insert_with(|| load(&path).unwrap_or_default())
    }

    /// Keeps `s` under the typed name; one of that name is replaced.
    pub fn save(&mut self, s: &Style) -> Result<String, String> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err("Type a name for the style first".into());
        }
        let path = self.path();
        let list = self.list();
        match list.iter().position(|p| p.0 == name) {
            Some(k) => list[k].1 = s.clone(),
            None if list.len() >= MAX => return Err(format!("At most {MAX} styles can be saved")),
            None => list.push((name.clone(), s.clone())),
        }
        store(&path, list)?;
        self.name.clear();
        Ok(name)
    }

    pub fn remove(&mut self, i: usize) -> Result<(), String> {
        let path = self.path();
        let list = self.list();
        if i < list.len() {
            list.remove(i);
        }
        store(&path, list)
    }

    pub fn close(&mut self) {
        *self = Self { at: self.at.take(), ..Self::default() };
    }
}

fn store(p: &Path, list: &[(String, Style)]) -> Result<(), String> {
    let mut out = MAGIC.to_vec();
    for (name, s) in list {
        for d in [name.as_bytes(), &s.encode()] {
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(d);
        }
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    crate::io::write_atomic_with(p, |f| std::io::Write::write_all(f, &out))
}

/// None when there is no such file. What of it is damaged is left out.
fn load(p: &Path) -> Option<Vec<(String, Style)>> {
    let b = std::fs::read(p).ok()?;
    Some(parse(&b))
}

fn parse(b: &[u8]) -> Vec<(String, Style)> {
    let mut out = Vec::new();
    let Some(mut b) = b.strip_prefix(MAGIC) else { return out };
    let mut next = || {
        let (n, rest) = b.split_at_checked(4)?;
        let (d, rest) = rest.split_at_checked(u32::from_le_bytes(n.try_into().ok()?) as usize)?;
        b = rest;
        Some(d)
    };
    while let (Some(name), Some(d)) = (next(), next()) {
        if let Some(s) = Style::decode(d).filter(|_| out.len() < MAX) {
            out.push((String::from_utf8_lossy(name).into_owned(), s));
        }
    }
    out
}

fn stops(v: &[(f32, [f32; 3])], angle: f32) -> Option<Box<Paint>> {
    let stops = v.iter().map(|(t, c)| (*t, [c[0], c[1], c[2], 1.0])).collect();
    Some(Box::new(Paint { fill: Fill::Gradient(Gradient { stops, shape: 0, angle, scale: 1.0, offset: [0.0; 2], reverse: false }), align: true }))
}

fn effect(k: usize, change: impl FnOnce(&mut More)) -> More {
    let mut m = More::new(k);
    change(&mut m);
    m
}

pub const BUILT_IN: [&str; 6] = ["Soft shadow", "Sticker", "Neon", "Gold", "Glossy button", "Letterpress"];

/// The style that comes with fude as entry `i` of `BUILT_IN`.
pub fn built_in(i: usize) -> Style {
    let mut s = Style::default();
    let base = s.fx;
    let mut on = |k: usize, f: Fx| s.fx[k] = Fx { on: true, ..f };
    match i {
        0 => on(style::SHADOW, Fx { opacity: 0.35, size: 24.0, dist: 12.0, angle: 90.0, ..base[style::SHADOW] }),
        1 => {
            on(style::STROKE, Fx { color: [1.0; 3], size: 8.0, ..base[style::STROKE] });
            on(style::SHADOW, Fx { opacity: 0.5, size: 10.0, dist: 10.0, ..base[style::SHADOW] });
        }
        2 => {
            on(style::GLOW, Fx { color: [0.1, 0.9, 1.0], opacity: 0.9, size: 30.0, ..base[style::GLOW] });
            on(style::INNER_GLOW, Fx { color: [1.0; 3], opacity: 0.9, size: 6.0, ..base[style::INNER_GLOW] });
            on(style::OVERLAY, Fx { color: [0.3, 0.95, 1.0], ..base[style::OVERLAY] });
        }
        3 => {
            on(style::SHADOW, Fx { opacity: 0.5, ..base[style::SHADOW] });
            let gold = [(0.0, [0.55, 0.34, 0.07]), (0.35, [0.98, 0.84, 0.42]), (0.5, [1.0, 0.96, 0.75]), (0.65, [0.9, 0.68, 0.22]), (1.0, [0.6, 0.38, 0.08])];
            s.more.push(effect(more::GRADIENT, |m| m.paint = stops(&gold, 90.0)));
            s.more.push(effect(more::BEVEL, |m| m.fx.size = 6.0));
        }
        4 => {
            on(style::INNER_SHADOW, Fx { color: [1.0; 3], blend: 2, opacity: 0.6, size: 2.0, dist: 2.0, angle: 90.0, ..base[style::INNER_SHADOW] });
            on(style::STROKE, Fx { color: [0.05, 0.2, 0.45], size: 2.0, ..base[style::STROKE] });
            let blue = [(0.0, [0.1, 0.35, 0.75]), (0.49, [0.2, 0.5, 0.9]), (0.51, [0.4, 0.68, 0.98]), (1.0, [0.65, 0.85, 1.0])];
            s.more.push(effect(more::GRADIENT, |m| m.paint = stops(&blue, 90.0)));
        }
        _ => {
            on(style::INNER_SHADOW, Fx { opacity: 0.55, size: 4.0, dist: 3.0, angle: 90.0, ..base[style::INNER_SHADOW] });
            on(style::SHADOW, Fx { color: [1.0; 3], blend: 0, opacity: 0.6, size: 0.0, dist: 1.0, angle: 90.0, ..base[style::SHADOW] });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_styles_come_back_and_damage_is_left_out() {
        let list: Vec<(String, Style)> = (0..BUILT_IN.len()).map(|i| (BUILT_IN[i].to_string(), built_in(i))).collect();
        assert!(list.iter().all(|s| s.1.live()));
        let p = std::env::temp_dir().join(format!("fude-styles-{}.tmp", std::process::id()));
        store(&p, &list).unwrap();
        let b = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(parse(&b), list);
        for n in 0..b.len() {
            assert!(parse(&b[..n]).len() <= list.len());
        }
        assert!(load(&p).is_none() && parse(b"other").is_empty());
    }
}
