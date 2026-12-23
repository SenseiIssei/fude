//! Self test of layer styles.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Dialog, Tool};
use crate::style::{self, Style};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

pub(super) fn near(a: [u8; 4], b: [u8; 3], tol: u8) -> bool {
    a[..3].iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol)
}

/// How much of a blurred edge pair (the square from `a` to `b`) is left at `x`, worked
/// out on the CPU: a Gaussian of 0.4 times the size, cut off at the size.
fn blurred(x: f32, a: f32, b: f32, size: f32) -> f32 {
    let (mut v, mut sum) = (0.0, 0.0);
    let n = size.ceil() as i32;
    for i in -n..=n {
        let w = (-0.5 * (i * i) as f32 / (size * size * 0.16)).exp();
        sum += w;
        let p = x + i as f32;
        if p > a && p < b {
            v += w;
        }
    }
    v / sum
}

pub(super) fn biggest_diff(a: &[u8], b: &[u8]) -> u8 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

impl App {
    /// A white page with a blue square from (150, 100) to (250, 200) on its own layer.
    pub(super) fn style_page(&mut self) {
        self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fill_rect([150.0, 100.0], [250.0, 200.0], [0.0, 0.0, 1.0]);
        self.test_frame();
    }

    pub(super) fn put_style(&mut self, f: impl FnOnce(&mut Style)) {
        let mut s = Style::default();
        f(&mut s);
        self.canvas.apply_style(Some(s), "Layer style");
        self.test_frame();
    }

    /// The composite now, and after every effect picture was made again from nothing.
    fn style_twice(&mut self) -> (Vec<u8>, Vec<u8>) {
        let a = self.canvas.read_composite(&mut self.gpu);
        for l in &mut self.canvas.layers {
            l.style.iter_mut().for_each(|s| s.free());
        }
        self.canvas.mark_all_dirty();
        (a, self.canvas.read_composite(&mut self.gpu))
    }

