//! Content-aware scale (seam carving, Avidan and Shamir 2007, with the forward energy of
//! Rubinstein 2008): takes out or doubles paths of pixels that nobody misses, one at a
//! time, on its own thread.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{mpsc, Arc};

use egui::{Align2, Context};

use crate::app::{App, Dialog};
use crate::canvas::{Canvas, IRect, Remake};
use crate::depth::Depth;
use crate::gpu::{Gpu, Tex};
use crate::theme::{self, Btn, Tip};

/// This pixel is the middle between its source and the next one.
const BETWEEN: u16 = 1 << 15;

/// One direction done: for every new pixel where in its old line it comes from.
pub struct Pass {
    /// Lines run down the picture instead of across.
    down: bool,
    /// Old and new length of a line, and how many there are.
    from: usize,
    to: usize,
    lines: usize,
    src: Vec<u16>,
}

impl Pass {
    /// New size after it, from the old one.
    fn size(&self) -> [usize; 2] {
        if self.down { [self.lines, self.to] } else { [self.to, self.lines] }
    }

    /// Does to raw pixels of `n` bytes what was found. `mix` makes the middle of two.
    fn apply(&self, px: &[u8], n: usize, mix: &dyn Fn(&[u8], &[u8], &mut [u8])) -> Vec<u8> {
        let [w, h] = self.size();
        let old_w = if self.down { self.lines } else { self.from };
        let mut out = vec![0u8; w * h * n];
        for line in 0..self.lines {
            for i in 0..self.to {
                let s = self.src[line * self.to + i];
                let k = (s & !BETWEEN) as usize;
                let at = |k: usize| if self.down { k * old_w + line } else { line * old_w + k } * n;
                let d = if self.down { i * w + line } else { line * w + i } * n;
                let a = at(k);
                if s & BETWEEN != 0 {
                    let b = at((k + 1).min(self.from - 1));
                    mix(&px[a..a + n], &px[b..b + n], &mut out[d..d + n]);
                } else {
                    out[d..d + n].copy_from_slice(&px[a..a + n]);
                }
            }
        }
        out
    }
}

pub fn apply_raw(passes: &[Pass], px: Vec<u8>, d: Depth) -> Vec<u8> {
    let mix = |a: &[u8], b: &[u8], out: &mut [u8]| {
        let (a, b) = (d.get(a), d.get(b));
        d.put(out, std::array::from_fn(|k| (a[k] + b[k]) * 0.5));
    };
    passes.iter().fold(px, |px, p| p.apply(&px, d.bytes(), &mix))
}

fn apply_gray(passes: &[Pass], px: Vec<u8>) -> Vec<u8> {
    passes.iter().fold(px, |px, p| p.apply(&px, 1, &|a, b, out| out[0] = ((a[0] as u16 + b[0] as u16) / 2) as u8))
}

struct Work<'a> {
    stop: &'a AtomicBool,
    progress: &'a dyn Fn(usize),
}

/// Finds `k` seams from top to bottom one after the other. `gray` and `extra` (added to the
/// cost) are taken apart as it goes. Returns where in their line the pixels that are left
/// came from, `w - k` in each line (lines stay `w` apart), and those taken out.
fn carve(gray: &mut [u8], extra: &mut [i16], w: usize, h: usize, k: usize, work: &Work) -> Option<(Vec<u16>, Vec<Vec<u16>>)> {
    let mut idx: Vec<u16> = (0..w * h).map(|i| (i % w) as u16).collect();
    let mut gone = vec![Vec::with_capacity(k); h];
    // Which of the three above every pixel follows: 0 left, 1 straight, 2 right.
    let mut way = vec![1u8; w * h];
    // Costs of the line above and this one, with a wall on both sides.
    let (mut up, mut now) = (vec![0i32; w + 2], vec![0i32; w + 2]);
    const WALL: i32 = i32::MAX / 4;
    for n in 0..k {
        if work.stop.load(Relaxed) {
            return None;
        }
        (work.progress)(1);
        let cw = w - n;
        up.fill(0);
        for y in 0..h {
            let row = &gray[y * w..y * w + cw];
            let above = &gray[y.saturating_sub(1) * w..][..cw];
            let add = &extra[y * w..y * w + cw];
            let dir = &mut way[y * w..y * w + cw];
            (up[0], up[cw + 1]) = (WALL, WALL);
            let mut cost = |x: usize| {
                let l = row[x.saturating_sub(1)] as i32;
                let r = row[(x + 1).min(cw - 1)] as i32;
                let u = above[x] as i32;
                let across = (r - l).abs();
                let a = up[x] + across + (u - l).abs();
                let b = up[x + 1] + across;
                let c = up[x + 2] + across + (u - r).abs();
                let m = a.min(b).min(c);
                dir[x] = if b == m { 1 } else if a == m { 0 } else { 2 };
                now[x + 1] = m + add[x] as i32;
            };
            for x in 0..cw {
                cost(x);
            }
            std::mem::swap(&mut up, &mut now);
        }
        let mut x = (0..cw).min_by_key(|x| up[x + 1]).unwrap_or(0);
        for y in (0..h).rev() {
            let at = y * w;
            gone[y].push(idx[at + x]);
            let step = way[at + x] as usize;
            gray.copy_within(at + x + 1..at + cw, at + x);
            extra.copy_within(at + x + 1..at + cw, at + x);
            idx.copy_within(at + x + 1..at + cw, at + x);
            // Wall costs keep it inside, the clamp is for the narrowest picture.
            x = (x + step).saturating_sub(1).min(cw.saturating_sub(2));
        }
    }
    Some((idx, gone))
}

