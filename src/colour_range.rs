//! Selection by colour range: picks every pixel close to the sampled colours, or all
//! shadows, midtones or highlights. The window shows a small preview; the picture is
//! read in full only for a moment when it opens and when the selection is made.

use egui::{Align2, Color32, Context, TextureHandle, Ui};

use crate::app::{App, Dialog};
use crate::raster::{self, SelMode};
use crate::selfilm::Look;
use crate::theme::{self, Btn, Tip};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Sampled,
    Shadows,
    Midtones,
    Highlights,
    Reds,
    Yellows,
    Greens,
    Cyans,
    Blues,
    Magentas,
}

impl What {
    pub const ALL: [What; 10] = [What::Sampled, What::Reds, What::Yellows, What::Greens, What::Cyans, What::Blues, What::Magentas, What::Shadows, What::Midtones, What::Highlights];

    pub fn name(self) -> &'static str {
        ["Sampled colours", "Shadows", "Midtones", "Highlights", "Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas"][self as usize]
    }

    /// The hue in the middle of a colour family, in degrees.
    fn hue(self) -> Option<f32> {
        (self as usize).checked_sub(What::Reds as usize).map(|k| k as f32 * 60.0)
    }
}

/// What a click on the picture does with the colour there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    New,
    Add,
    Remove,
}

/// What to select.
#[derive(Clone, Debug)]
pub struct Range {
    pub what: What,
    /// How far a colour may be from a sample; the outer half fades out.
    pub tolerance: u8,
    pub add: Vec<[u8; 3]>,
    pub remove: Vec<[u8; 3]>,
    /// Brightness limits: shadows up to, midtones from and to, highlights from.
    pub shadows: u8,
    pub mid: [u8; 2],
    pub highlights: u8,
    /// Brightness steps over which the tone ranges fade out.
    pub soft: u8,
    pub invert: bool,
}

impl Default for Range {
    fn default() -> Self {
        Self { what: What::Sampled, tolerance: 40, add: Vec::new(), remove: Vec::new(), shadows: 65, mid: [105, 150], highlights: 190, soft: 20, invert: false }
    }
}

/// More samples than this say nothing new and would slow the pass down.
const MAX_SAMPLES: usize = 32;

impl Range {
    /// 0..1, how much a colour belongs to the range.
    fn weight(&self, c: [u8; 3]) -> f32 {
        // Full for the inner half of the tolerance, then down to nothing just past it.
        let near = |s: &[u8; 3]| {
            let d = (0..3).map(|k| c[k].abs_diff(s[k])).max().unwrap_or(0) as f32;
            let t = self.tolerance as f32;
            ((t + 1.0 - d) / (t * 0.5 + 1.0)).clamp(0.0, 1.0)
        };
        let most = |v: &[[u8; 3]]| v.iter().map(near).fold(0.0, f32::max);
        // Distance past a limit, over the soft edge.
        let y = (c[0] as f32 * 77.0 + c[1] as f32 * 150.0 + c[2] as f32 * 29.0) / 256.0;
        let fade = |past: f32| (1.0 - past.max(0.0) / (self.soft as f32 + 1.0)).clamp(0.0, 1.0);
        let w = match self.what {
            What::Sampled => most(&self.add) * (1.0 - most(&self.remove)),
            What::Shadows => fade(y - self.shadows as f32),
            What::Midtones => fade((self.mid[0] as f32 - y).max(y - self.mid[1] as f32)),
            What::Highlights => fade(self.highlights as f32 - y),
            family => {
                // Half of the way to the next family belongs to it for sure; greys to none.
                let (max, min) = (c[0].max(c[1]).max(c[2]) as f32, c[0].min(c[1]).min(c[2]) as f32);
                let d = max - min;
                let [r, g, b] = c.map(|v| v as f32);
                let hue = if d == 0.0 { 0.0 } else if max == r { 60.0 * (g - b) / d } else if max == g { 60.0 * (b - r) / d + 120.0 } else { 60.0 * (r - g) / d + 240.0 };
                let off = (hue - family.hue().unwrap_or(0.0)).rem_euclid(360.0);
                let off = off.min(360.0 - off);
                let edge = (self.soft as f32 * 0.6).clamp(1.0, 30.0);
                let near = ((30.0 + edge * 0.5 - off) / edge).clamp(0.0, 1.0);
                near * (d / max.max(1.0) * 4.0 - 0.2).clamp(0.0, 1.0) * (max / 24.0).min(1.0)
            }
        };
        if self.invert { 1.0 - w } else { w }
    }

