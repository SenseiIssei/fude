//! Self test part 9: the brush engine. How long a dab takes, what each sensor does to a
//! stroke, the tips and edges of brush dynamics, presets and their files.

use std::path::Path;
use std::time::Instant;

use std::fmt::Write as _;

use crate::app::{Action, App, Tool};
use crate::brush::{Brush, Sample, StrokeEngine, TIP_HAIRS};
use crate::gpu::StampInstance;
use crate::sensors::{Dynamics, Link, Param, Sensor};

/// FNV over bytes, to compare what two builds paint.
fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, v| (h ^ *v as u64).wrapping_mul(0x0100_0000_01b3))
}

/// A wavy line with swelling pressure, `n` samples long.
fn wave(n: usize) -> impl Iterator<Item = Sample> {
    (0..=n).map(move |k| {
        let t = k as f32 / n as f32;
        let p = (t * 20.0).sin() * 0.5 + 0.5;
        Sample { x: 60.0 + t * 880.0, y: 300.0 + (t * 25.0).sin() * 200.0, pressure: p.max(0.02), tilt: [20.0, -10.0], ..Default::default() }
    })
}

/// All dabs of one stroke along `wave`.
fn run(b: &Brush, out: &mut Vec<StampInstance>) {
    out.clear();
    let mut e = StrokeEngine::default();
    for (k, s) in wave(600).enumerate() {
        if k == 0 { e.begin(s, b, out) } else { e.add(s, b, out) }
        e.second_dabs().clear();
    }
    e.end(b, out);
}

impl App {
    pub(super) fn brush_engine(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.dab_times(r, check);
        let old = (self.brush.clone(), self.brush_idx, self.eraser.clone(), self.eraser_idx, self.tool, self.color, self.bg);
        self.sensors_painted(r, check);
        self.tips_and_edges(r, check);
        self.airbrush_and_average(r, check);
        self.brush_files(dir, r, check);
        self.brush_sheet(dir, r, check);
        self.brush_panes(dir, r, check);
        (self.brush, self.brush_idx, self.eraser, self.eraser_idx, self.tool, self.color, self.bg) = old;
    }

    /// A stroke through `line` on an empty layer; returns the layer's pixels, 1000 by 600.
    fn engine_line(&mut self, b: &Brush, line: impl Iterator<Item = Sample>) -> Vec<u8> {
        self.fresh(1000, 600);
        self.engine_draw(b, line);
        self.canvas.read_layer(&self.gpu, self.canvas.active)
    }

