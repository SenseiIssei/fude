//! `fude --selftest <dir>`: drives the real app without a mouse or pen. Draws strokes with
//! synthetic pen samples, exercises layers, selection, fill, filters, undo, save/load and
//! export, renders the whole window offscreen and writes screenshots and a report.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Pointer, Src, Tool};
use crate::gpu::Tex;

mod anim;
mod area;
#[cfg(feature = "demo")]
mod demo;
mod brushes;
mod color;
mod comics;
mod depth;
mod engine;
mod files;
mod fills;
mod filters;
mod fx;
mod hands;
mod lapse;
mod lapsefuzz;
mod layers;
mod linked;
mod parity;
mod seams;
mod styles;
mod vectors;
mod words;

const W: u32 = 1600;
const H: u32 = 1000;

// Size of the offscreen frame. W x H, except while the screen size check runs.
static FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(((W as u64) << 32) | H as u64);

fn frame_size() -> (u32, u32) {
    let v = FRAME.load(std::sync::atomic::Ordering::Relaxed);
    ((v >> 32) as u32, v as u32)
}

fn set_frame_size(w: u32, h: u32) {
    FRAME.store(((w as u64) << 32) | h as u64, std::sync::atomic::Ordering::Relaxed);
}

// Which part runs: 0 all of them, 1 the app as a whole, 2 the parity features on
// documents of their own, 3 the brush and selection tools, 4 layer styles, fill, file and
// shape layers, 5 colour profiles, 6 animation, 7 the time lapse, 8 all of them together,
// 9 the brush engine, 10 adjustments and filters, 11 several layers, groups and the layers
// panel, 12 text, paths and comics, 14 selection, transform and colour. The parts need nothing
// from each other, so several processes can share the work.
static PART: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_part(n: u8) {
    PART.store(n, std::sync::atomic::Ordering::Relaxed);
}

/// Runs the whole test in documents of another depth (`--depth 16`): every tool then goes
/// through that depth's pipelines.
static DEPTH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(8);

pub fn set_depth(bits: u8) {
    DEPTH.store(bits, std::sync::atomic::Ordering::Relaxed);
}

pub fn depth() -> crate::depth::Depth {
    crate::depth::Depth::from_bits(DEPTH.load(std::sync::atomic::Ordering::Relaxed) as u32).unwrap_or_default()
}

fn part(n: u8) -> bool {
    let p = PART.load(std::sync::atomic::Ordering::Relaxed);
    p == 0 || p == n
}

