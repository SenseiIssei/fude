//! The filters of fx.rs: what each does, that bands leave no seams, selection, locked
//! transparency, undo, the last filter once more, fading and automatic levels.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::app::{Action, App, Dialog, FilterKind};
use crate::fx::{Fx, Kind, DEFS, ROWS, VALUES};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

const SW: usize = 240;
const SH: usize = 160;

/// A layer's pixels as 8 bit premultiplied RGBA.
struct Px(Vec<u8>, usize);

impl Px {
    fn at(&self, x: usize, y: usize) -> [i32; 4] {
        let i = (y * self.1 + x) * 4;
        [0, 1, 2, 3].map(|k| self.0[i + k] as i32)
    }
    fn far(&self, o: &Px) -> u8 {
        self.0.iter().zip(&o.0).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(255)
    }
    fn mean(&self, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> f32 {
        let n = x.len() * y.len();
        y.flat_map(|y| x.clone().map(move |x| (x, y))).map(|(x, y)| self.at(x, y)[0] as f32).sum::<f32>() / n as f32
    }
}

fn values(k: Kind, set: &[f32]) -> [f32; VALUES] {
    let mut v = k.start();
    v[..set.len()].copy_from_slice(set);
    v
}

impl App {
    fn px(&self) -> Px {
        Px(self.canvas.read_layer(&self.gpu, self.canvas.active), self.canvas.w as usize)
    }

    /// Puts 8 bit premultiplied pixels on the active layer.
    fn put(&mut self, f: impl Fn(usize, usize) -> [u8; 4]) {
        let (w, h) = (self.canvas.w as usize, self.canvas.h as usize);
        let px: Vec<u8> = (0..w * h).flat_map(|i| f(i % w, i / w)).collect();
        let a = self.canvas.active;
        self.canvas.ensure_active_full(&self.gpu);
        let d = self.canvas.depth;
        self.canvas.upload_layer(&self.gpu, a, &crate::depth::Depth::U8.converted(px, d));
        self.canvas.layers[a].rev += 1;
        self.canvas.mark_all_dirty();
        self.test_frame();
    }

    /// The filter through its window, as a person uses it.
    fn filtered(&mut self, k: Kind, set: &[f32]) -> Px {
        self.actions.push(Action::Filter(FilterKind::Fx(k)));
        self.test_frame();
        if let Dialog::Filter { v, .. } = &mut self.dialog {
            *v = values(k, set);
        }
        self.update_filter_preview();
        self.test_frame();
        let f = self.fx_of(k, values(k, set));
        self.fx.remember(f);
        self.filter_done(Some(k.def().name));
        self.dialog = Dialog::None;
        self.test_frame();
        self.px()
    }

    fn undo_now(&mut self) {
        self.actions.push(Action::Undo);
        self.test_frame();
    }

    pub(super) fn fx_checks(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.fx_each(dir, r, check);
        self.fx_values(r, check);
        self.fx_window(dir, r, check);
        self.fx_layers(dir, r, check);
        self.auto_checks(r, check);
        self.fx_large(r, check);
    }

    /// Colours, a clear corner and fine detail, the same in every run.
    fn scene(&mut self) {
        self.new_document(SW as u32, SH as u32, None);
        self.put(|x, y| {
            let a = if (x as i32 - 200).pow(2) + (y as i32 - 40).pow(2) < 700 { 0 } else if x < 30 { 128 } else { 255 };
            let c = [((x * 7) ^ (y * 3)) as u8, (x * 255 / SW) as u8, if (x / 20 + y / 20) % 2 == 0 { 230 } else { 40 }];
            [c[0] as u32 * a / 255, c[1] as u32 * a / 255, c[2] as u32 * a / 255, a].map(|v| v as u8)
        });
    }

