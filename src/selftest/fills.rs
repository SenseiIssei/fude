//! Self test of fill layers.

use std::path::Path;
use std::time::Instant;

use super::styles::{biggest_diff, near};
use crate::app::{Action, App, Dialog, Tool};
use crate::fill::{Fill, Tile};
use crate::style;

impl App {
    fn new_fill(&mut self, k: u8, set: impl FnOnce(&mut Fill)) {
        self.actions.push(Action::NewFill(k));
        self.test_frame();
        let l = &self.canvas.layers[self.canvas.active];
        let (id, mut f) = (l.id, l.fill.as_deref().cloned().unwrap_or(Fill::Color([0.0; 3])));
        set(&mut f);
        self.canvas.set_fill(&self.gpu, id, f);
        self.fill_done(true);
        self.test_frame();
    }

    pub(super) fn fill_layers(&mut self, dir: &Path, r: &mut String, check: &mut dyn FnMut(&mut String, bool, &str)) {
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        // ---------- colour, window, undo ----------
        self.set_color([1.0, 0.0, 0.0]);
        self.bg = [0.0, 0.0, 1.0];
        let n0 = self.canvas.layers.len();
        self.actions.push(Action::NewFill(0));
        self.test_frame();
        let opened = matches!(self.dialog, Dialog::Fill(_));
        let bytes = self.canvas.layers[self.canvas.active].tex.bytes();
        let red = self.comp_px(200, 150);
        self.fill_done(false);
        self.test_frame();
        let gone = self.canvas.layers.len() == n0 && self.canvas.redo.is_empty();
        check(r, opened && near(red, [255, 0, 0], 0) && bytes == self.canvas.depth.bytes() as u64 && gone, &format!("a colour fill layer covers the picture with a {bytes} byte texture; cancel takes the new layer away"));
        self.new_fill(0, |f| *f = Fill::Color([0.0, 1.0, 0.0]));
        let green = self.comp_px(200, 150);
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.comp_px(200, 150);
        self.actions.push(Action::Undo);
        self.test_frame();
        let none = self.comp_px(200, 150);
        self.actions.push(Action::Redo);
        self.actions.push(Action::Redo);
        self.test_frame();
        let again = self.comp_px(200, 150);
        check(
            r,
            near(green, [0, 255, 0], 0) && near(back, [255, 0, 0], 0) && near(none, [255; 3], 0) && near(again, [0, 255, 0], 0),
            "fill settings and the new layer are one undo step each",
        );

        // ---------- mask ----------
        self.tool = Tool::Brush;
        self.brush = crate::brush::Brush { size: 60.0, smoothing: 0.0, ..crate::brush::Brush::base("Test") };
        self.set_color([0.0; 3]);
        self.test_stroke(150.0, 50.0, 350.0, 0.0);
        self.test_frame();
        let l = &self.canvas.layers[self.canvas.active];
        let ok = l.mask.is_some() && l.tex.bytes() == self.canvas.depth.bytes() as u64;
        let (hidden, shown) = (self.comp_px(200, 150), self.comp_px(200, 50));
        check(r, ok && near(hidden, [255; 3], 2) && near(shown, [0, 255, 0], 2), &format!("painting on a fill layer paints its mask ({hidden:?}, {shown:?})"));
        self.actions.push(Action::FillFg);
        self.actions.push(Action::Filter(crate::app::FilterKind::Blur));
        self.test_frame();
        check(r, self.status.contains("fill layer") && matches!(self.dialog, Dialog::None), "pixel tools explain that a fill layer has none");

        // ---------- gradient ----------
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        self.set_color([1.0, 0.0, 0.0]);
        self.new_fill(1, |f| {
            if let Fill::Gradient(g) = f {
                g.angle = 0.0;
            }
        });
        let g = [0, 100, 200, 300, 399].map(|x| self.comp_px(x, 77));
        let ok = (0..5).all(|k| {
            let t = ([0.0, 100.0, 200.0, 300.0, 399.0][k] + 0.5) / 400.0;
            near(g[k], [(255.0 * (1.0 - t)) as u8, 0, (255.0 * t) as u8], 2)
        });
        let bytes = self.canvas.layers[self.canvas.active].tex.bytes();
        check(r, ok && bytes == 256 * self.canvas.depth.bytes() as u64, &format!("a linear gradient runs from edge to edge ({bytes} bytes) {}", if ok { String::new() } else { format!("{g:?}") }));
        let id = self.canvas.layers[self.canvas.active].id;
        let mut seen = Vec::new();
        for shape in 1..5u8 {
            let Some(Fill::Gradient(mut g)) = self.canvas.active_fill().cloned() else { break };
            g.shape = shape;
            self.canvas.set_fill(&self.gpu, id, Fill::Gradient(g));
            seen.push([(200, 150), (300, 150), (200, 75), (100, 150), (300, 200)].map(|(x, y)| self.comp_px(x, y)[2]));
        }
        // Blue grows with t: distance 100 of 200 is the middle.
        let want: [[i32; 5]; 4] = [[0, 128, 96, 128, 143], [-1, -1, 64, 128, 237], [0, 128, 0, 128, 128], [0, 128, 96, 128, 191]];
        let ok = seen.len() == 4 && seen.iter().zip(&want).all(|(s, w)| s.iter().zip(w).all(|(a, b)| *b < 0 || (*a as i32 - b).abs() <= 3));
        check(r, ok, &format!("radial, angle, reflected and diamond gradients {}", if ok { String::new() } else { format!("{seen:?}") }));
        // Turned with the picture.
        let Some(Fill::Gradient(mut g)) = self.canvas.active_fill().cloned() else { return };
        g.shape = 0;
        g.stops[1].1 = [0.0, 0.0, 1.0, 0.0];
        self.canvas.set_fill(&self.gpu, id, Fill::Gradient(g));
        let clear = self.comp_px(399, 10);
        let look = self.canvas.read_composite(&mut self.gpu);
        self.actions.push(Action::Reorient(1));
        self.test_frame();
        let turned = self.canvas.read_composite(&mut self.gpu);
        let worst = (0..300usize).flat_map(|y| (0..400usize).map(move |x| (x, y))).map(|(x, y)| {
            let (a, b) = ((y * 400 + x) * 4, (x * 300 + 299 - y) * 4);
            biggest_diff(&look[a..a + 4], &turned[b..b + 4])
        });
        let worst = worst.max().unwrap_or(255);
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        check(r, near(clear, [255; 3], 2) && worst <= 2 && undone <= 1, &format!("gradients fade to nothing and turn with the picture ({worst}, undo {undone})"));

        // ---------- pattern ----------
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        self.set_color([0.0; 3]);
        self.new_fill(2, |f| {
            if let Fill::Pattern(p) = f {
                (p.tile, p.bg) = (Tile::Drawn(3), [1.0, 1.0, 0.0, 1.0]);
            }
        });
        let c = [(4, 4), (12, 4), (4, 12), (36, 4), (268, 196)].map(|(x, y)| self.comp_px(x, y));
        let ok = near(c[0], [0; 3], 2) && near(c[1], [255, 255, 0], 2) && near(c[2], [255, 255, 0], 2) && near(c[3], [0; 3], 2) && near(c[4], self.comp_px(12, 4)[..3].try_into().unwrap_or([0; 3]), 2);
        check(r, ok, &format!("a drawn pattern repeats every 32 px in two colours {}", if ok { String::new() } else { format!("{c:?}") }));
        // A pattern from the picture repeats it pixel for pixel.
        self.new_document(64, 48, None);
        self.test_frame();
        self.fill_rect([0.0, 0.0], [10.0, 9.0], [1.0, 0.0, 0.0]);
        self.fill_rect([3.0, 2.0], [6.0, 7.0], [0.0, 0.4, 1.0]);
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [10.0, 9.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::DefinePattern);
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.new_fill(2, |_| {});
        let px = self.canvas.read_composite(&mut self.gpu);
        let ok = (0..48usize).all(|y| (0..64usize).all(|x| {
            let i = (y * 64 + x) * 4;
            let want: [u8; 3] = if (3..6).contains(&(x % 10)) && (2..7).contains(&(y % 9)) { [0, 102, 255] } else { [255, 0, 0] };
            px[i..i + 3] == want
        }));
        let l = &self.canvas.layers[self.canvas.active];
        check(r, ok && (l.tex.w, l.tex.h) == (10, 9), "a pattern defined from the selection repeats it exactly and keeps only one tile");

        // ---------- everything together: style, saving, rasterizing ----------
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        self.set_color([0.2, 0.3, 0.9]);
        self.new_fill(1, |_| {});
        self.apply_selection(crate::raster::rect_poly([60.0, 60.0], [180.0, 200.0]), crate::raster::SelMode::Replace);
        self.new_fill(0, |f| *f = Fill::Color([1.0, 0.8, 0.0]));
        self.apply_selection(crate::raster::rect_poly([200.0, 80.0], [360.0, 260.0]), crate::raster::SelMode::Replace);
        self.new_fill(2, |f| {
            if let Fill::Pattern(p) = f {
                (p.tile, p.scale, p.angle) = (Tile::Drawn(6), 1.3, 20.0);
            }
        });
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.canvas.active -= 1;
        let mut s = style::Style::default();
        s.fx[style::STROKE].on = true;
        (s.fx[style::STROKE].size, s.fx[style::STROKE].color) = (8.0, [1.0, 0.0, 0.0]);
        self.canvas.apply_style(Some(s), "Layer style");
        self.test_frame();
        let edge = (self.comp_px(56, 100), self.comp_px(120, 120));
        self.canvas.style_idle(&mut self.gpu);
        let idle = self.canvas.style_bytes();
        check(r, near(edge.0, [255, 0, 0], 2) && near(edge.1, [255, 204, 0], 2) && idle < 30000, &format!("a masked fill layer takes a layer style ({idle} bytes at rest)"));
        for g in 0..3 {
            if let Some(k) = self.ui.dock.groups[g].iter().position(|p| *p == crate::ui::Pane::Layers) {
                self.ui.dock.open[g] = k;
                self.ui.dock.folded[g] = false;
            }
        }
        let base = self.canvas.layers.iter().position(|l| l.fill.is_some()).unwrap_or(0);
        self.canvas.active = base;
        self.actions.push(Action::EditFill);
        (0..20).for_each(|_| drop(self.test_frame()));
        let _ = self.shot(&dir.join("fill.png"));
        self.fill_done(false);
        self.test_frame();
        let look = self.canvas.read_composite(&mut self.gpu);
        let fills: Vec<Option<Fill>> = self.canvas.layers.iter().map(|l| l.fill.as_deref().cloned()).collect();
        let path = dir.join("fill.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc());
        let kb = std::fs::metadata(&path).map_or(0, |m| m.len() / 1024);
        self.open_path(path);
        self.test_frame();
        let same = fills == self.canvas.layers.iter().map(|l| l.fill.as_deref().cloned()).collect::<Vec<_>>();
        let d = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        check(r, saved.is_ok() && same && d <= 1, &format!("fill layers survive saving and opening ({d}/255, file {kb} KB)"));
        let psd = dir.join("fill.psd");
        let mut doc = self.collect_doc();
        self.bake_for_export(&mut doc, true);
        // Without a mask Photoshop gets a real fill layer, with one its pixels.
        let saved = crate::io::export_psd(&psd, &doc, look.clone());
        drop(doc);
        self.open_path(psd);
        self.test_frame();
        let kinds: Vec<bool> = self.canvas.layers.iter().map(|l| l.fill.is_some()).collect();
        let d = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        check(r, saved.is_ok() && d <= 2 && kinds.iter().enumerate().all(|(i, k)| *k == (i == base)), &format!("PSD keeps an unmasked gradient as a fill layer and the others as pixels ({d}/255, {kinds:?})"));
        self.open_path(dir.join("fill.fude"));
        self.test_frame();
        let mut worst = 0;
        for i in base..base + 3 {
            self.canvas.active = i;
            self.actions.push(Action::RasterizeLayer);
            self.test_frame();
            worst = worst.max(biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu)));
        }
        let plain = self.canvas.layers.iter().all(|l| l.fill.is_none() && l.pixels());
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = self.canvas.layers[base + 2].fill.is_some() && biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu)) <= 1;
        self.canvas.active = base + 2;
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let merged = biggest_diff(&look, &self.canvas.read_composite(&mut self.gpu));
        check(r, plain && worst <= 1 && undone && merged <= 2, &format!("rasterizing and merging fill layers changes nothing you see ({worst}, {merged})"));

        // ---------- time ----------
        self.new_document(3000, 2000, Some([1.0; 3]));
        self.test_frame();
        self.new_fill(2, |f| {
            if let Fill::Pattern(p) = f {
                p.scale = 0.5;
            }
        });
        let id = self.canvas.layers[self.canvas.active].id;
        let _ = self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let t0 = Instant::now();
        for k in 0..30 {
            if let Some(Fill::Pattern(mut p)) = self.canvas.active_fill().cloned() {
                p.angle = k as f32;
                self.canvas.set_fill(&self.gpu, id, Fill::Pattern(p));
            }
            self.test_frame();
        }
        let _ = self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let ms = t0.elapsed().as_secs_f32() * 1000.0 / 30.0;
        let bytes = self.canvas.layers[self.canvas.active].tex.bytes() / 1024;
        check(r, ms < 200.0, &format!("a pattern fill on 3000 x 2000 px: {ms:.1} ms per change with a frame, {bytes} KB of texture"));
        self.style_page();
    }
}