    pub(super) fn layer_styles(&mut self, dir: &Path, r: &mut String, check: Check) {
        const RED: [f32; 3] = [1.0, 0.0, 0.0];
        self.style_page();
        let none = (self.canvas.style_bytes(), self.gpu.style_gpu.get().is_some());
        check(r, none == (0, false), "a document without styles holds no style pictures or pipelines");

        // ---------- stroke ----------
        let pixels = self.canvas.read_layer(&self.gpu, self.canvas.active);
        self.put_style(|s| {
            s.fx[style::STROKE].on = true;
            (s.fx[style::STROKE].size, s.fx[style::STROKE].color) = (10.0, RED);
        });
        let p: Vec<[u8; 4]> = [(141, 150), (138, 150), (142, 92), (144, 94), (200, 150), (150, 150), (149, 150)].iter().map(|&(x, y)| self.comp_px(x, y)).collect();
        let ok = near(p[0], [255, 0, 0], 2) && near(p[1], [255; 3], 2) && near(p[2], [255; 3], 2) && near(p[3], [255, 0, 0], 2) && near(p[4], [0, 0, 255], 2) && near(p[5], [0, 0, 255], 2) && near(p[6], [255, 0, 0], 2);
        let kept = self.canvas.read_layer(&self.gpu, self.canvas.active) == pixels;
        check(r, ok && kept, &format!("stroke outside: 10 px, round corners, the pixels stay as they were {}", if ok { String::new() } else { format!("{p:?}") }));
        let bytes = self.canvas.style_bytes();
        self.canvas.style_idle(&mut self.gpu);
        let idle = self.canvas.style_bytes();
        check(r, idle == 124 * 124, &format!("the stroke of a 100 px square holds {idle} bytes at rest (one byte per pixel of 124 x 124), {} KB while working", bytes / 1024));

        let mut set = self.canvas.active_style().cloned().unwrap_or_default();
        set.fx[style::STROKE].pos = style::INSIDE;
        self.canvas.apply_style(Some(set.clone()), "Layer style");
        let inside = [(149, 150), (151, 150), (159, 150), (161, 150)].map(|(x, y)| self.comp_px(x, y));
        set.fx[style::STROKE].pos = style::CENTER;
        self.canvas.apply_style(Some(set), "Layer style");
        let centre = [(144, 150), (146, 150), (154, 150), (156, 150)].map(|(x, y)| self.comp_px(x, y));
        let ok = near(inside[0], [255; 3], 2) && near(inside[1], [255, 0, 0], 2) && near(inside[2], [255, 0, 0], 2) && near(inside[3], [0, 0, 255], 2)
            && near(centre[0], [255; 3], 2) && near(centre[1], [255, 0, 0], 2) && near(centre[2], [255, 0, 0], 2) && near(centre[3], [0, 0, 255], 2);
        check(r, ok, &format!("stroke inside and centred end where they should {}", if ok { String::new() } else { format!("{inside:?} {centre:?}") }));

        // ---------- shadow ----------
        self.put_style(|s| {
            let f = &mut s.fx[style::SHADOW];
            (f.on, f.opacity, f.size, f.angle, f.dist) = (true, 1.0, 0.0, 180.0, 20.0);
        });
        let hard = [(260, 150), (268, 150), (272, 150), (200, 150)].map(|(x, y)| self.comp_px(x, y));
        check(
            r,
            near(hard[0], [0; 3], 2) && near(hard[1], [0; 3], 2) && near(hard[2], [255; 3], 2) && near(hard[3], [0, 0, 255], 2),
            &format!("drop shadow: light from the left moves it 20 px to the right {hard:?}"),
        );
        let mut worst = 0.0f32;
        for size in [6.0f32, 40.0, 90.0] {
            self.put_style(|s| {
                let f = &mut s.fx[style::SHADOW];
                (f.on, f.opacity, f.size, f.dist) = (true, 1.0, size, 0.0);
            });
            for (x, y) in [(252, 150), (260, 150), (275, 150), (300, 150), (255, 205), (270, 215)] {
                let got = 1.0 - self.comp_px(x, y)[0] as f32 / 255.0;
                let want = blurred(x as f32 + 0.5, 150.0, 250.0, size) * blurred(y as f32 + 0.5, 100.0, 200.0, size);
                worst = worst.max((got - want).abs());
            }
        }
        check(r, worst < 0.012, &format!("soft shadows of 6, 40 and 90 px match the reference blur (largest difference {:.1}/255)", worst * 255.0));

        // ---------- glow, overlay, inner effects ----------
        self.put_style(|s| {
            let f = &mut s.fx[style::GLOW];
            (f.on, f.blend, f.color, f.opacity, f.size, f.spread) = (true, 0, [0.0, 1.0, 0.0], 1.0, 12.0, 1.0);
            let f = &mut s.fx[style::OVERLAY];
            (f.on, f.color, f.opacity) = (true, RED, 0.5);
        });
        let g = [(139, 150), (137, 150), (200, 150)].map(|(x, y)| self.comp_px(x, y));
        check(
            r,
            near(g[0], [0, 255, 0], 2) && near(g[1], [255; 3], 2) && near(g[2], [128, 0, 128], 2),
            &format!("outer glow at full spread is solid for 12 px; colour overlay at 50% mixes with the paint {g:?}"),
        );
        self.put_style(|s| {
            let f = &mut s.fx[style::INNER_SHADOW];
            (f.on, f.opacity, f.size, f.angle, f.dist) = (true, 1.0, 0.0, 180.0, 15.0);
            let f = &mut s.fx[style::INNER_GLOW];
            (f.on, f.blend, f.color, f.opacity, f.size) = (true, 0, [1.0, 1.0, 1.0], 1.0, 20.0);
        });
        let i = [(160, 150), (240, 150), (249, 150), (200, 150), (255, 150)].map(|(x, y)| self.comp_px(x, y));
        check(
            r,
            near(i[0], [0; 3], 2) && i[2][0] > 90 && i[2][0] < 135 && i[1][0] < i[2][0] && near(i[3], [0, 0, 255], 2) && near(i[4], [255; 3], 2),
            &format!("inner shadow and inner glow stay inside the paint {i:?}"),
        );

        // ---------- painting, undo ----------
        self.put_style(|s| {
            for k in [style::SHADOW, style::GLOW, style::INNER_GLOW, style::STROKE] {
                s.fx[k].on = true;
            }
            s.fx[style::SHADOW].size = 30.0;
            s.fx[style::STROKE].color = RED;
        });
        let before = self.canvas.read_composite(&mut self.gpu);
        self.tool = Tool::Brush;
        self.brush.size = 24.0;
        self.brush.opacity = 1.0;
        // The stroke must not catch up at the end, live and finished are compared.
        self.brush.smoothing = 0.0;
        self.set_color([0.1, 0.6, 0.2]);
        self.pointer_down(self.pen([120.0, 60.0], 0.8));
        for k in 1..=40 {
            self.pointer_move(self.pen([120.0 + k as f32 * 5.0, 60.0 + k as f32 * 4.0], 0.8));
            if k % 4 == 0 {
                self.test_frame();
            }
        }
        let live = self.canvas.read_composite(&mut self.gpu);
        self.pointer_up(self.pen([320.0, 220.0], 0.8));
        self.test_frame();
        let (after, fresh) = self.style_twice();
        let (d_live, d_full) = (biggest_diff(&live, &after), biggest_diff(&after, &fresh));
        let changed = biggest_diff(&before, &after);
        check(r, changed > 100 && d_live <= 3 && d_full <= 3, &format!("effects follow the brush while painting: live against finished {d_live}/255, updated piece by piece against made at once {d_full}/255"));
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = biggest_diff(&before, &self.canvas.read_composite(&mut self.gpu));
        self.actions.push(Action::Undo);
        self.test_frame();
        let older = self.canvas.active_style().is_some_and(|s| s.fx[style::INNER_SHADOW].on);
        self.actions.push(Action::Redo);
        self.test_frame();
        let redone = biggest_diff(&before, &self.canvas.read_composite(&mut self.gpu));
        check(r, back <= 2 && older && redone <= 2, &format!("undo takes back the stroke with its effects, then the style, redo brings it back ({back}, {redone})"));

        // ---------- mask, moving ----------
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [200.0, 300.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::AddMask);
        self.actions.push(Action::Deselect);
        self.put_style(|s| {
            let f = &mut s.fx[style::STROKE];
            (f.on, f.size, f.color) = (true, 10.0, RED);
        });
        let m = [(205, 150), (212, 150), (195, 150)].map(|(x, y)| self.comp_px(x, y));
        check(r, near(m[0], [255, 0, 0], 2) && near(m[1], [255; 3], 2) && near(m[2], [0, 0, 255], 2), &format!("effects follow the layer mask {m:?}"));
        self.actions.push(Action::DeleteMask);
        self.test_frame();
        let id = self.canvas.layers[self.canvas.active].id;
        self.canvas.move_offset = Some((id, [40, 20]));
        self.canvas.mark_all_dirty();
        let live = self.canvas.read_composite(&mut self.gpu);
        self.canvas.commit_move(&mut self.gpu);
        let done = self.canvas.read_composite(&mut self.gpu);
        let at = self.comp_px(295, 150);
        check(r, biggest_diff(&live, &done) <= 1 && near(at, [255, 0, 0], 2), &format!("effects move with the layer {at:?}"));
        self.actions.push(Action::Undo);
        self.test_frame();

        // ---------- copy, paste, hide, clear ----------
        self.actions.push(Action::CopyStyle);
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([20.0, 20.0], [60.0, 60.0], [0.0, 0.0, 0.0]);
        self.actions.push(Action::PasteStyle);
        self.test_frame();
        let pasted = self.comp_px(65, 40);
        self.actions.push(Action::ToggleStyle);
        self.test_frame();
        let hidden = (self.comp_px(65, 40), self.canvas.layers[self.canvas.active].style.as_ref().map(|s| s.bytes()));
        self.actions.push(Action::ToggleStyle);
        self.test_frame();
        let shown = self.comp_px(65, 40);
        self.actions.push(Action::ClearStyle);
        self.test_frame();
        let cleared = (self.comp_px(65, 40), self.canvas.active_style().is_none());
        check(
            r,
            near(pasted, [255, 0, 0], 2) && near(hidden.0, [255; 3], 2) && hidden.1 == Some(0) && near(shown, [255, 0, 0], 2) && near(cleared.0, [255; 3], 2) && cleared.1,
            "a style can be copied to another layer, hidden (its pictures are freed), shown and cleared",
        );
        self.actions.push(Action::Undo);
        self.test_frame();

        // ---------- saving ----------
        let all = |s: &mut Style| {
            for (k, f) in s.fx.iter_mut().enumerate() {
                (f.on, f.opacity, f.size) = (true, 0.5, 4.0 + k as f32);
            }
            s.fx[style::STROKE].pos = style::CENTER;
        };
        self.put_style(all);
        let styles: Vec<Option<Style>> = self.canvas.layers.iter().map(|l| l.style.as_ref().map(|s| s.set.clone())).collect();
        let look = self.canvas.read_composite(&mut self.gpu);
        for name in ["style.fude", "style.psd"] {
            let path = dir.join(name);
            let doc = self.collect_doc();
            let saved = if name.ends_with("psd") { {
                let merged = self.canvas.read_composite_raw(&mut self.gpu);
                crate::io::export_psd(&path, &doc, merged)
            } } else { crate::io::save_fude(&path, &doc) };
            drop(doc);
            self.open_path(path);
            self.test_frame();
            let back: Vec<Option<Style>> = self.canvas.layers.iter().map(|l| l.style.as_ref().map(|s| s.set.clone())).collect();
            let d = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
            let same = back.len() == styles.len() && back.iter().zip(&styles).all(|(a, b)| match (a, b) {
                (Some(a), Some(b)) => (0..style::COUNT).filter(|&k| b.fx[k].on).all(|k| {
                    let (a, b) = (a.fx[k], b.fx[k]);
                    (a.on, a.blend, a.pos, a.shift()) == (b.on, b.blend, b.pos, b.shift()) && (k == style::OVERLAY || (a.size - b.size).abs() < 0.01) && (a.opacity - b.opacity).abs() < 0.01
                }),
                (a, b) => a.is_none() && b.is_none(),
            });
            check(r, saved.is_ok() && same && d <= 2, &format!("{name}: styles come back as settings and look the same ({d}/255){}", if same { "" } else { " settings differ" }));
        }

        // ---------- merging ----------
        let top = self.canvas.layers.len() - 1;
        self.canvas.active = top;
        self.actions.push(Action::RasterizeStyle);
        self.test_frame();
        let raster = (biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu)), self.canvas.active_style().is_none());
        self.actions.push(Action::Undo);
        self.test_frame();
        let n = self.canvas.layers.len();
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let merged = (biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu)), self.canvas.layers.len() == n - 1);
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        let count = self.canvas.layers.iter().filter(|l| l.style.is_some()).count();
        // Effects blend with each other and the page, which one normal layer cannot keep.
        check(
            r,
            raster.1 && merged.1 && undone <= 2 && count == 2,
            &format!("rasterize and merge down turn styles into pixels and undo brings them back (difference to the live look {}, {}, {undone})", raster.0, merged.0),
        );
        self.put_style(|s| {
            for k in [style::OVERLAY, style::STROKE] {
                s.fx[k].on = true;
            }
        });
        let look = self.canvas.read_composite(&mut self.gpu);
        self.actions.push(Action::RasterizeStyle);
        self.test_frame();
        let d = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        self.actions.push(Action::Undo);
        self.actions.push(Action::GroupLayer);
        self.test_frame();
        let g = self.canvas.active;
        self.canvas.layers[g].visible = false;
        self.actions.push(Action::MergeDown);
        self.test_frame();
        self.canvas.layers[g - 1].visible = true;
        self.canvas.mark_all_dirty();
        let flat = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        check(r, d <= 2 && flat <= 2, &format!("plain styles rasterize without a visible change ({d}/255), also when a hidden group is flattened ({flat}/255)"));

        // ---------- the window ----------
        self.style_page();
        self.actions.push(Action::StyleDialog);
        self.test_frame();
        let opened = matches!(self.dialog, Dialog::Style { .. });
        let mut s = Style::default();
        s.fx[style::SHADOW].on = true;
        s.fx[style::STROKE].on = true;
        s.fx[style::STROKE].color = RED;
        s.fx[style::GLOW].on = true;
        let id = self.canvas.layers[self.canvas.active].id;
        self.canvas.preview_style(id, Some(s.clone()));
        if let Dialog::Style { set, .. } = &mut self.dialog {
            **set = s;
        }
        let steps = self.canvas.undo.len();
        // Lets the window fade in.
        (0..20).for_each(|_| drop(self.test_frame()));
        let _ = self.shot(&dir.join("style.png"));
        let live = near(self.comp_px(148, 150), [255, 0, 0], 2);
        self.style_done(false);
        self.test_frame();
        let cancelled = self.canvas.active_style().is_none() && near(self.comp_px(148, 150), [255; 3], 2) && self.canvas.undo.len() == steps;
        self.actions.push(Action::StyleDialog);
        self.test_frame();
        let mut s = Style::default();
        s.fx[style::STROKE].on = true;
        self.canvas.preview_style(id, Some(s));
        self.style_done(true);
        self.test_frame();
        check(r, opened && live && cancelled && self.canvas.undo.len() == steps + 1, "the style window shows changes live, cancel puts the old look back, apply is one step");

        // ---------- time ----------
        self.new_document(3000, 2000, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fill_rect([800.0, 500.0], [2200.0, 1500.0], [0.2, 0.3, 0.8]);
        let run = |app: &mut App| {
            app.test_frame();
            let _ = app.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            app.brush.size = 40.0;
            app.pointer_down(app.pen([1000.0, 1000.0], 0.6));
            app.test_frame();
            let _ = app.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            let t0 = Instant::now();
            for k in 1..=60 {
                app.pointer_move(app.pen([1000.0 + k as f32 * 8.0, 1000.0], 0.6));
                app.test_frame();
            }
            let _ = app.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            let ms = t0.elapsed().as_secs_f32() * 1000.0 / 60.0;
            app.pointer_up(app.pen([1480.0, 1000.0], 0.6));
            app.test_frame();
            ms
        };
        let plain = run(self);
        let t0 = Instant::now();
        self.put_style(|s| {
            for k in [style::SHADOW, style::INNER_GLOW, style::STROKE] {
                s.fx[k].on = true;
            }
        });
        let _ = self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let first = t0.elapsed().as_secs_f32() * 1000.0;
        // The best of a few runs, so other work on the machine does not count.
        let mut styled = run(self);
        for _ in 0..4 {
            if styled < plain + 12.0 {
                break;
            }
            styled = styled.min(run(self));
        }
        check(
            r,
            styled < plain + 12.0,
            &format!("painting on a layer with shadow, inner glow and stroke at 3000 x 2000: {styled:.1} ms per frame (without {plain:.1} ms), making all effects at once {first:.0} ms"),
        );
        self.style_page();
        self.canvas.style_idle(&mut self.gpu);
    }
}
