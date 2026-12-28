//! Refine edge: finds how much of every pixel near the selection's edge belongs to the
//! subject, for hair and fur. For each pixel in the band around the edge, or where the pen
//! painted, colours are looked up on both sides and the pair that explains the pixel best
//! says how much of each is in it. The work runs on its own thread and can be stopped.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc};

use egui::{Align2, Context};

use crate::app::{App, Dialog};
use crate::canvas::IRect;
use crate::raster::{self, SelMode};
use crate::selfilm::Look;
use crate::selmath;
use crate::theme::{self, Btn, Tip};

/// What goes in: a premultiplied picture, the rough selection, and where the pen said
/// that hair is.
pub struct Input {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
    pub mask: Vec<u8>,
}

/// How much of a pixel is the subject, and the subject's colour where it is mixed.
pub struct Matte {
    pub alpha: Vec<u8>,
    /// Place in the picture and the subject's own colour, premultiplied by the pixel's
    /// alpha in the layer.
    pub clean: Vec<(u32, [u8; 3])>,
}

const DIRS: usize = 12;

/// Runs `f` over the rows of `list` on a few threads and puts the answers behind each other.
fn spread<T: Send, R: Send>(list: &[T], f: impl Fn(&[T]) -> Vec<R> + Sync) -> Vec<R>
where
    T: Sync,
{
    let n = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 6);
    let part = list.len().div_ceil(n).max(1);
    std::thread::scope(|s| {
        let jobs: Vec<_> = list.chunks(part).map(|c| s.spawn(|| f(c))).collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    })
}