    /// Every sensor on the size, and every setting on one sensor, measured in pixels at the
    /// start and at the end of a stroke.
    fn sensors_painted(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tool = Tool::Brush;
        (self.color, self.bg) = ([0.9, 0.1, 0.1], [0.1, 0.2, 0.9]);
        // The pen goes right; what the sensor sees grows from nothing to all of it.
        let line = |s: Sensor| {
            (0..=180).map(move |k| {
                let t = k as f32 / 180.0;
                let mut q = Sample { x: 50.0 + 900.0 * t, y: 300.0, pressure: 1.0, time: t as f64, ..Default::default() };
                match s {
                    Sensor::Pressure => q.pressure = t,
                    Sensor::Tilt => q.tilt = [t * 90.0, 0.0],
                    Sensor::TiltDir => {
                        let (s, c) = (std::f32::consts::TAU * t * 0.98).sin_cos();
                        q.tilt = [40.0 * c, 40.0 * s];
                    }
                    Sensor::Rotation => q.twist = t * 355.0,
                    // Constantly faster: the way grows with the square of the time.
                    Sensor::Speed => q.time = (t as f64).sqrt(),
                    _ => {}
                }
                q
            })
        };
        let height = |px: &[u8], x: usize| (0..600).filter(|y| px[(y * 1000 + x) * 4 + 3] > 100).count();
        let plain = Brush { size: 60.0, hardness: 1.0, size_pressure: 0.0, flow_pressure: 0.0, spacing: 0.03, smoothing: 0.0, ..Brush::base("Test") };
        let (mut said, mut ok) = (String::new(), true);
        for (s, _, name) in Sensor::ALL {
            if s.random() || s == Sensor::Direction {
                continue;
            }
            let span = match s {
                Sensor::Speed => 1800.0,
                Sensor::Distance => 900.0,
                // 900 px at 3% of a brush that gets larger: about as many dabs.
                Sensor::Fade => 1000.0,
                _ => 1.0,
            };
            let b = Brush { dy: Dynamics::links([Link::new(Param::Size, s, 0.9).over(span)]), ..plain.clone() };
            let px = self.engine_line(&b, line(s));
            let (a, m, z) = (height(&px, 120), height(&px, 500), height(&px, 880));
            let _ = write!(said, " {name} {a}/{m}/{z}");
            ok &= a < m && m < z && a < 30 && z > 40;
        }
        check(r, ok, &format!("sensors: the stroke gets wider with each of them, px at start/middle/end:{said}"));

        // Direction: the size follows where the stroke goes.
        let b = Brush { dy: Dynamics::links([Link::new(Param::Size, Sensor::Direction, 0.9).curve(&[[0.0, 1.0], [0.25, 0.0], [0.75, 0.0], [1.0, 1.0]])]), ..plain.clone() };
        let there = self.engine_line(&b, (0..=100).map(|k| Sample { x: 100.0 + 8.0 * k as f32, y: 300.0, pressure: 1.0, ..Default::default() }));
        let back = self.engine_line(&b, (0..=100).map(|k| Sample { x: 900.0 - 8.0 * k as f32, y: 300.0, pressure: 1.0, ..Default::default() }));
        let d = (height(&there, 500), height(&back, 500));
        check(r, d.0.abs_diff(d.1) > 30, &format!("sensors: a stroke to the right is {} px wide, one to the left {} px", d.0, d.1));

        // One setting after the other from none to all along the way.
        let at = |px: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&px[(y * 1000 + x) * 4..][..4]).unwrap_or_default();
        let one = |p: Param, k: f32| Dynamics::links([Link::new(p, Sensor::Distance, k).over(900.0)]);
        let go = || line(Sensor::Distance);
        let px = self.engine_line(&Brush { dy: one(Param::Opacity, 1.0), ..plain.clone() }, go());
        let v = [120, 500, 880].map(|x| at(&px, x, 300)[3]);
        check(r, v[0] < 60 && v[1].abs_diff(128) < 25 && v[2] > 215, &format!("opacity follows a sensor and does not build up over itself: {v:?}"));
        let px = self.engine_line(&Brush { flow: 0.05, dy: one(Param::Flow, 1.0), ..plain.clone() }, go());
        let v = [120, 500, 880].map(|x| at(&px, x, 300)[3]);
        check(r, v[0] < v[1] && v[1] < v[2] && v[0] < 80, &format!("flow follows a sensor: {v:?}"));
        let px = self.engine_line(&Brush { dy: one(Param::Roundness, 0.9), ..plain.clone() }, go());
        let v = [120, 500, 880].map(|x| height(&px, x));
        check(r, v[0] < v[1] && v[1] < v[2] && v[0] < 25 && v[2] > 45, &format!("roundness follows a sensor: {v:?} px high"));
        let px = self.engine_line(&Brush { spacing: 0.5, dy: one(Param::Hardness, 1.0), ..plain.clone() }, go());
        let soft = |x: usize| (0..600).filter(|y| (20..235).contains(&at(&px, x, *y)[3])).count();
        let v = [120, 880].map(soft);
        check(r, v[0] > v[1] + 8, &format!("hardness follows a sensor: {v:?} px of soft edge"));
        // A flat tip lying along the stroke turns until it stands across it.
        let px = self.engine_line(&Brush { roundness: 0.1, dy: one(Param::Angle, 0.25), ..plain.clone() }, go());
        let v = [120, 500, 880].map(|x| height(&px, x));
        check(r, v[0] < v[1] && v[1] < v[2] && v[2] > 45, &format!("the angle follows a sensor: a flat tip is {v:?} px high"));
        let px = self.engine_line(&Brush { size: 10.0, scatter: 10.0, dy: one(Param::Scatter, 1.0), ..plain.clone() }, go());
        let reach = |a: usize, b: usize| (0..600).flat_map(|y| (a..b).map(move |x| (x, y))).filter(|(x, y)| at(&px, *x, *y)[3] > 100).map(|(_, y)| y.abs_diff(300)).max().unwrap_or(0);
        let v = [reach(60, 160), reach(800, 940)];
        check(r, v[0] < 40 && v[1] > 60, &format!("scatter follows a sensor: dabs up to {v:?} px off the line"));
        // Colours: towards the background colour, and around the wheel.
        let px = self.engine_line(&Brush { dy: one(Param::Mix, 1.0), ..plain.clone() }, go());
        let v = [at(&px, 70, 300), at(&px, 930, 300)];
        check(r, v[0][0] > 200 && v[0][2] < 60 && v[1][2] > 200 && v[1][0] < 60, &format!("the colour goes from the brush colour to the background colour: {v:?}"));
        let px = self.engine_line(&Brush { dy: one(Param::Hue, 1.0 / 3.0), ..plain.clone() }, go());
        let v = [at(&px, 70, 300), at(&px, 930, 300)];
        check(r, v[0][0] > 200 && v[0][1] < 60 && v[1][1] > 200 && v[1][0] < 60, &format!("the hue goes a third of the wheel on, from red to green: {v:?}"));
        let px = self.engine_line(&Brush { dy: one(Param::Brightness, -1.0), ..plain.clone() }, go());
        let v = [at(&px, 70, 300)[0], at(&px, 930, 300)[0]];
        check(r, v[0] > 200 && v[1] < 40, &format!("the brightness goes down with a negative amount: {v:?}"));