    /// The selection for premultiplied pixels. Empty places are never selected.
    pub fn mask(&self, rgba: &[u8]) -> Vec<u8> {
        // Neighbours are often the same colour, so the last answer is kept.
        let (mut last, mut value) = ([0u8; 4], 0u8);
        rgba.chunks_exact(4)
            .map(|p| {
                let p = [p[0], p[1], p[2], p[3]];
                if p != last {
                    last = p;
                    value = match p[3] {
                        0 => 0,
                        a => (self.weight(straight(p)) * a as f32).round() as u8,
                    };
                }
                value
            })
            .collect()
    }

    pub fn sample(&mut self, c: [u8; 3], pick: Pick) {
        let list = match pick {
            Pick::New => {
                self.add.clear();
                self.remove.clear();
                &mut self.add
            }
            Pick::Add => &mut self.add,
            Pick::Remove => &mut self.remove,
        };
        if !list.contains(&c) && list.len() < MAX_SAMPLES {
            list.push(c);
        }
    }

    fn ready(&self) -> bool {
        self.what != What::Sampled || !self.add.is_empty()
    }
}

fn straight(p: [u8; 4]) -> [u8; 3] {
    let a = p[3] as u32;
    if a == 255 {
        return [p[0], p[1], p[2]];
    }
    [0, 1, 2].map(|k| ((p[k] as u32 * 255 + a / 2) / a.max(1)).min(255) as u8)
}

/// Longest side of the preview.
const SMALL: u32 = 268;

/// The open window.
pub struct State {
    pub range: Range,
    pub pick: Pick,
    /// How the result joins the selection there is.
    pub mode: SelMode,
    /// Every n-th pixel of the picture, premultiplied, and its size.
    small: Vec<u8>,
    size: [usize; 2],
    /// Undo and redo steps the small picture was taken at, and from all layers or one.
    taken: (usize, usize, bool),
    /// Show the picture on black instead of the mask.
    matte: bool,
    /// How the canvas shows it, the picture for that and what it was taken at.
    pub look: Look,
    full: (Vec<u8>, (usize, usize, bool)),
    pub redraw: bool,
    tex: Option<TextureHandle>,
    /// The settings changed since the preview was drawn.
    dirty: bool,
}

impl App {
    /// Opens the window; the foreground colour is the first sample.
    pub(crate) fn open_colour_range(&mut self) {
        if self.canvas.qm_on {
            self.say("Colour range does not work in quick mask. Q goes back");
            return;
        }
        let mut range = Range::default();
        range.add.push(self.color.map(|c| (c * 255.0).round() as u8));
        let mode = if self.canvas.sel.is_some() { SelMode::Intersect } else { SelMode::Replace };
        let mut s = State { range, pick: Pick::New, mode, small: Vec::new(), size: [0, 0], taken: (0, 0, true), matte: false, look: Look::Off, full: Default::default(), redraw: false, tex: None, dirty: true };
        self.colour_range_look(&mut s);
        self.dialog = Dialog::ColourRange(Box::new(s));
    }

    fn colour_range_source(&mut self) -> Vec<u8> {
        if self.wand_merged || self.canvas.active_no_pixels() {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        }
    }

    /// Takes the small picture again when the document changed under the window.
    fn colour_range_look(&mut self, s: &mut State) {
        let now = (self.canvas.undo.len(), self.canvas.redo.len(), self.wand_merged);
        let (w, h) = (self.canvas.w, self.canvas.h);
        let step = w.max(h).div_ceil(SMALL).max(1);
        let size = [w.div_ceil(step) as usize, h.div_ceil(step) as usize];
        if s.taken == now && s.size == size {
            return;
        }
        let px = self.colour_range_source();
        s.small.clear();
        s.small.reserve_exact(size[0] * size[1] * 4);
        for row in px.chunks_exact(w as usize * 4).step_by(step as usize) {
            row.chunks_exact(4).step_by(step as usize).for_each(|p| s.small.extend_from_slice(p));
        }
        (s.size, s.taken, s.dirty) = (size, now, true);
    }

    /// A click on the picture while the window is open.
    pub(crate) fn colour_range_click(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let merged = self.wand_merged || self.canvas.active_no_pixels();
        let c = self.canvas.pick(&mut self.gpu, d[0].floor() as i32, d[1].floor() as i32, merged);
        let (add, remove) = (self.mods.shift_key(), self.mods.alt_key());
        let Dialog::ColourRange(s) = &mut self.dialog else { return };
        if let Some(c) = c.filter(|c| c[3] > 0.0) {
            let pick = if add { Pick::Add } else if remove { Pick::Remove } else { s.pick };
            s.range.what = What::Sampled;
            s.range.sample([c[0], c[1], c[2]].map(|v| (v * 255.0).round() as u8), pick);
            s.dirty = true;
        }
        self.window.request_redraw();
    }

