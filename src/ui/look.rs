//! Fonts, egui's style and the size of the interface.

use std::path::PathBuf;

use crate::theme;

static SCALE_OVERRIDE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `--ui-scale 150` from the command line: interface size for this run only (tests on
/// other screen sizes without touching the settings).
pub fn set_scale_override(v: f32) {
    SCALE_OVERRIDE.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

pub fn scale_override() -> Option<f32> {
    let v = f32::from_bits(SCALE_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed));
    (v > 0.0).then_some(v)
}

/// The Windows UI font when it is there (one file, read once), egui's own as fallback
/// for symbols it lacks. With `cjk` a Japanese font goes last in both families: it holds
/// 14 MB, so it is only loaded while a text needs it (see `wants_cjk`). Returns whether
/// the Japanese font could be loaded.
pub fn setup_fonts(ctx: &egui::Context, cjk: bool) -> bool {
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&fam) {
                let at = if fam == egui::FontFamily::Proportional { 0 } else { list.len() };
                list.insert(at, "segoe".into());
            }
        }
    }
    let mut loaded = false;
    if cjk {
        // Yu Gothic matches what the canvas text falls back to; MS Gothic is older but smaller.
        if let Some(bytes) = ["YuGothR.ttc", "msgothic.ttc"].iter().find_map(|f| std::fs::read(dir.join(f)).ok()) {
            fonts.font_data.insert("cjk".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for list in fonts.families.values_mut() {
                list.push("cjk".into());
            }
            loaded = true;
        }
    }
    ctx.set_fonts(fonts);
    loaded
}

/// Whether `text` has characters from the scripts the UI font lacks (kana, kanji, hangul,
/// CJK punctuation and full-width forms).
pub fn wants_cjk(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF))
}

pub fn setup_style(ctx: &egui::Context) {
    setup_fonts(ctx, false);
    theme::apply(ctx);
}
