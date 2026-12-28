//! Self test of paths, joined shapes, SVG, comic panels, lines and screentone.

use std::path::Path as File;

use super::styles::{biggest_diff, near};
use super::words::{ink, painted};
use crate::app::{Action, App, ShapeKind, Tool};
use crate::pathui::{Cmd, set_taper};
use crate::source::Source;
use crate::vector::{Path, Vector};

const W: usize = 400;

impl App {
    fn path_cmd(&mut self, c: Cmd) {
        self.actions.push(Action::Path(c));
        self.test_frame();
    }

    fn undo_once(&mut self) {
        self.actions.push(Action::Undo);
        self.test_frame();
    }

    fn area(&mut self) -> usize {
        self.seen().chunks_exact(4).filter(|p| painted(p)).count()
    }

    fn blank_page(&mut self) {
        self.new_document(W as u32, 300, Some([1.0; 3]));
        self.test_frame();
        self.set_color([0.0; 3]);
        self.bg = [0.0; 3];
        self.tool = Tool::Shape;
        self.vector.shapes = true;
        self.vector.look = Vector { fill_on: true, line_on: false, sharp: true, ..Default::default() };
    }

    pub(super) fn path_tools(&mut self, dir: &File, r: &mut String, check: &mut dyn FnMut(&mut String, bool, &str)) {
        // ---------- joining ----------
        self.blank_page();
        self.shape = ShapeKind::Rect;
        self.path_drag(&[[50.0, 50.0], [150.0, 150.0]]);
        self.path_drag(&[[100.0, 100.0], [200.0, 200.0]]);
        let before = self.seen();
        let n = self.canvas.layers.len();
        let mut got = Vec::new();
        for k in 0..4 {
            self.path_cmd(Cmd::Join(k));
            let one = self.canvas.layers.len() == n - 1 && self.canvas.active_vector().is_some();
            got.push((self.area(), one));
            self.undo_once();
        }
        let same = biggest_diff(&before, &self.seen()) == 0 && self.canvas.layers.len() == n;
        let want = [17500, 7500, 2500, 15000];
        let ok = got.iter().zip(want).all(|(g, w)| g.1 && g.0.abs_diff(w) <= 20);
        check(r, ok && same, &format!("unite, subtract, intersect, exclude two squares of 10000 px, one undo step each ({got:?}, {same})"));

        // ---------- polygon, star, rounded corners ----------
        self.blank_page();
        let mut areas = Vec::new();
        for (kind, round) in [(ShapeKind::Polygon, 0.0), (ShapeKind::Star, 0.0), (ShapeKind::Rect, 0.0), (ShapeKind::Rect, 30.0)] {
            self.shape = kind;
            (self.vector.extra.sides, self.vector.extra.inner, self.vector.extra.round) = (6, 0.5, round);
            self.path_drag(&[[100.0, 50.0], [200.0, 100.0], [300.0, 250.0]]);
            areas.push(self.area() as f32);
            self.undo_once();
        }
        self.vector.extra.round = 0.0;
        // A hexagon that just fits, a star, a square with and without four round corners.
        let lost = areas[2] - areas[3];
        let ok = areas[2] == 40000.0 && (areas[0] - 25981.0).abs() < 4100.0 && areas[1] < areas[0] * 0.75 && (lost - 900.0 * (4.0 - std::f32::consts::PI)).abs() < 30.0;
        check(r, ok, &format!("polygon, star and rounded corners cover what they should ({areas:?})"));

        // ---------- dashes, ends, width along the line ----------
        self.blank_page();
        let line = |a: &mut App, f: &dyn Fn(&mut Vector)| {
            let mut v = Vector { paths: vec![Path::line([100.0, 150.0], [300.0, 150.0])], fill_on: false, line_on: true, width: 20.0, cap: 2, ..Default::default() };
            f(&mut v);
            a.canvas.add_vector(&a.gpu, v);
            a.test_frame();
            let n = a.area();
            a.undo_once();
            n
        };
        let flat = line(self, &|_| {});
        let square = line(self, &|v| v.cap = 3);
        let round = line(self, &|v| v.cap = 1);
        let dash = line(self, &|v| v.dash = [1.0, 1.0]);
        let thin = line(self, &|v| set_taper(&mut v.paths[0], 1));
        let tip = line(self, &|v| v.tips = [false, true]);
        let ok = flat == 4000 && square == 4400 && round.abs_diff(4314) < 20 && dash.abs_diff(2000) <= 220 && (2400..3900).contains(&thin) && tip > flat;
        check(r, ok, &format!("line ends, dashes, a width that changes, arrow ({flat}, {square}, {round}, {dash}, {thin}, {tip})"));

        // ---------- path and selection ----------
        self.blank_page();
        self.shape = ShapeKind::Ellipse;
        self.path_drag(&[[100.0, 50.0], [200.0, 100.0], [300.0, 250.0]]);
        let disc = self.seen();
        self.path_cmd(Cmd::ToSelection);
        let sum = |a: &App| a.canvas.sel.as_ref().map_or(0, |s| s.mask.iter().map(|v| *v as u64).sum::<u64>() / 255);
        let there = sum(self);
        self.path_cmd(Cmd::FromSelection);
        self.actions.push(Action::Deselect);
        self.test_frame();
        let v = self.canvas.active_vector().cloned().unwrap_or_default();
        let pts = v.paths.first().map_or(0, |p| p.pts.len());
        let below = self.canvas.active - 1;
        self.canvas.layers[below].visible = false;
        self.canvas.mark_all_dirty();
        let far = self.seen().chunks_exact(4).zip(disc.chunks_exact(4)).filter(|(a, b)| biggest_diff(a, b) > 160).count();
        check(r, there.abs_diff(31416) < 40 && v.paths.len() == 1 && pts <= 16 && far < 60, &format!("path to selection ({there} px of 31416) and back to a path of {pts} points ({far} px differ much)"));

        // ---------- the brush along a path, filling ----------
        self.blank_page();
        self.shape = ShapeKind::Line;
        self.vector.look = Vector { fill_on: false, line_on: true, width: 1.0, ..Default::default() };
        self.path_drag(&[[50.0, 150.0], [200.0, 150.0], [350.0, 150.0]]);
        self.brush = self.brushes[0].clone();
        (self.brush.size, self.brush.smudge) = (24.0, false);
        let n = self.canvas.layers.len();
        let steps = self.canvas.undo.len();
        self.path_cmd(Cmd::Stroke);
        let own = self.canvas.layers.len() == n + 1 && self.canvas.undo.len() == steps + 1 && self.canvas.active_source().is_none();
        let _ = self.shot(&dir.join("path-brush.png"));
        let px = self.seen();
        let tall = |px: &[u8], x: usize| (0..300).filter(|y| px[(y * W + x) * 4] < 200).count();
        let (mid, end) = (tall(&px, 200), tall(&px, 54));
        self.undo_once();
        let undone = self.canvas.layers.len() == n && self.canvas.undo.len() == steps;
        check(r, own && undone && mid >= 8 && end < mid, &format!("the brush draws along a path with thin ends on its own layer, one undo step ({own}, {undone}, {mid} px in the middle, {end} at the end)"));
        self.blank_page();
        self.shape = ShapeKind::Rect;
        self.vector.look = Vector { fill_on: false, line_on: true, width: 2.0, ..Default::default() };
        self.path_drag(&[[100.0, 100.0], [200.0, 200.0]]);
        self.set_color([0.0, 0.0, 1.0]);
        self.path_cmd(Cmd::Fill);
        let c = self.comp_px(150, 150);
        check(r, near(c, [0, 0, 255], 0) && self.canvas.active_source().is_none(), &format!("a path is filled with the foreground colour ({c:?})"));

        // ---------- SVG ----------
        self.blank_page();
        for (k, c) in [(ShapeKind::Ellipse, [1.0, 0.0, 0.0]), (ShapeKind::Star, [0.0, 0.5, 0.0])] {
            self.shape = k;
            self.bg = c;
            self.vector.look = Vector { fill_on: true, line_on: true, width: 5.0, ..Default::default() };
            self.path_drag(&[[60.0, 60.0], [200.0, 100.0], [220.0, 240.0]]);
        }
        let i = self.canvas.active;
        self.canvas.layers[i].opacity = 0.5;
        self.canvas.mark_all_dirty();
        let shown = self.seen();
        let (svg, left) = self.svg_text();
        let file = dir.join("shapes.svg");
        let _ = std::fs::write(&file, &svg);
        self.blank_page();
        let steps = self.canvas.undo.len();
        self.place_svg(&file);
        self.test_frame();
        let back = self.seen();
        let (d, n) = (biggest_diff(&shown, &back), self.canvas.layers.iter().filter(|l| l.source.is_some()).count());
        let one = self.canvas.undo.len() == steps + 1;
        self.undo_once();
        let empty = self.area() == 0;
        check(r, d <= 3 && n == 2 && one && empty && left == ["painted and file layers"], &format!("SVG written and read again looks the same ({d}/255, {n} shapes, {one}, {empty}, left out {left:?})"));
        let _ = std::fs::write(&file, "<svg><path");
        self.place_svg(&file);
        check(r, self.status_text().contains("could not be read"), "a damaged SVG file gives a message");
    }