    /// Makes the selection. False when nothing matches; the old one stays then.
    pub(crate) fn colour_range_select(&mut self, range: &Range, mode: SelMode) -> bool {
        let px = self.colour_range_source();
        let new = range.mask(&px);
        drop(px);
        let base = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let mask = raster::combine(base, new, mode);
        if mask.iter().all(|m| *m == 0) {
            self.say("No pixel is in this colour range");
            return false;
        }
        let outlines = raster::mask_outline(&mask, self.canvas.w, self.canvas.h).unwrap_or_default();
        self.canvas.select(&self.gpu, mask, outlines, "Colour range");
        true
    }

    /// The window. False once it is done.
    pub(crate) fn colour_range_window(&mut self, ctx: &Context, s: &mut State) -> bool {
        self.colour_range_look(s);
        let has_sel = self.canvas.sel.is_some();
        let (closed, b) = crate::ui::tool_dialog(ctx, "colour-range", "Colour range", 300.0, Align2::LEFT_TOP, egui::vec2(56.0, 100.0), true, |ui| {
            settings(ui, s, &mut self.wand_merged, has_sel);
            s.redraw |= s.dirty;
            preview(ui, s);
            ui.label("On the canvas");
            s.redraw |= App::film_buttons(ui, &mut s.look);
            theme::footer(ui, "Select", Some("Cancel"), &[])
        });
        self.colour_range_film(s);
        let keep = match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary if s.range.ready() => {
                let mode = if has_sel { s.mode } else { SelMode::Replace };
                !self.colour_range_select(&s.range, mode)
            }
            Btn::Cancel => false,
            _ => true,
        };
        if !keep {
            self.canvas.film_look(Look::Off);
        }
        keep
    }

    /// Shows the range on the canvas. The picture is held in memory only while it does.
    pub(crate) fn colour_range_film(&mut self, s: &mut State) {
        if s.look == Look::Off {
            s.full = Default::default();
            self.canvas.film_look(Look::Off);
            return;
        }
        if s.full.0.is_empty() || s.full.1 != s.taken {
            s.full = (self.colour_range_source(), s.taken);
        } else if !s.redraw {
            return;
        }
        s.redraw = false;
        // Rows on a few threads, so a slider stays smooth on big pictures.
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 6);
        let part = (s.full.0.len() / 4).div_ceil(threads).max(1) * 4;
        let r = &s.range;
        let mask: Vec<u8> = std::thread::scope(|t| {
            let jobs: Vec<_> = s.full.0.chunks(part).map(|p| t.spawn(|| r.mask(p))).collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
        });
        let mask = raster::combine(self.canvas.sel.as_ref().map(|s| s.mask.as_slice()), mask, if self.canvas.sel.is_some() { s.mode } else { SelMode::Replace });
        self.canvas.film_show(&self.gpu, &mask, s.look);
        self.window.request_redraw();
    }
}

fn settings(ui: &mut Ui, s: &mut State, merged: &mut bool, has_sel: bool) {
    let r = &mut s.range;
    let mut changed = false;
    egui::ComboBox::from_id_salt("range-what").width(180.0).selected_text(r.what.name()).show_ui(ui, |ui| {
        for w in What::ALL {
            changed |= ui.selectable_value(&mut r.what, w, w.name()).changed();
        }
    });
    ui.spacing_mut().slider_width = 150.0;
    match r.what {
        What::Sampled => {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.pick, Pick::New, "Sample").tip("Click the picture to start from the colour there");
                ui.selectable_value(&mut s.pick, Pick::Add, "Add").tip("Click further colours to select them too (Shift+click)");
                ui.selectable_value(&mut s.pick, Pick::Remove, "Remove").tip("Click colours to leave out (Alt+click)");
            });
            changed |= ui.add(egui::Slider::new(&mut r.tolerance, 0..=200).text("Tolerance")).changed();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (list, sign) in [(&r.add, "+"), (&r.remove, "-")] {
                    if !list.is_empty() {
                        ui.label(sign);
                    }
                    for c in list.iter().take(8) {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 3.0, Color32::from_rgb(c[0], c[1], c[2]));
                    }
                }
            });
        }
        What::Shadows => changed |= ui.add(egui::Slider::new(&mut r.shadows, 0..=255).text("Up to")).changed(),
        What::Midtones => {
            changed |= ui.add(egui::Slider::new(&mut r.mid[0], 0..=255).text("From")).changed();
            changed |= ui.add(egui::Slider::new(&mut r.mid[1], 0..=255).text("To")).changed();
        }
        What::Highlights => changed |= ui.add(egui::Slider::new(&mut r.highlights, 0..=255).text("From")).changed(),
        _ => {}
    }
    if r.what != What::Sampled {
        changed |= ui.add(egui::Slider::new(&mut r.soft, 0..=100).text("Soft edge")).changed();
    }
    ui.horizontal(|ui| {
        changed |= ui.checkbox(&mut r.invert, "Invert").changed();
        ui.checkbox(merged, "All layers");
    });
    if has_sel {
        ui.horizontal(|ui| {
            for (m, name, tip) in [
                (SelMode::Intersect, "Within", "Keep only what is inside the selection there is"),
                (SelMode::Add, "Add", "Add to the selection there is"),
                (SelMode::Subtract, "Take away", "Take away from the selection there is"),
                (SelMode::Replace, "New", "Drop the selection there is"),
            ] {
                changed |= ui.selectable_value(&mut s.mode, m, name).tip(tip).changed();
            }
        });
    }
    s.dirty |= changed;
}

