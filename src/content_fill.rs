//! Content-aware fill and patch: fills the selection with matching pieces of what is
//! around it, or of a place the selection is dragged to. The matching (patchmatch.rs)
//! runs on its own thread on the part of the picture around the selection only; it can be
//! cancelled, and its buffers go with it.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Weak};

use egui::{Align2, Context, Painter, Pos2, Shape, Stroke, Ui};

use crate::app::{App, Dialog};
use crate::canvas::{Canvas, IRect};
use crate::depth::Depth;
use crate::gpu::Gpu;
use crate::patchmatch::{self, Fail};
use crate::theme::{self, th, Btn, Tip};

/// The open window.
pub struct State {
    /// Pixels around the selection to copy from.
    pub reach: f32,
    pub blend: bool,
    /// Look at all layers instead of the active one; the result goes to the active one.
    pub merged: bool,
    /// Copy from a pointed place, and how far from the selection that is.
    pub patch: bool,
    pub shift: [f32; 2],
    /// Where the drag of the outline began, less the shift it had.
    grab: Option<[f32; 2]>,
    seed: u32,
    job: Option<Running>,
}

type Answer = Result<Vec<u8>, Fail>;

struct Running {
    stop: Arc<AtomicBool>,
    /// 0..1 as bits.
    done: Arc<AtomicU32>,
    rx: mpsc::Receiver<Answer>,
    layer: u64,
    /// The part of the picture it works on, and the part that changes.
    area: IRect,
    hole: IRect,
}