/// None when it was stopped. `radius` is the width of the band on each side of the edge,
/// `brush` marks more pixels to work out.
pub fn matte(i: &Input, brush: &[bool], radius: f32, stop: &AtomicBool) -> Option<Matte> {
    let (w, h) = (i.w, i.h);
    let mut alpha: Vec<u8> = i.mask.clone();
    let mut unknown = vec![false; w * h];
    if radius >= 0.5 {
        let out = raster::distance2(|k| i.mask[k] >= 128, w, h);
        let inn = raster::distance2(|k| i.mask[k] < 128, w, h);
        let r2 = radius * radius;
        for k in 0..w * h {
            // An edge needs both sides: with everything selected there is none.
            unknown[k] = out[k].max(inn[k]) <= r2 && out[k].is_finite() && inn[k].is_finite();
        }
    }
    for (u, b) in unknown.iter_mut().zip(brush) {
        *u |= b;
    }
    let list: Vec<u32> = (0..(w * h) as u32).filter(|&k| unknown[k as usize]).collect();
    if list.is_empty() || stop.load(Relaxed) {
        return (!stop.load(Relaxed)).then_some(Matte { alpha, clean: Vec::new() });
    }
    // Rays stop after this many steps: hair drawn over with the pen can be far from both.
    let far = (radius * 3.0).max(48.0) as i32;
    let far = if brush.iter().any(|b| *b) { far.max(160) } else { far };
    let at = |k: usize| std::array::from_fn::<f32, 4, _>(|c| i.rgba[k * 4 + c] as f32);
    let dirs: Vec<[f32; 2]> = (0..DIRS).map(|k| (k as f32 / DIRS as f32 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| [c, s]).collect();
    let found = spread(&list, |part| {
        let mut out = Vec::with_capacity(part.len());
        let (mut fg, mut bg): (Vec<([f32; 4], f32)>, Vec<([f32; 4], f32)>) = (Vec::new(), Vec::new());
        for &k in part {
            if k % 64 == 0 && stop.load(Relaxed) {
                break;
            }
            let k = k as usize;
            let (x, y) = ((k % w) as i32, (k / w) as i32);
            fg.clear();
            bg.clear();
            for d in &dirs {
                let (mut f, mut b) = (false, false);
                // Every step looks at one pixel, later ones are longer.
                let mut t = 1.0f32;
                while t < far as f32 && !(f && b) {
                    let (px, py) = (x + (d[0] * t).round() as i32, y + (d[1] * t).round() as i32);
                    if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                        break;
                    }
                    let q = py as usize * w + px as usize;
                    if !unknown[q] {
                        let inside = i.mask[q] >= 128;
                        let (seen, list) = if inside { (&mut f, &mut fg) } else { (&mut b, &mut bg) };
                        if !*seen {
                            *seen = true;
                            // A pixel or two further in the colour is surer.
                            let deep = [px + (d[0] * 2.0).round() as i32, py + (d[1] * 2.0).round() as i32];
                            let ok = deep[0] >= 0 && deep[1] >= 0 && deep[0] < w as i32 && deep[1] < h as i32;
                            let z = if ok { deep[1] as usize * w + deep[0] as usize } else { q };
                            let z = if !unknown[z] && (i.mask[z] >= 128) == inside { z } else { q };
                            list.push((at(z), t));
                        }
                    }
                    t += 1.0 + t * 0.06;
                }
            }
            let c = at(k);
            if fg.is_empty() || bg.is_empty() {
                // Nothing on one side in reach: it belongs to the other one.
                let a = if fg.is_empty() && bg.is_empty() { i.mask[k] as f32 / 255.0 } else if bg.is_empty() { 1.0 } else { 0.0 };
                out.push((a, 0.0, [c[0], c[1], c[2]]));
                continue;
            }
            let near_f = fg.iter().map(|v| v.1).fold(f32::MAX, f32::min);
            let near_b = bg.iter().map(|v| v.1).fold(f32::MAX, f32::min);
            let mut best = (f32::MAX, 0.0, 0.0, [0.0; 3]);
            for (f, tf) in &fg {
                for (b, tb) in &bg {
                    let (mut dot, mut len) = (0.0, 0.0);
                    for n in 0..4 {
                        dot += (c[n] - b[n]) * (f[n] - b[n]);
                        len += (f[n] - b[n]) * (f[n] - b[n]);
                    }
                    let a = if len < 1.0 { 0.5 } else { (dot / len).clamp(0.0, 1.0) };
                    let miss: f32 = (0..4).map(|n| (c[n] - (f[n] * a + b[n] * (1.0 - a))).powi(2)).sum::<f32>().sqrt();
                    let cost = miss + 3.0 * (tf / near_f + tb / near_b);
                    if cost < best.0 {
                        // Colours close to each other say little.
                        best = (cost, a, (len.sqrt() / 60.0).min(1.0) * (-miss / 24.0).exp(), [f[0], f[1], f[2]]);
                    }
                }
            }
            out.push((best.1, best.2, best.3));
        }
        out
    });
    if stop.load(Relaxed) || found.len() != list.len() {
        return None;
    }
    // Neighbours of the same colour agree on an answer, sure ones count more.
    let mut slot = vec![u32::MAX; w * h];
    for (n, &k) in list.iter().enumerate() {
        slot[k as usize] = n as u32;
    }
    let even = spread(&list, |part| {
        part.iter()
            .map(|&k| {
                let k = k as usize;
                let (x, y) = ((k % w) as i32, (k / w) as i32);
                let c = at(k);
                let (mut sum, mut all) = (0.0, 1e-6);
                for dy in -2..=2i32 {
                    for dx in -2..=2i32 {
                        let (px, py) = (x + dx, y + dy);
                        if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                            continue;
                        }
                        let q = py as usize * w + px as usize;
                        let (a, sure) = match slot[q] {
                            u32::MAX => (if i.mask[q] >= 128 { 1.0 } else { 0.0 }, 0.3),
                            n => (found[n as usize].0, found[n as usize].1 + 0.02),
                        };
                        let z = at(q);
                        let d2: f32 = (0..4).map(|n| (z[n] - c[n]).powi(2)).sum();
                        let near = (-(dx * dx + dy * dy) as f32 / 3.0).exp();
                        let wt = near * sure * (-d2 / 300.0).exp();
                        sum += a * wt;
                        all += wt;
                    }
                }
                sum / all
            })
            .collect()
    });
    let mut clean = Vec::new();
    for ((&k, a), f) in list.iter().zip(&even).zip(&found) {
        let v = (a * 255.0).round() as u8;
        alpha[k as usize] = v;
        if v > 0 && v < 250 {
            clean.push((k, f.2.map(|v| v.round() as u8)));
        }
    }
    Some(Matte { alpha, clean })
}