fn preview(ui: &mut Ui, s: &mut State) {
    if s.dirty || s.tex.is_none() {
        let mask = s.range.mask(&s.small);
        let px = mask
            .iter()
            .zip(s.small.chunks_exact(4))
            .map(|(&m, p)| if s.matte { Color32::from_rgb(p[0], p[1], p[2]).gamma_multiply(m as f32 / 255.0).to_opaque() } else { Color32::from_gray(m) })
            .collect();
        let img = egui::ColorImage::new(s.size, px);
        match &mut s.tex {
            Some(t) => t.set(img, egui::TextureOptions::NEAREST),
            None => s.tex = Some(ui.ctx().load_texture("colour-range", img, egui::TextureOptions::NEAREST)),
        }
        s.dirty = false;
    }
    if let Some(t) = &s.tex {
        let k = SMALL as f32 / s.size[0].max(s.size[1]).max(1) as f32;
        ui.vertical_centered(|ui| ui.image((t.id(), egui::vec2(s.size[0] as f32 * k, s.size[1] as f32 * k))));
    }
    if ui.checkbox(&mut s.matte, "Show the picture on black").changed() {
        s.dirty = true;
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_fade_out_over_the_outer_half_of_the_tolerance() {
        let mut r = Range { tolerance: 40, ..Default::default() };
        r.sample([100, 100, 100], Pick::New);
        assert_eq!(r.weight([100, 100, 100]), 1.0);
        assert_eq!(r.weight([120, 100, 90]), 1.0);
        let edge = r.weight([131, 100, 100]);
        assert!(edge > 0.3 && edge < 0.6, "{edge}");
        assert_eq!(r.weight([141, 100, 100]), 0.0);
        r.sample([200, 0, 0], Pick::Add);
        assert_eq!(r.weight([200, 0, 0]), 1.0);
        r.sample([100, 100, 100], Pick::Remove);
        assert_eq!(r.weight([100, 100, 100]), 0.0);
        r.tolerance = 0;
        assert_eq!((r.weight([200, 0, 0]), r.weight([201, 0, 0])), (1.0, 0.0));
        r.sample([1, 2, 3], Pick::New);
        assert_eq!((r.add.len(), r.remove.len()), (1, 0));
    }

    #[test]
    fn colour_families_split_by_hue_and_leave_greys_out() {
        let of = |what, c: [u8; 3]| Range { what, ..Default::default() }.weight(c);
        let pure = [[230, 20, 20], [220, 220, 20], [20, 200, 30], [10, 200, 200], [20, 30, 220], [210, 20, 200]];
        for (k, w) in [What::Reds, What::Yellows, What::Greens, What::Cyans, What::Blues, What::Magentas].into_iter().enumerate() {
            for (n, c) in pure.iter().enumerate() {
                assert_eq!(of(w, *c), if n == k { 1.0 } else { 0.0 }, "{w:?} {c:?}");
            }
            assert_eq!((of(w, [128; 3]), of(w, [0; 3])), (0.0, 0.0));
        }
        // Orange lies between red and yellow.
        assert!((of(What::Reds, [240, 120, 0]) - 0.5).abs() < 0.1);
        assert_eq!(What::ALL.map(|w| w.name())[1], "Reds");
    }

    #[test]
    fn tones_split_by_brightness_and_empty_pixels_stay_out() {
        let of = |what, v: u8| Range { what, ..Default::default() }.weight([v; 3]);
        assert_eq!([30, 128, 220].map(|v| of(What::Shadows, v)), [1.0, 0.0, 0.0]);
        assert_eq!([30, 128, 220].map(|v| of(What::Midtones, v)), [0.0, 1.0, 0.0]);
        assert_eq!([30, 128, 220].map(|v| of(What::Highlights, v)), [0.0, 0.0, 1.0]);
        let r = Range { what: What::Highlights, invert: true, ..Default::default() };
        // Black, empty, half see-through white.
        assert_eq!(r.mask(&[0, 0, 0, 255, 0, 0, 0, 0, 128, 128, 128, 128]), [255, 0, 0]);
        let r = Range { what: What::Highlights, ..Default::default() };
        assert_eq!(r.mask(&[128, 128, 128, 128]), [128]);
    }
}
