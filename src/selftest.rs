//! `fude --selftest <dir>`: drives the real app without a mouse or pen. Draws strokes with
//! synthetic pen samples, exercises layers, selection, fill, filters, undo, save/load and
//! export, renders the whole window offscreen and writes screenshots and a report.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Pointer, Src, Tool};
use crate::gpu::Tex;

const W: u32 = 1600;
const H: u32 = 1000;

impl App {
    /// One full UI + canvas frame, rendered offscreen.
    fn test_frame(&mut self) -> Tex {
        self.tick();
        let mut events = self.process_pen();
        events.append(&mut self.test_events);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(W as f32, H as f32))),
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
        let t = Tex::new(
            &self.gpu.device,
            "offscreen",
            W,
            H,
            self.gpu.config.format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        self.draw_frame(&t.view, [W, H], full);
        t
    }

    fn shot(&mut self, path: &Path) -> Result<(), String> {
        // Two frames so thumbnails and layout settle.
        self.test_frame();
        let t = self.test_frame();
        let mut px = self.gpu.read_rgba(&t.texture, 0, 0, W, H);
        if matches!(self.gpu.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
        }
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        image::save_buffer(path, &px, W, H, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())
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

    /// Lets a view animation run at ~120 Hz. Returns the number of steps and the time taken.
    fn run_view_anim(&mut self) -> (usize, f32) {
        let t0 = Instant::now();
        let mut n = 0;
        while self.goal.is_some() && n < 500 {
            std::thread::sleep(std::time::Duration::from_millis(8));
            self.tick();
            n += 1;
        }
        (n, t0.elapsed().as_secs_f32() * 1000.0)
    }

    fn comp_px(&mut self, x: i32, y: i32) -> [u8; 4] {
        let c = self.canvas.pick(&mut self.gpu, x, y, true).unwrap_or([0.0; 4]);
        [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8]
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
        self.recent_files.clear();

        self.test_frame();
        check(&mut r, self.home && self.canvas.w == 16, "starts on the start screen with only a 16 x 16 placeholder canvas");
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        check(&mut r, !self.home, "new canvas leaves the start screen");
        self.test_frame();
        self.fit_view();

        // Strokes with every brush preset, one per row.
        let presets = self.brushes.len();
        let mut times = Vec::new();
        let colors = [[0.1, 0.1, 0.12], [0.75, 0.2, 0.15], [0.15, 0.35, 0.7], [0.2, 0.55, 0.35], [0.8, 0.6, 0.15], [0.45, 0.25, 0.6]];
        for i in 0..presets {
            self.brush_idx = i;
            self.brush = self.brushes[i].clone();
            self.set_color(colors[i % colors.len()]);
            self.tool = Tool::Brush;
            let y = 110.0 + i as f32 * 105.0;
            times.push(self.test_stroke(y, 120.0, 1500.0, 30.0));
        }
        let avg = times.iter().sum::<f32>() / times.len() as f32;
        let _ = writeln!(r, "stroke incl. {} frames each: avg {avg:.1} ms", 140 / 12);
        // Middle of the second stroke: x = 810, the wave is at its low point there.
        let ink = self.comp_px(810, 215 - 30);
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
        let ev = |phase, x: f32, y: f32| crate::pen::PenEvent { phase, x, y, pressure: 0.6, tilt: [0.0, 0.0], barrel: false, eraser: false };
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
        check(&mut r, (self.view.rot.to_degrees() - 15.0).abs() < 0.01, &format!("Ctrl+] rotates the view by 15° ({:.2}°)", self.view.rot.to_degrees()));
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
        let n = self.brushes.len() as f32;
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

        // Screenshots
        self.tool = Tool::Brush;
        self.say("Self test");
        let shot = dir.join("window.png");
        match self.shot(&shot) {
            Ok(()) => check(&mut r, true, &format!("screenshot {}", shot.display())),
            Err(e) => check(&mut r, false, &format!("screenshot: {e}")),
        }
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
                    && doc.layers.iter().zip(&original.layers).all(|(a, b)| a.rgba == b.rgba && a.name == b.name && a.blend == b.blend);
                let kb = std::fs::metadata(&fude).map(|m| m.len() / 1024).unwrap_or(0);
                check(&mut r, same, &format!("save + load round trip is lossless ({} layers, {kb} KB)", doc.layers.len()));
            }
            Err(e) => check(&mut r, false, &format!("load: {e}")),
        }
        check(&mut r, !self.is_dirty(), "document clean after save");

        // Exports
        for (ext, a) in [("png", "png"), ("psd", "psd"), ("jpg", "jpg")] {
            let p = dir.join(format!("export.{ext}"));
            let _ = std::fs::remove_file(&p);
            let merged = self.canvas.read_composite(&mut self.gpu);
            let res = match a {
                "png" => crate::io::export_png(&p, merged, self.canvas.w, self.canvas.h),
                "jpg" => crate::io::export_jpeg(&p, merged, self.canvas.w, self.canvas.h),
                _ => {
                    let doc = self.collect_doc();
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

        let _ = writeln!(r, "\n{} checks failed", fails);
        let _ = std::fs::write(dir.join("report.txt"), &r);
        r
    }
}