/// The steps after the matte: all four are 0 for leaving it as it is.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Finish {
    pub smooth: f32,
    pub feather: f32,
    /// 0..1
    pub contrast: f32,
    /// -1..1, inwards to outwards.
    pub shift: f32,
}

pub fn finish(alpha: &[u8], w: u32, h: u32, f: &Finish) -> Vec<u8> {
    let mut m = if f.smooth >= 0.5 { selmath::smooth(alpha, w, h, f.smooth) } else { alpha.to_vec() };
    if f.feather >= 0.5 {
        m = raster::feather_mask(&m, w, h, f.feather);
    }
    if f.contrast > 0.0 || f.shift != 0.0 {
        // One curve for both: steeper, around a middle that is moved.
        let k = 1.0 / (1.0 - f.contrast.clamp(0.0, 1.0) * 0.98);
        let mid = 0.5 - f.shift.clamp(-1.0, 1.0) * 0.49;
        let mut t = [0u8; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let a = i as f32 / 255.0;
            // Move the middle first, ends stay ends.
            let a = if a < mid { a * 0.5 / mid } else { 0.5 + (a - mid) * 0.5 / (1.0 - mid) };
            *v = (((a - 0.5) * k + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        m.iter_mut().for_each(|v| *v = t[*v as usize]);
    }
    m
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    Selection,
    Mask,
    Layer,
}

struct Running {
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Option<Matte>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// The open window.
pub struct State {
    input: Arc<Input>,
    brush: Vec<bool>,
    pub radius: f32,
    pub finish: Finish,
    pub to: To,
    /// Takes the background's colour out of mixed pixels (new layer only).
    pub clean: bool,
    look: Look,
    /// Diameter of the pen that marks hair, and where it was.
    pub size: f32,
    last: Option<[f32; 2]>,
    matte: Option<Matte>,
    shown: Vec<u8>,
    job: Option<Running>,
    /// The matte, or only the finish, has to be made again.
    due: bool,
    due_finish: bool,
}

impl State {
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.due || self.due_finish
    }

    /// Marks (or unmarks) pixels from the last place to `d`.
    pub fn paint(&mut self, d: [f32; 2], erase: bool) {
        let from = self.last.unwrap_or(d);
        self.last = Some(d);
        let r = (self.size * 0.5).max(0.5);
        let (w, h) = (self.input.w as i32, self.input.h as i32);
        let v = [d[0] - from[0], d[1] - from[1]];
        let len2 = (v[0] * v[0] + v[1] * v[1]).max(1e-6);
        let lo = [0, 1].map(|k| (from[k].min(d[k]) - r).floor() as i32);
        let hi = [0, 1].map(|k| (from[k].max(d[k]) + r).ceil() as i32);
        for y in lo[1].max(0)..hi[1].min(h) {
            for x in lo[0].max(0)..hi[0].min(w) {
                let p = [x as f32 + 0.5 - from[0], y as f32 + 0.5 - from[1]];
                let t = ((p[0] * v[0] + p[1] * v[1]) / len2).clamp(0.0, 1.0);
                if (p[0] - v[0] * t).hypot(p[1] - v[1] * t) <= r {
                    self.brush[(y * w + x) as usize] = !erase;
                }
            }
        }
    }
}

impl App {
    pub(crate) fn open_refine(&mut self) {
        let no = if self.canvas.sel.is_none() {
            "Select the subject roughly first"
        } else if self.canvas.qm_on {
            "Leave the quick mask first"
        } else if self.canvas.active_no_pixels() {
            "Pick a layer with pixels"
        } else {
            ""
        };
        if !no.is_empty() {
            return self.say(no);
        }
        let mask = self.canvas.sel.as_ref().map(|s| s.mask.clone()).unwrap_or_default();
        let rgba = self.canvas.read_layer(&self.gpu, self.canvas.active);
        let n = mask.len();
        let input = Arc::new(Input { w: self.canvas.w as usize, h: self.canvas.h as usize, rgba, mask });
        self.dialog = Dialog::Refine(Box::new(State {
            input,
            brush: vec![false; n],
            radius: 8.0,
            finish: Finish::default(),
            to: To::Selection,
            clean: true,
            look: Look::White,
            size: 40.0,
            last: None,
            matte: None,
            shown: Vec::new(),
            job: None,
            due: true,
            due_finish: false,
        }));
    }

    /// Starts what is due and takes what is done.
    pub(crate) fn refine_step(&mut self, s: &mut State) {
        if s.due && s.last.is_none() {
            s.due = false;
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel();
            let (stop2, input, brush, radius, window) = (stop.clone(), s.input.clone(), s.brush.clone(), s.radius, self.window.clone());
            let ok = std::thread::Builder::new().name("refine".into()).spawn(move || {
                let _ = tx.send(matte(&input, &brush, radius, &stop2));
                window.request_redraw();
            });
            // The one before is stopped as it is dropped.
            s.job = ok.ok().map(|_| Running { stop, rx });
        }
        let answer = s.job.as_ref().and_then(|j| match j.rx.try_recv() {
            Ok(m) => Some(m),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        });
        if let Some(m) = answer {
            s.job = None;
            if m.is_some() {
                s.matte = m;
                s.due_finish = true;
            }
        }
        if std::mem::take(&mut s.due_finish) {
            if let Some(m) = &s.matte {
                s.shown = finish(&m.alpha, self.canvas.w, self.canvas.h, &s.finish);
                self.canvas.film_show(&self.gpu, &s.shown, s.look);
                self.window.request_redraw();
            }
        }
    }

    /// The window. False once it is done.
    pub(crate) fn refine_window(&mut self, ctx: &Context, s: &mut State) -> bool {
        self.refine_step(s);
        let working = s.job.is_some();
        let mut relook = false;
        let (closed, b) = crate::ui::tool_dialog(ctx, "refine-edge", "Refine edge", 320.0, Align2::LEFT_TOP, egui::vec2(56.0, 100.0), true, |ui| {
            relook = App::film_buttons(ui, &mut s.look);
            ui.spacing_mut().slider_width = 150.0;
            let r = ui.add(egui::Slider::new(&mut s.radius, 0.0..=100.0).max_decimals(1).suffix(" px").text("Radius")).tip("How far from the edge pixels can be partly selected");
            s.due |= r.changed();
            ui.add(egui::Slider::new(&mut s.size, 1.0..=500.0).logarithmic(true).max_decimals(0).suffix(" px").text("Hair pen")).tip("Paint over hair and fur on the picture, Alt takes it back");
            ui.separator();
            let was = s.finish;
            let f = &mut s.finish;
            ui.add(egui::Slider::new(&mut f.smooth, 0.0..=40.0).max_decimals(1).text("Smooth"));
            ui.add(egui::Slider::new(&mut f.feather, 0.0..=100.0).max_decimals(1).suffix(" px").text("Feather"));
            ui.add(egui::Slider::new(&mut f.contrast, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).text("Contrast"));
            ui.add(egui::Slider::new(&mut f.shift, -1.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).text("Shift edge"));
            s.due_finish |= was != s.finish;
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Result");
                for (t, name) in [(To::Selection, "Selection"), (To::Mask, "Layer mask"), (To::Layer, "New layer")] {
                    ui.selectable_value(&mut s.to, t, name);
                }
            });
            ui.add_enabled(s.to == To::Layer, egui::Checkbox::new(&mut s.clean, "Clean colours")).tip("Takes the background's colour out of hair and soft edges");
            theme::hint(ui, if working { "Working..." } else { " " });
            theme::footer(ui, "OK", Some("Cancel"), &[])
        });
        if relook {
            self.canvas.film_show(&self.gpu, &s.shown, s.look);
        }
        if s.due || s.due_finish {
            self.window.request_redraw();
        }
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            // What is still being worked out comes first.
            Btn::Primary if !s.busy() && s.matte.is_some() => {
                self.canvas.film_look(Look::Off);
                self.refine_apply(s);
                false
            }
            Btn::Cancel => {
                self.canvas.film_look(Look::Off);
                false
            }
            _ => true,
        }
    }

    pub(crate) fn refine_apply(&mut self, s: &State) {
        match s.to {
            To::Selection => {
                self.mask_to_selection(s.shown.clone(), SelMode::Replace, "Refine edge");
            }
            To::Mask => {
                if !self.canvas.mask_from(&self.gpu, &s.shown, "Refine edge") {
                    self.say("The layer cannot have a mask");
                }
            }
            To::Layer => {
                let clean = s.matte.as_ref().filter(|_| s.clean).map_or(&[][..], |m| &m.clean);
                self.canvas.cut_out(&self.gpu, &s.shown, clean);
            }
        }
    }

    /// The hair pen on the picture. True when the window took the press or move.
    pub(crate) fn refine_pen(&mut self, d: Option<[f32; 2]>, start: bool) -> bool {
        let erase = self.mods.alt_key();
        let Dialog::Refine(s) = &mut self.dialog else { return false };
        match d {
            Some(d) if start || s.last.is_some() => s.paint(d, erase),
            Some(_) => return false,
            None => {
                if s.last.take().is_none() {
                    return false;
                }
                s.due = true;
            }
        }
        self.window.request_redraw();
        true
    }
}

