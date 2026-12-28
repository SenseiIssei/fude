//! The filter window's rows, remembered settings, the last filter once more, fading what a
//! filter did, before and after, and automatic levels.

use std::collections::HashMap;

use egui::{vec2, Align2, Ui};

use crate::app::{App, Dialog, FilterKind};
use crate::canvas::{Filter, BLEND_MENU, BLEND_NAMES};
use crate::depth::Depth;
use crate::fx::{Fx, Kind, Row, DEFS, VALUES};
use crate::raster;
use crate::settings::Settings;
use crate::theme::{self, Btn, Tip};

#[derive(Default)]
pub struct State {
    /// The settings each filter was applied with last.
    seen: HashMap<Kind, [f32; VALUES]>,
    pub last: Option<Fx>,
    /// The window shows the picture without the change.
    pub before: bool,
    /// The step that can be faded, by the number of steps so far.
    fade_at: Option<u64>,
}

impl State {
    pub fn load(s: &Settings) -> Self {
        let mut out = Self::default();
        for d in &DEFS {
            let f = s.floats(&format!("filter_{}", d.key));
            if !f.is_empty() {
                let mut v = d.kind.start();
                f.iter().zip(&mut v).for_each(|(a, b)| *b = *a);
                out.seen.insert(d.kind, d.kind.sound(v));
            }
        }
        out
    }

    pub fn store(&self, s: &mut Settings) {
        for d in &DEFS {
            if let Some(v) = self.seen.get(&d.kind) {
                s.set_floats(&format!("filter_{}", d.key), &v[..d.params.len()]);
            }
        }
    }

    fn values(&self, k: Kind) -> [f32; VALUES] {
        let mut v = self.seen.get(&k).copied().unwrap_or(k.start());
        for (i, p) in k.def().params.iter().enumerate() {
            match p.row {
                // Another pattern each time, and no layer of another picture.
                Row::Seed => v[i] = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_micros()) % 997) as f32 + 1.0,
                Row::Map => v[i] = 0.0,
                _ => {}
            }
        }
        v
    }

    pub fn remember(&mut self, f: Fx) {
        self.seen.insert(f.kind, f.v);
        self.last = Some(f);
    }
}

/// The settings of a filter, one under the other. Says whether something changed.
/// `layers`: what can be a map.
pub fn rows(ui: &mut Ui, k: Kind, v: &mut [f32; VALUES], layers: &[(u64, String)]) -> bool {
    let mut changed = false;
    for (i, p) in k.def().params.iter().enumerate() {
        // Rows that do nothing with the other settings stay, but cannot be used.
        let on = match (k, i) {
            (Kind::Fringe, 3) => v[2] > 0.5,
            (Kind::Fringe, 4 | 5) => v[2] < 0.5,
            (Kind::Lens, 2) => v[1] > 0.5,
            (Kind::Lens, 4) => v[3] > 0.0,
            (Kind::Ripple, 2) => v[4] < 1.5,
            _ => true,
        };
        let x = &mut v[i];
        ui.add_enabled_ui(on, |ui| match p.row {
            Row::None => {}
            Row::Slide | Row::Centre | Row::Whole | Row::Log => {
                let digits = if p.row == Row::Whole { 0 } else { 1 };
                let mut s = egui::Slider::new(x, p.lo..=p.hi).text(p.name).max_decimals(digits);
                if p.row == Row::Log {
                    s = s.logarithmic(true);
                } else if p.hi > 1000.0 {
                    s = s.logarithmic(true).smallest_positive(1.0);
                }
                changed |= ui.add(s).changed();
            }
            Row::Check => {
                let mut b = *x > 0.5;
                if ui.checkbox(&mut b, p.name).changed() {
                    *x = b as u8 as f32;
                    changed = true;
                }
            }
            Row::Choice(of) => {
                let mut now = (x.round().max(0.0) as usize).min(of.len() - 1);
                egui::ComboBox::from_label(p.name).selected_text(of[now]).width(200.0).show_ui(ui, |ui| {
                    for (n, name) in of.iter().enumerate() {
                        changed |= ui.selectable_value(&mut now, n, *name).changed();
                    }
                });
                *x = now as f32;
            }
            Row::Seed => {
                if ui.button(p.name).clicked() {
                    *x = (*x * 7.31 + 13.0) % 996.0 + 1.0;
                    changed = true;
                }
            }
            Row::Map => {
                let name = layers.iter().find(|l| l.0 as f32 == *x).map_or("Pick a layer", |l| l.1.as_str());
                egui::ComboBox::from_label(p.name).selected_text(name).width(200.0).show_ui(ui, |ui| {
                    for (id, name) in layers {
                        changed |= ui.selectable_value(x, *id as f32, name).changed();
                    }
                });
            }
        });
    }
    if k.centre().is_some() {
        theme::hint(ui, "A click on the picture sets the centre");
    }
    if !k.def().hint.is_empty() {
        theme::hint(ui, k.def().hint);
    }
    changed
}