fn turned<T: Copy + Default>(px: &[T], w: usize, h: usize) -> Vec<T> {
    let mut out = vec![T::default(); w * h];
    for y in 0..h {
        for x in 0..w {
            out[x * h + y] = px[y * w + x];
        }
    }
    out
}

/// How to get from `w` x `h` to `nw` x `nh`, or None when stopped. `gray` is what the
/// picture looks like, `extra` holds what to keep (above 0) or be rid of (below 0).
pub fn plan(gray: Vec<u8>, extra: Vec<i16>, [w, h]: [usize; 2], [nw, nh]: [usize; 2], stop: &AtomicBool, progress: &dyn Fn(f32)) -> Option<Vec<Pass>> {
    let total = (w.abs_diff(nw) + h.abs_diff(nh)).max(1);
    let done = std::cell::Cell::new(0usize);
    let step = |n: usize| {
        done.set(done.get() + n);
        // Every percent is enough.
        if done.get() * 100 / total != (done.get() - n) * 100 / total {
            progress(done.get() as f32 / total as f32);
        }
    };
    let work = Work { stop, progress: &step };
    let (mut gray, mut extra, mut size) = (gray, extra, [w, h]);
    let mut passes = Vec::new();
    for (down, goal) in [(false, nw), (true, nh)] {
        loop {
            let (len, lines) = if down { (size[1], size[0]) } else { (size[0], size[1]) };
            if len == goal {
                break;
            }
            let (mut g, mut e) = if down { (turned(&gray, size[0], size[1]), turned(&extra, size[0], size[1])) } else { (gray.clone(), extra.clone()) };
            let pass = if goal < len {
                let (idx, _) = carve(&mut g, &mut e, len, lines, len - goal, &work)?;
                let src = (0..lines).flat_map(|l| idx[l * len..l * len + goal].iter().copied()).collect();
                Pass { down, from: len, to: goal, lines, src }
            } else {
                // Doubling too much of it at once would only stretch the same few seams.
                let k = (goal - len).min((len / 2).max(1)).min(len.saturating_sub(1).max(1));
                if len < 2 {
                    Pass { down, from: len, to: goal, lines, src: vec![0; goal * lines] }
                } else {
                    // What is to go must not be doubled.
                    e.iter_mut().for_each(|v| *v = (*v).max(0));
                    let (_, gone) = carve(&mut g, &mut e, len, lines, k, &work)?;
                    let mut src = Vec::with_capacity((len + k) * lines);
                    let mut twice = vec![false; len];
                    for line in &gone {
                        twice.fill(false);
                        line.iter().for_each(|x| twice[*x as usize] = true);
                        for (x, t) in twice.iter().enumerate() {
                            src.push(x as u16);
                            if *t {
                                src.push(x as u16 | BETWEEN);
                            }
                        }
                    }
                    Pass { down, from: len, to: len + k, lines, src }
                }
            };
            gray = pass.apply(&gray, 1, &|a, b, out| out[0] = ((a[0] as u16 + b[0] as u16) / 2) as u8);
            let bytes = pass.apply(bytemuck::cast_slice(&extra), 2, &|a, _, out| out.copy_from_slice(a));
            extra = bytemuck::pod_collect_to_vec(&bytes);
            size = pass.size();
            passes.push(pass);
        }
    }
    Some(passes)
}