impl State {
    /// Alive as long as the thread is, for the self test.
    pub fn thread(&self) -> Option<Weak<AtomicBool>> {
        self.job.as_ref().map(|j| Arc::downgrade(&j.stop))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn moved(r: IRect, by: [i32; 2]) -> IRect {
    IRect::new(r.x0 + by[0], r.y0 + by[1], r.x1 + by[0], r.y1 + by[1])
}

fn grown(r: IRect, n: i32) -> IRect {
    IRect::new(r.x0 - n, r.y0 - n, r.x1 + n, r.y1 + n)
}

/// The rows of `r` out of a picture `of` with `bpp` bytes a pixel.
fn cut(px: &[u8], of: IRect, r: IRect, bpp: usize) -> Vec<u8> {
    let (w, x) = (of.w() as usize * bpp, (r.x0 - of.x0) as usize * bpp);
    let mut out = Vec::with_capacity((r.w() * r.h()) as usize * bpp);
    for y in (r.y0 - of.y0) as usize..(r.y1 - of.y0) as usize {
        out.extend_from_slice(&px[y * w + x..y * w + x + r.w() as usize * bpp]);
    }
    out
}

impl Canvas {
    /// Replaces a part of a layer's pixels (premultiplied RGBA8) as one undo step. Finer
    /// documents keep what the 8 bit picture shows as unchanged.
    pub fn replace_part(&mut self, gpu: &Gpu, id: u64, r: IRect, rgba: &[u8], label: &'static str) {
        let Some(i) = self.index_of(id) else { return };
        self.ensure_full(gpu, i);
        let mut enc = gpu.encoder("replace part");
        let old = self.snapshot(gpu, &mut enc, i, r);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let (tex, x, y) = (&self.layers[i].tex.texture, r.x0 as u32, r.y0 as u32);
        if self.depth == Depth::U8 {
            gpu.write_raw(tex, x, y, r.w(), r.h(), rgba);
        } else {
            let mut px = gpu.read_raw(tex, x, y, r.w(), r.h());
            self.depth.take_changes(&mut px, rgba);
            gpu.write_raw(tex, x, y, r.w(), r.h(), &px);
        }
        self.layers[i].rev += 1;
        self.mark_dirty(r);
        self.push_history(label, vec![old]);
    }
}

impl App {
    /// Opens the window for the selection there is.
    pub(crate) fn open_content_fill(&mut self) {
        let Some(b) = self.canvas.sel.as_ref().map(|s| s.bounds).filter(|b| !b.is_empty()) else {
            self.say("Select what to fill first");
            return;
        };
        let no = if self.canvas.qm_on {
            "Content-aware fill does not work in quick mask. Q goes back"
        } else if self.canvas.active_no_pixels() || self.canvas.edit_mask {
            "Pick a layer with pixels to fill"
        } else if self.canvas.active_source().is_some() {
            crate::source::LOCKED
        } else if self.canvas.active_hidden() {
            "The active layer is hidden"
        } else {
            ""
        };
        if !no.is_empty() {
            self.say(no);
            return;
        }
        let reach = (b.w().max(b.h()) as f32).clamp(64.0, 600.0).round();
        let shift = [b.w() as f32 * 1.25, 0.0];
        self.dialog = Dialog::ContentFill(Box::new(State { reach, blend: true, merged: false, patch: false, shift, grab: None, seed: 1, job: None }));
    }

    /// Starts matching in the background.
    pub(crate) fn content_fill_start(&mut self, s: &mut State) {
        let full = self.canvas.full();
        let Some((hole, layer)) = self.canvas.sel.as_ref().map(|s| s.bounds.intersect(&full)).zip(self.canvas.paint_index()) else { return };
        if hole.is_empty() {
            return;
        }
        let shift = s.patch.then(|| s.shift.map(|v| v.round() as i32));
        let area = match shift {
            Some(d) => grown(hole.union(&moved(hole, d)), 8),
            None => grown(hole, s.reach as i32),
        }
        .intersect(&full);
        let l = &self.canvas.layers[layer];
        let (id, keep_alpha) = (l.id, l.lock_alpha);
        let (x, y, w, h) = (area.x0 as u32, area.y0 as u32, area.w(), area.h());
        let px = if s.merged {
            self.canvas.settle(&mut self.gpu);
            self.gpu.read_rgba(&self.canvas.final_tex().texture, x, y, w, h)
        } else {
            self.canvas.ensure_full(&self.gpu, layer);
            self.gpu.read_rgba(&self.canvas.layers[layer].tex.texture, x, y, w, h)
        };
        let Some(sel) = self.canvas.sel.as_ref().map(|s| cut(&s.mask, full, area, 1)) else { return };
        let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let (tx, rx) = mpsc::channel();
        let (stop2, done2, window) = (stop.clone(), done.clone(), self.window.clone());
        let (blend, seed) = (s.blend, s.seed);
        s.seed = s.seed.wrapping_mul(0x9e37_79b9).wrapping_add(12345);
        let started = std::thread::Builder::new().name("fill".into()).spawn(move || {
            let progress = |v: f32| {
                done2.store(v.to_bits(), Relaxed);
                window.request_redraw();
            };
            let job = patchmatch::Job { w: w as usize, h: h as usize, sel: &sel, shift, blend, keep_alpha, seed, stop: &stop2, progress: &progress };
            let _ = tx.send(patchmatch::fill(px, &job).map(|px| cut(&px, area, hole, 4)));
            window.request_redraw();
        });
        if started.is_ok() {
            s.job = Some(Running { stop, done, rx, layer: id, area, hole });
        }
    }

    /// Takes the result when it is there. True once the layer is filled.
    pub(crate) fn content_fill_poll(&mut self, s: &mut State) -> bool {
        let Some(j) = &s.job else { return false };
        let answer = match j.rx.try_recv() {
            Ok(a) => a,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(Fail::Stopped),
        };
        let (layer, hole) = (j.layer, j.hole);
        s.job = None;
        match answer {
            Ok(px) => {
                self.canvas.replace_part(&self.gpu, layer, hole, &px, if s.patch { "Patch" } else { "Content-aware fill" });
                return true;
            }
            Err(Fail::NoSource) if s.patch => self.say("Drag the outline to a place outside the selection"),
            Err(Fail::NoSource) => self.say("There is nothing around the selection to copy from"),
            Err(Fail::Stopped) => {}
        }
        false
    }

    /// The window. False once it is done.
    pub(crate) fn content_fill_window(&mut self, ctx: &Context, s: &mut State) -> bool {
        if self.content_fill_poll(s) {
            return false;
        }
        let (closed, b) = crate::ui::tool_dialog(ctx, "content-fill", "Content-aware fill", 300.0, Align2::LEFT_TOP, egui::vec2(56.0, 100.0), true, |ui| {
            if let Some(j) = &s.job {
                ui.add(egui::ProgressBar::new(f32::from_bits(j.done.load(Relaxed))).show_percentage());
                theme::hint(ui, &format!("Looking at {} x {} px around the selection", j.area.w(), j.area.h()));
                return theme::footer(ui, "", Some("Cancel"), &[]);
            }
            settings(ui, s);
            theme::footer(ui, "Fill", Some("Cancel"), &[])
        });
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary => self.content_fill_start(s),
            // While it works Cancel only ends the work, the settings stay.
            Btn::Cancel if s.job.is_some() && !closed => s.job = None,
            Btn::Cancel => return false,
            _ => {}
        }
        true
    }

    /// Dragging on the picture moves the place to copy from. True when the window took it.
    pub(crate) fn content_fill_press(&mut self, d: Option<[f32; 2]>) -> bool {
        let Dialog::ContentFill(s) = &mut self.dialog else { return false };
        s.grab = d.filter(|_| s.patch && s.job.is_none()).map(|d| [d[0] - s.shift[0], d[1] - s.shift[1]]);
        self.window.request_redraw();
        true
    }

    pub(crate) fn content_fill_drag(&mut self, d: [f32; 2]) -> bool {
        let Dialog::ContentFill(s) = &mut self.dialog else { return false };
        let Some(g) = s.grab else { return false };
        s.shift = [d[0] - g[0], d[1] - g[1]];
        self.window.request_redraw();
        true
    }

    /// The outline of the place a patch is copied from.
    pub(crate) fn content_fill_guides(&self, painter: &Painter, to: &dyn Fn([f32; 2]) -> Pos2) {
        let (Dialog::ContentFill(s), Some(sel)) = (&self.dialog, &self.canvas.sel) else { return };
        if !s.patch {
            return;
        }
        for o in &sel.outlines {
            let pts: Vec<Pos2> = o.iter().map(|p| to([p[0] + s.shift[0], p[1] + s.shift[1]])).collect();
            painter.add(Shape::closed_line(pts.clone(), Stroke::new(3.0, egui::Color32::from_black_alpha(120))));
            painter.add(Shape::closed_line(pts, Stroke::new(1.5, th().accent)));
        }
    }
}

fn settings(ui: &mut Ui, s: &mut State) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut s.patch, false, "From around").tip("Pieces of the surroundings that fit, wherever they are");
        ui.selectable_value(&mut s.patch, true, "From a place").tip("Drag the outline on the picture to the place to copy from");
    });
    if s.patch {
        theme::hint(ui, "Drag the coloured outline to the place to copy from");
    } else {
        ui.spacing_mut().slider_width = 150.0;
        ui.add(egui::Slider::new(&mut s.reach, 16.0..=2000.0).logarithmic(true).max_decimals(0).suffix(" px").text("Reach"))
            .tip("How far around the selection to look. More takes longer and more memory");
    }
    ui.checkbox(&mut s.blend, "Match the edge").tip("Takes on the brightness and colour around the selection");
    ui.checkbox(&mut s.merged, "Look at all layers").tip("The result still goes to the active layer, which may be empty");
}