impl crate::canvas::Canvas {
    /// Gives the active layer this mask, in place of the one it may have.
    pub fn mask_from(&mut self, gpu: &crate::gpu::Gpu, mask: &[u8], label: &'static str) -> bool {
        let Some(i) = self.mask_index() else { return false };
        let (id, on) = (self.layers[i].id, self.layers[i].mask_on);
        let old = self.layers[i].mask.take();
        self.put_mask_raw(gpu, i, mask, on || old.is_none());
        self.mark_all_dirty();
        self.push_history(label, vec![crate::canvas::Op::Mask { id, tex: old }]);
        true
    }

    /// The layer's picture once more on a new layer above, with `mask` as its layer mask
    /// and the colours in `clean` in place of its own. The old layer is hidden.
    pub fn cut_out(&mut self, gpu: &crate::gpu::Gpu, mask: &[u8], clean: &[(u32, [u8; 3])]) {
        let Some(from) = self.paint_index() else { return };
        self.ensure_full(gpu, from);
        let mut px = self.read_raw(gpu, from);
        let d = self.depth;
        for &(k, c) in clean {
            let at = &mut px[k as usize * d.bytes()..][..d.bytes()];
            let a = d.get(at)[3];
            d.put(at, [c[0] as f32 / 255.0 * a.min(1.0), c[1] as f32 / 255.0 * a.min(1.0), c[2] as f32 / 255.0 * a.min(1.0), a]);
        }
        let old = self.layers[from].props();
        let (old_id, name) = (self.layers[from].id, self.unique_name(&format!("{} cut out", self.layers[from].name)));
        let i = self.add_in_slot(gpu, &name);
        gpu.write_raw(&self.layers[i].tex.texture, 0, 0, self.w, self.h, &px);
        self.put_mask_raw(gpu, i, mask, true);
        let id = self.layers[i].id;
        self.active = i;
        if let Some(k) = self.index_of(old_id) {
            self.layers[k].visible = false;
        }
        self.mark_dirty(IRect::full(self.w, self.h));
        self.push_history("Cut out", vec![crate::canvas::Op::Remove { id }, crate::canvas::Op::Props { id: old_id, props: old }]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thin strands of dark hair on a light ground, right of a dark block.
    fn hair() -> (Input, Vec<f32>) {
        let (w, h) = (120usize, 60usize);
        let mut truth = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let strand = 0.7 * (1.0 - ((y as f32 % 6.0) - 2.5).abs()).clamp(0.0, 1.0);
                truth[y * w + x] = if x < 40 { 1.0 } else if x < 64 { strand } else { 0.0 };
            }
        }
        let rgba = truth.iter().flat_map(|a| {
            let c = [40.0, 25.0, 15.0].map(|f| 0.0f32 + f * a);
            let b = [200.0, 215.0, 235.0].map(|b| b * (1.0 - a));
            [(c[0] + b[0]) as u8, (c[1] + b[1]) as u8, (c[2] + b[2]) as u8, 255]
        }).collect();
        // The rough selection ends in the middle of the hair.
        let mask = (0..w * h).map(|i| if i % w < 52 { 255 } else { 0 }).collect();
        (Input { w, h, rgba, mask }, truth)
    }

