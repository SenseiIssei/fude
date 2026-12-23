//! `fude --demo <dir>`, only in builds with `--features demo`: paints the picture and records
//! the stroke animation shown in the README. Every stroke goes through the same path a pen
//! does (pressure, tilt, stabiliser, brush engine), only the points come from code.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use super::{H, W};
use crate::app::{Action, App, Tool};
use crate::gpu::Tex;

const PAPER: [f32; 3] = [0.96, 0.93, 0.86];
const RED: [f32; 3] = [0.89, 0.27, 0.21];
const DARK_RED: [f32; 3] = [0.72, 0.16, 0.15];
const BLUE: [f32; 3] = [0.18, 0.34, 0.64];
const NAVY: [f32; 3] = [0.09, 0.13, 0.28];
const PINK: [f32; 3] = [0.97, 0.70, 0.64];

/// Half-size GIF of the window. Only the part that changed goes into each frame.
struct Rec {
    enc: gif::Encoder<BufWriter<File>>,
    prev: Vec<u8>,
    pending: Option<gif::Frame<'static>>,
    frames: usize,
}

const GW: u32 = W / 2;
const GH: u32 = H / 2;
/// Centiseconds per recorded frame.
const STEP: u16 = 4;

impl Rec {
    fn new(path: &Path) -> Result<Self, String> {
        let f = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
        let mut enc = gif::Encoder::new(f, GW as u16, GH as u16, &[]).map_err(|e| e.to_string())?;
        enc.set_repeat(gif::Repeat::Infinite).map_err(|e| e.to_string())?;
        Ok(Self { enc, prev: Vec::new(), pending: None, frames: 0 })
    }

    fn add(&mut self, app: &App, t: &Tex) {
        let px = app.gpu.read_rgba(&t.texture, 0, 0, W, H);
        let bgra = matches!(app.gpu.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        // 2 x 2 box filter down to half size.
        let mut small = vec![255u8; (GW * GH * 4) as usize];
        for y in 0..GH as usize {
            for x in 0..GW as usize {
                for c in 0..3 {
                    let src = if bgra { 2 - c } else { c };
                    let at = |dx: usize, dy: usize| px[((2 * y + dy) * W as usize + 2 * x + dx) * 4 + src] as u32;
                    small[(y * GW as usize + x) * 4 + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
                }
            }
        }
        // Bounding box of what changed since the last frame.
        let (mut x0, mut y0, mut x1, mut y1) = (0usize, 0usize, GW as usize, GH as usize);
        if !self.prev.is_empty() {
            (x0, y0, x1, y1) = (usize::MAX, usize::MAX, 0, 0);
            for y in 0..GH as usize {
                for x in 0..GW as usize {
                    let i = (y * GW as usize + x) * 4;
                    if small[i..i + 3] != self.prev[i..i + 3] {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                    }
                }
            }
            if x1 == 0 {
                // Nothing moved: the frame before simply stays up longer.
                if let Some(p) = self.pending.as_mut() {
                    p.delay += STEP;
                }
                return;
            }
        }
        let mut sub = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            sub.extend_from_slice(&small[(y * GW as usize + x0) * 4..(y * GW as usize + x1) * 4]);
        }
        let mut frame = gif::Frame::from_rgba_speed((x1 - x0) as u16, (y1 - y0) as u16, &mut sub, 10);
        frame.left = x0 as u16;
        frame.top = y0 as u16;
        frame.delay = STEP;
        frame.dispose = gif::DisposalMethod::Keep;
        self.flush();
        self.pending = Some(frame);
        self.prev = small;
    }

    fn flush(&mut self) {
        if let Some(f) = self.pending.take() {
            let _ = self.enc.write_frame(&f);
            self.frames += 1;
        }
    }

    /// The last frame stays up for `hold` centiseconds before the loop starts again.
    fn finish(mut self, hold: u16) -> usize {
        if let Some(p) = self.pending.as_mut() {
            p.delay = hold;
        }
        self.flush();
        self.frames
    }
}

impl App {
    /// One stroke of `n` pen samples along `path`, pressure from `pr`, both over t in 0..1.
    /// With a recorder, a frame is taken every `every` samples.
    fn demo_stroke(&mut self, n: usize, path: impl Fn(f32) -> [f32; 2], pr: impl Fn(f32) -> f32, mut rec: Option<&mut Rec>, every: usize) {
        self.pointer_down(self.pen(path(0.0), pr(0.0).max(0.02)));
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let p = self.pen(path(t), pr(t).max(0.02));
            self.pointer_move(p);
            if i % every == 0 {
                let f = self.test_frame();
                if let Some(r) = rec.as_deref_mut() {
                    r.add(self, &f);
                }
            }
        }
        self.pointer_up(self.pen(path(1.0), 0.01));
        let f = self.test_frame();
        if let Some(r) = rec {
            r.add(self, &f);
        }
    }