/// The box that takes the change away for a look. Says whether it was clicked.
pub fn before_box(ui: &mut Ui, before: &mut bool) -> bool {
    let mut on = !*before;
    let r = ui.checkbox(&mut on, "Preview").tip("Without the tick the picture shows as it was");
    *before = !on;
    r.changed()
}

impl App {
    /// The first picture row on screen: filters begin there.
    fn first_row(&self) -> i32 {
        let (r, ppp, doc) = (self.canvas_rect.get(), self.ppp(), self.doc_size());
        if !r.is_positive() {
            return 0;
        }
        [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()].iter().map(|c| self.view.screen_to_doc([c.x * ppp, c.y * ppp], doc)[1]).fold(f32::MAX, f32::min).max(0.0) as i32
    }

    pub(crate) fn fx_open(&mut self, k: Kind) {
        if self.canvas.active_hidden() {
            self.say("The active layer is hidden");
            return;
        }
        self.dialog = Dialog::Filter { kind: FilterKind::Fx(k), v: self.fx.values(k) };
        self.update_filter_preview();
    }

    pub(crate) fn fx_of(&self, kind: Kind, v: [f32; VALUES]) -> Fx {
        Fx { fg: self.color, bg: self.bg, ..Fx::new(kind, v) }
    }

    pub(crate) fn fx_preview(&mut self, kind: Kind, v: [f32; VALUES]) {
        let (f, first) = (self.fx_of(kind, v), self.first_row());
        self.canvas.start_fx(&mut self.gpu, f, first);
        self.window.request_redraw();
    }

    /// The last filter once more, with the same settings.
    pub(crate) fn last_filter(&mut self) {
        let Some(f) = self.fx.last else {
            self.say("No filter was used yet");
            return;
        };
        self.canvas.apply_filter(&mut self.gpu, Filter::Fx(f), f.kind.def().name);
        self.may_fade();
    }

    /// The step just made can be faded.
    pub(crate) fn may_fade(&mut self) {
        self.fx.fade_at = Some(self.canvas.steps_total);
    }

    pub(crate) fn can_fade(&self) -> bool {
        self.fx.fade_at == Some(self.canvas.steps_total) && self.canvas.redo.is_empty() && self.canvas.can_fade()
    }

    pub(crate) fn fade_open(&mut self) {
        if !self.can_fade() {
            self.say("Fade works right after a filter or an adjustment");
            return;
        }
        let name = self.canvas.undo.last().map_or("", |e| e.label);
        self.dialog = Dialog::Fade { opacity: 100.0, mode: 0, name };
        self.update_filter_preview();
    }