thread_local! {
    static TEST_TIME: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

impl App {
    /// One full UI + canvas frame, rendered offscreen.
    fn test_frame(&mut self) -> Tex {
        self.tick();
        let mut events = self.process_pen();
        events.append(&mut self.test_events);
        // Same as egui-winit: the screen in points shrinks with the interface size.
        let z = self.ctx.zoom_factor();
        let (fw, fh) = frame_size();
        // A clock at 60 frames a second, so fades and animations end as on a real screen.
        let t = TEST_TIME.with(|t| {
            let v = t.get() + 1.0 / 60.0;
            t.set(v);
            v
        });
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(fw as f32 / z, fh as f32 / z))),
            time: Some(t),
            predicted_dt: 1.0 / 60.0,
            events,
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let full = ctx.run_ui(raw, |ui| self.ui(ui));
        self.run_actions();
        self.poll_saves();
        self.offscreen(full)
    }

    fn pen(&self, d: [f32; 2], pressure: f32) -> Pointer {
        let s = self.view.doc_to_screen(d, self.doc_size());
        Pointer { pos: s, pressure, tilt: [20.0, -10.0], barrel: false, eraser: false, src: Src::Pen }
    }

    /// Draws a wavy stroke across the document with a pressure swell, like a real pen.
    fn test_stroke(&mut self, y: f32, x0: f32, x1: f32, amp: f32) -> f32 {
        let n = 140;
        let t0 = Instant::now();
        self.pointer_down(self.pen([x0, y], 0.05));
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let x = x0 + (x1 - x0) * t;
            let yy = y + (t * std::f32::consts::TAU * 1.5).sin() * amp;
            let pr = (t * std::f32::consts::PI).sin().powf(0.7);
            let p = self.pen([x, yy], pr.max(0.02));
            self.pointer_move(p);
            if i % 12 == 0 {
                // Frames in between, as in real use.
                self.test_frame();
            }
        }
        let p = self.pen([x1, y], 0.01);
        self.pointer_up(p);
        t0.elapsed().as_secs_f32() * 1000.0
    }

    fn offscreen(&mut self, full: egui::FullOutput) -> Tex {
        let (fw, fh) = frame_size();
        let t = Tex::new(
            &self.gpu.device,
            "offscreen",
            fw,
            fh,
            self.gpu.config.format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        self.draw_frame(&t.view, [fw, fh], full);
        t
    }

    fn shot(&mut self, path: &Path) -> Result<(), String> {
        // Two frames so thumbnails and layout settle.
        self.test_frame();
        let t = self.test_frame();
        let (fw, fh) = frame_size();
        let mut px = self.gpu.read_rgba(&t.texture, 0, 0, fw, fh);
        if matches!(self.gpu.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
        }
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        image::save_buffer(path, &px, fw, fh, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())
    }

    /// A primary click on the UI at `p` (points).
    fn click(&mut self, p: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.test_events.push(egui::Event::PointerMoved(p));
        self.test_frame();
        self.test_events.push(button(true));
        self.test_frame();
        self.test_events.push(button(false));
        self.test_frame();
    }

    /// Runs a view animation in steps of 8 ms (~120 Hz), whatever else the machine does.
    /// Returns the number of steps and the time they stand for.
    fn run_view_anim(&mut self) -> (usize, f32) {
        const STEP: std::time::Duration = std::time::Duration::from_millis(8);
        let mut n = 0;
        while self.goal.is_some() && n < 500 {
            self.last_tick = Instant::now().checked_sub(STEP).unwrap_or(self.last_tick);
            self.tick();
            n += 1;
        }
        (n, n as f32 * STEP.as_secs_f32() * 1000.0)
    }

    fn comp_px(&mut self, x: i32, y: i32) -> [u8; 4] {
        let c = self.canvas.pick(&mut self.gpu, x, y, true).unwrap_or([0.0; 4]);
        [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8]
    }

    /// Straight colour of the active layer at a document pixel, 0..255.
    fn layer_px(&mut self, x: i32, y: i32) -> [u8; 4] {
        let c = self.canvas.pick(&mut self.gpu, x, y, false).unwrap_or([0.0; 4]);
        c.map(|v| (v * 255.0).round() as u8)
    }

    /// Fills a rectangle on the active layer with a colour and drops the selection.
    fn fill_rect(&mut self, a: [f32; 2], b: [f32; 2], color: [f32; 3]) {
        self.apply_selection(crate::raster::rect_poly(a, b), crate::raster::SelMode::Replace);
        self.set_color(color);
        self.actions.push(Action::FillFg);
        self.actions.push(Action::Deselect);
        self.test_frame();
    }

    fn wait_saves(&mut self, n: usize) {
        let t0 = Instant::now();
        let mut got = 0;
        while got < n && t0.elapsed().as_secs() < 60 {
            let before = self.status.clone();
            self.test_frame();
            if self.status != before && (self.status.starts_with("Saved") || self.status.starts_with("Export")) {
                got += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    pub fn selftest(&mut self, dir: &Path) -> String {
        let mut r = String::new();
        let mut fails = 0;
        let mut check = |r: &mut String, ok: bool, what: &str| {
            let _ = writeln!(r, "[{}] {what}", if ok { " ok " } else { "FAIL" });
            if !ok {
                fails += 1;
            }
        };
        let _ = std::fs::create_dir_all(dir);
        let _ = writeln!(r, "adapter: {}", self.gpu.adapter_name);
        let _ = writeln!(r, "surface format: {:?}, present mode: {:?}", self.gpu.config.format, self.gpu.config.present_mode);
        self.dialog = crate::app::Dialog::None;
        // Never touch the user's settings, recent list or preview cache from here.
        self.persist = false;
        self.display.plain();
        // Same pictures whatever Windows uses: start dark, as the checks expect.
        crate::theme::set_light(&self.ctx, false);
        self.recent_files.clear();
        // The built-in presets and keys, whatever the user changed.
        self.brushes = crate::brush::presets();
        self.erasers = crate::brush::eraser_presets();
        self.brush_idx = 0;
        self.eraser_idx = 0;
        self.brush = self.brushes[0].clone();
        self.eraser = self.erasers[0].clone();
        self.keymap = crate::keys::Keymap::new(&crate::settings::Settings::default());
        let _ = writeln!(
            r,
            "wintab: {}",
            crate::pen::wintab_info()
                .map(|(n, l)| format!("{n}, {l} pressure levels, in use: {}", self.wintab))
                .unwrap_or_else(|| if crate::pen::wintab_waiting() { "waiting for the pen".into() } else { "not available".into() })
        );
        // Wintab waits for the pen: nothing loaded at start while Ink lists a pen, and the
        // loader never opens it during a stroke.
        let script = crate::penload::check_script();
        let ink_pen = crate::pen::ink_has_pen();
        let quiet = !ink_pen || !self.wintab || !crate::pen::wintab_in_process();
        check(
            &mut r,
            script.is_none() && quiet,
            &format!("wintab loads only after the pen shows up, between strokes (ink pen {ink_pen}, loaded {}, script {script:?})", crate::pen::wintab_in_process()),
        );

        self.test_frame();
        if part(1) {
            self.whole_app(dir, &mut r, &mut check);
        }
        if part(2) {
            self.parity_files(dir, &mut r, &mut check);
        }
        if part(3) {
            self.brush_tools(dir, &mut r, &mut check);
        }
        if part(4) {
            self.layer_styles(dir, &mut r, &mut check);
            self.fill_layers(dir, &mut r, &mut check);
            self.file_layers_test(dir, &mut r, &mut check);
            self.vector_layers(dir, &mut r, &mut check);
        }
        if part(5) {
            self.color_checks(dir, &mut r, &mut check);
            self.depth_checks(dir, &mut r, &mut check);
        }
        if part(6) {
            // Deep documents have none and say why, so the rest of this part is in 8 bit.
            let d = depth();
            if d != crate::depth::Depth::U8 {
                self.new_document(64, 64, None);
                let n = self.canvas.layers.len();
                for (c, name) in [(crate::anim::Cmd::New, "New frame"), (crate::anim::Cmd::Animate, "Animate layer")] {
                    self.cmd(c);
                    let ok = !self.canvas.animated() && self.canvas.layers.len() == n && self.status_text().contains("8 bit");
                    check(&mut r, ok, &format!("{name} in a {} document says why not ({})", d.name(), self.status_text()));
                }
                set_depth(8);
            }
            self.animation(dir, &mut r, &mut check);
            set_depth(d.bits() as u8);
        }
        if part(7) {
            self.time_lapse(dir, &mut r, &mut check);
        }
        if part(8) {
            self.seams(dir, &mut r, &mut check);
        }
        if part(9) {
            self.brush_engine(dir, &mut r, &mut check);
        }
        if part(10) {
            self.filter_checks(dir, &mut r, &mut check);
        }
        if part(11) {
            self.layer_checks(dir, &mut r, &mut check);
        }
        if part(12) {
            self.text_layers(dir, &mut r, &mut check);
            self.path_tools(dir, &mut r, &mut check);
            self.comic_tools(dir, &mut r, &mut check);
        }
        if part(14) {
            self.area_tools(dir, &mut r, &mut check);
        }

        let _ = writeln!(r, "\n{} checks failed", fails);
        let _ = std::fs::write(dir.join("report.txt"), &r);
        r
    }

    /// The app from the start screen to saved files, on one big document.
    fn whole_app(&mut self, dir: &Path, mut r: &mut String, mut check: &mut impl FnMut(&mut String, bool, &str)) {
        check(&mut r, self.home && self.canvas.w == 16, "starts on the start screen with only a 16 x 16 placeholder canvas");
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        check(&mut r, !self.home, "new canvas leaves the start screen");
        self.test_frame();
        self.fit_view();

        // Strokes with every brush preset, one per row.
        let presets = self.brushes.len();
        let row = (1340.0 / presets.max(1) as f32).min(105.0);
        let mut times = Vec::new();
        let colors = [[0.1, 0.1, 0.12], [0.75, 0.2, 0.15], [0.15, 0.35, 0.7], [0.2, 0.55, 0.35], [0.8, 0.6, 0.15], [0.45, 0.25, 0.6]];
        for i in 0..presets {
            self.brush_idx = i;
            self.brush = self.brushes[i].clone();
            self.set_color(colors[i % colors.len()]);
            self.tool = Tool::Brush;
            // Rows close enough that every preset fits on the 1500 px canvas.
            let y = 110.0 + i as f32 * row;
            times.push(self.test_stroke(y, 120.0, 1500.0, 30.0));
        }
        let avg = times.iter().sum::<f32>() / times.len() as f32;
        let _ = writeln!(r, "stroke incl. {} frames each: avg {avg:.1} ms", 140 / 12);
        // Middle of the second stroke: x = 810, the wave is at its low point there.
        let ink = self.comp_px(810, (110.0 + row - 30.0) as i32);
        check(&mut r, ink[0] < 240, &format!("ink stroke left paint on the canvas (px {:?})", ink));
        check(&mut r, self.canvas.undo.len() == presets, &format!("{} history steps for {presets} strokes", self.canvas.undo.len()));

        // Undo / redo
        let probe = (810, 215);
        let before = self.comp_px(probe.0, probe.1);
        self.actions.push(Action::Undo);
        self.actions.push(Action::Undo);
        self.actions.push(Action::Undo);
        self.test_frame();
        self.actions.push(Action::Redo);
        self.actions.push(Action::Redo);
        self.actions.push(Action::Redo);
        self.test_frame();
        let after = self.comp_px(probe.0, probe.1);
        check(&mut r, before == after, "undo x3 then redo x3 restores the pixels");

        // Eraser
        self.tool = Tool::Eraser;
        self.eraser.size = 60.0;
        self.test_stroke(215.0, 700.0, 900.0, 0.0);
        let erased = self.comp_px(800, 215);
        check(&mut r, erased[0] > 230 && erased[1] > 225, &format!("eraser shows the paper again (px {:?})", erased));

        // Layers, blend mode, fill inside a selection
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.canvas.layers.last_mut().unwrap().blend = 1;
        self.set_color([0.95, 0.75, 0.2]);
        self.apply_selection(crate::raster::ellipse_poly([1650.0, 200.0], [2300.0, 800.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::FillFg);
        self.test_frame();
        let inside = self.comp_px(1975, 500);
        let outside = self.comp_px(1620, 180);
        check(&mut r, inside[2] < 120 && inside[0] > 150, &format!("fill in ellipse selection, multiply blend (px {:?})", inside));
        check(&mut r, outside[2] > 200, &format!("nothing painted outside the selection (px {:?})", outside));
        self.actions.push(Action::Deselect);

        // Flood fill a closed ring drawn with the ink pen
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.brush = self.brushes[1].clone();
        self.brush.size = 14.0;
        self.brush.smoothing = 0.0;
        self.set_color([0.1, 0.1, 0.12]);
        self.tool = Tool::Brush;
        let c = [1950.0, 1180.0];
        let n = 90;
        self.pointer_down(self.pen([c[0] + 180.0, c[1]], 0.9));
        for i in 1..=n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            let p = self.pen([c[0] + 180.0 * a.cos(), c[1] + 180.0 * a.sin()], 0.9);
            self.pointer_move(p);
        }
        let p = self.pen([c[0] + 180.0, c[1]], 0.9);
        self.pointer_up(p);
        self.set_color([0.3, 0.6, 0.85]);
        let t0 = Instant::now();
        self.flood_fill(c);
        let fill_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let f = self.comp_px(c[0] as i32, c[1] as i32);
        let o = self.comp_px(c[0] as i32 + 260, c[1] as i32);
        check(&mut r, f[2] > 150 && f[0] < 120, &format!("flood fill inside the ring (px {:?}, {fill_ms:.0} ms)", f));
        check(&mut r, o[2] < 235 || o[0] > 230, &format!("flood fill stopped at the line (outside px {:?})", o));

        // Filters
        let t0 = Instant::now();
        self.actions.push(Action::Filter(crate::app::FilterKind::Blur));
        self.test_frame();
        self.canvas.apply_preview(&mut self.gpu, "Gaussian blur");
        self.dialog = crate::app::Dialog::None;
        let blur_ms = t0.elapsed().as_secs_f32() * 1000.0;
        check(&mut r, self.canvas.preview.is_none(), &format!("gaussian blur applied ({blur_ms:.0} ms)"));
        self.actions.push(Action::Invert);
        self.actions.push(Action::Undo);
        self.test_frame();

        // Move layer
        self.tool = Tool::Move;
        let a = self.pen([1000.0, 700.0], 1.0);
        self.pointer_down(a);
        let b = self.pen([1040.0, 720.0], 1.0);
        self.pointer_move(b);
        self.pointer_up(b);
        check(&mut r, self.canvas.undo.last().map(|e| e.label) == Some("Move layer"), "move layer recorded in history");

        // Left-handed mode: tablet turned 180 degrees.
        let (fx, fy) = crate::pen::rotate180(10.0, 20.0, [0.0, 0.0, 2560.0, 1440.0]);
        check(&mut r, (fx, fy) == (2550.0, 1420.0), "rotate180 mirrors through the centre of the mapped area");
        self.set_lefty(true);
        let ev = |phase, x: f32, y: f32| crate::pen::PenEvent { phase, x, y, pressure: 0.6, tilt: [0.0, 0.0], twist: 0.0, barrel: false, eraser: false };
        use crate::pen::{inject, PenPhase};
        self.tool = Tool::Brush;
        let cr = self.canvas_rect.get();
        let mid = cr.center();
        inject(ev(PenPhase::Hover, mid.x, mid.y));
        self.test_frame();
        check(&mut r, self.hover.is_some() && self.pen_in_range, "pen hover reaches the canvas in left-handed mode");
        // Tap the eraser button (second tool, left toolbar) with the pen.
        let eraser_btn = (27.0, cr.top() + 8.0 + 38.0 + 19.0 + 5.0);
        inject(ev(PenPhase::Hover, eraser_btn.0, eraser_btn.1));
        self.test_frame();
        inject(ev(PenPhase::Down, eraser_btn.0, eraser_btn.1));
        self.test_frame();
        inject(ev(PenPhase::Up, eraser_btn.0, eraser_btn.1));
        self.test_frame();
        check(&mut r, self.tool == Tool::Eraser, &format!("pen tap on a toolbar button works in left-handed mode (tool {:?})", self.tool));
        self.tool = Tool::Brush;
        let steps = self.canvas.undo.len();
        inject(ev(PenPhase::Down, mid.x - 100.0, mid.y));
        for i in 1..=30 {
            inject(ev(PenPhase::Move, mid.x - 100.0 + i as f32 * 7.0, mid.y + (i as f32 * 0.3).sin() * 20.0));
        }
        inject(ev(PenPhase::Up, mid.x + 110.0, mid.y));
        self.test_frame();
        check(&mut r, self.canvas.undo.len() == steps + 1 && self.canvas.undo.last().map(|e| e.label) == Some("Brush stroke"), "pen stroke on the canvas in left-handed mode");
        inject(ev(PenPhase::Leave, 0.0, 0.0));
        self.test_frame();
        check(&mut r, !self.pen_in_range, "pen leaving hides the custom cursor");
        self.set_lefty(false);

        // Smooth zoom: eases over several frames and keeps the point under the pointer.
        self.fit_view();
        self.test_frame();
        let at = [self.canvas_rect.get().center().x * 0.8, self.canvas_rect.get().center().y * 1.1];
        let doc_before = self.view.screen_to_doc(at, self.doc_size());
        let z0 = self.view.zoom;
        let goal = z0 * 1.2 * 1.2;
        self.animate_zoom(self.goal_zoom() * 1.2, at);
        self.animate_zoom(self.goal_zoom() * 1.2, at);
        let (steps, ms) = self.run_view_anim();
        let doc_after = self.view.screen_to_doc(at, self.doc_size());
        let drift = ((doc_after[0] - doc_before[0]).powi(2) + (doc_after[1] - doc_before[1]).powi(2)).sqrt() * self.view.zoom;
        check(&mut r, (self.view.zoom - goal).abs() < 1e-4, &format!("two wheel notches stack to {:.0}% (from {:.0}%)", goal * 100.0, z0 * 100.0));
        check(&mut r, steps >= 8 && ms < 400.0, &format!("zoom eases over {steps} frames in {ms:.0} ms"));
        check(&mut r, drift < 0.5, &format!("the point under the pointer stays put while zooming ({drift:.2} px)"));
        // Rotation in 15 degree steps and smooth fit back.
        self.actions.push(Action::RotateBy(15.0));
        self.test_frame();
        self.run_view_anim();
        check(&mut r, (self.view.rot.to_degrees() - 15.0).abs() < 0.01, &format!("rotate view right turns it by 15° ({:.2}°)", self.view.rot.to_degrees()));
        self.actions.push(Action::Fit);
        self.test_frame();
        let (steps, _) = self.run_view_anim();
        let mid = self.view.doc_to_screen([self.doc_size()[0] * 0.5, self.doc_size()[1] * 0.5], self.doc_size());
        let c = self.canvas_rect.get().center();
        let off = (mid[0] - c.x).abs() + (mid[1] - c.y).abs();
        check(&mut r, self.view.rot.abs() < 1e-4 && off < 1.0 && steps >= 8, &format!("fit eases back unrotated and centred ({steps} frames, {off:.2} px off)"));

        // Pop-up palette: right click opens it, a brush on its ring picks that brush.
        self.tool = Tool::Brush;
        self.brush_idx = 0;
        self.brush = self.brushes[0].clone();
        let c = self.canvas_rect.get().center();
        let right = Pointer { pos: [c.x, c.y], pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(winit::event::MouseButton::Right) };
        self.pointer_down(right);
        self.pointer_up(right);
        self.test_frame();
        check(&mut r, self.palette.is_some(), "right click opens the pop-up palette");
        let _ = self.shot(&dir.join("palette.png"));
        let n = crate::brushlib::ring(&self.brushes).len() as f32;
        let a = -std::f32::consts::FRAC_PI_2 + 3.0 / n * std::f32::consts::TAU;
        self.click(c + egui::vec2(a.cos(), a.sin()) * 124.0);
        check(&mut r, self.brush_idx == 3 && self.palette.is_none(), &format!("picking a brush on the ring selects it and closes the palette ({})", self.brush.name));
        self.pointer_down(right);
        self.test_frame();
        self.click(egui::pos2(c.x + 260.0, c.y));
        check(&mut r, self.palette.is_none(), "a click outside closes the palette");

        // Ctrl+Alt + drag sets the brush size and paints nothing.
        let steps = self.canvas.undo.len();
        let size0 = self.brush.size;
        self.set_test_mods(true, true);
        let left = |x: f32| Pointer { pos: [x, c.y], pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(winit::event::MouseButton::Left) };
        self.pointer_down(left(c.x));
        self.pointer_move(left(c.x + 100.0));
        self.pointer_up(left(c.x + 100.0));
        self.set_test_mods(false, false);
        let k = self.brush.size / size0;
        check(&mut r, (k - 0.6f32.exp()).abs() < 0.01 && self.canvas.undo.len() == steps, &format!("Ctrl+Alt + drag resizes the brush ({size0:.0} to {:.0} px) without painting", self.brush.size));
        self.brush.size = size0;

        // Clipping mask: a layer filled with red shows only where the layer below has paint.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.set_color([0.85, 0.15, 0.2]);
        self.actions.push(Action::FillFg);
        self.test_frame();
        let bare = self.comp_px(2350, 100);
        check(&mut r, bare[0] > 180 && bare[1] < 80, &format!("unclipped fill covers the paper (px {:?})", bare));
        self.actions.push(Action::ToggleClip);
        self.test_frame();
        let bare = self.comp_px(2350, 100);
        let ring = self.comp_px(1990, 1200);
        check(&mut r, bare[0] > 230 && bare[1] > 225, &format!("clipped layer hides where the layer below is empty (px {:?})", bare));
        check(&mut r, ring[0] > 120 && ring[1] < 90, &format!("clipped layer shows where the layer below has paint (px {:?})", ring));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, !self.canvas.layers[self.canvas.active].clip, "undo releases the clipping mask");
        self.actions.push(Action::Redo);
        self.test_frame();
        check(&mut r, self.canvas.layers[self.canvas.active].clip, "redo clips it again");

        // Free transform: tight bounds, move, proportional corner scale, apply, undo.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([200.0, 1250.0], [400.0, 1350.0], [0.1, 0.7, 0.3]);
        self.tool = Tool::Brush;
        self.actions.push(Action::Transform);
        self.test_frame();
        let rect = self.canvas.xform.as_ref().map(|x| x.rect);
        check(&mut r, rect.is_some_and(|q| q.w().abs_diff(200) <= 2 && q.h().abs_diff(100) <= 2), &format!("Ctrl+T finds the painted bounds ({rect:?})"));
        let (cx, cy) = self.canvas.xform.as_ref().map(|x| (x.center[0], x.center[1])).unwrap_or((300.0, 1300.0));
        let drag = |app: &mut App, from: [f32; 2], to: [f32; 2]| {
            app.pointer_down(app.pen(from, 1.0));
            for i in 1..=6 {
                let t = i as f32 / 6.0;
                let p = app.pen([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t], 1.0);
                app.pointer_move(p);
            }
            app.test_frame();
            app.pointer_up(app.pen(to, 1.0));
        };
        drag(self, [cx, cy], [cx + 300.0, cy]);
        let br = self.canvas.xform.as_ref().map(|x| x.corners()[2]).unwrap_or([0.0; 2]);
        drag(self, br, [br[0] + 100.0, br[1] + 50.0]);
        let (sx, sy, c) = self.canvas.xform.as_ref().map(|x| (x.sx, x.sy, x.center)).unwrap_or((0.0, 0.0, [0.0; 2]));
        check(&mut r, (sx - 1.5).abs() < 0.02 && (sy - 1.5).abs() < 0.02, &format!("corner drag scales proportionally ({:.0}% x {:.0}%)", sx * 100.0, sy * 100.0));
        check(&mut r, (c[0] - (cx + 350.0)).abs() < 2.0 && (c[1] - (cy + 25.0)).abs() < 2.0, &format!("the opposite corner stays put (centre {:.0}, {:.0})", c[0], c[1]));
        let _ = self.shot(&dir.join("transform.png"));
        self.shortcut_test(winit::keyboard::NamedKey::Enter);
        self.test_frame();
        let gone = self.layer_px(cx as i32, cy as i32);
        let moved = self.layer_px((cx + 470.0) as i32, (cy + 70.0) as i32);
        check(&mut r, self.canvas.xform.is_none() && self.canvas.undo.last().map(|e| e.label) == Some("Transform"), "Enter applies the transform as one history step");
        check(&mut r, gone[3] == 0 && moved[1] > 150 && moved[3] > 250, &format!("pixels left the old place and fill the new box (old {:?}, new {:?})", gone, moved));
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.layer_px(cx as i32, cy as i32);
        check(&mut r, back[1] > 150 && back[3] > 250, &format!("undo puts the pixels back (px {:?})", back));
        // Only the selected half floats; the other half stays where it was.
        self.apply_selection(crate::raster::rect_poly([150.0, 1200.0], [300.0, 1400.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::Transform);
        self.test_frame();
        drag(self, [250.0, 1300.0], [250.0, 1420.0]);
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let left = self.layer_px(250, 1300);
        let right = self.layer_px(350, 1300);
        let below = self.layer_px(250, 1420);
        check(&mut r, left[3] == 0 && right[3] > 250 && below[3] > 250, &format!("transforming a selection moves only that part (left {}, right {}, moved {})", left[3], right[3], below[3]));
        self.actions.push(Action::Transform);
        self.test_frame();
        self.shortcut_test(winit::keyboard::NamedKey::Escape);
        self.test_frame();
        check(&mut r, self.canvas.xform.is_none() && self.canvas.preview.is_none() && self.canvas.undo.last().map(|e| e.label) == Some("Transform"), "Esc cancels a transform without a history step");

        // Smudge pulls paint along the stroke and is one undo step.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([1000.0, 1250.0], [1200.0, 1450.0], [0.85, 0.2, 0.15]);
        let before = self.layer_px(1240, 1350);
        let si = self.brushes.iter().position(|b| b.name == "Smudge").unwrap_or(0);
        self.brush_idx = si;
        self.brush = self.brushes[si].clone();
        self.brush.smoothing = 0.0;
        self.tool = Tool::Brush;
        let t0 = Instant::now();
        self.pointer_down(self.pen([1100.0, 1350.0], 0.9));
        for i in 1..=60 {
            let p = self.pen([1100.0 + i as f32 * 5.0, 1350.0], 0.9);
            self.pointer_move(p);
            if i % 10 == 0 {
                self.test_frame();
            }
        }
        self.pointer_up(self.pen([1400.0, 1350.0], 0.9));
        let smudge_ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.test_frame();
        let after = self.layer_px(1240, 1350);
        let edge = self.layer_px(1100, 1350);
        check(&mut r, before[3] == 0 && after[3] > 40 && after[0] > after[2], &format!("smudge drags red past the edge (alpha {} to {}, {smudge_ms:.0} ms)", before[3], after[3]));
        check(&mut r, edge[3] > 100, &format!("the start of a smudge keeps its paint (alpha {})", edge[3]));
        check(&mut r, self.canvas.undo.last().map(|e| e.label) == Some("Smudge"), "smudge is one history step");
        let _ = self.shot(&dir.join("smudge.png"));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, self.layer_px(1240, 1350)[3] == 0, "undo removes the smudge");
        self.brush_idx = 1;
        self.brush = self.brushes[1].clone();

        // Copy a corner of the red square and paste it: same place, new layer.
        self.apply_selection(crate::raster::rect_poly([1000.0, 1250.0], [1100.0, 1350.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::Copy);
        self.test_frame();
        let copied = self.test_clipboard.as_ref().map(|c| (c.0, c.1));
        check(&mut r, copied.is_some_and(|(w, h)| w.abs_diff(100) <= 1 && h.abs_diff(100) <= 1), &format!("Ctrl+C copies the selection ({copied:?})"));
        self.actions.push(Action::Deselect);
        let n = self.canvas.layers.len();
        self.actions.push(Action::Paste);
        self.test_frame();
        let pin = self.layer_px(1050, 1300);
        let pout = self.layer_px(1150, 1400);
        check(&mut r, self.canvas.layers.len() == n + 1 && pin[0] > 200 && pin[3] == 255 && pout[3] == 0, &format!("Ctrl+V pastes it as a new layer in the same place (in {:?}, out {:?})", pin, pout));
        self.apply_selection(crate::raster::rect_poly([1000.0, 1250.0], [1050.0, 1350.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::Cut);
        self.actions.push(Action::Deselect);
        self.test_frame();
        check(&mut r, self.layer_px(1025, 1300)[3] == 0 && self.layer_px(1075, 1300)[3] == 255 && self.canvas.undo.iter().rev().nth(1).map(|e| e.label) == Some("Cut"), "Ctrl+X cuts only the selection");
        // Deselect, cut, the selection for it and the paste: selection changes are steps too.
        for _ in 0..4 {
            self.actions.push(Action::Undo);
        }
        self.test_frame();
        check(&mut r, self.canvas.layers.len() == n && self.canvas.sel.is_none(), "undo removes the pasted layer");

        // Gradient: black to white across the canvas on a new layer.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.set_color([0.0, 0.0, 0.0]);
        self.bg = [1.0, 1.0, 1.0];
        self.grad.shape = 0;
        self.grad_clear = false;
        self.grad_opacity = 1.0;
        self.tool = Tool::Gradient;
        self.pointer_down(self.pen([200.0, 700.0], 1.0));
        for i in 1..=8 {
            let p = self.pen([200.0 + i as f32 * 250.0, 700.0], 1.0);
            self.pointer_move(p);
        }
        self.test_frame();
        let shown = self.comp_px(1200, 300);
        self.pointer_up(self.pen([2200.0, 700.0], 1.0));
        self.test_frame();
        let (g0, gm, g1) = (self.layer_px(150, 300), self.layer_px(1200, 300), self.layer_px(2250, 300));
        check(&mut r, shown[0].abs_diff(128) < 12, &format!("the gradient shows while dragging (px {:?})", shown));
        check(&mut r, g0[0] < 4 && g1[0] > 251 && gm[0].abs_diff(128) < 6 && gm[3] == 255, &format!("linear gradient black to white (ends {} / {}, middle {})", g0[0], g1[0], gm[0]));
        check(&mut r, self.canvas.undo.last().map(|e| e.label) == Some("Gradient") && self.canvas.preview.is_none(), "gradient is one history step");
        self.grad.shape = 1;
        self.grad_clear = true;
        self.pointer_down(self.pen([1200.0, 750.0], 1.0));
        self.pointer_move(self.pen([1500.0, 750.0], 1.0));
        self.pointer_up(self.pen([1500.0, 750.0], 1.0));
        self.test_frame();
        check(&mut r, self.layer_px(1200, 750)[0] < 4 && self.layer_px(1350, 750)[0] < 100, "radial gradient to transparent darkens the middle");
        let _ = self.shot(&dir.join("gradient.png"));
        self.actions.push(Action::Undo);
        self.actions.push(Action::Undo);
        self.actions.push(Action::Undo);
        self.test_frame();
        self.grad.shape = 0;
        self.grad_clear = false;
        self.tool = Tool::Brush;

        // Canvas size, image size and crop, each undoable.
        let red = self.comp_px(1050, 1300);
        self.actions.push(Action::ResizeCanvas { w: 2600, h: 1600, dx: 100, dy: 50 });
        self.test_frame();
        let moved = self.comp_px(1150, 1350);
        check(&mut r, (self.canvas.w, self.canvas.h) == (2600, 1600) && moved == red, &format!("canvas size grows around the picture ({} x {}, px {:?})", self.canvas.w, self.canvas.h, moved));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, (self.canvas.w, self.canvas.h) == (2400, 1500) && self.comp_px(1050, 1300) == red, "undo restores the canvas size");
        let t0 = Instant::now();
        self.actions.push(Action::ResizeImage { w: 1200, h: 750 });
        self.test_frame();
        let scale_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let half = self.comp_px(525, 650);
        check(&mut r, (self.canvas.w, self.canvas.h) == (1200, 750) && half[0].abs_diff(red[0]) < 8 && half[1].abs_diff(red[1]) < 8, &format!("image size halves every layer ({half:?}, {scale_ms:.0} ms)"));
        self.actions.push(Action::Undo);
        self.test_frame();
        self.apply_selection(crate::raster::rect_poly([1000.0, 1250.0], [1200.0, 1450.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::CropToSelection);
        self.test_frame();
        check(&mut r, self.canvas.w.abs_diff(200) <= 1 && self.canvas.h.abs_diff(200) <= 1 && self.comp_px(60, 60) == red && self.canvas.sel.is_none(), &format!("crop to selection ({} x {})", self.canvas.w, self.canvas.h));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, (self.canvas.w, self.canvas.h) == (2400, 1500) && self.comp_px(1050, 1300) == red, "undo restores the uncropped picture");
        self.actions.push(Action::Redo);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, (self.canvas.w, self.canvas.h) == (2400, 1500), "redo and undo of a crop keep sizes in step");

        // Magic wand on a blue block, then grow, shrink and feather.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([300.0, 300.0], [500.0, 450.0], [0.2, 0.4, 0.85]);
        self.tool = Tool::Wand;
        self.sel_mode = crate::raster::SelMode::Replace;
        self.wand_contiguous = true;
        self.wand_merged = false;
        let t0 = Instant::now();
        self.pointer_down(self.pen([400.0, 375.0], 1.0));
        self.pointer_up(self.pen([400.0, 375.0], 1.0));
        let wand_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let b = self.canvas.sel.as_ref().map(|s| (s.bounds, s.outlines.len(), s.outlines.first().map_or(0, |o| o.len())));
        check(&mut r, b.is_some_and(|(q, n, k)| q == crate::canvas::IRect::new(300, 300, 500, 450) && n == 1 && k == 4), &format!("magic wand selects the block with a 4 corner outline ({b:?}, {wand_ms:.0} ms)"));
        let sel_at = |app: &App, x: usize, y: usize| app.canvas.sel.as_ref().map_or(0, |s| s.mask[y * app.canvas.w as usize + x]);
        self.wand_contiguous = false;
        self.sel_mode = crate::raster::SelMode::Add;
        self.pointer_down(self.pen([50.0, 50.0], 1.0));
        self.pointer_up(self.pen([50.0, 50.0], 1.0));
        check(&mut r, sel_at(self, 50, 1400) == 255 && sel_at(self, 400, 375) == 255, "wand adds every matching pixel when not connected only");
        self.sel_mode = crate::raster::SelMode::Replace;
        self.wand_contiguous = true;
        self.pointer_down(self.pen([400.0, 375.0], 1.0));
        self.pointer_up(self.pen([400.0, 375.0], 1.0));
        let t0 = Instant::now();
        self.actions.push(Action::ModifySel { r: 10.0, soft: false });
        self.test_frame();
        let grow_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let gb = self.canvas.sel.as_ref().map(|s| s.bounds);
        check(&mut r, gb == Some(crate::canvas::IRect::new(290, 290, 510, 460)) && sel_at(self, 292, 292) == 0 && sel_at(self, 295, 375) == 255, &format!("grow by 10 px with round corners ({gb:?}, {grow_ms:.0} ms)"));
        self.actions.push(Action::ModifySel { r: -20.0, soft: false });
        self.test_frame();
        let sb = self.canvas.sel.as_ref().map(|s| s.bounds);
        check(&mut r, sb == Some(crate::canvas::IRect::new(310, 310, 490, 440)), &format!("shrink by 20 px ({sb:?})"));
        self.pointer_down(self.pen([400.0, 375.0], 1.0));
        self.pointer_up(self.pen([400.0, 375.0], 1.0));
        let t0 = Instant::now();
        self.actions.push(Action::ModifySel { r: 8.0, soft: true });
        self.test_frame();
        let feather_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let (edge, inner, outer) = (sel_at(self, 300, 375), sel_at(self, 400, 375), sel_at(self, 294, 375));
        check(&mut r, edge.abs_diff(128) < 40 && inner == 255 && outer > 0 && outer < edge, &format!("feather softens the edge (edge {edge}, outside {outer}, {feather_ms:.0} ms)"));
        self.actions.push(Action::Deselect);
        self.test_frame();

        // Line and shapes with the ink pen.
        self.brush_idx = 1;
        self.brush = self.brushes[1].clone();
        self.brush.size = 10.0;
        self.set_color([0.1, 0.1, 0.12]);
        self.tool = Tool::Shape;
        let draw = |app: &mut App, a: [f32; 2], b: [f32; 2]| {
            app.pointer_down(app.pen(a, 1.0));
            for i in 1..=5 {
                let t = i as f32 / 5.0;
                app.pointer_move(app.pen([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], 1.0));
                app.test_frame();
            }
            app.pointer_up(app.pen(b, 1.0));
            app.test_frame();
        };
        let steps = self.canvas.undo.len();
        self.shape = crate::app::ShapeKind::Line;
        self.shape_fill = false;
        draw(self, [600.0, 300.0], [900.0, 300.0]);
        let on = self.layer_px(750, 300);
        check(&mut r, on[3] > 200 && self.canvas.undo.len() == steps + 1 && self.canvas.undo.last().map(|e| e.label) == Some("Line"), &format!("line tool draws one straight stroke (alpha {})", on[3]));
        self.shape = crate::app::ShapeKind::Rect;
        draw(self, [600.0, 350.0], [800.0, 450.0]);
        let (edge, mid) = (self.layer_px(700, 350), self.layer_px(700, 400));
        check(&mut r, edge[3] > 200 && mid[3] == 0, &format!("rectangle outline leaves the inside empty (edge {}, inside {})", edge[3], mid[3]));
        self.shape = crate::app::ShapeKind::Ellipse;
        self.shape_fill = true;
        draw(self, [850.0, 350.0], [1050.0, 450.0]);
        let (c, out) = (self.layer_px(950, 400), self.layer_px(860, 360));
        check(&mut r, c[3] == 255 && out[3] == 0 && self.canvas.undo.len() == steps + 3, &format!("filled ellipse (centre {}, corner {})", c[3], out[3]));
        self.shape_fill = false;
        self.tool = Tool::Wand;
        self.pointer_down(self.pen([400.0, 375.0], 1.0));
        self.pointer_up(self.pen([400.0, 375.0], 1.0));
        self.actions.push(Action::Fit);
        self.test_frame();
        self.run_view_anim();
        let _ = self.shot(&dir.join("shapes.png"));
        self.actions.push(Action::Deselect);
        self.test_frame();

        // Layer groups: a red block, a blue block above it, the blue one put in a group.
        self.tool = Tool::Brush;
        let paper = self.comp_px(1720, 925);
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([1530.0, 870.0], [1650.0, 980.0], [0.9, 0.1, 0.1]);
        let red_i = self.canvas.active;
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([1600.0, 870.0], [1760.0, 980.0], [0.1, 0.2, 0.9]);
        let blue_i = self.canvas.active;
        let (red_id, blue_id) = (self.canvas.layers[red_i].id, self.canvas.layers[blue_i].id);
        let px3 = |app: &mut App| [app.comp_px(1560, 925), app.comp_px(1625, 925), app.comp_px(1720, 925)];
        let flat = px3(self);
        let n0 = self.canvas.layers.len();
        self.actions.push(Action::GroupLayer);
        self.test_frame();
        let g = self.canvas.active;
        let gid = self.canvas.layers[g].id;
        check(
            &mut r,
            self.canvas.layers[g].group && g == blue_i + 1 && self.canvas.layers[blue_i].parent == gid && self.canvas.layers.len() == n0 + 1 && px3(self) == flat && self.canvas.group_buffers() == 0,
            &format!("Ctrl+G puts the layer in a group, the picture stays and a plain group needs no buffer ({} buffers)", self.canvas.group_buffers()),
        );
        self.pointer_down(self.pen([1700.0, 900.0], 1.0));
        let refused = !self.canvas.stroke_active() && self.status.starts_with("A group");
        self.pointer_up(self.pen([1700.0, 900.0], 1.0));
        check(&mut r, refused, "painting with a group selected is refused with a hint");
        // Blend modes inside a group stay inside it.
        self.canvas.layers[blue_i].blend = 1;
        self.canvas.mark_all_dirty();
        let iso = self.comp_px(1625, 925);
        check(&mut r, iso == flat[1] && self.canvas.group_buffers() == 2, &format!("multiply inside a group only mixes with the group ({iso:?} vs {:?}, {} buffers)", flat[1], self.canvas.group_buffers()));
        self.canvas.layers[blue_i].blend = 0;
        self.canvas.layers[g].blend = 1;
        self.canvas.mark_all_dirty();
        let mul = self.comp_px(1625, 925);
        let sum = |p: [u8; 4]| p[0] as u32 + p[1] as u32 + p[2] as u32;
        check(&mut r, sum(mul) + 60 < sum(flat[1]), &format!("a multiply group darkens what is below it ({mul:?})"));
        self.canvas.layers[g].blend = 0;
        self.canvas.layers[g].opacity = 0.5;
        self.canvas.mark_all_dirty();
        let half = self.comp_px(1720, 925);
        check(&mut r, half[0] > flat[2][0] + 40 && half[0] + 40 < paper[0] && half[1] > flat[2][1] + 40, &format!("group opacity fades its layers ({half:?})"));
        self.canvas.layers[g].opacity = 1.0;
        self.canvas.layers[g].visible = false;
        self.canvas.mark_all_dirty();
        let (gone, red_left) = (self.comp_px(1720, 925), self.comp_px(1560, 925));
        check(&mut r, gone == paper && red_left == flat[0] && self.canvas.group_buffers() == 0, "hiding the group hides its layers only and frees the buffers");
        self.canvas.layers[g].visible = true;
        self.canvas.mark_all_dirty();
        self.test_frame();
        // Up and down move into and out of the group.
        self.canvas.active = red_i;
        self.actions.push(Action::MoveLayerUp);
        self.test_frame();
        let inside = self.canvas.layers[red_i].parent == gid && self.canvas.layers[red_i].id == red_id;
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = self.canvas.layers[red_i].parent == 0;
        self.actions.push(Action::Redo);
        self.actions.push(Action::MoveLayerDown);
        self.test_frame();
        let out = self.canvas.layers[red_i].parent == 0 && self.canvas.layers[red_i].id == red_id;
        check(&mut r, inside && undone && out && px3(self) == flat, "moving up enters the group, down leaves it, undo follows");
        // Painting inside the group.
        self.canvas.active = blue_i;
        self.fill_rect([1700.0, 940.0], [1720.0, 960.0], [0.1, 0.8, 0.2]);
        let green = self.comp_px(1710, 950);
        check(&mut r, green[1] > 150 && green[2] < 100, &format!("painting on a layer inside a group ({green:?})"));
        // Duplicate, delete, undo.
        self.canvas.active = g;
        self.actions.push(Action::DuplicateLayer);
        self.test_frame();
        let d = self.canvas.active;
        let dup = self.canvas.layers.len() == n0 + 3 && self.canvas.layers[d].group && d == g + 2 && self.canvas.layers[g + 1].parent == self.canvas.layers[d].id;
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        let del = self.canvas.layers.len() == n0 + 1;
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.canvas.layers.len() == n0 + 3;
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, dup && del && back && self.canvas.layers.len() == n0 + 1, "duplicate and delete take the whole group, undo brings it back");
        // The move tool moves everything in the group.
        self.canvas.active = g;
        self.tool = Tool::Move;
        self.pointer_down(self.pen([1700.0, 925.0], 1.0));
        self.pointer_move(self.pen([1720.0, 925.0], 1.0));
        self.test_frame();
        self.pointer_up(self.pen([1720.0, 925.0], 1.0));
        self.test_frame();
        let (moved, green2) = (self.comp_px(1775, 925), self.comp_px(1730, 950));
        let label = self.canvas.undo.last().map(|e| e.label);
        check(&mut r, moved[2] > 150 && green2[1] > 150 && label == Some("Move group"), &format!("moving a group moves its layers ({moved:?}, {label:?})"));
        self.actions.push(Action::Undo);
        self.test_frame();
        self.tool = Tool::Brush;
        let grouped = px3(self);
        // Flatten into one layer and back.
        self.canvas.active = g;
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let flat_ok = self.canvas.layers.len() == n0 && !self.canvas.layers[blue_i].group && px3(self) == grouped;
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, flat_ok && self.canvas.layers[g].group && self.canvas.layers[blue_i].id == blue_id, "Ctrl+E on a group flattens it into one layer that looks the same");
        // Ungroup keeps the picture; undo regroups.
        self.canvas.active = g;
        self.actions.push(Action::Ungroup);
        self.test_frame();
        let ung = self.canvas.layers.len() == n0 && self.canvas.layers[blue_i].parent == 0 && px3(self) == grouped;
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, ung && self.canvas.layers[g].group && self.canvas.layers[blue_i].parent == gid, "Ctrl+Shift+G ungroups, undo puts the group back");
        // A nested group for the panel picture and the save test.
        self.canvas.active = blue_i;
        self.actions.push(Action::GroupLayer);
        self.canvas.layers[g].opacity = 0.8;
        self.canvas.mark_all_dirty();
        self.test_frame();
        let _ = self.shot(&dir.join("groups.png"));

        // Levels and curves: one table per channel, previewed, applied, undone.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let li = self.canvas.active;
        let lid = self.canvas.layers[li].id;
        self.fill_rect([100.0, 100.0], [200.0, 200.0], [0.5, 0.5, 0.5]);
        let grey = self.layer_px(150, 150);
        self.actions.push(Action::LevelsDialog);
        self.test_frame();
        if let crate::app::Dialog::Levels { v, .. } = &mut self.dialog {
            *v = [0.0, 128.0, 1.0, 0.0, 255.0];
        }
        self.update_filter_preview();
        self.test_frame();
        self.canvas.apply_preview(&mut self.gpu, "Levels");
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        let lv = self.layer_px(150, 150);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, lv[0] > 240 && lv[3] == 255 && self.layer_px(150, 150) == grey, &format!("levels white point 128 lifts grey to white, undo restores ({grey:?} -> {lv:?})"));
        self.actions.push(Action::CurvesDialog);
        self.test_frame();
        if let crate::app::Dialog::Curves { pts, .. } = &mut self.dialog {
            pts[0] = vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]];
            pts[3] = vec![[0.0, 0.0], [1.0, 0.0]];
        }
        self.update_filter_preview();
        self.test_frame();
        self.canvas.apply_preview(&mut self.gpu, "Curves");
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        let cv = self.layer_px(150, 150);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, (185..=220).contains(&cv[0]) && cv[1] == cv[0] && cv[2] == 0 && self.layer_px(150, 150) == grey, &format!("curves bend the master and zero the blue channel ({cv:?})"));
        // Select the layer's pixels.
        self.actions.push(Action::SelectLayerPixels);
        self.test_frame();
        let lb = self.canvas.sel.as_ref().map(|s| s.bounds);
        check(&mut r, lb == Some(crate::canvas::IRect::new(100, 100, 200, 200)), &format!("select layer pixels takes the painted area ({lb:?})"));
        self.actions.push(Action::Deselect);
        self.test_frame();
        // Rotate the whole image a quarter turn and back.
        let t0 = Instant::now();
        self.actions.push(Action::Reorient(1));
        self.test_frame();
        let rot_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let (rw, rh) = (self.canvas.w, self.canvas.h);
        let turned = self.layer_px(1349, 150);
        let empty = self.layer_px(150, 150);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, (rw, rh) == (1500, 2400) && turned == grey && empty[3] == 0 && (self.canvas.w, self.canvas.h) == (2400, 1500) && self.layer_px(150, 150) == grey, &format!("rotate image 90° turns every layer, undo turns it back ({rot_ms:.0} ms)"));
        self.actions.push(Action::Reorient(4));
        self.test_frame();
        let fl = self.layer_px(2249, 150);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, fl == grey && self.layer_px(150, 150) == grey, "flip image horizontally and back");
        // Merge visible and flatten keep the look and undo brings every layer back.
        let spots = [(150, 150), (1050, 1300), (1710, 950), (400, 375)];
        let look = |app: &mut App| spots.map(|(x, y)| app.comp_px(x, y));
        let before = look(self);
        let n_before = self.canvas.layers.len();
        let groups = self.canvas.layers.iter().filter(|l| l.group).count();
        self.actions.push(Action::MergeVisible);
        self.test_frame();
        let mv = (self.canvas.layers.len(), look(self));
        self.actions.push(Action::Undo);
        self.test_frame();
        let mv_back = self.canvas.layers.len() == n_before && look(self) == before;
        check(&mut r, mv.0 < n_before && mv.1 == before && mv_back, &format!("merge visible keeps the picture ({n_before} -> {} layers), undo restores", mv.0));
        self.actions.push(Action::FlattenImage);
        self.test_frame();
        let fi = (self.canvas.layers.len(), look(self));
        self.actions.push(Action::Undo);
        self.test_frame();
        let fi_back = self.canvas.layers.len() == n_before && self.canvas.layers.iter().filter(|l| l.group).count() == groups && look(self) == before;
        check(&mut r, fi.0 == 1 && fi.1 == before && fi_back, &format!("flatten image gives one layer that looks the same ({:?} vs {:?}), undo restores", fi.1, before));
        if let Some(i) = self.canvas.layers.iter().position(|l| l.id == lid) {
            self.canvas.active = i;
            self.actions.push(Action::DeleteLayer);
            self.test_frame();
        }

        self.new_features(dir, &mut r, &mut check);
        self.parity_features(dir, &mut r, &mut check);
        self.round7_features(dir, &mut r, &mut check);
        self.selection_history(&mut r, &mut check);
        self.second_view(dir, &mut r, &mut check);
        self.assistants_and_tiles(dir, &mut r, &mut check);

        // Screenshots
        self.tool = Tool::Brush;
        self.say("Self test");
        let shot = dir.join("window.png");
        match self.shot(&shot) {
            Ok(()) => check(&mut r, true, &format!("screenshot {}", shot.display())),
            Err(e) => check(&mut r, false, &format!("screenshot: {e}")),
        }
        // The two tone dialogs, on the layer with the most going on.
        if let Some(i) = self.canvas.layers.iter().position(|l| !l.group && l.visible) {
            self.canvas.active = i;
        }
        // Windows fade in over a few frames.
        let settle = |app: &mut App| {
            for _ in 0..15 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                app.test_frame();
            }
        };
        self.actions.push(Action::LevelsDialog);
        self.test_frame();
        if let crate::app::Dialog::Levels { v, .. } = &mut self.dialog {
            *v = [20.0, 230.0, 1.3, 0.0, 255.0];
        }
        self.update_filter_preview();
        settle(self);
        let _ = self.shot(&dir.join("levels.png"));
        self.canvas.cancel_preview();
        self.dialog = crate::app::Dialog::None;
        self.actions.push(Action::CurvesDialog);
        self.test_frame();
        if let crate::app::Dialog::Curves { pts, .. } = &mut self.dialog {
            pts[0] = vec![[0.0, 0.0], [0.3, 0.2], [0.7, 0.85], [1.0, 1.0]];
        }
        self.update_filter_preview();
        settle(self);
        let _ = self.shot(&dir.join("curves.png"));
        self.canvas.cancel_preview();
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        self.view.zoom = 2.5;
        self.view.rot = 0.4;
        self.view.flip = true;
        self.view.pin([400.0, 300.0], [600.0, 500.0], self.doc_size());
        let shot2 = dir.join("zoomed-rotated.png");
        let _ = self.shot(&shot2);
        self.fit_view();
        self.ui_hidden = true;
        let _ = self.shot(&dir.join("no-panels.png"));
        self.ui_hidden = false;

        // Frame timing while idle
        let t0 = Instant::now();
        for _ in 0..30 {
            self.canvas.mark_all_dirty();
            self.test_frame();
        }
        let _ = self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let _ = writeln!(r, "full recomposite + UI frame: {:.2} ms", t0.elapsed().as_secs_f32() * 1000.0 / 30.0);

        // Save, reload, compare
        let fude = dir.join("test.fude");
        self.path = Some(fude.clone());
        let original = self.collect_doc();
        self.actions.push(Action::Save);
        self.test_frame();
        self.wait_saves(1);
        match crate::io::load_fude(&fude) {
            Ok(doc) => {
                let same = doc.layers.len() == original.layers.len()
                    && doc.layers.iter().zip(&original.layers).all(|(a, b)| {
                        a.rgba == b.rgba && a.name == b.name && a.blend == b.blend && a.clip == b.clip && a.group == b.group && a.parent == b.parent && a.opacity == b.opacity && a.mask == b.mask && a.mask_on == b.mask_on
                    })
                    && doc.layers.iter().any(|l| l.clip)
                    && doc.layers.iter().any(|l| l.mask.is_some())
                    && doc.layers.iter().filter(|l| l.group).count() == 2;
                let kb = std::fs::metadata(&fude).map(|m| m.len() / 1024).unwrap_or(0);
                check(&mut r, same, &format!("save + load round trip is lossless ({} layers, {kb} KB)", doc.layers.len()));
            }
            Err(e) => check(&mut r, false, &format!("load: {e}")),
        }
        check(&mut r, !self.is_dirty(), "document clean after save");

        // Exports
        let merged_ref = self.canvas.read_composite(&mut self.gpu);
        let mut ora_left = None;
        let mut ora_ms = 0.0;
        for (ext, a) in [("png", "png"), ("psd", "psd"), ("jpg", "jpg"), ("ora", "ora")] {
            let p = dir.join(format!("export.{ext}"));
            let _ = std::fs::remove_file(&p);
            let merged = self.canvas.read_composite(&mut self.gpu);
            let res = match a {
                "png" => crate::io::export_png(&p, merged, self.canvas.w, self.canvas.h, &None),
                "jpg" => crate::io::export_jpeg(&p, merged, self.canvas.w, self.canvas.h, &None),
                "ora" => {
                    let doc = self.collect_doc();
                    let t0 = Instant::now();
                    let r = crate::ora::export_ora(&p, &doc, merged).map(|n| ora_left = n.text());
                    ora_ms = t0.elapsed().as_secs_f32() * 1000.0;
                    r
                }
                _ => {
                    let doc = self.collect_doc();
                    let merged = self.canvas.read_composite_raw(&mut self.gpu);
                    crate::io::export_psd(&p, &doc, merged)
                }
            };
            let size = std::fs::metadata(&p).map(|m| m.len() / 1024).unwrap_or(0);
            check(&mut r, res.is_ok() && size > 0, &format!("export {ext} ({size} KB) {}", res.err().unwrap_or_default()));
        }
        if let Ok(img) = image::open(dir.join("export.png")) {
            check(&mut r, img.width() == self.canvas.w, "exported PNG opens again");
        }

        // Start screen preview: written on a worker thread.
        let thumb = dir.join("thumb.png");
        let _ = std::fs::remove_file(&thumb);
        self.write_thumb(thumb.clone());
        let t0 = Instant::now();
        while !thumb.exists() && t0.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        match image::open(&thumb) {
            Ok(img) => check(&mut r, img.width() <= 320 && img.height() <= 220 && img.width() >= 200, &format!("document preview {} x {}", img.width(), img.height())),
            Err(e) => check(&mut r, false, &format!("document preview: {e}")),
        }

        // Close back to the start screen, which lists the saved file, then reopen it.
        let layers = self.canvas.layers.len();
        self.add_recent(&fude);
        let cache = crate::settings::thumb_path(&std::path::absolute(&fude).unwrap_or(fude.clone()));
        let _ = std::fs::create_dir_all(cache.parent().unwrap());
        let _ = std::fs::copy(&thumb, &cache);
        self.actions.push(Action::Close);
        self.test_frame();
        check(&mut r, self.home && self.canvas.w == 16 && self.thumbs.is_empty(), "Ctrl+W closes to the start screen and frees the document");
        let _ = self.shot(&dir.join("home.png"));
        let _ = std::fs::remove_file(&cache);
        self.actions.push(Action::OpenPath(fude.clone()));
        self.test_frame();
        check(&mut r, !self.home && self.canvas.layers.len() == layers && self.path.as_deref() == Some(fude.as_path()), "opening from the start screen restores the document");
        // The exported PSD opens as layers again.
        let psd = dir.join("export.psd");
        let t0 = Instant::now();
        self.actions.push(Action::OpenPath(psd.clone()));
        self.test_frame();
        let psd_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let pixel_layers = self.canvas.layers.iter().filter(|l| !l.group).count();
        check(
            &mut r,
            !self.home && (self.canvas.w, self.canvas.h) == (2400, 1500) && pixel_layers > 3 && self.canvas.layers.iter().any(|l| l.group) && self.path.is_none(),
            &format!("PSD opens with its layers and groups ({} layers, {psd_ms:.0} ms), saving will not overwrite it", self.canvas.layers.len()),
        );

        // The exported OpenRaster file opens as the same picture.
        let t0 = Instant::now();
        self.actions.push(Action::OpenPath(dir.join("export.ora")));
        self.test_frame();
        let open_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let back = self.canvas.read_composite(&mut self.gpu);
        let off = back.len() == merged_ref.len() && back.chunks_exact(4).zip(merged_ref.chunks_exact(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| (*x as i32 - *y as i32).abs() > 3)).count() == 0;
        let ora_kb = std::fs::metadata(dir.join("export.ora")).map(|m| m.len() / 1024).unwrap_or(0);
        check(
            &mut r,
            off && self.canvas.layers.iter().any(|l| l.group) && self.path.is_none(),
            &format!(
                "OpenRaster: written in {ora_ms:.0} ms ({ora_kb} KB), opens in {open_ms:.0} ms ({} layers) as the same picture; left out: {}",
                self.canvas.layers.len(),
                ora_left.unwrap_or_else(|| "nothing".into())
            ),
        );

    }

    /// Layer masks, the new filters, perspective and warp, text, tips and textures,
    /// palettes, keys, guides, perspective strokes, the navigator and shrunk layers.
    fn new_features(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let settle = |app: &mut App| {
            for _ in 0..15 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                app.test_frame();
            }
        };
        self.tool = Tool::Brush;
        let paper = self.comp_px(2300, 1450);

        // ---- Layer mask: paint black on it to hide, undo, switch off, invert, apply.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let mi = self.canvas.active;
        self.fill_rect([300.0, 1100.0], [520.0, 1300.0], [0.85, 0.15, 0.1]);
        let red = self.comp_px(410, 1200);
        self.actions.push(Action::AddMask);
        self.test_frame();
        let added = self.canvas.layers[mi].mask.is_some() && self.canvas.painting_mask();
        self.brush_idx = 3;
        self.brush = self.brushes[3].clone();
        self.brush.size = 60.0;
        self.brush.size_pressure = 0.0;
        self.set_color([0.0, 0.0, 0.0]);
        self.test_stroke(1200.0, 280.0, 540.0, 0.0);
        let hidden = self.comp_px(410, 1200);
        let still = self.layer_px(410, 1200);
        check(r, added && hidden != red && still[3] == 255 && still[0] > 200, &format!("painting black on the mask hides the layer, its pixels stay ({red:?} -> {hidden:?})"));
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = self.comp_px(410, 1200);
        self.actions.push(Action::Redo);
        self.test_frame();
        self.canvas.toggle_mask_on();
        let off = self.comp_px(410, 1200);
        self.canvas.toggle_mask_on();
        check(r, undone == red && off == red && self.comp_px(410, 1200) == hidden, "undo brings it back, switching the mask off shows the layer");
        self.actions.push(Action::InvertMask);
        self.test_frame();
        let inv = (self.comp_px(410, 1200), self.comp_px(330, 1120));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(r, inv.0 == red && inv.1 != red, "invert mask swaps what shows");
        self.actions.push(Action::ApplyMask);
        self.test_frame();
        let applied = (self.canvas.layers[mi].mask.is_none(), self.layer_px(410, 1200)[3], self.comp_px(410, 1200));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(r, applied.0 && applied.1 == 0 && applied.2 == hidden && self.canvas.layers[mi].mask.is_some(), "apply mask bakes it into the pixels, undo gives the mask back");
        self.actions.push(Action::EditMask(true));
        self.actions.push(Action::Filter(crate::app::FilterKind::Blur));
        self.test_frame();
        let asked = matches!(self.dialog, crate::app::Dialog::None) && self.status.starts_with("Switch");
        if !asked {
            self.canvas.cancel_preview();
            self.dialog = crate::app::Dialog::None;
        }
        check(r, asked, "filters ask to switch from the mask to the pixels");
        self.actions.push(Action::EditMask(false));
        self.test_frame();
        let _ = self.shot(&dir.join("mask.png"));

        // ---- New filters on a grey block next to a darker one.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let fi = self.canvas.active;
        self.fill_rect([1000.0, 1100.0], [1100.0, 1300.0], [0.5, 0.5, 0.5]);
        self.fill_rect([1100.0, 1100.0], [1200.0, 1300.0], [0.3, 0.3, 0.3]);
        let run = |app: &mut App, kind: crate::app::FilterKind, a: f32, b: f32, c: f32| {
            app.actions.push(Action::Filter(kind));
            app.test_frame();
            if let crate::app::Dialog::Filter { v: [x, y, z, ..], .. } = &mut app.dialog {
                *x = a;
                *y = b;
                *z = c;
            }
            app.update_filter_preview();
            app.test_frame();
            app.canvas.apply_preview(&mut app.gpu, "Filter");
            app.dialog = crate::app::Dialog::None;
            app.test_frame();
        };
        let undo = |app: &mut App| {
            app.actions.push(Action::Undo);
            app.test_frame();
        };
        let base = self.layer_px(1050, 1200);
        use crate::app::FilterKind as K;
        use crate::fx::Kind as X;
        let t0 = Instant::now();
        run(self, K::Fx(X::Motion), 0.0, 30.0, 0.0);
        let mb = (self.layer_px(1210, 1200)[3], self.layer_px(1150, 1305)[3]);
        undo(self);
        check(r, mb.0 > 0 && mb.0 < 255 && mb.1 == 0, &format!("motion blur smears sideways only (alpha {} beside, {} below, {:.0} ms)", mb.0, mb.1, t0.elapsed().as_secs_f32() * 1000.0));
        run(self, K::Fx(X::Noise), 40.0, 1.0, 7.0);
        let nz = [self.layer_px(1050, 1200), self.layer_px(1051, 1200), self.layer_px(1052, 1200)];
        undo(self);
        check(r, nz[0] != nz[1] || nz[1] != nz[2], &format!("noise varies neighbouring pixels ({:?})", nz.map(|p| p[0])));
        run(self, K::Fx(X::Unsharp), 4.0, 200.0, 0.0);
        let us = (self.layer_px(1099, 1200)[0], self.layer_px(1101, 1200)[0]);
        undo(self);
        check(r, us.0 > base[0] + 8 && us.1 + 8 < 77, &format!("unsharp mask lifts the edge contrast ({} | {})", us.0, us.1));
        run(self, K::Fx(X::Pixelate), 24.0, 0.0, 0.0);
        let px = self.layer_px(1100, 1200);
        undo(self);
        check(r, px[0] > 80 && px[0] < 125, &format!("pixelate averages each cell ({})", px[0]));
        run(self, K::GradientMap, 1.0, 0.0, 0.0);
        let gm = self.layer_px(1050, 1200);
        check(r, gm[0] > gm[2] + 30, &format!("gradient map sepia tints grey warm ({gm:?})"));
        self.actions.push(Action::Filter(K::GradientMap));
        self.test_frame();
        self.update_filter_preview();
        settle(self);
        let _ = self.shot(&dir.join("gradient-map.png"));
        self.canvas.cancel_preview();
        self.dialog = crate::app::Dialog::None;
        undo(self);
        check(r, self.layer_px(1050, 1200) == base, "every filter undoes cleanly");

        // ---- Perspective transform: the selection follows the pixels.
        self.canvas.active = fi;
        self.apply_selection(crate::raster::rect_poly([1000.0, 1100.0], [1100.0, 1300.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::Transform);
        self.test_frame();
        if let Some(x) = self.canvas.xform.as_mut() {
            x.set_mode(crate::canvas::XMode::Perspective);
            x.quad[1][0] += 150.0;
            x.quad[2][0] += 60.0;
        }
        self.canvas.update_transform();
        self.test_frame();
        let _ = self.shot(&dir.join("perspective.png"));
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let sb = self.canvas.sel.as_ref().map(|s| s.bounds);
        let top_right = self.layer_px(1230, 1105);
        check(
            r,
            sb.is_some_and(|b| b.x1 > 1200 && b.x0 <= 1001) && top_right[3] > 0 && self.canvas.undo.last().map(|e| e.label) == Some("Transform"),
            &format!("perspective moves the corner and the selection follows ({sb:?})"),
        );
        undo(self);
        self.actions.push(Action::Deselect);
        self.test_frame();
        // Warp: pull the middle of the grid down.
        self.actions.push(Action::Transform);
        self.test_frame();
        if let Some(x) = self.canvas.xform.as_mut() {
            x.set_mode(crate::canvas::XMode::Warp);
            for k in [5, 6, 9, 10] {
                x.mesh[k][1] += 60.0;
            }
            x.mesh[13][1] += 60.0;
            x.mesh[14][1] += 60.0;
        }
        self.canvas.update_transform();
        self.test_frame();
        let _ = self.shot(&dir.join("warp.png"));
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let warped = (self.layer_px(1100, 1340)[3], self.layer_px(1002, 1102)[3]);
        undo(self);
        check(r, warped.0 > 0 && warped.1 > 0, &format!("warp bends the middle down and keeps the corners (below {}, corner {})", warped.0, warped.1));

        // ---- Text tool: a click puts a caret there, typing draws on a new layer.
        let n = self.canvas.layers.len();
        self.set_color([0.1, 0.2, 0.6]);
        self.tool = Tool::Text;
        self.text.look.size = 90.0;
        self.pointer_down(self.pen([1400.0, 1250.0], 1.0));
        self.pointer_up(self.pen([1400.0, 1250.0], 1.0));
        self.type_text("Fude 筆");
        settle(self);
        let _ = self.shot(&dir.join("text.png"));
        let tl = self.canvas.active;
        let tpx = self.canvas.read_layer(&self.gpu, tl);
        let inked = tpx.chunks_exact(4).filter(|p| p[3] > 128).count();
        self.type_key(winit::keyboard::NamedKey::Escape);
        self.test_frame();
        check(
            r,
            self.canvas.layers.len() == n + 1 && inked > 500 && self.canvas.layers[tl].name == "Text" && self.canvas.undo.last().map(|e| e.label) == Some("Text"),
            &format!("text tool draws on its own layer as one step ({inked} px, font {})", self.text.look.font),
        );
        check(r, !self.ui.cjk_font, "writing Japanese on the canvas loads no font into the interface");
        undo(self);
        check(r, self.canvas.layers.len() == n, "undo removes the text layer");
        self.tool = Tool::Brush;

        // ---- Brush tips and paper textures.
        self.canvas.active = fi;
        self.brush_idx = 3;
        self.brush = self.brushes[3].clone();
        self.brush.size = 70.0;
        self.brush.tip = 2;
        self.brush.texture = 1;
        self.brush.grain = 0.8;
        self.brush.grain_scale = 2.0;
        self.set_color([0.6, 0.2, 0.5]);
        self.test_stroke(1380.0, 300.0, 1500.0, 0.0);
        // Across the stroke: the bristles leave streaks.
        let row: Vec<u8> = (1355..1405).map(|y| self.layer_px(900, y)[3]).collect();
        let (lo, hi) = (*row.iter().min().unwrap(), *row.iter().max().unwrap());
        check(r, hi > 150 && lo < hi / 2, &format!("bristle tip with canvas texture leaves broken, textured paint (alpha {lo}..{hi})"));
        self.brush = self.brushes[3].clone();

        // ---- Palettes and keys.
        let pals = self.palettes.len();
        self.actions.push(Action::SavePalette);
        self.test_frame();
        let saved = self.palettes.len() == pals + 1 && self.palette_sel == Some(pals) && !self.palettes[pals].colors.is_empty();
        let gpl = crate::app::parse_gpl("GIMP Palette\nName: Test\nColumns: 4\n# c\n255 0 0 Red\n  0 128 255\tBlue\n", "x");
        check(r, saved && gpl.as_ref().is_some_and(|p| p.name == "Test" && p.colors.len() == 2), "recent colours become a palette, .gpl files are read");
        self.palettes.truncate(pals);
        self.palette_sel = None;
        let prefs = self.keymap.cmds.iter().position(|c| matches!(c.target, crate::keys::Target::Act(Action::Preferences))).unwrap_or(0);
        let before = self.keymap.find("Ctrl+K").map(|c| c.label);
        let mut fake = crate::settings::Settings::default();
        self.keymap.assign(prefs, "F9".into(), &mut fake);
        let moved = (self.keymap.find("F9").map(|c| c.label), self.keymap.find("Ctrl+K").is_none());
        self.keymap.reset_all(&mut fake);
        check(r, before == Some("Preferences") && moved == (Some("Preferences"), true) && self.keymap.label_for(&Action::Undo) == Some("Ctrl+Z"), "shortcuts can be moved to another key and reset");
        self.dialog = crate::app::Dialog::Preferences { tab: 2 };
        settle(self);
        let _ = self.shot(&dir.join("preferences.png"));
        self.dialog = crate::app::Dialog::About;
        settle(self);
        check(r, matches!(self.dialog, crate::app::Dialog::About), "Help, About shows the version and links");
        let _ = self.shot(&dir.join("about.png"));
        self.dialog = crate::app::Dialog::None;

        // ---- Command palette: type a name, Enter runs it.
        self.actions.push(Action::CommandPalette);
        self.test_frame();
        self.test_frame();
        self.test_events.push(egui::Event::Text("gaussian".into()));
        settle(self);
        let _ = self.shot(&dir.join("command-palette.png"));
        let enter = egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        self.test_events.push(enter);
        self.test_frame();
        self.test_frame();
        let found = self.ui.cmd.is_none() && self.adj_old.is_none() && matches!(self.dialog, crate::app::Dialog::Filter { kind: crate::app::FilterKind::Blur, .. });
        check(r, found, "the command palette finds a filter by name and Enter opens it");
        settle(self);
        let _ = self.shot(&dir.join("filter.png"));
        self.canvas.cancel_preview();
        self.dialog = crate::app::Dialog::None;
        self.test_frame();

        // ---- Light theme: every surface follows, and back to dark.
        let dark_bg = self.ctx.global_style().visuals.panel_fill;
        crate::theme::set_light(&self.ctx, true);
        settle(self);
        let light_bg = self.ctx.global_style().visuals.panel_fill;
        let _ = self.shot(&dir.join("window-light.png"));
        crate::theme::set_light(&self.ctx, false);
        settle(self);
        check(r, light_bg.r() > 200 && dark_bg.r() < 60 && !crate::theme::is_light(), "the light theme switches every panel and back");
        // Nothing picked: Windows switching to light or dark switches fude along; a pick stays.
        {
            use winit::event::WindowEvent;
            use winit::window::Theme;
            let saved = self.settings.has("theme").then(|| self.settings.usize("theme", 0));
            self.settings.remove("theme");
            self.on_window_event(&WindowEvent::ThemeChanged(Theme::Light));
            let follows_light = crate::theme::is_light();
            self.on_window_event(&WindowEvent::ThemeChanged(Theme::Dark));
            let follows_dark = !crate::theme::is_light();
            self.settings.set("theme", 0u8);
            self.on_window_event(&WindowEvent::ThemeChanged(Theme::Light));
            let pick_stays = !crate::theme::is_light();
            match saved {
                Some(v) => self.settings.set("theme", v),
                None => self.settings.remove("theme"),
            }
            crate::theme::set_light(&self.ctx, false);
            self.test_frame();
            check(r, follows_light && follows_dark && pick_stays, &format!("the theme follows Windows until one is picked (light {follows_light}, dark {follows_dark}, pick stays {pick_stays})"));
        }

        // ---- Dock: a tab moves to another group and folds with it.
        let mut d = crate::ui::Dock::default();
        d.show(crate::ui::Pane::History);
        let open_hist = d.groups[2][d.open[2]] == crate::ui::Pane::History;
        let mut s = crate::settings::Settings::default();
        d.folded[0] = true;
        d.store(&mut s);
        let back = crate::ui::Dock::load(&s);
        check(r, open_hist && back.folded[0] && back.groups == d.groups, "dock layout, open tabs and folds survive a restart");

        // ---- Workspaces: a built-in one, a saved one, and focus mode.
        let before = self.ui.dock.encode();
        self.actions.push(Action::Workspace("Editing".into()));
        settle(self);
        let editing = self.ui.dock.groups[2] == vec![crate::ui::Pane::Layers];
        let _ = self.shot(&dir.join("workspace-editing.png"));
        let mut fake = crate::settings::Settings::default();
        self.ui.dock.save_workspace(&mut fake, "Mine");
        let mine = crate::ui::Dock::workspace(&fake, "Mine").map(|d| d.encode()) == Some(self.ui.dock.encode()) && crate::ui::Dock::saved_names(&fake) == ["Mine"];
        crate::ui::Dock::delete_workspace(&mut fake, "Mine");
        let gone = crate::ui::Dock::saved_names(&fake).is_empty();
        self.actions.push(Action::Workspace("Painting".into()));
        self.test_frame();
        let painting = self.ui.dock.encode() == crate::ui::Dock::default().encode();
        check(r, editing && mine && gone && painting, "workspaces: Editing and Painting load, a saved one comes back and can be deleted");
        self.ui.dock = crate::ui::Dock::decode(&before).unwrap_or_default();
        self.actions.push(Action::FocusMode);
        settle(self);
        let focused = self.focus_mode && self.ui_hidden;
        let _ = self.shot(&dir.join("focus.png"));
        self.actions.push(Action::FocusMode);
        self.test_frame();
        check(r, focused && !self.focus_mode && !self.ui_hidden, "focus mode shows only the picture and comes back");

        // ---- Interface size: 150 % whatever Windows says, then back.
        let old = self.ui_scale;
        self.ui_scale = 1.5;
        settle(self);
        let ppp = self.ctx.pixels_per_point();
        let _ = self.shot(&dir.join("scale-150.png"));
        self.ui_scale = old;
        settle(self);
        check(r, (ppp - 1.5).abs() < 0.01, &format!("interface size 150 % gives {:.0} %", ppp * 100.0));

        // ---- Common screens: everything has to fit, the picture keeps a usable area.
        let tool_before = self.tool;
        self.tool = crate::app::Tool::Brush;
        for (sw, sh, k) in [(1600u32, 1000u32, 1.5f32), (1280, 800, 1.5), (1920u32, 1080u32, 1.0f32), (1920, 1080, 1.25), (2560, 1440, 1.25), (2560, 1440, 1.5), (2560, 1440, 2.0)] {
            set_frame_size(sw, sh);
            self.ui_scale = k;
            settle(self);
            let pct = (k * 100.0).round() as u32;
            let _ = self.shot(&dir.join(format!("screen-{sh}p-{pct}.png")));
            let screen = self.ctx.content_rect();
            let canvas = self.canvas_rect.get();
            let ok = (screen.width() - sw as f32 / k).abs() < 1.0 && canvas.width() > 400.0 && canvas.height() > 300.0;
            check(r, ok, &format!("{sw} x {sh} at {pct} %: {:.0} x {:.0} points for the picture", canvas.width(), canvas.height()));
            let o = &self.ui.opts;
            check(r, o.over <= 0.5, &format!("{sw} x {sh} at {pct} %: brush options fit (sliders {:.0} pt, wrapped {})", o.slider, o.wrap));
        }
        set_frame_size(W, H);
        self.tool = tool_before;
        self.ui_scale = old;
        settle(self);

        // ---- Sweep: every dialog, menu and dock tab, dark and light, 100 and 150 %.
        // Each one gets a picture and must go quiet: no repaint without input.
        {
            use crate::app::{Action as A, Dialog, FilterKind};
            let sweep = dir.join("sweep");
            let _ = std::fs::create_dir_all(&sweep);
            set_frame_size(1600, 1000);
            let mut busy: Vec<String> = Vec::new();
            let mut n = 0;
            // Lets the state settle, then a quiet frame must not ask for another.
            let idle = |app: &mut App, name: &str, busy: &mut Vec<String>| {
                // Half a second: every fade (0.2 s) and scroll bar highlight is over by then.
                for _ in 0..30 {
                    app.test_frame();
                }
                let _ = app.shot(&sweep.join(format!("{name}.png")));
                app.test_frame();
                // A blinking text cursor wakes every half second while a field has focus;
                // anything else must stay quiet.
                let why: Vec<String> = app.ctx.repaint_causes().iter().map(|c| c.to_string()).filter(|c| !c.contains("text_selection")).collect();
                if app.ctx.has_requested_repaint() && !why.is_empty() {
                    busy.push(format!("{name} {why:?}"));
                }
            };
            let dialogs: Vec<(&str, Option<A>)> = vec![
                ("new", Some(A::NewConfirmed)),
                ("image-size", Some(A::ImageSizeDialog)),
                ("canvas-size", Some(A::CanvasSizeDialog)),
                ("feather", Some(A::SelModifyDialog(2))),
                ("levels", Some(A::LevelsDialog)),
                ("curves", Some(A::CurvesDialog)),
                ("hue-sat", Some(A::Tint(2))),
                ("blur", Some(A::Filter(FilterKind::Blur))),
                ("assign-profile", Some(A::Color(crate::color::Cmd::Assign))),
                ("convert-profile", Some(A::Color(crate::color::Cmd::Convert))),
                ("proof-setup", Some(A::Color(crate::color::Cmd::ProofSetup))),
                ("export-cmyk", Some(A::Color(crate::color::Cmd::Press))),
                ("shortcuts", Some(A::Shortcuts)),
                ("about", Some(A::About)),
                ("save-workspace", Some(A::SaveWorkspaceDialog)),
                ("prefs-0", None),
                ("prefs-1", None),
                ("prefs-2", None),
                ("prefs-3", None),
            ];
            let old = self.ui_scale;
            for light in [false, true] {
                crate::theme::set_light(&self.ctx, light);
                for k in [1.0f32, 1.5] {
                    self.ui_scale = k;
                    let tag = format!("{}-{}", if light { "light" } else { "dark" }, (k * 100.0) as u32);
                    idle(self, &format!("{tag}-main"), &mut busy);
                    for (name, act) in &dialogs {
                        match act {
                            Some(a) => {
                                self.actions.push(a.clone());
                                self.run_actions();
                            }
                            None => self.dialog = Dialog::Preferences { tab: name[6..].parse().unwrap_or(0) },
                        }
                        idle(self, &format!("{tag}-{name}"), &mut busy);
                        self.canvas.cancel_preview();
                        self.display.plain();
                        self.dialog = Dialog::None;
                        self.test_frame();
                        n += 1;
                    }
                    for (i, c) in ['f', 'e', 'i', 'l', 's', 'v', 'h'].iter().enumerate() {
                        self.keyboard_menu(Some(*c));
                        idle(self, &format!("{tag}-menu-{i}"), &mut busy);
                        self.test_events.push(crate::ui::key_event(egui::Key::Escape));
                        self.test_frame();
                        self.test_events.push(crate::ui::key_event(egui::Key::Escape));
                        self.test_frame();
                        self.test_frame();
                        n += 1;
                    }
                    self.timeline.open = true;
                    idle(self, &format!("{tag}-timeline"), &mut busy);
                    self.timeline.open = false;
                    n += 1;
                    let dock = self.ui.dock.encode();
                    for g in 0..3 {
                        for t in 0..self.ui.dock.groups[g].len() {
                            self.ui.dock.open[g] = t;
                            self.ui.dock.folded[g] = false;
                            let name = self.ui.dock.groups[g][t].name().to_lowercase();
                            idle(self, &format!("{tag}-pane-{name}"), &mut busy);
                            n += 1;
                        }
                    }
                    if let Some(d) = crate::ui::Dock::decode(&dock) {
                        self.ui.dock = d;
                    }
                }
            }
            crate::theme::set_light(&self.ctx, false);
            self.ui_scale = old;
            set_frame_size(W, H);
            settle(self);
            check(r, busy.is_empty(), &format!("{n} dialogs, menus and dock tabs in dark and light at 100 and 150 % go quiet (still repainting: {busy:?})"));
        }

        // ---- Own title bar: Windows asks fude which part of the bar is what.
        #[cfg(windows)]
        {
            use crate::frame::*;
            // Windows tests the points against the real window, so the frame the bar comes
            // from has to be as big as that window's client area (without --size it is
            // smaller than the usual offscreen frame).
            let (cw, ch, shown) = test_client().unwrap_or((W, H, false));
            check(r, !shown, "the self test window stays hidden, on every screen");
            set_frame_size(cw, ch);
            settle(self);
            let c = caption();
            let y = c.bar.center().y;
            let free = (0..160).map(|i| c.bar.min.x + 10.0 * i as f32).find(|&x| {
                let p = egui::pos2(x, y);
                !c.max.contains(p) && !c.controls.iter().any(|r| r.expand(4.0).contains(p))
            });
            let drag = free.map(|x| test_hit(x as i32, y as i32));
            let menu = test_hit(c.bar.min.x as i32 + 48, y as i32);
            let max = test_hit(c.max.center().x as i32, y as i32);
            let close = c.controls.iter().find(|r| r.max.x >= c.bar.max.x - 1.0).map(|r| test_hit(r.center().x as i32, y as i32));
            let top = test_hit(c.bar.center().x as i32, 1);
            let canvas = test_hit(800, 500);
            check(
                r,
                drag == Some(HTCAPTION) && menu == HTCLIENT && max == HTMAXBUTTON && close == Some(HTCLIENT) && top == HTTOP && canvas == HTCLIENT,
                &format!("title bar: free space drags ({drag:?}), menus {menu}, maximize {max} (snap layouts), close {close:?}, top edge {top}, canvas {canvas}"),
            );
            let normal = test_normal_client();
            check(
                r,
                normal.is_some_and(|(w, c)| c[1] == w[1] && c[0] > w[0] && c[2] < w[2] && c[3] < w[3]),
                &format!("no Windows caption, resize edges stay with the system frame ({normal:?})"),
            );
            set_frame_size(W, H);
            settle(self);
            let maxed = test_maximized_client();
            check(r, maxed.is_some_and(|(got, want)| got == want), &format!("maximized fills exactly the work area, nothing over the edge, taskbar free ({maxed:?})"));
            // Hover look of the buttons, dark and light.
            let close_c = c.controls.iter().find(|r| r.max.x >= c.bar.max.x - 1.0).map(|r| r.center()).unwrap_or_default();
            self.test_events.push(egui::Event::PointerMoved(close_c));
            settle(self);
            let _ = self.shot(&dir.join("titlebar.png"));
            crate::theme::set_light(&self.ctx, true);
            settle(self);
            let _ = self.shot(&dir.join("titlebar-light.png"));
            crate::theme::set_light(&self.ctx, false);
            self.test_events.push(egui::Event::PointerGone);
            self.test_frame();
        }

        // ---- Keyboard: Alt+letter opens a menu with the first entry focused, a tap on
        // Alt goes to the menu bar and Down opens it, Esc closes, F6 walks the areas.
        {
            use crate::ui::{AREA_CANVAS, AREA_DOCK, AREA_MENU, AREA_OPTIONS, AREA_TOOLS};
            let esc = |app: &mut App| {
                app.test_events.push(crate::ui::key_event(egui::Key::Escape));
                app.test_frame();
                app.test_frame();
            };
            self.test_frame();
            let bar_bottom = crate::frame::caption().bar.max.y / self.ctx.pixels_per_point();
            self.keyboard_menu(Some('v'));
            for _ in 0..8 {
                self.test_frame();
            }
            let focus = self.ctx.memory(|m| m.focused()).and_then(|id| self.ctx.read_response(id));
            let focus_y = focus.as_ref().map(|r| r.rect.center().y);
            // The entry sits in the menu's own layer, not in a panel under the bar.
            let in_menu = focus.as_ref().is_some_and(|r| r.layer_id.order != egui::Order::Background);
            let opened = egui::Popup::is_any_open(&self.ctx) && in_menu && focus_y.is_some_and(|y| y > bar_bottom);
            for _ in 0..12 {
                self.test_frame();
            }
            let _ = self.shot(&dir.join("keyboard-menu.png"));
            esc(self);
            esc(self);
            let closed = !egui::Popup::is_any_open(&self.ctx);
            check(r, opened && closed, &format!("Alt+V opens the View menu with its first entry focused (at y {focus_y:?}), Esc closes it"));
            self.keyboard_menu(None);
            self.test_frame();
            self.test_frame();
            let on_bar = self.focused_area() == Some(AREA_MENU);
            let fx = |app: &App| app.ctx.memory(|m| m.focused()).and_then(|id| app.ctx.read_response(id)).map_or(0.0, |r| r.rect.center().x);
            let x0 = fx(self);
            self.test_events.push(crate::ui::key_event(egui::Key::ArrowRight));
            for _ in 0..3 {
                self.test_frame();
            }
            let x1 = fx(self);
            check(r, x1 > x0 && self.focused_area() == Some(AREA_MENU), &format!("Right moves along the menu bar ({x0} to {x1})"));
            self.test_events.push(crate::ui::key_event(egui::Key::ArrowDown));
            for _ in 0..8 {
                self.test_frame();
            }
            let down_opens = egui::Popup::is_any_open(&self.ctx)
                && self.ctx.memory(|m| m.focused()).and_then(|id| self.ctx.read_response(id)).is_some_and(|r| r.layer_id.order != egui::Order::Background);
            esc(self);
            esc(self);
            check(r, on_bar && down_opens, &format!("a tap on Alt focuses the menu bar ({on_bar}), Down opens the menu ({down_opens})"));
            let mut seen = Vec::new();
            for _ in 0..6 {
                self.cycle_area(false);
                for _ in 0..3 {
                    self.test_frame();
                }
                seen.push(self.focused_area().unwrap_or(AREA_CANVAS));
            }
            let _ = self.shot(&dir.join("keyboard-f6.png"));
            let walk = seen.starts_with(&[AREA_MENU, AREA_TOOLS, AREA_OPTIONS, AREA_DOCK]) && seen.iter().any(|&a| a > AREA_DOCK);
            self.cycle_area(true);
            for _ in 0..3 {
                self.test_frame();
            }
            let back = self.focused_area().unwrap_or(AREA_CANVAS);
            esc(self);
            check(r, walk && back == seen[4], &format!("F6 walks menu bar, tools, options and each dock group ({seen:?}), Shift+F6 goes back ({back})"));
        }

        // ---- Tooltips name the command and its keys, like Visual Studio.
        self.test_events.push(egui::Event::PointerMoved(egui::pos2(22.0, 86.0)));
        for _ in 0..45 {
            self.test_frame();
        }
        let tip = self.ctx.memory(|m| m.layer_ids().any(|l| l.order == egui::Order::Tooltip));
        let _ = self.shot(&dir.join("tooltip.png"));
        self.test_events.push(egui::Event::PointerGone);
        self.test_frame();
        check(r, tip, "resting on a tool shows its tooltip with the key");
        // Tooltips take their keys from the keymap, so a new binding shows up there too.
        {
            use crate::app::Action as A;
            use crate::keys::Target;
            let up = self.keymap.label_for(&A::MoveLayerUp).unwrap_or("").replace("Plus", "+");
            let brush = self.keymap.label_target(&Target::Tool(crate::app::Tool::Brush)).flatten().unwrap_or("").to_string();
            let t_up = self.ka("Move layer up", A::MoveLayerUp);
            let t_brush = self.kt("Brush", Target::Tool(crate::app::Tool::Brush), "?");
            let ok = !up.is_empty() && t_up.ends_with(&up) && !brush.is_empty() && t_brush.ends_with(&brush);
            check(r, ok, &format!("tooltips show the current keys (\"{t_up}\", \"{t_brush}\")"));
        }

        // ---- Dialogs in the house style.
        self.dialog = crate::app::Dialog::NewDoc { w: 1920, h: 1080, bg: 0, depth: crate::depth::Depth::U8, prof: Box::new(crate::color::Picker::new(&None, false)) };
        settle(self);
        let _ = self.shot(&dir.join("new-canvas.png"));
        self.dialog = crate::app::Dialog::None;
        self.test_frame();

        // ---- Guides, grid and snapping; perspective strokes.
        self.fit_view();
        self.show_grid = true;
        self.canvas.aids.guides = vec![(true, 1000.0), (false, 600.0)];
        let tol = 8.0 * self.ppp() / self.view.zoom;
        let snapped = self.snap_point([1000.0 + tol * 0.6, 600.0 - tol * 0.6]);
        let free = self.snap_point([1000.0 + tol * 3.0, 603.0 + tol * 3.0]);
        check(r, snapped == [1000.0, 600.0] && free[0] != 1000.0, &format!("points snap to guides within {tol:.0} px only"));
        self.actions.push(Action::Perspective(2));
        self.test_frame();
        self.canvas.active = fi;
        self.brush = self.brushes[1].clone();
        self.set_color([0.2, 0.2, 0.25]);
        // Toward the right vanishing point, drawn a little off on purpose.
        let vp = self.canvas.aids.vps[1];
        let o = [1300.0, 1200.0];
        let (dx, dy) = (vp[0] - o[0], vp[1] - o[1]);
        let l = dx.hypot(dy);
        self.pointer_down(self.pen(o, 0.6));
        for i in 1..=40 {
            let t = i as f32 * 10.0;
            let wobble = (i as f32 * 0.7).sin() * 12.0;
            self.pointer_move(self.pen([o[0] + dx / l * t - dy / l * wobble, o[1] + dy / l * t + dx / l * wobble], 0.6));
        }
        self.test_frame();
        let end = self.last_end.map(|s| [s.x, s.y]).unwrap_or([0.0; 2]);
        self.pointer_up(self.pen(end, 0.6));
        self.test_frame();
        let d = [vp[0] - o[0], vp[1] - o[1]];
        let len = d[0].hypot(d[1]);
        let off_line = ((end[0] - o[0]) * d[1] - (end[1] - o[1]) * d[0]).abs() / len;
        check(r, off_line < 1.5 && end[0] > 1600.0, &format!("a wobbly stroke follows the line to the vanishing point ({off_line:.2} px off)"));
        self.show_rulers = true;
        self.show_navigator = true;
        settle(self);
        let _ = self.shot(&dir.join("guides-navigator.png"));
        check(r, self.thumbs.contains_key(&crate::app::NAV_THUMB), "navigator shows the whole picture");
        self.show_rulers = false;
        self.show_navigator = false;
        self.show_grid = false;
        self.canvas.aids.guides.clear();
        self.actions.push(Action::Perspective(0));
        self.test_frame();

        // ---- Idle layers shrink to their paint and come back whole when edited.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let si = self.canvas.active;
        self.fill_rect([1800.0, 200.0], [1900.0, 260.0], [0.2, 0.7, 0.3]);
        let look = self.comp_px(1850, 230);
        let pixels = self.canvas.read_layer(&self.gpu, si);
        let vram = |app: &App| app.canvas.layers.iter().map(|l| l.tex.bytes()).sum::<u64>();
        let before = vram(self);
        self.canvas.active = mi;
        let t0 = Instant::now();
        let mut n = 0;
        while self.canvas.compact_idle(&self.gpu) && n < 100 {
            n += 1;
        }
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.canvas.mark_all_dirty();
        self.test_frame();
        let after = vram(self);
        let small = (self.canvas.layers[si].tex.w, self.canvas.layers[si].tex.h, self.canvas.layers[si].origin);
        check(
            r,
            small == (100, 60, [1800, 200]) && self.comp_px(1850, 230) == look && self.canvas.read_layer(&self.gpu, si) == pixels,
            &format!("an idle layer shrinks to its paint and looks the same ({small:?})"),
        );
        let _ = writeln!(r, "layer video memory: {} MB -> {} MB ({n} layers looked at in {ms:.0} ms)", before >> 20, after >> 20);
        self.canvas.active = si;
        self.brush = self.brushes[3].clone();
        self.test_stroke(400.0, 1700.0, 2000.0, 10.0);
        check(r, self.canvas.is_full(si) && self.comp_px(1850, 230) == look, "painting on it makes it whole again first");
        self.actions.push(Action::Undo);
        self.test_frame();
        self.canvas.active = 0;
        let _ = paper;
    }

    /// Polygon lasso, quick mask and radial symmetry.
    fn round7_features(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use winit::keyboard::{Key, ModifiersState, NamedKey};
        let doc = self.doc_size();
        let c = [doc[0] * 0.5, doc[1] * 0.5];
        let sel_at = |app: &App, x: f32, y: f32| app.canvas.sel.as_ref().map_or(0, |s| s.mask[(y as u32 * app.canvas.w + x as u32) as usize]);
        let click = |app: &mut App, d: [f32; 2]| {
            let p = app.pen(d, 1.0);
            app.pointer_down(p);
            app.pointer_up(p);
        };

        // ---- Polygon lasso: corners by click, Enter closes, Esc drops, the first corner closes.
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.tool = Tool::PolyLasso;
        let tri = [[c[0] - 200.0, c[1] + 150.0], [c[0] + 200.0, c[1] + 150.0], [c[0], c[1] - 200.0]];
        for q in tri {
            click(self, q);
        }
        let open = self.poly.as_ref().map_or(0, |p| p.pts.len());
        self.poly_key(&Key::Named(NamedKey::Enter));
        self.test_frame();
        let inside = sel_at(self, c[0], c[1] + 50.0);
        let outside = sel_at(self, c[0] + 190.0, c[1] - 190.0);
        check(r, open == 3 && self.poly.is_none() && inside == 255 && outside == 0, &format!("polygon lasso: three clicks and Enter select a triangle ({open} corners, in {inside}, out {outside})"));
        let _ = self.shot(&dir.join("poly-lasso.png"));
        let before = self.canvas.sel.as_ref().map(|s| s.mask.iter().map(|&v| v as u64).sum::<u64>());
        click(self, [c[0] - 300.0, c[1] - 300.0]);
        click(self, [c[0] - 100.0, c[1] - 300.0]);
        self.poly_key(&Key::Named(NamedKey::Escape));
        let after = self.canvas.sel.as_ref().map(|s| s.mask.iter().map(|&v| v as u64).sum::<u64>());
        check(r, self.poly.is_none() && before == after, "polygon lasso: Esc drops the open polygon");
        let sq = [[c[0] - 300.0, c[1] - 300.0], [c[0] - 100.0, c[1] - 300.0], [c[0] - 100.0, c[1] - 100.0], [c[0] - 300.0, c[1] - 100.0], [c[0] - 300.0, c[1] - 300.0]];
        for q in sq {
            click(self, q);
        }
        check(r, self.poly.is_none() && sel_at(self, c[0] - 200.0, c[1] - 200.0) == 255, "polygon lasso: a click on the first corner closes it");

        // ---- Alt while the freehand lasso is down turns it into straight lines.
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.tool = Tool::Lasso;
        self.pointer_down(self.pen([c[0] - 250.0, c[1] - 250.0], 1.0));
        self.pointer_move(self.pen([c[0] + 250.0, c[1] - 250.0], 1.0));
        self.mods = ModifiersState::ALT;
        self.pointer_up(self.pen([c[0] + 250.0, c[1] - 250.0], 1.0));
        let went_poly = self.poly.is_some();
        click(self, [c[0], c[1] + 250.0]);
        self.mods = ModifiersState::empty();
        self.poly_mods(false);
        check(r, went_poly && self.poly.is_none() && sel_at(self, c[0], c[1] - 100.0) == 255, "lasso: Alt switches to straight lines, letting go of Alt closes");
        let lassos = self.keymap.label_for(&Action::QuickMask).unwrap_or("").to_string();
        self.tool = Tool::Lasso;
        self.run_command(crate::keys::Target::Tool(Tool::Lasso));
        let cycled = self.tool == Tool::PolyLasso;
        self.run_command(crate::keys::Target::Tool(Tool::Lasso));
        let cycled = cycled && self.tool == Tool::MagLasso;
        self.run_command(crate::keys::Target::Tool(Tool::Lasso));
        check(r, cycled && self.tool == Tool::Lasso, "the lasso key again goes through freehand, polygon and magnetic");

        // ---- Quick mask: paint the selection as a red film.
        self.actions.push(Action::Deselect);
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let keep = self.brush.clone();
        self.brush.smudge = false;
        self.brush.size = 40.0;
        self.brush.opacity = 1.0;
        self.brush.flow = 1.0;
        self.brush.hardness = 1.0;
        self.set_color([0.0, 0.0, 0.0]);
        self.actions.push(Action::QuickMask);
        self.test_frame();
        let full = self.canvas.qm_on && sel_at(self, 5.0, 5.0) == 255;
        self.tool = Tool::Brush;
        let y = c[1] + 300.0;
        self.test_stroke(y, c[0] - 300.0, c[0] + 300.0, 0.0);
        self.test_frame();
        let painted = sel_at(self, c[0], y);
        let layer_clean = self.layer_px(c[0] as i32, y as i32)[3] == 0;
        let _ = self.shot(&dir.join("quick-mask.png"));
        check(r, full && painted < 40 && layer_clean && lassos == "Q", &format!("quick mask: Q, black paints the film onto the selection, not the layer (value {painted})"));
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = sel_at(self, c[0], y);
        self.actions.push(Action::Redo);
        self.test_frame();
        check(r, undone == 255 && sel_at(self, c[0], y) == painted, "quick mask: the stroke undoes and redoes");
        self.tool = Tool::Fill;
        click(self, c);
        check(r, self.canvas.qm_on && self.layer_px(c[0] as i32, c[1] as i32)[3] == 0, "quick mask: the fill tool is refused");
        let steps = self.canvas.steps_total;
        let layer0 = self.layer_px(c[0] as i32, y as i32);
        self.actions.push(Action::Liquify);
        self.actions.push(Action::Invert);
        self.actions.push(Action::Filter(crate::app::FilterKind::Blur));
        self.test_frame();
        let refused = self.liquify.is_none() && matches!(self.dialog, crate::app::Dialog::None) && self.canvas.preview.is_none();
        check(
            r,
            self.canvas.qm_on && refused && self.canvas.steps_total == steps && self.layer_px(c[0] as i32, y as i32) == layer0,
            "quick mask: liquify, invert and the blur filter are refused with a note",
        );
        self.tool = Tool::Brush;
        self.actions.push(Action::QuickMask);
        self.test_frame();
        let s = self.canvas.sel.as_ref();
        let ok = !self.canvas.qm_on && s.is_some_and(|s| !s.outlines.is_empty()) && sel_at(self, c[0], y) == painted && sel_at(self, 5.0, 5.0) == 255;
        check(r, ok, "quick mask: Q again gives a selection with marching ants");
        self.actions.push(Action::QuickMask);
        self.actions.push(Action::QuickMask);
        self.actions.push(Action::SelectAll);
        self.actions.push(Action::QuickMask);
        self.actions.push(Action::QuickMask);
        self.test_frame();
        check(r, self.canvas.sel.is_none(), "quick mask: all selected comes back as no selection");

        // ---- Radial symmetry: four axes put a dab at each quarter turn.
        self.sym_radial = true;
        self.sym_axes = 4;
        self.canvas.aids.sym_center = None;
        let d = 220.0;
        self.pointer_down(self.pen([c[0] + d, c[1]], 1.0));
        self.pointer_up(self.pen([c[0] + d, c[1]], 1.0));
        self.test_frame();
        let hits = [[c[0] + d, c[1]], [c[0], c[1] + d], [c[0] - d, c[1]], [c[0], c[1] - d]].iter().filter(|q| self.layer_px(q[0] as i32, q[1] as i32)[3] > 200).count();
        let gap = self.layer_px((c[0] + d * 0.7) as i32, (c[1] + d * 0.7) as i32)[3];
        let _ = self.shot(&dir.join("radial.png"));
        check(r, hits == 4 && gap == 0, &format!("radial symmetry: 4 axes, one dab gives 4 ({hits} found)"));
        self.actions.push(Action::SymCenter);
        self.test_frame();
        let target = [c[0] - 100.0, c[1] + 60.0];
        click(self, target);
        let moved = self.canvas.aids.sym_center.is_some_and(|m| (m[0] - target[0]).abs() < 1.0 && (m[1] - target[1]).abs() < 1.0) && !self.sym_pick;
        self.sym_axes = 16;
        self.sym_x = true;
        self.pointer_down(self.pen([target[0] + 80.0, target[1]], 1.0));
        self.pointer_up(self.pen([target[0] + 80.0, target[1]], 1.0));
        self.test_frame();
        let n = self.canvas.undo.len();
        check(r, moved && n > 0, "radial symmetry: the centre moves with a click, 16 axes with mirror paint");
        self.sym_radial = false;
        self.sym_x = false;
        self.sym_axes = 6;
        self.canvas.aids.sym_center = None;
        self.brush = keep;
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
    }

    /// Selection changes are undo steps of their own, kept small; quick mask strokes undo
    /// after quick mask too.
    fn selection_history(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let doc = self.doc_size();
        let c = [doc[0] * 0.5, doc[1] * 0.5];
        let at = |app: &App, x: f32, y: f32| app.canvas.sel.as_ref().map_or(0, |s| s.mask[(y as u32 * app.canvas.w + x as u32) as usize]);
        let undo = |app: &mut App| {
            app.actions.push(Action::Undo);
            app.test_frame();
        };
        let redo = |app: &mut App| {
            app.actions.push(Action::Redo);
            app.test_frame();
        };
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.apply_selection(crate::raster::rect_poly([c[0] - 50.0, c[1] - 40.0], [c[0] + 50.0, c[1] + 40.0]), crate::raster::SelMode::Replace);
        let kept = self.canvas.undo.last().map_or(0, |e| e.ops.iter().map(|o| match o {
            crate::canvas::Op::SelMask { bytes, .. } => bytes.len(),
            _ => usize::MAX,
        }).sum::<usize>());
        undo(self);
        let gone = self.canvas.sel.is_none();
        redo(self);
        let back = at(self, c[0], c[1]) == 255 && self.canvas.sel.as_ref().is_some_and(|s| !s.outlines.is_empty());
        check(r, gone && back && kept <= 101 * 81, &format!("a new selection undoes and redoes, the step keeps only its rectangle ({kept} bytes)"));
        self.actions.push(Action::Deselect);
        self.test_frame();
        let label = self.canvas.undo.last().map(|e| e.label);
        undo(self);
        check(r, label == Some("Deselect") && at(self, c[0], c[1]) == 255, "deselect is a step and undo brings the selection back");
        self.actions.push(Action::InvertSel);
        self.test_frame();
        let inverted = at(self, 5.0, 5.0) == 255 && at(self, c[0], c[1]) == 0;
        undo(self);
        check(r, inverted && at(self, 5.0, 5.0) == 0 && at(self, c[0], c[1]) == 255, "invert selection undoes");

        // Quick mask: paint, leave, then undo still takes the stroke back.
        self.actions.push(Action::Deselect);
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let keep = self.brush.clone();
        self.brush.smudge = false;
        self.brush.size = 40.0;
        self.brush.opacity = 1.0;
        self.brush.flow = 1.0;
        self.set_color([0.0, 0.0, 0.0]);
        self.tool = Tool::Brush;
        self.actions.push(Action::QuickMask);
        self.test_frame();
        let y = c[1] + 200.0;
        self.test_stroke(y, c[0] - 200.0, c[0] + 200.0, 0.0);
        self.actions.push(Action::QuickMask);
        self.test_frame();
        let painted = at(self, c[0], y);
        undo(self);
        let undone = self.canvas.sel.is_none();
        redo(self);
        check(r, painted < 40 && undone && at(self, c[0], y) == painted && self.canvas.sel.as_ref().is_some_and(|s| !s.outlines.is_empty()), "after quick mask, undo takes the painted selection back and redo returns it");
        self.brush = keep;
        self.actions.push(Action::Deselect);
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
    }

    /// View, Second view: two panes on one composite, each with its own zoom; the pane
    /// under the pointer takes the tools.
    fn second_view(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tool = Tool::Hand;
        let full0 = self.canvas_all.get();
        self.actions.push(Action::SplitView);
        let frame = self.test_frame();
        let (a, all) = (self.canvas_rect.get(), self.canvas_all.get());
        let other = self.split_other().map(|o| o.1);
        let ppp = self.ppp();
        let px = |app: &App, t: &Tex, p: egui::Pos2| app.gpu.read_rgba(&t.texture, (p.x * ppp) as u32, (p.y * ppp) as u32, 1, 1);
        let (pa, po) = (px(self, &frame, a.center()), other.map(|o| px(self, &frame, o.center())).unwrap_or_default());
        let shows = |c: &[u8]| c.len() == 4 && c[..3].iter().map(|&v| v as u32).sum::<u32>() > 60;
        check(
            r,
            self.split.is_some() && all == full0 && (a.width() * 2.0 - all.width()).abs() < 4.0 && shows(&pa) && shows(&po),
            &format!("second view: two panes side by side, both show the picture ({pa:?} / {po:?})"),
        );
        let _ = self.shot(&dir.join("second-view.png"));
        let other_zoom = self.split.as_ref().map_or(0.0, |s| s.view.zoom);
        let z0 = self.view.zoom;
        self.actions.push(Action::ZoomIn);
        self.test_frame();
        self.finish_view_anim();
        let own = self.view.zoom > z0 * 1.01 && self.split.as_ref().is_some_and(|s| s.view.zoom == other_zoom);
        check(r, own, &format!("second view: zoom changes only the active pane ({z0} -> {}, other {other_zoom} -> {:?}, left {:?})", self.view.zoom, self.split.as_ref().map(|s| s.view.zoom), self.split.as_ref().map(|s| s.left)));
        let o = other.unwrap_or(a).center();
        let p = Pointer { pos: [o.x * ppp, o.y * ppp], pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(winit::event::MouseButton::Left) };
        self.pointer_down(p);
        self.pointer_up(p);
        self.test_frame();
        let moved = self.split.as_ref().is_some_and(|s| !s.left) && (self.view.zoom - other_zoom).abs() < 1e-6 && self.canvas_rect.get().center().x > all.center().x;
        check(r, moved, "second view: a press in the other pane makes it the active one with its own view");
        self.actions.push(Action::SplitView);
        self.test_frame();
        check(r, self.split.is_none() && self.canvas_rect.get() == self.canvas_all.get(), "second view: again gives one view");
        self.tool = Tool::Brush;
        self.actions.push(Action::Fit);
        self.test_frame();
    }

    /// Drawing assistants (strokes follow them, undo, moving, saving) and tile mode.
    fn assistants_and_tiles(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::assist::Kind;
        let doc = self.doc_size();
        let c = [doc[0] * 0.5, doc[1] * 0.5];
        let (persp0, snap0) = (self.canvas.aids.persp, self.persp_snap);
        self.canvas.aids.persp = 0;
        self.persp_snap = true;
        self.actions.push(Action::ClearAssists);
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let keep = self.brush.clone();
        self.brush.smudge = false;
        self.brush.size = 10.0;
        self.brush.opacity = 1.0;
        self.brush.flow = 1.0;
        self.set_color([0.0, 0.0, 0.0]);
        self.tool = Tool::Brush;
        let a = |app: &mut App, x: f32, y: f32| app.layer_px(x as i32, y as i32)[3];
        check(r, self.assist_begin(c).is_none() && self.guides_chunk().is_empty(), "assistants: none set costs nothing and adds nothing to the file");

        // Ruler: a wavy stroke below it lands on its line.
        self.actions.push(Action::AddAssist(Kind::Ruler));
        self.test_frame();
        let y = c[1] - 250.0;
        self.canvas.assists[0].p = [[c[0] - 300.0, y], [c[0] + 300.0, y], [0.0; 2], [0.0; 2]];
        self.test_stroke(y + 40.0, c[0] - 200.0, c[0] + 200.0, 20.0);
        let (on, off) = (a(self, c[0], y), a(self, c[0], y + 40.0).max(a(self, c[0] + 60.0, y + 50.0)));
        check(r, on > 200 && off == 0, &format!("ruler: the stroke follows the line ({on} on it, {off} where the pen was)"));
        let steps = self.canvas.undo.len();
        for _ in 0..2 {
            self.actions.push(Action::Undo);
        }
        self.test_frame();
        let gone = self.canvas.assists.is_empty();
        for _ in 0..2 {
            self.actions.push(Action::Redo);
        }
        self.test_frame();
        check(r, gone && self.canvas.assists.len() == 1 && self.canvas.undo.len() == steps, "assistants: adding one is an undo step");
        // Its end handle, dragged.
        let ppp = self.ppp();
        let _ = ppp;
        let ptr = |app: &App, d: [f32; 2]| Pointer { pos: app.view.doc_to_screen(d, doc), pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(winit::event::MouseButton::Left) };
        let from = self.canvas.assists[0].p[1];
        let to = [from[0] + 40.0, from[1] - 30.0];
        self.pointer_down(ptr(self, from));
        self.pointer_move(ptr(self, to));
        self.pointer_up(ptr(self, to));
        self.test_frame();
        let moved = self.canvas.assists[0].p[1];
        check(
            r,
            (moved[0] - to[0]).abs() < 1.0 && (moved[1] - to[1]).abs() < 1.0 && self.canvas.undo.last().map(|e| e.label) == Some("Move assistant") && a(self, to[0], to[1]) == 0,
            "assistants: a handle drags without painting, as one undo step",
        );

        // Ellipse: a straight stroke inside it is pulled onto the curve.
        self.actions.push(Action::ClearAssists);
        self.actions.push(Action::AddAssist(Kind::Ellipse));
        self.test_frame();
        let e = [c[0], c[1] + 120.0];
        self.canvas.assists[0].p = [[e[0] - 200.0, e[1]], [e[0] + 200.0, e[1]], [e[0], e[1] - 120.0], [0.0; 2]];
        self.test_stroke(e[1] - 100.0, e[0] - 90.0, e[0] + 90.0, 0.0);
        let (on, off) = (a(self, e[0], e[1] - 120.0), a(self, e[0], e[1] - 100.0));
        check(r, on > 100 && off == 0, &format!("ellipse: the stroke follows the ellipse ({on} on it, {off} where the pen was)"));
        // Concentric: one through where the stroke starts, half the size here.
        self.canvas.assists[0].kind = Kind::Concentric;
        self.test_stroke(e[1] - 60.0, e[0] - 90.0, e[0] + 90.0, 0.0);
        let f = ((90.0f32 / 200.0).powi(2) + (60.0f32 / 120.0).powi(2)).sqrt();
        let yc = e[1] - 120.0 * f * (1.0 - (50.0 / (200.0 * f)).powi(2)).sqrt();
        let (on, off) = (a(self, e[0] + 50.0, yc), a(self, e[0] + 50.0, e[1] - 60.0));
        check(r, on > 100 && off == 0, &format!("concentric ellipses: the stroke follows the one through its start ({on} on it, {off} where the pen was)"));
        // Curve.
        self.actions.push(Action::ClearAssists);
        self.actions.push(Action::AddAssist(Kind::Curve));
        self.test_frame();
        let y2 = c[1] + 380.0;
        self.canvas.assists[0].p = [[c[0] - 200.0, y2], [c[0] - 60.0, y2 - 150.0], [c[0] + 60.0, y2 + 150.0], [c[0] + 200.0, y2]];
        self.test_stroke(y2, c[0] - 180.0, c[0] + 180.0, 0.0);
        let (on, off) = (a(self, c[0] - 98.2, y2 - 42.2), a(self, c[0] - 98.2, y2));
        check(r, on > 100 && off == 0, &format!("curve: the stroke follows the curve ({on} on it, {off} where the pen was)"));
        // Snapping off: the stroke goes where the pen goes.
        self.persp_snap = false;
        self.test_stroke(y2 + 60.0, c[0] - 100.0, c[0] + 100.0, 0.0);
        self.persp_snap = true;
        check(r, a(self, c[0], y2 + 60.0) > 200, "assistants: with snapping off strokes go where the pen goes");

        // Tile mode: a stroke over the right edge comes back in on the left, and the view
        // repeats the picture.
        self.actions.push(Action::ClearAssists);
        self.actions.push(Action::TileMode);
        self.actions.push(Action::Fit);
        self.set_color([1.0, 0.0, 0.0]);
        self.test_frame();
        self.finish_view_anim();
        let yt = c[1] + 20.0;
        self.test_stroke(yt, doc[0] - 40.0, doc[0] + 40.0, 0.0);
        let frame = self.test_frame();
        let s = self.view.doc_to_screen([doc[0] + 6.0, yt], doc);
        let px = self.gpu.read_rgba(&frame.texture, s[0] as u32, s[1] as u32, 1, 1);
        let red = px.len() == 4 && px[1] < 90 && px[0].max(px[2]) > 150;
        check(
            r,
            self.canvas.wrap && a(self, 6.0, yt) > 150 && a(self, doc[0] - 6.0, yt) > 150 && red,
            &format!("tile mode: the stroke wraps over the edge and the view repeats the picture ({} {} {px:?} at {s:?})", a(self, 6.0, yt), a(self, doc[0] - 6.0, yt)),
        );
        let _ = self.shot(&dir.join("tile-mode.png"));

        // Saved with the document.
        self.actions.push(Action::AddAssist(Kind::Curve));
        self.actions.push(Action::AddAssist(Kind::Concentric));
        self.actions.push(Action::AddAssist(Kind::Parallel));
        self.test_frame();
        let _ = self.shot(&dir.join("assistants.png"));
        let ext = self.guides_chunk();
        let path = dir.join("assistants.fude");
        let doc_data = self.collect_doc();
        let saved = crate::io::save_fude_ext(&path, &doc_data, &ext);
        drop(doc_data);
        let back = crate::io::load_fude_ext(&path).map(|(_, x)| x).unwrap_or_default();
        let list = self.canvas.assists.clone();
        self.canvas.assists.clear();
        self.canvas.wrap = false;
        self.load_guides_chunk(&back);
        check(r, saved.is_ok() && back == ext && self.canvas.assists == list && self.canvas.wrap, "assistants and tile mode are saved in the .fude file");

        self.actions.push(Action::TileMode);
        self.actions.push(Action::ClearAssists);
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        self.brush = keep;
        self.canvas.aids.persp = persp0;
        self.persp_snap = snap0;
    }
}