    /// What holds for all of them.
    fn fx_each(&mut self, dir: &Path, r: &mut String, check: Check) {
        for d in &DEFS {
            let k = d.kind;
            // Settings that surely do something, large where size matters.
            let set: &[f32] = match k {
                Kind::Blur | Kind::Unsharp | Kind::HighPass | Kind::Glow => &[37.0],
                Kind::Undistort => &[40.0, 20.0, 90.0],
                Kind::Offset => &[33.0, -21.0],
                Kind::Displace => &[15.0, 10.0, 1.0],
                Kind::Tones => &[60.0, 60.0, 40.0, 60.0, 20.0],
                Kind::Lens => &[24.0, 2.0, 10.0, 50.0, 200.0],
                Kind::Surface => &[20.0, 60.0],
                Kind::Oil => &[9.0],
                Kind::Median => &[8.0],
                Kind::Dust => &[4.0, 10.0],
                _ => &[],
            };
            self.scene();
            let mut set = values(k, set);
            if k == Kind::Displace {
                // Its map: a layer with slopes.
                self.actions.push(Action::NewLayer);
                self.test_frame();
                self.put(|x, y| [x as u8, (y + 40) as u8, 128, 255]);
                set[3] = self.canvas.layers[self.canvas.active].id as f32;
                self.canvas.active = self.canvas.layers.iter().position(|l| l.id as f32 != set[3]).unwrap_or(0);
            }
            let old = self.px();
            let steps = self.canvas.undo.len();
            let new = self.filtered(k, &set);
            let label = self.canvas.undo.last().map(|e| e.label) == Some(d.name) && self.canvas.undo.len() == steps + 1;
            if self.canvas.depth == crate::depth::Depth::U8 {
                let _ = self.shot(&dir.join(format!("fx_{}.png", d.key)));
            }
            self.undo_now();
            let back = self.px().far(&old) == 0;
            // The same in bands of 24 rows, read back row by row the same.
            ROWS.store(24, Ordering::Relaxed);
            let bands = self.filtered(k, &set);
            ROWS.store(0, Ordering::Relaxed);
            self.undo_now();
            let seams = bands.far(&new);
            // Half of it selected: the rest stays. Mixing may round the last bit differently.
            self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [120.0, 160.0]), crate::raster::SelMode::Replace);
            let half = self.filtered(k, &set);
            let held = (0..SH).all(|y| (0..SW).all(|x| if x < 119 { (0..4).all(|k| (half.at(x, y)[k] - new.at(x, y)[k]).abs() <= 1) } else { x < 121 || half.at(x, y) == old.at(x, y) }));
            self.undo_now();
            self.actions.push(Action::Deselect);
            self.test_frame();
            // Locked transparency.
            let a = self.canvas.active;
            self.canvas.layers[a].lock_alpha = true;
            let locked = self.filtered(k, &set);
            let kept = k == Kind::LineArt || (0..SH).all(|y| (0..SW).all(|x| locked.at(x, y)[3] == old.at(x, y)[3]));
            let sound = new.0.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
            check(
                r,
                new.far(&old) > 8 && label && back && seams == 0 && held && kept && sound,
                &format!("{}: changes the layer in one step ({label} {back}), without seams between bands ({seams}), keeps to the selection ({held}) and to locked transparency ({kept})", d.name),
            );
        }
    }

    /// What single filters must give.
    fn fx_values(&mut self, r: &mut String, check: Check) {
        let dark_left = |x: usize, _: usize| if x < SW / 2 { [50, 50, 50, 255] } else { [200, 200, 200, 255] };
        let flat = |_: usize, _: usize| [90u8, 140, 200, 255];
        let same = |p: [i32; 4], c: [i32; 3], by: i32| (0..3).all(|k| (p[k] - c[k]).abs() <= by);
        self.new_document(SW as u32, SH as u32, None);

        // A step blurred by a Gaussian is the error function, whatever the radius.
        for radius in [3.0f32, 12.0, 60.0, 90.0] {
            self.put(dark_left);
            let p = self.filtered(Kind::Blur, &[radius]);
            let s = radius / 2.5;
            let mut worst = 0.0f32;
            let mut at = 0;
            for x in 60..180 {
                // The integral of the bell, by small steps.
                let want: f32 = {
                    let (mut sum, mut w) = (0.0, 0.0);
                    for i in -400..=400 {
                        let d = i as f32 / 400.0 * 3.0 * s;
                        let g = (-0.5 * d * d / (s * s)).exp();
                        sum += g * ((x as f32 + 0.5 + d - SW as f32 / 2.0).clamp(-0.5, 0.5) + 0.5);
                        w += g;
                    }
                    50.0 + 150.0 * sum / w
                };
                let d = (p.at(x, 80)[0] as f32 - want).abs();
                if d > worst { (worst, at) = (d, x) }
            }
            check(r, worst < 2.0, &format!("blur of {radius} px is a true Gaussian (off by {worst:.1} of 255 at {at})"));
        }

        // Flat areas stay flat.
        for (k, set, want) in [
            (Kind::Blur, &[400.0][..], [90, 140, 200]),
            (Kind::Lens, &[40.0, 0.0, 0.0, 0.0], [90, 140, 200]),
            (Kind::Surface, &[30.0], [90, 140, 200]),
            (Kind::Median, &[12.0], [90, 140, 200]),
            (Kind::Denoise, &[], [90, 140, 200]),
            (Kind::Oil, &[], [90, 140, 200]),
            (Kind::Spin, &[60.0], [90, 140, 200]),
            (Kind::Zoom, &[60.0], [90, 140, 200]),
            (Kind::Unsharp, &[20.0, 400.0], [90, 140, 200]),
            (Kind::HighPass, &[], [128; 3]),
            (Kind::Edges, &[], [255; 3]),
            (Kind::Emboss, &[], [128; 3]),
        ] {
            self.put(flat);
            let p = self.filtered(k, set);
            let ok = [(0, 0), (120, 80), (239, 159)].iter().all(|&(x, y)| same(p.at(x, y), want, 1) && p.at(x, y)[3] == 255);
            check(r, ok, &format!("{} leaves an even area even ({:?})", k.def().name, p.at(120, 80)));
        }

        // Settings that move nothing leave every pixel as it is.
        for (k, set) in [
            (Kind::Undistort, &[0.0][..]),
            (Kind::Ripple, &[0.0]),
            (Kind::Twirl, &[0.0]),
            (Kind::Sphere, &[0.0]),
            (Kind::Offset, &[0.0, 0.0]),
            (Kind::Displace, &[0.0, 0.0]),
            (Kind::Fringe, &[0.0, 0.0]),
            (Kind::Vignette, &[0.0]),
            (Kind::Tones, &[0.0, 50.0, 0.0]),
            (Kind::Noise, &[0.0]),
            (Kind::Sharpen, &[0.0]),
        ] {
            self.scene();
            let old = self.px();
            let far = self.filtered(k, set).far(&old);
            check(r, far <= 1, &format!("{} with nothing to do changes nothing ({far})", k.def().name));
        }

        self.new_document(SW as u32, SH as u32, None);
        // One white pixel on black.
        let dot = |x: usize, y: usize| if (x, y) == (120, 80) { [255; 4] } else { [0, 0, 0, 255] };
        self.put(dot);
        let p = self.filtered(Kind::Median, &[1.0]);
        check(r, p.at(120, 80)[0] == 0, "median takes away a single bright pixel");
        self.put(dark_left);
        let p = self.filtered(Kind::Median, &[4.0]);
        check(r, p.at(119, 80)[0] == 50 && p.at(120, 80)[0] == 200, "median leaves an edge where it is");
        self.put(|x, y| if (x, y) == (120, 80) { [120, 120, 120, 255] } else { [100, 100, 100, 255] });
        let p = (self.filtered(Kind::Dust, &[2.0, 40.0]).at(120, 80)[0], self.filtered(Kind::Dust, &[2.0, 10.0]).at(120, 80)[0]);
        check(r, p == (120, 100), &format!("dust and scratches: only what differs by the threshold goes ({p:?})"));
        // Light spread over a disc of 6 pixels radius: 255 / 113 is 2.3; brighter lights shine.
        self.put(dot);
        let p = self.filtered(Kind::Lens, &[6.0]);
        let q = [p.at(120, 80)[0], p.at(125, 80)[0], p.at(128, 80)[0]];
        self.put(dot);
        let l = self.filtered(Kind::Lens, &[6.0, 0.0, 0.0, 100.0, 200.0]).at(123, 80)[0];
        check(r, (2..=3).contains(&q[0]) && (2..=3).contains(&q[1]) && q[2] == 0 && l > 8, &format!("lens blur spreads a light over an even disc ({q:?}, brighter {l})"));
        // Noise in two halves: the noise goes, the edge between them stays.
        let noisy = |x: usize, y: usize| {
            let n = ((x * 7919 + y * 104729) ^ (x * y * 31)) % 21;
            let v = if x < SW / 2 { 60 } else { 180 } + n as u8;
            [v, v, v, 255]
        };
        for (k, set) in [(Kind::Surface, &[5.0, 25.0][..]), (Kind::Surface, &[20.0, 25.0]), (Kind::Denoise, &[60.0, 60.0, 0.0])] {
            self.put(noisy);
            let old = self.px();
            let p = self.filtered(k, set);
            let rough = |p: &Px| (20..100).map(|x| (p.at(x, 80)[0] - p.at(x + 1, 80)[0]).abs()).sum::<i32>();
            let edge = p.at(121, 80)[0] - p.at(118, 80)[0];
            check(r, rough(&p) * 3 < rough(&old) && edge > 100, &format!("{} {:.0}: noise goes ({} to {}), the edge stays ({edge})", k.def().name, set[0], rough(&old), rough(&p)));
        }
        // Halftone keeps the brightness on average.
        for (n, v) in [(0.0, 128u8), (1.0, 128), (0.0, 60), (1.0, 60), (1.0, 200)] {
            self.put(|_, _| [v, v, v, 255]);
            let m = self.filtered(Kind::Halftone, &[8.0, 30.0, n]).mean(20..220, 20..140);
            check(r, (m - v as f32).abs() < 26.0, &format!("halftone of {v} looks like {m:.0}"));
        }
        self.put(|x, y| if (x / 20 + y / 20) % 2 == 0 { [40, 40, 40, 255] } else { [220, 220, 220, 255] });
        let old = self.px();
        let p = self.filtered(Kind::Vignette, &[-80.0]);
        check(r, p.at(120, 80) == old.at(120, 80) && p.at(238, 158)[0] * 2 < old.at(238, 158)[0], "vignette darkens the corners, not the middle");
        // Shift by whole pixels, around the edges, and back.
        self.scene();
        let old = self.px();
        let p = self.filtered(Kind::Offset, &[100.0, 50.0, 2.0]);
        let there = (0..SH).all(|y| (0..SW).all(|x| p.at((x + 100) % SW, (y + 50) % SH) == old.at(x, y)));
        let back = self.filtered(Kind::Offset, &[-100.0, -50.0, 2.0]).far(&old);
        check(r, there && back == 0, "offset wraps every pixel around and back");
        let p = self.filtered(Kind::Offset, &[10.0, 0.0, 0.0]);
        check(r, p.at(5, 80)[3] == 0 && p.at(100, 80) == old.at(90, 80), "offset with clear edges leaves them clear");
        // White in the map moves by the whole amount.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.put(|_, _| [255, 128, 0, 255]);
        let map = self.canvas.layers[self.canvas.active].id;
        self.canvas.active = self.canvas.layers.iter().position(|l| l.id != map).unwrap_or(0);
        self.put(|x, _| [x as u8, x as u8, x as u8, 255]);
        let p = self.filtered(Kind::Displace, &[20.0, 0.0, 1.0, map as f32]);
        check(r, (p.at(100, 80)[0] - 120).abs() <= 1, &format!("displace takes the pixel the map points at ({})", p.at(100, 80)[0]));
        // Lines from a scan: paper goes, ink stays, over white it looks the same.
        self.new_document(SW as u32, SH as u32, None);
        self.put(|x, _| [x.min(255) as u8, x.min(255) as u8, x.min(255) as u8, 255]);
        let old = self.px();
        let p = self.filtered(Kind::LineArt, &[0.0, 255.0]);
        let over = (0..SW).map(|x| (p.at(x, 80)[0] + 255 - p.at(x, 80)[3] - old.at(x, 80)[0]).abs()).max();
        check(r, p.at(0, 80)[3] == 255 && over <= Some(1), &format!("white to transparent looks the same over white ({over:?})"));
        self.put(|x, _| if x < 120 { [200, 20, 20, 255] } else { [255; 4] });
        let p = self.filtered(Kind::LineArt, &[0.0, 255.0, 1.0]);
        let c = p.at(60, 80);
        check(r, same([c[0] + 255 - c[3], c[1] + 255 - c[3], c[2] + 255 - c[3], 0], [200, 20, 20], 1) && p.at(200, 80)[3] == 0, &format!("and keeps coloured lines when asked ({c:?})"));
        // Shadows lift, lights stay; lights come down, shadows stay.
        self.put(|x, _| if x < 120 { [40, 40, 40, 255] } else { [230, 230, 230, 255] });
        let a = self.filtered(Kind::Tones, &[80.0, 50.0, 0.0, 50.0, 10.0]);
        self.put(|x, _| if x < 120 { [40, 40, 40, 255] } else { [230, 230, 230, 255] });
        let b = self.filtered(Kind::Tones, &[0.0, 50.0, 80.0, 50.0, 10.0]);
        let v = [a.at(20, 80)[0], a.at(220, 80)[0], b.at(20, 80)[0], b.at(220, 80)[0]];
        check(r, v[0] > 60 && v[1] == 230 && v[2] == 40 && v[3] < 215, &format!("shadows and highlights work apart ({v:?})"));
        // Clouds: another pattern for another seed, the same for the same.
        let c = [7.0, 7.0, 8.0].map(|seed| self.filtered(Kind::Clouds, &[60.0, 5.0, 60.0, 0.0, seed]));
        check(r, c[0].far(&c[1]) == 0 && c[0].far(&c[2]) > 20 && c[0].at(3, 3)[3] == 255, "clouds are the same for the same pattern number");
        // Motion along x blurs nothing across it, long ones as well as short ones.
        for d in [10.0, 200.0, 900.0] {
            self.put(|_, y| if y < 80 { [50, 50, 50, 255] } else { [200, 200, 200, 255] });
            let p = self.filtered(Kind::Motion, &[0.0, d]);
            check(r, same(p.at(120, 70), [50; 3], 1) && same(p.at(120, 90), [200; 3], 1), &format!("motion blur of {d} px stays on its line"));
        }
        // Around the centre a ring stays a ring.
        let ring = |x: usize, y: usize| {
            let d = (x as f32 + 0.5 - 120.0).hypot(y as f32 + 0.5 - 80.0);
            let v = (128.0 + 100.0 * (d * 0.2).sin()) as u8;
            [v, v, v, 255]
        };
        self.put(ring);
        let old = self.px();
        let p = self.filtered(Kind::Spin, &[90.0]);
        let far = (45..115).chain(125..195).map(|x| (p.at(x, 80)[0] - old.at(x, 80)[0]).abs()).max();
        check(r, far <= Some(6), &format!("spin blur leaves rings alone ({far:?})"));
    }

    /// Remembered settings, the last filter, fading, before and after, the centre by a click.
    fn fx_window(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.scene();
        let old = self.px();
        let once = self.filtered(Kind::Pixelate, &[13.0]);
        self.actions.push(Action::Filter(FilterKind::Fx(Kind::Pixelate)));
        self.test_frame();
        let seen = matches!(self.dialog, Dialog::Filter { v, .. } if v[0] == 13.0);
        self.filter_done(None);
        self.dialog = Dialog::None;
        self.test_frame();
        check(r, seen && self.px().far(&once) == 0, "a filter window opens with the last settings, cancel changes nothing");
        self.undo_now();
        self.actions.push(Action::LastFilter);
        self.test_frame();
        check(r, self.px().far(&once) == 0 && self.canvas.undo.last().map(|e| e.label) == Some("Pixelate"), "the last filter works once more with the same settings");

        // Half of the change; then as a blend mode.
        for (mode, name) in [(0u32, "Normal"), (1, "Multiply")] {
            self.actions.push(Action::Fade);
            self.test_frame();
            let open = matches!(self.dialog, Dialog::Fade { .. });
            if let Dialog::Fade { opacity, mode: m, .. } = &mut self.dialog {
                (*opacity, *m) = (50.0, mode);
            }
            self.update_filter_preview();
            let _ = self.shot(&dir.join("fade.png"));
            self.filter_done(Some("Fade"));
            self.dialog = Dialog::None;
            self.test_frame();
            let p = self.px();
            let mut far = 0;
            for y in 0..SH {
                for x in 40..170 {
                    for k in 0..3 {
                        let (a, b) = (old.at(x, y)[k], once.at(x, y)[k]);
                        let to = if mode == 0 { b } else { a * b / 255 };
                        far = far.max((p.at(x, y)[k] - (a + to) / 2).abs());
                    }
                }
            }
            let label = self.canvas.undo.last().map(|e| e.label) == Some("Fade");
            self.undo_now();
            check(r, open && far <= 2 && label && self.px().far(&once) == 0, &format!("fade to half with {name} is half way ({far}) and a step of its own"));
            // Undoing the fade leaves the filter; do it again so that it can fade once more.
            self.undo_now();
            self.actions.push(Action::Fade);
            self.test_frame();
            check(r, matches!(self.dialog, Dialog::None), "nothing to fade after undo");
            self.actions.push(Action::LastFilter);
            self.test_frame();
        }

        // Without the tick the picture shows as it was.
        self.undo_now();
        let shown = self.comp_px(100, 70);
        self.actions.push(Action::Filter(FilterKind::Fx(Kind::Edges)));
        self.test_frame();
        let with = self.comp_px(100, 70);
        self.fx.before = true;
        self.before_now();
        let without = self.comp_px(100, 70);
        self.filter_done(None);
        self.dialog = Dialog::None;
        self.test_frame();
        check(r, with != shown && without == shown && !self.fx.before, &format!("before and after ({shown:?} {with:?} {without:?})"));

        // A click on the picture sets the centre.
        self.actions.push(Action::Filter(FilterKind::Fx(Kind::Twirl)));
        self.test_frame();
        let took = self.fx_press([60.0, 40.0]);
        let v = if let Dialog::Filter { v, .. } = self.dialog { [v[2], v[3]] } else { [0.0; 2] };
        self.filter_done(None);
        self.dialog = Dialog::None;
        self.test_frame();
        check(r, took && v == [25.0, 25.0], &format!("a click sets the centre of a twirl ({v:?})"));
    }

    fn auto_checks(&mut self, r: &mut String, check: Check) {
        self.new_document(256, 32, None);
        let ramp = |x: usize, _: usize| [(60 + x / 2) as u8, (100 + x / 4) as u8, x as u8, 255];
        for (how, name) in [(0u8, "Auto tone"), (2, "Auto colour")] {
            self.put(ramp);
            self.actions.push(Action::AutoLevels(how));
            self.test_frame();
            let p = self.px();
            let ends = [p.at(0, 5), p.at(255, 5)];
            let ok = (0..3).all(|k| ends[0][k] <= 2 && ends[1][k] >= 253) && self.canvas.undo.last().map(|e| e.label) == Some(name);
            check(r, ok, &format!("{name} stretches each channel ({ends:?})"));
        }
        self.put(|x, _| [(60 + x / 2) as u8, (70 + x / 2) as u8, (65 + x / 2) as u8, 255]);
        self.actions.push(Action::AutoLevels(1));
        self.test_frame();
        let p = self.px();
        let (a, b) = (p.at(0, 5), p.at(255, 5));
        check(r, a[0] <= 1 && b[1] >= 254 && a[1] > a[0] + 5 && b[0] + 5 < b[1], &format!("auto contrast keeps the colour cast ({a:?} {b:?})"));
        // Only what is selected counts and changes.
        self.put(|x, _| if x < 128 { [(100 + x / 4) as u8; 3].map(|v| v).into_iter().chain([255]).collect::<Vec<_>>().try_into().unwrap_or([0; 4]) } else { [0, 255, 0, 255] });
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [128.0, 32.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::AutoLevels(0));
        self.actions.push(Action::Deselect);
        self.test_frame();
        let p = self.px();
        check(r, p.at(1, 5)[0] < 12 && p.at(126, 5)[0] > 243 && p.at(200, 5) == [0, 255, 0, 255], &format!("automatic levels keep to the selection ({:?} {:?})", p.at(1, 5), p.at(126, 5)));
    }

    /// Filters as layers: the same picture as the filter gives, however it is redrawn.
    fn fx_layers(&mut self, dir: &Path, r: &mut String, check: Check) {
        use crate::adjust::Adjust;
        for (k, kind) in crate::fxlayer::LAYERS.into_iter().enumerate() {
            self.scene();
            let name = kind.def().name;
            // What the filter itself makes of the layer.
            let mut set = kind.start();
            set[0] = 17.0;
            let want = self.filtered(kind, &set);
            self.undo_now();
            let steps = self.canvas.undo.len();
            self.actions.push(Action::NewAdjust((crate::fxlayer::FIRST + k) as u8));
            self.test_frame();
            let open = matches!(self.dialog, Dialog::Filter { kind: FilterKind::Fx(f), .. } if f == kind);
            if !open {
                self.actions.push(Action::EditAdjust);
                self.test_frame();
            }
            if let Dialog::Filter { v, .. } = &mut self.dialog {
                *v = set;
            }
            self.update_filter_preview();
            self.filter_done(Some(name));
            self.dialog = Dialog::None;
            self.test_frame();
            let _ = self.shot(&dir.join(format!("layer_{}.png", kind.def().key)));
            let got = Px(self.canvas.read_composite(&mut self.gpu), SW);
            let far = got.far(&want);
            check(r, far <= 2 && self.canvas.undo.len() <= steps + 2, &format!("{name} as a layer looks like the filter ({far})"));

            // A stroke below: only its surroundings are drawn again, and nothing is missed.
            let i = self.canvas.active;
            self.canvas.active = 0;
            self.fill_rect([60.0, 60.0], [64.0, 66.0], [1.0, 0.0, 0.0]);
            self.test_frame();
            let part = self.canvas.read_composite_raw(&mut self.gpu);
            self.canvas.mark_all_dirty();
            let full = self.canvas.read_composite_raw(&mut self.gpu);
            let differs = part.iter().zip(&full).filter(|(a, b)| a != b).count();
            check(r, differs == 0, &format!("{name}: a change below gives the same picture as drawing it all ({differs} bytes differ)"));

            // Mask, opacity, a group around it, a second one on top.
            self.canvas.active = i;
            self.canvas.layers[i].opacity = 0.5;
            self.canvas.mark_all_dirty();
            self.actions.push(Action::NewAdjust(crate::fxlayer::FIRST as u8));
            self.test_frame();
            self.filter_done(None);
            self.dialog = Dialog::None;
            self.canvas.active = i;
            self.actions.push(Action::GroupLayer);
            self.test_frame();
            self.canvas.active = 0;
            self.fill_rect([200.0, 100.0], [206.0, 103.0], [0.0, 1.0, 0.0]);
            self.test_frame();
            let part = self.canvas.read_composite_raw(&mut self.gpu);
            self.canvas.mark_all_dirty();
            let full = self.canvas.read_composite_raw(&mut self.gpu);
            check(r, part == full, &format!("{name}: the same inside a group and below another blur"));
        }

        // Merged down it becomes pixels; undo brings the layer back.
        self.scene();
        self.actions.push(Action::NewAdjust(crate::fxlayer::FIRST as u8));
        self.test_frame();
        self.filter_done(None);
        self.dialog = Dialog::None;
        self.canvas.mark_all_dirty();
        let look = self.canvas.read_composite(&mut self.gpu);
        // Files keep it, PSD leaves it out and keeps the look of the whole.
        let doc = self.collect_doc();
        let path = dir.join("filter_layer.fude");
        let kept = crate::io::save_fude(&path, &doc).is_ok() && crate::io::load_fude(&path).is_ok_and(|d| matches!(d.layers[1].adjust, Some(Adjust::Fx(f)) if f.v[0] == 4.0));
        let psd = dir.join("filter_layer.psd");
        let merged = self.canvas.read_composite_raw(&mut self.gpu);
        let left = crate::io::export_psd(&psd, &doc, merged).is_ok() && crate::io::load_psd(&psd).is_ok_and(|d| d.0.layers.len() == 1);
        check(r, kept && left, &format!("filter layers in .fude ({kept}), left out of PSD ({left})"));
        let n = self.canvas.layers.len();
        self.canvas.active = 1;
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let one = self.canvas.layers.len() == n - 1;
        let far = self.canvas.read_composite(&mut self.gpu).iter().zip(&look).map(|(a, b)| a.abs_diff(*b)).max();
        self.undo_now();
        let back = self.canvas.layers.len() == n && self.canvas.read_composite(&mut self.gpu) == look;
        check(r, one && far <= Some(2) && back, &format!("a blur layer merges down looking the same ({far:?}) and comes back ({back})"));
        // Nothing stays behind when the program rests.
        while self.canvas.style_idle(&mut self.gpu) {}
        check(r, self.canvas.fx_tmp.borrow().is_none(), "filter layers hold no pictures of their own at rest");
    }

    /// Big radii on a bigger picture: done in parts, each part short.
    fn fx_large(&mut self, r: &mut String, check: Check) {
        // The size it must work for; deeper documents of that size would fill the card.
        let n = if self.canvas.depth == crate::depth::Depth::U8 { 8000 } else { 3000 };
        self.new_document(n, n, None);
        let side = n as f32;
        self.fill_rect([0.0, 0.0], [side, side / 2.0], [0.2, 0.4, 0.8]);
        self.fill_rect([0.0, side / 2.0], [side, side], [0.9, 0.6, 0.1]);
        let mut times = String::new();
        let mut slow = (0.0f32, "");
        let mut all = true;
        for (k, set) in [(Kind::Blur, &[1000.0][..]), (Kind::Lens, &[300.0]), (Kind::Motion, &[60.0, 2000.0]), (Kind::Spin, &[100.0]), (Kind::Median, &[60.0]), (Kind::Oil, &[60.0])] {
            let f = Fx::new(k, values(k, set));
            let (mut longest, mut line) = (f32::MAX, String::new());
            // Once more when something else kept the graphics card busy meanwhile.
            for _ in 0..3 {
                let (mut parts, mut most, begun) = (1, 0.0f32, Instant::now());
                self.canvas.start_fx(&mut self.gpu, f, 0);
                loop {
                    let t = Instant::now();
                    let more = self.canvas.step_fx(&mut self.gpu);
                    self.gpu.wait();
                    most = most.max(t.elapsed().as_secs_f32() * 1000.0);
                    if !more {
                        break;
                    }
                    parts += 1;
                }
                all &= self.canvas.preview.is_some();
                self.canvas.cancel_preview();
                if most < longest {
                    longest = most;
                    line = format!(", {} {:.0} ms in {parts}", k.def().name, begun.elapsed().as_secs_f32() * 1000.0);
                }
                if longest < 100.0 {
                    break;
                }
            }
            times += &line;
            if longest > slow.0 {
                slow = (longest, k.def().name);
            }
        }
        check(r, all && slow.0 < 400.0, &format!("large radii on {n} x {n} come in short parts (longest {:.0} ms, {}{times})", slow.0, slow.1));
    }
}