/// What the selection means for the seams.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Nothing,
    Keep,
    Remove,
}

struct Running {
    stop: Arc<AtomicBool>,
    /// 0..1 as bits.
    done: Arc<AtomicU32>,
    rx: mpsc::Receiver<Option<Vec<Pass>>>,
    /// The layer (None: all of the picture), what of it changes, the new size.
    layer: Option<u64>,
    area: IRect,
    to: [u32; 2],
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

pub struct State {
    pub whole: bool,
    pub w: u32,
    pub h: u32,
    pub role: Role,
    /// Size of the active layer's pixels and of the picture.
    layer: Option<IRect>,
    full: [u32; 2],
    job: Option<Running>,
}

impl State {
    pub fn working(&self) -> bool {
        self.job.is_some()
    }

    fn size(&self) -> [u32; 2] {
        match self.layer {
            Some(r) if !self.whole => [r.w(), r.h()],
            _ => self.full,
        }
    }
}

impl App {
    pub(crate) fn open_seam(&mut self) {
        if self.canvas.qm_on {
            return self.say("Leave the quick mask first");
        }
        let usable = !self.canvas.active_no_pixels() && !self.canvas.edit_mask && self.canvas.active_source().is_none() && !self.canvas.active_hidden();
        let layer = self.canvas.paint_index().filter(|&i| usable && !self.canvas.locked(i, crate::canvas::lock::PIXELS) && !self.canvas.active_moved()).and_then(|i| {
            self.canvas.ensure_full(&self.gpu, i);
            let r = self.canvas.depth.bounds(&self.canvas.read_raw(&self.gpu, i), self.canvas.w);
            (!r.is_empty()).then_some(r)
        });
        let full = [self.canvas.w, self.canvas.h];
        let role = if self.canvas.sel.is_some() { Role::Keep } else { Role::Nothing };
        self.dialog = Dialog::Seam(Box::new(State { whole: true, w: full[0], h: full[1], role, layer, full, job: None }));
    }

    pub(crate) fn seam_start(&mut self, s: &mut State) {
        let full = self.canvas.full();
        let (layer, area) = match (s.layer.filter(|_| !s.whole), self.canvas.paint_index()) {
            (Some(r), Some(i)) => (Some(self.canvas.layers[i].id), r),
            _ => (None, full),
        };
        let to = [s.w, s.h];
        let (x, y, w, h) = (area.x0 as u32, area.y0 as u32, area.w(), area.h());
        // Bits of a line number are used for something else.
        if to == [w, h] || w.max(h).max(to[0]).max(to[1]) >= BETWEEN as u32 {
            return;
        }
        let rgba = match self.canvas.paint_index().filter(|_| layer.is_some()) {
            Some(i) => self.gpu.read_rgba(&self.canvas.layers[i].tex.texture, x, y, w, h),
            None => {
                self.canvas.settle(&mut self.gpu);
                self.gpu.read_rgba(&self.canvas.final_tex().texture, x, y, w, h)
            }
        };
        // Clear pixels cost a little less than plain ones, so empty paths go first.
        let gray = rgba.chunks_exact(4).map(|p| ((p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 18 + p[3] as u32) >> 8) as u8).collect();
        let mut extra: Vec<i16> = rgba.chunks_exact(4).map(|p| if p[3] == 0 { -1 } else { 0 }).collect();
        drop(rgba);
        if let Some(sel) = self.canvas.sel.as_ref().filter(|_| s.role != Role::Nothing) {
            for (k, e) in extra.iter_mut().enumerate() {
                let at = (y as usize + k / w as usize) * full.w() as usize + x as usize + k % w as usize;
                if sel.mask[at] > 127 {
                    *e = if s.role == Role::Keep { 4000 } else { -4000 };
                }
            }
        }
        let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let (tx, rx) = mpsc::channel();
        let (stop2, done2, window) = (stop.clone(), done.clone(), self.window.clone());
        let started = std::thread::Builder::new().name("seams".into()).spawn(move || {
            let progress = |v: f32| {
                done2.store(v.to_bits(), Relaxed);
                window.request_redraw();
            };
            let _ = tx.send(plan(gray, extra, [w as usize, h as usize], to.map(|v| v as usize), &stop2, &progress));
            window.request_redraw();
        });
        if started.is_ok() {
            s.job = Some(Running { stop, done, rx, layer, area, to });
        }
    }