    #[test]
    fn hair_comes_out_strand_by_strand() {
        let (i, truth) = hair();
        let m = matte(&i, &vec![false; i.w * i.h], 14.0, &AtomicBool::new(false)).unwrap();
        let off = |a: &[u8]| {
            let v: Vec<f32> = (0..i.w * i.h).filter(|k| (40..64).contains(&(k % i.w))).map(|k| (a[k] as f32 / 255.0 - truth[k]).abs()).collect();
            v.iter().sum::<f32>() / v.len() as f32
        };
        assert!(off(&i.mask) > 0.3, "the rough one is far off: {}", off(&i.mask));
        assert!(off(&m.alpha) < 0.06, "{}", off(&m.alpha));
        // The ground's light colour is gone from the strands.
        let k = m.clean.iter().filter(|c| m.alpha[c.0 as usize] > 60).map(|c| c.1[2]).max().unwrap();
        assert!(k < 60, "{k}");
        // The pen finds what the band does not reach.
        let small = matte(&i, &vec![false; i.w * i.h], 1.0, &AtomicBool::new(false)).unwrap();
        let brush: Vec<bool> = (0..i.w * i.h).map(|k| (38..68).contains(&(k % i.w))).collect();
        let pen = matte(&i, &brush, 1.0, &AtomicBool::new(false)).unwrap();
        assert!(off(&small.alpha) > 0.2 && off(&pen.alpha) < 0.06, "{} {}", off(&small.alpha), off(&pen.alpha));
    }

    #[test]
    fn it_stops_and_leaves_full_selections_alone() {
        let (mut i, _) = hair();
        assert!(matte(&i, &vec![false; i.w * i.h], 14.0, &AtomicBool::new(true)).is_none());
        i.mask.fill(255);
        let m = matte(&i, &vec![false; i.w * i.h], 14.0, &AtomicBool::new(false)).unwrap();
        assert!(m.alpha.iter().all(|&v| v == 255) && m.clean.is_empty());
    }

    #[test]
    fn the_finish_moves_and_hardens_the_edge() {
        let ramp: Vec<u8> = (0..256).map(|v| v as u8).collect();
        let f = |f: Finish| finish(&ramp, 256, 1, &f);
        assert_eq!(f(Finish::default()), ramp);
        let hard = f(Finish { contrast: 1.0, ..Default::default() });
        assert!(hard[100] == 0 && hard[155] == 255);
        let wide = f(Finish { shift: 0.5, ..Default::default() });
        let thin = f(Finish { shift: -0.5, ..Default::default() });
        assert!(wide[90] > 90 && thin[160] < 160 && wide[0] == 0 && wide[255] == 255 && thin[255] == 255);
    }
}