    fn demo_layer(&mut self, name: &str) {
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let i = self.canvas.active;
        self.canvas.layers[i].name = name.into();
    }

    fn demo_fill(&mut self, poly: Vec<[f32; 2]>, color: [f32; 3]) {
        self.apply_selection(poly, crate::raster::SelMode::Replace);
        self.set_color(color);
        self.actions.push(Action::FillFg);
        self.actions.push(Action::Deselect);
        self.test_frame();
    }

    fn demo_brush(&mut self, idx: usize, size: f32, color: [f32; 3]) {
        self.brush_idx = idx;
        self.brush = self.brushes[idx].clone();
        self.brush.size = size;
        self.set_color(color);
        self.tool = Tool::Brush;
    }

    pub fn demo(&mut self, dir: &Path) -> String {
        let _ = std::fs::create_dir_all(dir);
        self.dialog = crate::app::Dialog::None;
        self.persist = false;
        self.display.plain();
        self.recent_files.clear();
        // The README picture is the dark theme, whatever Windows uses.
        crate::theme::set_light(&self.ctx, false);
        // At 100 %, whatever the monitor it runs on is set to.
        self.ui_scale = 1.0;
        self.brushes = crate::brush::presets();
        self.keymap = crate::keys::Keymap::new(&crate::settings::Settings::default());
        self.test_frame();
        self.new_document(1800, 1100, Some(PAPER));
        self.test_frame();
        self.fit_view();
        self.run_view_anim();
        self.test_frame();

        // Evening sky: pink at the horizon, fading out upwards.
        self.demo_layer("Sky");
        self.set_color(PINK);
        self.grad_radial = false;
        self.grad_clear = true;
        self.grad_opacity = 0.9;
        self.tool = Tool::Gradient;
        self.pointer_down(self.pen([900.0, 820.0], 1.0));
        for i in 1..=6 {
            let p = self.pen([900.0, 820.0 - i as f32 * 130.0], 1.0);
            self.pointer_move(p);
        }
        self.pointer_up(self.pen([900.0, 40.0], 1.0));
        self.test_frame();

        // Sun with a chalky print texture inside it.
        self.demo_layer("Sun");
        self.demo_fill(crate::raster::ellipse_poly([1070.0, 150.0], [1530.0, 610.0]), RED);
        let i = self.canvas.active;
        self.canvas.layers[i].lock_alpha = true;
        self.demo_brush(8, 110.0, DARK_RED);
        self.brush.opacity = 0.35;
        for (y, x0, x1, wob) in [(205.0, 1180.0, 1460.0, 6.0), (300.0, 1060.0, 1540.0, -9.0), (420.0, 1120.0, 1560.0, 12.0), (530.0, 1080.0, 1420.0, -7.0)] {
            self.demo_stroke(60, |t| [x0 + (x1 - x0) * t, y + (t * 4.0).sin() * wob], |t| 0.3 + 0.5 * (t * 3.14).sin(), None, 1000);
        }

        // Mountain and its snow.
        self.demo_layer("Mountain");
        self.demo_fill(
            vec![[40.0, 900.0], [420.0, 640.0], [700.0, 420.0], [810.0, 330.0], [870.0, 318.0], [940.0, 322.0], [1010.0, 338.0], [1180.0, 470.0], [1460.0, 680.0], [1780.0, 900.0]],
            BLUE,
        );
        self.demo_fill(
            vec![
                [810.0, 330.0], [870.0, 318.0], [940.0, 322.0], [1010.0, 338.0], [1090.0, 400.0], [1050.0, 392.0], [1015.0, 440.0], [975.0, 398.0],
                [930.0, 462.0], [885.0, 402.0], [842.0, 448.0], [805.0, 398.0], [742.0, 428.0],
            ],
            PAPER,
        );
        let i = self.canvas.active;
        self.canvas.layers[i].lock_alpha = true;
        // Shade on the right flank, soft and broad.
        self.demo_brush(4, 300.0, NAVY);
        self.brush.opacity = 0.55;
        for (a, b) in [([1010.0, 380.0], [1560.0, 930.0]), ([1150.0, 420.0], [1800.0, 930.0])] {
            self.demo_stroke(60, |t| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], |t| 0.5 + 0.4 * t, None, 1000);
        }

        // A band of cloud across the mountain.
        self.demo_layer("Clouds");
        self.demo_brush(9, 80.0, PAPER);
        for (y, x0, x1) in [(560.0, 250.0, 1250.0), (610.0, 600.0, 1600.0), (650.0, 150.0, 900.0)] {
            self.demo_stroke(80, |t| [x0 + (x1 - x0) * t, y + (t * 5.0).sin() * 10.0], |t| 0.5 + 0.4 * (t * 3.14).sin(), None, 1000);
        }

        // The sea.
        self.demo_layer("Sea");
        self.demo_fill(crate::raster::rect_poly([0.0, 860.0], [1800.0, 1100.0]), NAVY);