    pub(crate) fn fade_dialog(&mut self, ctx: &egui::Context, opacity: &mut f32, mode: &mut u32, name: &str, preview: &mut bool) -> bool {
        let mut changed = false;
        let (closed, b) = crate::ui::tool_dialog(ctx, "fade", &format!("Fade {}", name.to_lowercase()), 320.0, Align2::CENTER_TOP, vec2(0.0, 70.0), true, |ui| {
            ui.spacing_mut().slider_width = 180.0;
            changed |= ui.add(egui::Slider::new(opacity, 0.0..=100.0).text("Opacity %").max_decimals(0)).changed();
            egui::ComboBox::from_label("Blend mode").selected_text(BLEND_NAMES[*mode as usize]).width(180.0).height(500.0).show_ui(ui, |ui| {
                for (g, group) in BLEND_MENU.iter().enumerate() {
                    if g > 0 {
                        ui.separator();
                    }
                    // Dissolve is a matter of layers.
                    for &m in group.iter().filter(|m| **m != 26) {
                        changed |= ui.selectable_value(mode, m, BLEND_NAMES[m as usize]).changed();
                    }
                }
            });
            self.before_row(ui);
            theme::footer(ui, "Apply", Some("Cancel"), &[])
        });
        let b = if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) };
        if b == Btn::Primary || b == Btn::Cancel {
            self.filter_done((b == Btn::Primary).then_some("Fade"));
            return false;
        }
        *preview |= changed;
        true
    }

    pub(crate) fn before_row(&mut self, ui: &mut Ui) {
        if before_box(ui, &mut self.fx.before) {
            self.before_now();
        }
    }

    /// Shows the picture with or without the change of the open window.
    pub(crate) fn before_now(&mut self) {
        let id = self.adj_old.as_ref().map(|a| a.0).or(self.canvas.preview);
        self.canvas.set_before(id.filter(|_| self.fx.before));
        self.window.request_redraw();
    }

    /// A press on the picture while a filter window with a centre is open. Says whether
    /// that is so.
    pub(crate) fn fx_press(&mut self, d: [f32; 2]) -> bool {
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let Dialog::Filter { kind: FilterKind::Fx(k), v } = &mut self.dialog else { return false };
        let Some(c) = k.centre() else { return false };
        v[c] = (d[0] / w * 100.0).clamp(0.0, 100.0);
        v[c + 1] = (d[1] / h * 100.0).clamp(0.0, 100.0);
        self.update_filter_preview();
        true
    }

    /// Automatic levels on the active layer. 0 tone: each channel from black to white;
    /// 1 contrast: all by the same amount; 2 colour: the middle turns neutral as well.
    pub(crate) fn auto_levels(&mut self, how: u8) {
        const NAMES: [&str; 3] = ["Auto tone", "Auto contrast", "Auto colour"];
        let how = how.min(2);
        self.canvas.ensure_active_full(&self.gpu);
        let Some(i) = self.canvas.paint_index() else { return };
        // Read in strips, never the whole layer at once.
        let (w, h) = (self.canvas.w, self.canvas.h);
        let mut n = [[0u32; 256]; 4];
        let mut y = 0;
        while y < h {
            let rows = (1 << 21) / w.max(1);
            let rows = rows.clamp(1, h - y);
            let px = self.gpu.read_rgba(&self.canvas.layers[i].tex.texture, 0, y, w, rows);
            let sel = self.canvas.sel.as_ref();
            let at = (y * w) as usize;
            let c = crate::histogram::count(&px, |k| sel.is_some_and(|s| s.mask.get(at + k).is_none_or(|m| *m < 128)));
            n.iter_mut().flatten().zip(c.iter().flatten()).for_each(|(a, b)| *a += b);
            y += rows;
        }
        let Some(v) = auto_levels_of(&n, how) else {
            self.say(if n[0].iter().all(|v| *v == 0) { "Nothing here to change" } else { "The tones already reach from black to white" });
            return;
        };
        let t = v.map(raster::levels_table);
        let line: [f32; 256] = std::array::from_fn(|i| i as f32 / 255.0);
        let lut = raster::pack_lut(&line, [&t[0], &t[1], &t[2]], self.canvas.depth != Depth::U8);
        self.canvas.set_lut(&self.gpu, &lut);
        self.canvas.apply_filter(&mut self.gpu, Filter::Lut { keep: false }, NAMES[how as usize]);
        self.may_fade();
    }
}