    /// Takes the result when it is there. True once it is done.
    pub(crate) fn seam_poll(&mut self, s: &mut State) -> bool {
        let Some(j) = &s.job else { return false };
        let answer = match j.rx.try_recv() {
            Ok(a) => a,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let (layer, area, to) = (j.layer, j.area, j.to);
        s.job = None;
        let Some(passes) = answer else { return false };
        match layer {
            Some(id) => self.canvas.seam_layer(&self.gpu, id, area, to, &passes),
            None => {
                self.canvas.seam_all(&mut self.gpu, to, &passes);
                self.fit_view();
            }
        }
        self.say(format!("Scaled to {} x {} px", to[0], to[1]));
        true
    }

    /// The window. False once it is done.
    pub(crate) fn seam_window(&mut self, ctx: &Context, s: &mut State) -> bool {
        if self.seam_poll(s) {
            return false;
        }
        let max = self.gpu.max_tex.min(16384);
        let has_sel = self.canvas.sel.is_some();
        let (closed, b) = crate::ui::tool_dialog(ctx, "seam-scale", "Content-aware scale", 300.0, Align2::LEFT_TOP, egui::vec2(56.0, 100.0), true, |ui| {
            if let Some(j) = &s.job {
                ui.add(egui::ProgressBar::new(f32::from_bits(j.done.load(Relaxed))).show_percentage());
                theme::hint(ui, "Looking for what can go");
                return theme::footer(ui, "", Some("Cancel"), &[]);
            }
            let was = s.whole;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.whole, true, "Whole picture");
                ui.add_enabled_ui(s.layer.is_some(), |ui| ui.selectable_value(&mut s.whole, false, "This layer"));
            });
            if was != s.whole {
                [s.w, s.h] = s.size();
            }
            let now = s.size();
            theme::hint(ui, &format!("Now {} x {} px", now[0], now[1]));
            egui::Grid::new("seam-grid").num_columns(3).spacing([12.0, 8.0]).show(ui, |ui| {
                for (name, v, now) in [("Width", &mut s.w, now[0]), ("Height", &mut s.h, now[1])] {
                    ui.label(name);
                    ui.add(egui::DragValue::new(v).range(1..=max).suffix(" px"));
                    let mut pct = *v as f32 / now as f32 * 100.0;
                    if ui.add(egui::DragValue::new(&mut pct).speed(0.5).range(1.0..=400.0).max_decimals(1).suffix("%")).changed() {
                        *v = ((now as f32 * pct / 100.0).round() as u32).clamp(1, max);
                    }
                    ui.end_row();
                }
            });
            ui.add_enabled_ui(has_sel, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Selection");
                    ui.selectable_value(&mut s.role, Role::Nothing, "Ignore");
                    ui.selectable_value(&mut s.role, Role::Keep, "Protect").tip("What is selected keeps its shape");
                    ui.selectable_value(&mut s.role, Role::Remove, "Remove first").tip("What is selected goes first when the picture shrinks");
                });
            });
            theme::footer(ui, "Scale", Some("Cancel"), &[])
        });
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary => self.seam_start(s),
            // While it works Cancel only ends the work, the settings stay.
            Btn::Cancel if s.job.is_some() && !closed => s.job = None,
            Btn::Cancel => return false,
            _ => {}
        }
        true
    }
}

impl Canvas {
    /// The pixels in `area` of one layer at their new size, from the same corner.
    fn seam_layer(&mut self, gpu: &Gpu, id: u64, area: IRect, to: [u32; 2], passes: &[Pass]) {
        let Some(i) = self.index_of(id) else { return };
        self.ensure_full(gpu, i);
        let new = IRect::new(area.x0, area.y0, area.x0 + to[0] as i32, area.y0 + to[1] as i32).intersect(&self.full());
        let r = area.union(&new);
        let n = self.depth.bytes();
        let px = apply_raw(passes, gpu.read_raw(&self.layers[i].tex.texture, area.x0 as u32, area.y0 as u32, area.w(), area.h()), self.depth);
        let mut out = vec![0u8; r.w() as usize * r.h() as usize * n];
        for y in 0..new.h() as usize {
            let (d, s) = (y * r.w() as usize * n, y * to[0] as usize * n);
            out[d..d + new.w() as usize * n].copy_from_slice(&px[s..s + new.w() as usize * n]);
        }
        let mut enc = gpu.encoder("seams");
        let old = self.snapshot(gpu, &mut enc, i, r);
        gpu.queue.submit(std::iter::once(enc.finish()));
        gpu.write_raw(&self.layers[i].tex.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h(), &out);
        self.layers[i].rev += 1;
        self.mark_dirty(r);
        self.push_history("Content-aware scale", vec![old]);
    }

