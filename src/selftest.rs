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
        check(&mut r, self.layer_px(1025, 1300)[3] == 0 && self.layer_px(1075, 1300)[3] == 255 && self.canvas.undo.last().map(|e| e.label) == Some("Cut"), "Ctrl+X cuts only the selection");
        self.actions.push(Action::Undo);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(&mut r, self.canvas.layers.len() == n, "undo removes the pasted layer");

        // Gradient: black to white across the canvas on a new layer.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.set_color([0.0, 0.0, 0.0]);
        self.bg = [1.0, 1.0, 1.0];
        self.grad_radial = false;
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
        self.grad_radial = true;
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
        self.grad_radial = false;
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
                        a.rgba == b.rgba && a.name == b.name && a.blend == b.blend && a.clip == b.clip && a.group == b.group && a.parent == b.parent && a.opacity == b.opacity
                    })
                    && doc.layers.iter().any(|l| l.clip)
                    && doc.layers.iter().filter(|l| l.group).count() == 2;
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