/// Levels for red, green and blue from counts of brightness, red, green and blue. None when
/// they would change nothing.
fn auto_levels_of(n: &[[u32; 256]; 4], how: u8) -> Option<[[f32; 5]; 3]> {
    let total: u64 = n[1].iter().map(|v| *v as u64).sum();
    if total == 0 {
        return None;
    }
    // The darkest and lightest tenth of a percent may go.
    let cut = total / 1000;
    let ends = |h: &[u32; 256]| {
        let find = |it: &mut dyn Iterator<Item = (usize, &u32)>| {
            let mut sum = 0u64;
            for (k, v) in it {
                sum += *v as u64;
                if sum > cut {
                    return k;
                }
            }
            0
        };
        (find(&mut h.iter().enumerate()) as f32, find(&mut h.iter().enumerate().rev()) as f32)
    };
    let mut e = [1, 2, 3].map(|k| ends(&n[k]));
    if how == 1 {
        let (lo, hi) = (e.iter().map(|e| e.0).fold(255.0, f32::min), e.iter().map(|e| e.1).fold(0.0, f32::max));
        e = [(lo, hi); 3];
    }
    // One single tone has no span to stretch.
    e.iter_mut().filter(|e| e.1 - e.0 < 2.0).for_each(|e| *e = (0.0, 255.0));
    let mut v = e.map(|(lo, hi)| [lo, hi, 1.0, 0.0, 255.0]);
    if how == 2 {
        let mean = |k: usize, v: [f32; 5]| {
            let t = raster::levels_table(v);
            n[k + 1].iter().zip(t).map(|(n, t)| *n as f64 * t as f64).sum::<f64>() / total as f64
        };
        let m = [0, 1, 2].map(|k| mean(k, v[k]));
        let to = (m[0] + m[1] + m[2]) / 3.0;
        for k in 0..3 {
            // The gamma that brings this channel's mean to the common one.
            let (mut lo, mut hi) = (0.4f32, 2.5f32);
            for _ in 0..16 {
                let g = (lo * hi).sqrt();
                v[k][2] = g;
                if mean(k, v[k]) < to { lo = g } else { hi = g }
            }
        }
    }
    let same = v.iter().all(|v| v[0] == 0.0 && v[1] == 255.0 && (v[2] - 1.0).abs() < 0.01);
    (!same).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(px: &[[u8; 3]]) -> [[u32; 256]; 4] {
        let rgba: Vec<u8> = px.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        *crate::histogram::count(&rgba, |_| false)
    }

    #[test]
    fn automatic_levels() {
        // Red from 50 to 200, green from 100 to 150, blue all over.
        let px: Vec<[u8; 3]> = (0..256u32).map(|i| [(50 + i * 150 / 255) as u8, (100 + i * 50 / 255) as u8, i as u8]).collect();
        let n = counts(&px);
        let v = auto_levels_of(&n, 0).unwrap();
        assert_eq!(v.map(|v| (v[0], v[1])), [(50.0, 200.0), (100.0, 150.0), (0.0, 255.0)]);
        // The same for all: blue already has everything.
        assert_eq!(auto_levels_of(&n, 1), None);
        // A colour cast goes: the means meet.
        let px: Vec<[u8; 3]> = (0..256u32).map(|i| [i as u8, i as u8, ((i * i) / 255) as u8]).collect();
        let n = counts(&px);
        let v = auto_levels_of(&n, 2).unwrap();
        let mean = |k: usize| n[k + 1].iter().zip(raster::levels_table(v[k])).map(|(n, t)| *n as f32 * t).sum::<f32>() / 256.0;
        assert!((mean(0) - mean(2)).abs() < 0.01 && v[2][2] > 1.1, "{v:?}");
        assert_eq!(auto_levels_of(&[[0; 256]; 4], 0), None);
        assert_eq!(auto_levels_of(&counts(&[[90, 90, 90]; 10]), 0), None);
    }

    #[test]
    fn settings_are_kept_and_made_sound() {
        let mut s = State::default();
        s.remember(Fx::new(Kind::Lens, [33.0, 2.0, 10.0, 50.0, 200.0, 0.0, 0.0, 0.0]));
        assert_eq!(s.values(Kind::Lens)[..5], [33.0, 2.0, 10.0, 50.0, 200.0]);
        assert_eq!(s.values(Kind::Blur), Kind::Blur.start());
        // Through the settings file, where a damaged value falls back.
        let mut f = Settings::default();
        s.store(&mut f);
        f.set_floats("filter_blur", &[f32::NAN]);
        let s = State::load(&f);
        assert_eq!(s.values(Kind::Lens)[..5], [33.0, 2.0, 10.0, 50.0, 200.0]);
        assert_eq!(s.values(Kind::Blur), Kind::Blur.start());
    }
}