        // Chance per stroke: all of one stroke the same, strokes differ.
        let b = Brush { dy: Dynamics::links([Link::new(Param::Hue, Sensor::RandomStroke, 1.0)]), ..plain };
        let mut seen = Vec::new();
        let mut same = true;
        self.brush = b;
        for _ in 0..4 {
            // With the pen: the app's engine goes on with its random numbers.
            self.fresh(1000, 600);
            self.pressure_line([60.0, 300.0], [940.0, 300.0], 1.0);
            let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
            let v = [at(&px, 120, 300), at(&px, 880, 300)];
            same &= v[0].iter().zip(&v[1]).all(|(a, b)| a.abs_diff(*b) < 3);
            seen.push(v[0]);
        }
        let differ = seen.windows(2).filter(|w| w[0].iter().zip(&w[1]).any(|(a, b)| a.abs_diff(*b) > 12)).count();
        check(r, same && differ >= 2, &format!("random per stroke: one colour in a stroke, another in the next: {seen:?}"));
    }

    /// Flipped tips, hairs, noise and wet edges, and all of it inside a selection.
    fn tips_and_edges(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tool = Tool::Brush;
        (self.color, self.bg) = ([0.1, 0.1, 0.1], [1.0; 3]);
        let plain = Brush { size: 200.0, hardness: 1.0, size_pressure: 0.0, flow_pressure: 0.0, spacing: 0.05, smoothing: 0.0, ..Brush::base("Test") };
        let dot = || std::iter::once(Sample { x: 500.0, y: 300.0, pressure: 1.0, ..Default::default() });
        let across = || (0..=100).map(|k| Sample { x: 100.0 + 8.0 * k as f32, y: 300.0, pressure: 1.0, ..Default::default() });
        let a = |px: &[u8], x: usize, y: usize| px[(y * 1000 + x) * 4 + 3];

        // The spatter tip has no symmetry of its own.
        let spatter = Brush { tip: 3, ..plain.clone() };
        let px = self.engine_line(&spatter, dot());
        let mut off = Vec::new();
        for flip in [[true, false], [false, true], [true, true]] {
            let f = self.engine_line(&Brush { dy: Dynamics { flip, ..Default::default() }, ..spatter.clone() }, dot());
            let (mut mirrored, mut unlike) = (0u8, 0u32);
            for y in 200..400 {
                for x in 400..600 {
                    let (sx, sy) = (if flip[0] { 999 - x } else { x }, if flip[1] { 599 - y } else { y });
                    mirrored = mirrored.max(a(&f, x, y).abs_diff(a(&px, sx, sy)));
                    unlike += (a(&f, x, y).abs_diff(a(&px, x, y)) > 60) as u32;
                }
            }
            off.push((mirrored, unlike));
        }
        check(r, off.iter().all(|o| o.0 <= 3 && o.1 > 500), &format!("a flipped tip is its mirror image (sideways, upside down, both): difference to the mirrored one, pixels unlike the plain one {off:?}"));

        // Hairs leave separate streaks; pressed down there are more of them.
        let streaks = |px: &[u8]| (201..400).filter(|y| a(px, 500, *y) > 90 && a(px, 500, y - 1) <= 90).count();
        let cover = |px: &[u8]| (200..400).filter(|y| a(px, 500, *y) > 90).count();
        let hairs = |h: f32| Brush { tip: TIP_HAIRS, hardness: h, dy: Dynamics { hair: [0.3, 0.2], ..Default::default() }, ..plain.clone() };
        let (light, hard) = (self.engine_line(&hairs(0.5), across()), self.engine_line(&hairs(1.0), across()));
        let v = [streaks(&light), cover(&light), streaks(&hard), cover(&hard)];
        check(r, v[0] >= 4 && v[3] > v[1] + 20 && v[1] > 10, &format!("hairs: held high {} streaks over {} px, low {} streaks over {} px", v[0], v[1], v[2], v[3]));

        // Noise: a soft dab turns into specks, about as many as it was opaque.
        let soft = Brush { hardness: 0.0, ..plain.clone() };
        let (even, noisy) = (self.engine_line(&soft, dot()), self.engine_line(&Brush { dy: Dynamics { noise: 1.0, ..Default::default() }, ..soft.clone() }, dot()));
        let sum = |px: &[u8]| px.chunks_exact(4).map(|p| p[3] as u64).sum::<u64>() as f64;
        let between = |px: &[u8]| px.chunks_exact(4).filter(|p| (30..225).contains(&p[3])).count();
        let (share, v) = (sum(&noisy) / sum(&even), [between(&even), between(&noisy)]);
        check(r, (0.93..1.07).contains(&share) && v[1] * 20 < v[0], &format!("noise: specks instead of half tones ({} and {} px in between), the same amount of paint ({:.1} %)", v[0], v[1], share * 100.0));

        // Wet edges: the rim as strong as the paint, the middle lighter.
        let wet = Brush { size: 90.0, hardness: 0.9, dy: Dynamics { wet: 1.0, ..Default::default() }, ..plain.clone() };
        let px = self.engine_line(&wet, across());
        let rim = (240..290).map(|y| a(&px, 500, y)).max().unwrap_or(0);
        let mid = a(&px, 500, 300);
        check(r, rim > 190 && mid < 130 && mid > 50, &format!("wet edges: {rim} at the rim, {mid} in the middle"));
        let steps = self.canvas.undo.len();
        self.canvas.undo(&mut self.gpu);
        let empty = self.canvas.read_layer(&self.gpu, self.canvas.active).chunks_exact(4).all(|p| p[3] == 0);
        check(r, empty, &format!("undo takes the wet stroke away ({steps} steps)"));

        // Everything at once inside a selection.
        self.fresh(1000, 600);
        self.actions.push(Action::SelectAll);
        self.test_frame();
        self.tool = Tool::RectSel;
        self.pointer_down(self.pen([300.0, 250.0], 1.0));
        self.pointer_move(self.pen([700.0, 350.0], 1.0));
        self.pointer_up(self.pen([700.0, 350.0], 1.0));
        self.test_frame();
        let all = Brush {
            tip: TIP_HAIRS,
            hardness: 0.7,
            dual: crate::dual::Dual { on: true, tip: 2, size: 0.6, spacing: 0.2, ..Default::default() },
            dy: Dynamics { noise: 0.5, wet: 0.7, hair: [0.5, 0.4], ..Dynamics::links([Link::new(Param::Hue, Sensor::RandomDab, 0.5), Link::new(Param::Opacity, Sensor::Pressure, 0.5)]) },
            ..plain
        };
        self.engine_draw(&all, across());
        let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
        let (mut inside, mut outside) = (0, 0);
        for (i, p) in px.chunks_exact(4).enumerate().filter(|(_, p)| p[3] > 0) {
            let (x, y) = (i % 1000, i / 1000);
            if (299..=701).contains(&x) && (249..=351).contains(&y) { inside += (p[3] > 20) as usize } else { outside += 1 }
        }
        check(r, inside > 4000 && outside == 0, &format!("hairs, noise, wet edges, dual tip and colours together stay in the selection: {inside} px in it, {outside} outside"));
        self.actions.push(Action::Deselect);
        self.test_frame();
    }

    /// The airbrush builds up while the pen rests, others do not; the averaging stabiliser
    /// smooths a shaky line and arrives where the pen is.
    fn airbrush_and_average(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tool = Tool::Brush;
        let base = Brush { size: 80.0, hardness: 1.0, flow: 0.05, size_pressure: 0.0, flow_pressure: 0.0, smoothing: 0.0, ..Brush::base("Test") };
        let mut got = Vec::new();
        for air in [0.0, 40.0] {
            self.fresh(400, 300);
            self.brush = Brush { dy: Dynamics { air, ..Default::default() }, ..base.clone() };
            self.pointer_down(self.pen([200.0, 150.0], 1.0));
            for _ in 0..30 {
                self.brush_rest_by(1.0 / 60.0);
            }
            let rests = self.engine.rests(&self.brush);
            self.pointer_up(self.pen([200.0, 150.0], 1.0));
            self.test_frame();
            got.push((self.layer_px(200, 150)[3], rests));
        }
        // 1 - 0.95^21 of 255 is 168.
        check(r, got[0].0 < 30 && !got[0].1 && got[1].0.abs_diff(168) < 14 && got[1].1, &format!("airbrush: half a second at rest gives {} of 255, without it {} and no frames are asked for", got[1].0, got[0].0));

        let mut wobble = Vec::new();
        let keep = self.average;
        for average in [0, 24] {
            self.fresh(1000, 300);
            self.average = average;
            self.brush = Brush { size: 6.0, flow: 1.0, spacing: 0.1, ..base.clone() };
            let at = |k: i32| [100.0 + 4.0 * k as f32, 150.0 + if k % 2 == 0 { 12.0 } else { -12.0 }];
            self.pointer_down(self.pen(at(0), 1.0));
            for k in 1..=200 {
                self.pointer_move(self.pen(at(k), 1.0));
            }
            self.pointer_up(self.pen([900.0, 150.0], 1.0));
            self.test_frame();
            let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
            let rows: Vec<usize> = (0..300).filter(|y| (300..600).any(|x| px[(y * 1000 + x) * 4 + 3] > 100)).collect();
            let end = (0..1000).rev().find(|x| (0..300).any(|y| px[(y * 1000 + x) * 4 + 3] > 100)).unwrap_or(0);
            wobble.push((rows.len(), end));
        }
        self.average = keep;
        check(r, wobble[0].0 > 24 && wobble[1].0 < 13 && wobble[1].1 >= 895, &format!("averaging stabiliser: a line shaking over {} px becomes {} px high and still ends at the pen (x {})", wobble[0].0, wobble[1].0, wobble[1].1));
    }

    /// Krita's presets, brush files, the last brush, discarding changes, favourites.
    fn brush_files(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tool = Tool::Brush;
        let (nb, ne) = (self.brushes.len(), self.erasers.len());
        let f = dir.join("krita.bundle");
        let _ = std::fs::write(&f, crate::kpp::fixtures::bundle());
        let t0 = Instant::now();
        let n = self.import_brushes(&f);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let new = self.brushes.get(nb).cloned().unwrap_or_else(|| Brush::base("none"));
        let picture = |f: &str| !f.is_empty() && crate::brush::tips_dir().join(f).exists();
        let ok = n == 2 && self.erasers.len() == ne + 1 && new.tags == "Ink, Dry & rough" && picture(&new.dual.tip_file) && picture(&new.texture_file) && new.dual.on;
        let line = (0..=100).map(|k| Sample { x: 100.0 + 8.0 * k as f32, y: 300.0, pressure: 0.8, time: k as f64 * 0.01, ..Default::default() });
        let px = self.engine_line(&new, line);
        let ink = px.chunks_exact(4).filter(|p| p[3] > 20).count();
        check(r, ok && ink > 500, &format!("Krita bundle: {n} of 4 presets come in as brushes ({}: tags {}, {} links, texture, masked tip), one paints {ink} px, {ms:.1} ms; {}", new.name, new.tags, new.dy.links.len(), self.status_text()));

        // Out to a file of our own and back in: the same brush, its pictures under new names.
        let f = dir.join("mine.fudebrushes");
        let wrote = self.export_brushes(&[0, nb], &f);
        let n = self.import_brushes(&f);
        let back = self.brushes.last().cloned().unwrap_or_else(|| Brush::base("none"));
        let same = Brush { tip_file: new.tip_file.clone(), texture_file: new.texture_file.clone(), dual: new.dual.clone(), ..back.clone() } == new;
        check(r, wrote && n == 2 && same && picture(&back.texture_file) && back.texture_file != new.texture_file, &format!("a brush file brings {n} brushes back with every setting and picture"));
        let _ = std::fs::write(&f, b"PK\x03\x04 broken");
        let len = self.brushes.len();
        check(r, self.import_brushes(&f) == 0 && self.brushes.len() == len, &format!("a damaged brush file changes nothing: {}", self.status_text()));

        for b in self.brushes[nb..].iter().chain(&self.erasers[ne..]) {
            for f in [&b.tip_file, &b.dual.tip_file, &b.texture_file].into_iter().filter(|f| f.starts_with("abr-") || f.starts_with("set-")) {
                let _ = std::fs::remove_file(crate::brush::tips_dir().join(f));
            }
        }
        self.brushes.truncate(nb);
        self.erasers.truncate(ne);

        // Last brush and discarding.
        self.tool = Tool::Brush;
        self.brush_idx = 0;
        self.pick_brush(1);
        self.brush.size = 77.0;
        let dirty = self.brush_changed();
        self.pick_brush(4);
        self.last_brush();
        let back = (self.brush_idx, self.brush.size);
        self.last_brush();
        let forth = self.brush_idx;
        self.last_brush();
        self.discard_brush_changes();
        let clean = !self.brush_changed() && self.brush == self.brushes[1];
        check(r, dirty && back == (1, 77.0) && forth == 4 && clean, &format!("last brush goes back {back:?} and forth {forth}, discarding brings the preset back"));

        // A preset made, stored, tagged as a favourite and deleted; the ring shows it.
        let before = self.brushes.clone();
        self.brush.size = 41.0;
        self.new_preset();
        let made = self.brush_idx == 2 && self.brushes[2].size == 41.0 && self.brushes[2].name.ends_with("copy");
        self.edit_preset(2, |b| b.fav = true);
        let ring = crate::brushlib::ring(&self.brushes);
        self.delete_preset(2);
        check(r, made && ring == [2] && self.brushes == before, &format!("a new preset comes after its original, as a favourite it is on the ring {ring:?}, deleted the list is as before"));
    }

    /// The list and the settings in the dock, to look at, with nothing moving afterwards.
    fn brush_panes(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::ui::Pane;
        self.tool = Tool::Brush;
        let dock = (self.ui.dock.groups.clone(), self.ui.dock.open);
        self.ui.dock.groups = [vec![Pane::Brushes], vec![Pane::Brush], vec![Pane::Layers]];
        self.ui.dock.open = [0; 3];
        self.brushes[3].fav = true;
        if let Some(i) = self.brushes.iter().position(|b| b.name == "Dry Bristles") {
            self.pick_brush(i);
        }
        self.brush.size = 44.0;
        for _ in 0..16 {
            self.test_frame();
        }
        let _ = self.shot(&dir.join("panes.png"));
        let (w, h) = super::frame_size();
        let k = self.ppp();
        let over = egui::pos2(w as f32 / k - 120.0, h as f32 / k * 0.6);
        self.ui.inject.push(egui::Event::PointerMoved(over));
        self.test_frame();
        self.ui.inject.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -600.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() });
        for _ in 0..30 {
            self.test_frame();
        }
        let _ = self.shot(&dir.join("dynamics.png"));
        let drawn = self.library.pictures();
        self.library.find = "ink".into();
        self.test_frame();
        let found = self.brushes.iter().filter(|b| self.library.shows(b)).count();
        let _ = self.shot(&dir.join("search.png"));
        self.library.find.clear();
        check(r, drawn >= 4 && found >= 5 && found < self.brushes.len(), &format!("brush list: {drawn} strokes drawn for what is visible, \"ink\" finds {found} of {}", self.brushes.len()));
        self.brushes[3].fav = false;
        (self.ui.dock.groups, self.ui.dock.open) = dock;
        self.test_frame();
    }

    /// Every built-in brush paints something, all on one sheet to look at.
    fn brush_sheet(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tool = Tool::Brush;
        (self.color, self.bg) = ([0.12, 0.3, 0.55], [0.95, 0.6, 0.2]);
        let list = crate::brush::presets();
        self.fresh(1500, 1300);
        let mut empty = Vec::new();
        let mut had = 0;
        for (i, b) in list.iter().enumerate() {
            let (cx, cy) = ((i % 3) as f32 * 500.0, (i / 3) as f32 * 160.0);
            let line = (0..=120).map(move |k| {
                let t = k as f32 / 120.0;
                Sample {
                    x: cx + 60.0 + 380.0 * t,
                    y: cy + 80.0 + (t * std::f32::consts::TAU).sin() * 40.0,
                    pressure: (t * std::f32::consts::PI).sin().max(0.05),
                    tilt: [60.0 * t, 10.0],
                    twist: 0.0,
                    time: 0.6 * t as f64,
                }
            });
            if b.smudge {
                // Something to smear: a stripe across.
                let stripe = Brush { size: 40.0, size_pressure: 0.0, ..list[3].clone() };
                self.engine_draw(&stripe, (0..=20).map(|k| Sample { x: cx + 250.0, y: cy + 30.0 + 5.0 * k as f32, pressure: 1.0, ..Default::default() }));
            }
            self.engine_draw(b, line);
            let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
            let n = px.chunks_exact(4).filter(|p| p[3] > 8).count();
            if n < had + 300 {
                empty.push(b.name.clone());
            }
            had = n;
            if i + 1 == list.len() {
                let mut img = image::RgbaImage::from_raw(1500, 1300, px).unwrap_or_default();
                for p in img.pixels_mut() {
                    let a = p[3] as f32 / 255.0;
                    *p = image::Rgba([0, 1, 2].map(|k| (p[k] as f32 + 255.0 * (1.0 - a)) as u8).into_iter().chain([255]).collect::<Vec<_>>().try_into().unwrap_or([0; 4]));
                }
                let _ = img.save(dir.join("brushes.png"));
            }
        }
        check(r, empty.is_empty(), &format!("all {} built-in brushes paint {empty:?}", list.len()));

        // The pictures in the list, all of them on one sheet as well.
        let (w, h) = (crate::dabview::W, crate::dabview::H);
        let mut sheet = image::RgbaImage::from_pixel(3 * (w as u32 + 8), list.len().div_ceil(3) as u32 * (h as u32 + 8), image::Rgba([40, 40, 44, 255]));
        let t0 = Instant::now();
        let mut slowest = 0.0f32;
        for (i, b) in list.iter().enumerate() {
            let t = Instant::now();
            let px = crate::dabview::stroke(b);
            slowest = slowest.max(t.elapsed().as_secs_f32() * 1000.0);
            for (k, p) in px.chunks_exact(4).enumerate() {
                let (x, y) = ((i % 3 * (w + 8) + k % w) as u32, (i / 3 * (h + 8) + k / w) as u32);
                let a = p[3] as f32 / 255.0;
                sheet.put_pixel(x, y, image::Rgba([(p[0] as f32 * a + 40.0 * (1.0 - a)) as u8, (p[1] as f32 * a + 40.0 * (1.0 - a)) as u8, (p[2] as f32 * a + 44.0 * (1.0 - a)) as u8, 255]));
            }
        }
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let _ = sheet.save(dir.join("previews.png"));
        check(r, slowest < 60.0, &format!("pictures for the list: {:.1} ms each, the slowest {slowest:.1} ms", ms / list.len() as f32));
    }

    /// Time per dab of the built-in presets, in the engine alone and with everything the
    /// graphics card does for it. The numbers go to the report; so do sums over the dabs
    /// and the pixels, which stay the same as long as the presets paint the same.
    fn dab_times(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = self.brush.clone();
        self.new_document(1000, 600, None);
        self.test_frame();
        let mut out = Vec::new();
        let (mut sum_cpu, mut sum_all) = (0.0, 0.0);
        // The brushes there were before the sensors, so the numbers can be compared.
        let list: Vec<Brush> = crate::brush::presets().into_iter().take(crate::brush::OLD_PRESETS).chain(crate::brush::eraser_presets()).collect();
        for b in &list {
            run(b, &mut out);
            let n = out.len();
            let sum = fnv(bytemuck::cast_slice(&out));
            // The fastest of many runs says most about the code on a busy machine.
            let mut cpu = f64::MAX;
            let t0 = Instant::now();
            while t0.elapsed().as_millis() < 40 {
                let t = Instant::now();
                run(b, &mut out);
                cpu = cpu.min(t.elapsed().as_secs_f64() * 1e9 / n as f64);
            }
            let mut all = f64::MAX;
            for _ in 0..12 {
                let t = Instant::now();
                self.engine_stroke(b);
                let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
                all = all.min(t.elapsed().as_secs_f64() * 1e6 / n as f64);
                if self.canvas.undo.len() > 1 {
                    self.canvas.undo(&mut self.gpu);
                }
            }
            self.engine_stroke(b);
            let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
            let _ = writeln!(r, "{:<16} {n:>6} dabs, engine {cpu:>6.1} ns, all {all:>6.3} us per dab, dabs {sum:016x}, pixels {:016x}", b.name, fnv(&px));
            sum_cpu += cpu;
            sum_all += all;
            self.canvas.undo(&mut self.gpu);
        }
        let n = list.len() as f64;
        check(r, sum_cpu > 0.0, &format!("time per dab over {n} presets: engine {:.1} ns, with the graphics card {:.3} us", sum_cpu / n, sum_all / n));
        self.brush = old;
    }

    /// One stroke along `wave` straight into the canvas, in batches as frames bring them.
    fn engine_stroke(&mut self, b: &Brush) {
        self.color = [0.1, 0.3, 0.7];
        self.engine_draw(b, wave(600));
    }

    fn engine_draw(&mut self, b: &Brush, line: impl Iterator<Item = Sample>) {
        let ok = if b.smudge {
            let c = self.color;
            self.canvas.begin_smudge(&self.gpu, b.opacity, [c[0], c[1], c[2], b.paint_load], None)
        } else {
            let style = self.brush_style(b, false);
            self.canvas.begin_stroke(&self.gpu, style)
        };
        if !ok {
            return;
        }
        let mut e = StrokeEngine::default();
        (e.ink, e.screen) = ([self.color, self.bg], 1.0);
        let mut out = Vec::new();
        for (k, s) in line.enumerate() {
            if k == 0 { e.begin(s, b, &mut out) } else { e.add(s, b, &mut out) }
            if k % 5 == 0 {
                self.engine_flush(&mut e, &mut out);
            }
        }
        e.end(b, &mut out);
        self.engine_flush(&mut e, &mut out);
        self.canvas.end_stroke(&mut self.gpu, "Brush stroke");
    }

    fn engine_flush(&mut self, e: &mut StrokeEngine, out: &mut Vec<StampInstance>) {
        self.canvas.add_stamps(&mut self.gpu, out);
        self.canvas.add_second(e.second_dabs());
        out.clear();
        let mut enc = self.gpu.encoder("engine test");
        self.canvas.render(&mut self.gpu, &mut enc);
        self.gpu.submit(enc);
    }
}