    fn seam_all(&mut self, gpu: &mut Gpu, [w, h]: [u32; 2], passes: &[Pass]) {
        let (ow, oh) = (self.w, self.h);
        let mut pixels = |gpu: &mut Gpu, src: &Tex| {
            let d = Depth::of(src.format);
            let px = apply_raw(passes, gpu.read_raw(&src.texture, 0, 0, src.w, src.h), d);
            let tex = Tex::layer(&gpu.device, "layer", w, h, d);
            gpu.write_raw(&tex.texture, 0, 0, w, h, &px);
            tex
        };
        let mask = |px: &[u8]| apply_gray(passes, px.to_vec());
        let point = |p: [f32; 2]| [p[0] * w as f32 / ow as f32, p[1] * h as f32 / oh as f32];
        let follow = crate::aids::Follow::scale([ow, oh], [w, h]);
        self.remake(gpu, Remake { w, h, label: "Content-aware scale", pixels: &mut pixels, mask: &mask, point: &point, follow });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two detailed blocks with a flat gap between them.
    fn scene() -> (Vec<u8>, [usize; 2]) {
        let (w, h) = (90, 40);
        let px = (0..w * h).map(|k| {
            let (x, y) = (k % w, k / w);
            if (10..30).contains(&x) || (60..80).contains(&x) { if (x + y) % 4 < 2 { 230 } else { 20 } } else { 128 }
        }).collect();
        (px, [w, h])
    }

    fn run(px: &[u8], size: [usize; 2], to: [usize; 2], extra: Option<Vec<i16>>) -> Vec<u8> {
        let e = extra.unwrap_or_else(|| vec![0; px.len()]);
        let p = plan(px.to_vec(), e, size, to, &AtomicBool::new(false), &|_| {}).unwrap();
        apply_gray(&p, px.to_vec())
    }

    #[test]
    fn plain_parts_go_first_and_details_stay() {
        let (px, size) = scene();
        let out = run(&px, size, [60, 40], None);
        assert_eq!(out.len(), 60 * 40);
        // All of both blocks is still there, line for line.
        let busy = |px: &[u8], w: usize, y: usize| px[y * w..(y + 1) * w].iter().filter(|v| **v != 128).count();
        assert!((0..40).all(|y| busy(&out, 60, y) == 40));
        let tall = run(&px, size, [90, 30], None);
        assert_eq!(tall.len(), 90 * 30);
    }

    #[test]
    fn growing_doubles_plain_parts() {
        let (px, size) = scene();
        let out = run(&px, size, [130, 40], None);
        assert_eq!(out.len(), 130 * 40);
        assert!((0..40).all(|y| out[y * 130..(y + 1) * 130].iter().filter(|v| **v != 128).count() <= 42));
        // More than half again takes more than one round.
        assert_eq!(run(&px, size, [90, 100], None).len(), 90 * 100);
    }

    #[test]
    fn a_selection_is_kept_or_goes() {
        let (px, size) = scene();
        let left = |v: i16| Some((0..px.len()).map(|k| if (10..30).contains(&(k % 90)) { v } else { 0 }).collect());
        let gone = run(&px, size, [70, 40], left(-4000));
        assert!((0..40).all(|y| gone[y * 70..(y + 1) * 70].iter().filter(|v| **v != 128).count() == 20));
        // Too narrow for both blocks: the protected one stays whole.
        let kept = run(&px, size, [30, 40], left(4000));
        assert!((0..40).all(|y| px[y * 90 + 10..y * 90 + 30].iter().all(|v| kept[y * 30..(y + 1) * 30].contains(v))));
        assert!((0..40).all(|y| kept[y * 30..(y + 1) * 30].windows(20).any(|v| v == &px[y * 90 + 10..y * 90 + 30])));
    }

    #[test]
    fn it_can_be_stopped() {
        let (px, size) = scene();
        assert!(plan(px, vec![0; size[0] * size[1]], size, [40, 40], &AtomicBool::new(true), &|_| {}).is_none());
    }
}