        // Waves and birds are drawn on camera.
        let mut rec = match Rec::new(&dir.join("stroke.gif")) {
            Ok(r) => r,
            Err(e) => return format!("gif: {e}"),
        };
        let first = self.test_frame();
        rec.add(self, &first);
        self.demo_layer("Waves");
        self.demo_brush(1, 14.0, PAPER);
        for (y, x0, len) in [(920.0, 80.0, 620.0), (975.0, 560.0, 700.0), (1035.0, 160.0, 760.0), (930.0, 1100.0, 600.0), (1040.0, 1020.0, 700.0)] {
            self.demo_stroke(
                90,
                |t| [x0 + len * t, y - (t * std::f32::consts::TAU * 1.5).sin() * 16.0 - (t * 3.14).sin() * 10.0],
                |t| (t * std::f32::consts::PI).sin().powf(0.6),
                Some(&mut rec),
                6,
            );
        }
        self.demo_layer("Birds");
        self.demo_brush(2, 6.0, NAVY);
        for (x, y, s) in [(420.0, 230.0, 1.0), (500.0, 280.0, 0.8), (360.0, 300.0, 0.7)] {
            self.demo_stroke(
                40,
                |t| {
                    if t < 0.5 {
                        let u = t * 2.0;
                        [x - 34.0 * s * (1.0 - u), y - 14.0 * s * (1.0 - u) + (u * 3.14).sin() * -6.0 * s]
                    } else {
                        let u = (t - 0.5) * 2.0;
                        [x + 36.0 * s * u, y - 16.0 * s * u + (u * 3.14).sin() * -6.0 * s]
                    }
                },
                |t| 0.25 + 0.7 * (1.0 - (2.0 * t - 1.0).abs()),
                Some(&mut rec),
                5,
            );
        }
        let frames = rec.finish(250);

        let shot = self.shot(&dir.join("screenshot.png"));
        let px = self.canvas.read_composite(&mut self.gpu);
        let painting = image::save_buffer(dir.join("painting.png"), &px, self.canvas.w, self.canvas.h, image::ExtendedColorType::Rgba8);
        let news = self.demo_news(dir);
        format!(
            "stroke.gif: {frames} frames\nscreenshot.png: {}\npainting.png: {}\nscreenshot-news.png: {news}",
            shot.err().unwrap_or_else(|| "ok".into()),
            painting.err().map(|e| e.to_string()).unwrap_or_else(|| "ok".into())
        )
    }

    /// The same picture with what came after: a glow on the sun as a layer style, a boat that
    /// sails over three frames with its onion skin, the timeline and the style window open.
    fn demo_news(&mut self, dir: &Path) -> String {
        let find = |app: &App, name: &str| app.canvas.layers.iter().position(|l| l.name == name);
        // The boat goes on top of the waves.
        if let Some(i) = find(self, "Waves") {
            self.canvas.active = i;
        }
        self.demo_layer("Boat");
        let boat = |x: f32| {
            let hull = vec![[x - 70.0, 945.0], [x + 70.0, 945.0], [x + 48.0, 975.0], [x - 50.0, 975.0]];
            let sail = vec![[x - 4.0, 860.0], [x - 4.0, 938.0], [x - 58.0, 938.0]];
            let jib = vec![[x + 4.0, 875.0], [x + 4.0, 938.0], [x + 44.0, 938.0]];
            (hull, sail, jib)
        };
        let draw = |app: &mut App, x: f32| {
            let (hull, sail, jib) = boat(x);
            app.demo_fill(hull, DARK_RED);
            app.demo_fill(sail, PAPER);
            app.demo_fill(jib, PAPER);
        };
        draw(self, 1260.0);
        self.time(crate::timeline::Act::Cmd(crate::anim::Cmd::Animate));
        for x in [1330.0, 1400.0] {
            self.time(crate::timeline::Act::Cmd(crate::anim::Cmd::New));
            draw(self, x);
        }
        self.time(crate::timeline::Act::Onion);
        if !self.timeline.open {
            self.time(crate::timeline::Act::Show);
        }
        self.test_frame();
        // A warm glow round the sun, and its style window open.
        if let Some(i) = find(self, "Sun") {
            self.canvas.active = i;
        }
        let mut set = crate::style::Style::default();
        let g = &mut set.fx[crate::style::GLOW];
        (g.on, g.color, g.opacity, g.size, g.spread) = (true, [1.0, 0.80, 0.48], 0.9, 120.0, 0.15);
        self.canvas.apply_style(Some(set), "Layer style");
        self.fit_view();
        self.run_view_anim();
        // Windows fade in: let the clock run before each picture.
        let settle = |app: &mut App| {
            for _ in 0..25 {
                app.test_frame();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            app.status.clear();
            app.test_frame();
        };
        self.actions.push(Action::StyleDialog);
        settle(self);
        let shot = self.shot(&dir.join("screenshot-news.png"));
        shot.err().unwrap_or_else(|| "ok".into())
    }
}