    pub(super) fn comic_tools(&mut self, dir: &File, r: &mut String, check: &mut dyn FnMut(&mut String, bool, &str)) {
        self.blank_page();
        self.bg = [1.0; 3];
        self.tool = Tool::Panel;
        self.vector.comic.cut = false;
        self.vector.comic.gutter = [20.0, 10.0];
        self.vector.comic.border = 4.0;
        self.path_drag(&[[50.0, 50.0], [200.0, 100.0], [350.0, 250.0]]);
        let g = self.canvas.layers[self.canvas.active].id;
        let made = self.canvas.panel_of(g).is_some() && near(self.comp_px(50, 150), [0; 3], 0) && near(self.comp_px(200, 150), [255; 3], 0);
        // A layer inside, painted across the edge.
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let inside = self.canvas.layers[self.canvas.active].parent == g && self.canvas.layers[self.canvas.active].clip;
        self.set_color([1.0, 0.0, 0.0]);
        self.tool = Tool::Brush;
        self.brush = self.brushes[0].clone();
        (self.brush.size, self.brush.smudge) = (30.0, false);
        self.test_stroke(150.0, 5.0, 395.0, 0.0);
        self.test_frame();
        let (out, on, edge) = (self.comp_px(20, 150), self.comp_px(200, 150), self.comp_px(50, 150));
        let ok = near(out, [255; 3], 0) && on[0] > 200 && on[1] < 120 && near(edge, [0; 3], 0);
        check(r, made && inside && ok, &format!("a panel is the mask of what is painted in it, its border stays on top ({made}, {inside}, {out:?}, {on:?}, {edge:?})"));

        // ---------- cutting ----------
        let whole = self.seen();
        let layers = self.canvas.layers.len();
        self.tool = Tool::Panel;
        self.vector.comic.cut = true;
        self.path_drag(&[[230.0, 20.0], [230.0, 100.0], [230.0, 280.0]]);
        let two = self.canvas.layers.len() == layers + 3;
        let gap = [self.comp_px(230, 120), self.comp_px(230, 150)];
        let borders = [self.comp_px(225, 120), self.comp_px(235, 120)];
        let far = self.comp_px(300, 150);
        let _ = self.shot(&dir.join("panels.png"));
        let ok = gap.iter().all(|p| near(*p, [255; 3], 0)) && borders.iter().all(|p| p[0] < 140) && near(far, [255; 3], 0) && self.comp_px(150, 150)[1] < 120;
        self.undo_once();
        let undone = biggest_diff(&whole, &self.seen());
        check(r, two && ok && undone == 0, &format!("the cut leaves a gutter of 10 px, the drawing stays in the larger panel ({two}, {gap:?}, {borders:?}, {far:?}, undo {undone})"));
        // Askew: both parts keep straight borders along the cut.
        self.path_drag(&[[150.0, 20.0], [200.0, 100.0], [250.0, 280.0]]);
        let askew = self.canvas.layers.len() == layers + 3 && near(self.comp_px(200, 150), [255; 3], 0);
        self.undo_once();
        self.path_drag(&[[5.0, 20.0], [10.0, 100.0], [15.0, 280.0]]);
        let missed = self.canvas.layers.len() == layers && self.status_text().contains("across a panel");
        check(r, askew && missed, &format!("askew cuts work, a line beside the panel cuts nothing ({askew}, {missed})"));

        // ---------- grid, saving ----------
        self.blank_page();
        self.bg = [1.0; 3];
        self.vector.comic.grid = [3, 2];
        self.path_cmd(Cmd::Panels);
        let count = |a: &App| a.canvas.layers.iter().filter(|l| l.group && a.canvas.panel_of(l.id).is_some()).count();
        let n = count(self);
        let look = self.seen();
        let path = dir.join("panels.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
        self.open_path(path);
        self.test_frame();
        let kept = count(self) == 6 && biggest_diff(&look, &self.seen()) == 0;
        check(r, n == 6 && saved && kept, &format!("a page of 3 x 2 panels, the same after saving and opening ({n}, {kept})"));

        // ---------- lines ----------
        self.blank_page();
        for (speed, name) in [(false, "Focus lines"), (true, "Speed lines")] {
            let steps = self.canvas.undo.len();
            self.path_cmd(Cmd::Rays(speed));
            let own = matches!(self.canvas.active_source(), Some(Source::Rays(_)));
            let all = self.area();
            let hole = self.comp_px(200, 150);
            let _ = self.shot(&dir.join(if speed { "speed.png" } else { "focus.png" }));
            let before = self.seen();
            // The middle follows the drag, as one undo step.
            self.path_drag(&[[200.0, 150.0], [150.0, 100.0], [100.0, 80.0]]);
            let moved = biggest_diff(&before, &self.seen()) > 200 && self.canvas.undo.len() == steps + 2;
            self.undo_once();
            let back = biggest_diff(&before, &self.seen());
            self.undo_once();
            check(r, own && all > 1500 && (speed || near(hole, [255; 3], 0)) && moved && back == 0, &format!("{name}: {all} px of ink, clear in the middle, moved by hand ({own}, {hole:?}, {moved}, {back})"));
        }

        // ---------- screentone ----------
        self.blank_page();
        let mut cover = Vec::new();
        for lines in [false, true] {
            for density in [10u8, 50, 80] {
                use crate::fill::{Fill, Pattern, Tile};
                let p = Pattern { tile: Tile::Tone { lines, density }, fg: [0.0, 0.0, 0.0, 1.0], bg: [0.0; 4], scale: 1.0, angle: 0.0, offset: [0.0; 2] };
                self.canvas.add_fill(&self.gpu, Fill::Pattern(p));
                self.test_frame();
                let px = self.seen();
                let dark = px.chunks_exact(4).map(|p| 255 - p[0] as u64).sum::<u64>() as f32 / (255.0 * (px.len() / 4) as f32);
                cover.push((density, (dark * 100.0).round() as i32));
                self.undo_once();
            }
        }
        let ok = cover.iter().all(|(d, c)| (*d as i32 - c).abs() <= 2);
        check(r, ok, &format!("screentone covers the density it is set to, in % ({cover:?})"));
        self.path_cmd(Cmd::Tone);
        let open = self.canvas.active_fill().is_some();
        for _ in 0..12 {
            self.test_frame();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let _ = self.shot(&dir.join("tone.png"));
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        check(r, open && ink(&self.seen(), W, painted).is_some(), "screentone comes as a fill layer from the menu");
    }
}
