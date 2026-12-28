//! Self test of working on several layers, of groups with masks and styles, and of the
//! rest of the layers panel (part 11).

use std::path::Path;

use super::styles::{biggest_diff, near};
use crate::app::{Action, App, ShapeKind, Tool};
use crate::canvas::XMode;
use crate::style;
use crate::vector::Vector;

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

const INK: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.8, 0.0], [0.0, 0.0, 1.0]];

impl App {
    fn page_px(&mut self) -> Vec<u8> {
        self.canvas.read_composite(&mut self.gpu)
    }

    /// A white page with a red, a green and a blue square on layers "A", "B" and "C",
    /// 60 pixels wide, at x = 40, 140 and 240. Returns their ids.
    fn three_layers(&mut self) -> [u64; 3] {
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        let mut ids = [0; 3];
        for (k, name) in ["A", "B", "C"].into_iter().enumerate() {
            if k > 0 || self.canvas.layers.len() < 2 {
                self.act(Action::NewLayer);
            }
            let x = 40.0 + 100.0 * k as f32;
            self.fill_rect([x, 100.0], [x + 60.0, 160.0], INK[k]);
            let l = &mut self.canvas.layers[self.canvas.active];
            l.name = name.into();
            ids[k] = l.id;
        }
        self.test_frame();
        ids
    }

    fn at(&self, id: u64) -> usize {
        self.canvas.index_of(id).unwrap_or(usize::MAX)
    }

    /// Picks exactly these layers, the last one active.
    fn pick_ids(&mut self, ids: &[u64]) {
        let all: Vec<usize> = ids.iter().map(|&id| self.at(id)).collect();
        self.canvas.pick_only(all[all.len() - 1]);
        self.canvas.pick_all(&all);
    }

    /// Names from the bottom up, a group in brackets around what is in it.
    fn stack_text(&self) -> String {
        let c = &self.canvas;
        fn put(c: &crate::canvas::Canvas, pid: u64, out: &mut String) {
            for l in c.layers.iter().filter(|l| l.parent == pid) {
                if l.group {
                    out.push('(');
                    put(c, l.id, out);
                    out.push(')');
                } else {
                    out.push(l.name.chars().next().unwrap_or('?'));
                }
            }
        }
        let mut s = String::new();
        put(c, 0, &mut s);
        s
    }

    /// Runs a command that must be one step, and takes it back and does it again.
    /// Returns the picture after it when everything fits.
    fn one_step(&mut self, a: Action) -> Option<(Vec<u8>, String)> {
        let (was, tree, n) = (self.page_px(), self.stack_text(), self.canvas.undo.len());
        self.act(a);
        let (now, new_tree) = (self.page_px(), self.stack_text());
        let one = self.canvas.undo.len() == n + 1;
        self.act(Action::Undo);
        let back = biggest_diff(&was, &self.page_px()) == 0 && self.stack_text() == tree;
        self.act(Action::Redo);
        let again = biggest_diff(&now, &self.page_px()) == 0 && self.stack_text() == new_tree;
        (one && back && again).then_some((now, new_tree))
    }

    /// Clicks the row of layer `id`, on its name or its thumbnail, with keys held.
    fn click_row(&mut self, id: u64, thumb: bool, ctrl: bool, shift: bool) {
        self.test_frame();
        let i = self.at(id);
        let Some(r) = self.ui.layer_rows.iter().find(|r| r.0 == i).map(|r| r.1) else { return };
        self.test_events.push(egui::Event::ModifiersChanged(egui::Modifiers { ctrl, shift, command: ctrl, ..Default::default() }));
        self.click(egui::pos2(if thumb { r.min.x + 60.0 } else { r.max.x - 20.0 }, r.center().y));
        self.test_events.push(egui::Event::ModifiersChanged(Default::default()));
        self.test_frame();
    }

    fn picked_names(&self) -> String {
        self.canvas.picks().iter().map(|&i| self.canvas.layers[i].name.clone()).collect()
    }

    /// Transforms what is picked through the real command. Returns the preview's
    /// difference to the result.
    fn transform_picks(&mut self, set: impl Fn(&mut crate::canvas::Xform)) -> Option<u8> {
        self.act(Action::Transform);
        set(self.canvas.xform.as_mut()?);
        self.canvas.update_transform();
        self.test_frame();
        let shown = self.page_px();
        self.act(Action::TransformApply);
        self.settled();
        Some(biggest_diff(&shown, &self.page_px()))
    }

    pub(super) fn layer_checks(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.several_layers(dir, r, check);
        self.together(dir, r, check);
        self.group_looks(dir, r, check);
    }

    fn several_layers(&mut self, dir: &Path, r: &mut String, check: Check) {
        let [a, b, c] = self.three_layers();
        let page = self.canvas.layers[0].id;

        // ---------- the panel ----------
        self.click_row(a, false, false, false);
        let one = (self.picked_names(), self.canvas.picked.capacity());
        self.click_row(c, false, false, true);
        let range = self.picked_names();
        let _ = self.shot(&dir.join("several-layers.png"));
        self.click_row(b, false, true, false);
        let less = self.picked_names();
        self.click_row(b, false, false, false);
        let alone = self.picked_names();
        check(r, one == ("A".into(), 0) && range == "ABC" && less == "AC" && alone == "B", &format!("click, Shift+click and Ctrl+click pick {one:?}, {range}, {less}, {alone}"));
        self.click_row(c, true, true, false);
        let sel = self.canvas.sel.as_ref().map(|s| s.bounds);
        check(r, self.picked_names() == "C" && sel.is_some_and(|b| (b.x0, b.y0, b.x1, b.y1) == (240, 100, 300, 160)), &format!("Ctrl+click on the thumbnail loads its pixels as a selection ({sel:?})"));
        self.act(Action::Deselect);
        self.act(Action::PickLayers);
        let all = self.canvas.picks().len();
        self.act(Action::StepLayer(false));
        check(r, all == 4 && self.canvas.picks().len() == 1, "every layer can be picked at once, and a step down the list picks one again");

        // ---------- settings ----------
        self.pick_ids(&[a, c]);
        let set = self.one_step(Action::Blend(1));
        let modes: Vec<u32> = [a, b, c].iter().map(|&i| self.canvas.layers[self.at(i)].blend).collect();
        check(r, set.is_some() && modes == [1, 0, 1], &format!("a blend mode for all picked layers is one step ({modes:?})"));
        self.act(Action::Undo);
        let n = self.canvas.undo.len();
        let before = self.canvas.picks().into_iter().map(|i| (self.canvas.layers[i].id, self.canvas.layers[i].props())).collect();
        for i in self.canvas.picks() {
            self.canvas.layers[i].opacity = 0.5;
        }
        self.ui.props_before = Some(before);
        self.test_frame();
        let half = [a, b, c].map(|i| self.canvas.layers[self.at(i)].opacity);
        let one = self.canvas.undo.len() == n + 1;
        self.act(Action::Undo);
        let full = [a, b, c].map(|i| self.canvas.layers[self.at(i)].opacity);
        check(r, one && half == [0.5, 1.0, 0.5] && full == [1.0; 3], &format!("one opacity drag for all picked layers is one step ({half:?}, undone {full:?})"));

        // ---------- moving ----------
        self.tool = Tool::Move;
        self.pick_ids(&[a, c]);
        let (was, n) = (self.page_px(), self.canvas.undo.len());
        self.pointer_down(self.pen([60.0, 120.0], 0.8));
        self.pointer_move(self.pen([75.0, 150.0], 0.8));
        self.test_frame();
        let shown = self.page_px();
        self.pointer_up(self.pen([75.0, 150.0], 0.0));
        self.test_frame();
        let now = self.page_px();
        let px = [self.comp_px(114, 189), self.comp_px(314, 189), self.comp_px(141, 101), self.comp_px(41, 101)];
        let moved = near(px[0], [255, 0, 0], 2) && near(px[1], [0, 0, 255], 2) && near(px[2], [0, 204, 0], 2) && near(px[3], [255; 3], 2);
        let one = self.canvas.undo.len() == n + 1;
        self.act(Action::Undo);
        check(r, moved && one && biggest_diff(&shown, &now) == 0 && biggest_diff(&was, &self.page_px()) == 0, &format!("the move tool moves all picked layers in one step, looking the same before and after ({px:?})"));

        // ---------- order ----------
        self.pick_ids(&[a, b]);
        let up = self.one_step(Action::MoveLayerUp).map(|s| s.1);
        let stuck = {
            self.act(Action::MoveLayerUp);
            self.stack_text()
        };
        check(r, up.as_deref() == Some("PCAB") && stuck == "PCAB", &format!("two layers move up together and stop at the top in their order ({up:?}, {stuck})"));
        self.act(Action::Undo);
        let start = self.stack_text();
        let down = self.one_step(Action::MoveLayerDown).map(|s| s.1);
        self.act(Action::Undo);
        check(r, down.as_deref() == Some("ABPC"), &format!("and down ({down:?})"));
        self.pick_ids(&[a, c]);
        self.canvas.drop_picks(self.at(c), self.at(page));
        let dropped = self.stack_text();
        self.act(Action::Undo);
        check(r, dropped[..2] == *"AC" && self.stack_text() == start, &format!("dragging a picked row takes the others along ({start} to {dropped})"));

        // ---------- duplicate, delete ----------
        self.pick_ids(&[a, c]);
        let twice = self.one_step(Action::DuplicateLayer).map(|s| s.1);
        self.act(Action::Undo);
        check(r, twice.as_ref().is_some_and(|t| t.len() == start.len() + 2 && t.ends_with("CAC")), &format!("picked layers are duplicated in one step, the copies on top ({twice:?})"));
        self.pick_ids(&[a, c]);
        let gone = self.one_step(Action::DeleteLayer).map(|s| s.1);
        self.act(Action::Undo);
        self.act(Action::PickLayers);
        let n = self.canvas.undo.len();
        self.act(Action::DeleteLayer);
        check(r, gone.as_ref().is_some_and(|t| t.len() == start.len() - 2 && t.ends_with('B')) && self.canvas.undo.len() == n && self.stack_text() == start, &format!("picked layers are deleted in one step ({gone:?}), but never all of them"));

        // ---------- group ----------
        self.pick_ids(&[a, c]);
        let was = self.page_px();
        let grouped = self.one_step(Action::GroupLayer);
        let same = grouped.as_ref().is_some_and(|g| biggest_diff(&g.0, &was) == 0);
        check(r, same && grouped.as_ref().is_some_and(|g| g.1.ends_with("B(AC)")), &format!("picked layers go into one group in one step ({:?})", grouped.map(|g| g.1)));
        self.act(Action::Undo);

        // ---------- merge ----------
        for (id, blend, op) in [(a, 1, 0.6), (c, 0, 0.5)] {
            let i = self.at(id);
            (self.canvas.layers[i].blend, self.canvas.layers[i].opacity) = (blend, op);
        }
        self.canvas.mark_all_dirty();
        self.pick_ids(&[b, c]);
        let was = self.page_px();
        let merged = self.one_step(Action::MergeDown);
        let diff = merged.as_ref().map(|m| biggest_diff(&m.0, &was));
        check(r, diff.is_some_and(|d| d <= 1) && self.canvas.layers.len() == 3 && self.canvas.layers[self.canvas.active].name == "C", &format!("picked layers merge into one that looks the same, in one step (off by {diff:?})"));
    }

    /// Masks and styles on groups: how they look, history, and every file format.
    fn group_looks(&mut self, dir: &Path, r: &mut String, check: Check) {
        let [a, b, _] = self.three_layers();
        self.pick_ids(&[a, b]);
        self.act(Action::GroupLayer);
        let g = self.canvas.layers[self.canvas.active].id;
        let plain = self.page_px();
        check(r, self.canvas.group_buffers() == 0 && self.canvas.layers[self.at(g)].tex.w == 1, "a group with neither mask nor style has no buffer and no picture");

        // ---------- mask ----------
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [170.0, 300.0]), crate::raster::SelMode::Replace);
        let added = self.one_step(Action::AddMask).is_some();
        self.act(Action::Deselect);
        let px = [self.comp_px(50, 130), self.comp_px(150, 130), self.comp_px(185, 130), self.comp_px(250, 130)];
        let cut = near(px[0], [255, 0, 0], 1) && near(px[1], [0, 204, 0], 1) && near(px[2], [255; 3], 1) && near(px[3], [0, 0, 255], 1);
        check(r, added && cut, &format!("a mask on a group hides that part of all its layers ({px:?})"));
        // Painted like any other mask.
        self.tool = Tool::Brush;
        self.brush = crate::brush::Brush { size: 40.0, smoothing: 0.0, ..crate::brush::Brush::base("Test") };
        self.set_color([0.0; 3]);
        self.test_stroke(130.0, 40.0, 100.0, 0.0);
        self.test_frame();
        let painted = self.comp_px(70, 130);
        self.act(Action::Undo);
        let back = self.comp_px(70, 130);
        self.act(Action::InvertMask);
        let turned = [self.comp_px(70, 130), self.comp_px(185, 130)];
        self.act(Action::Undo);
        check(r, near(painted, [255; 3], 1) && near(back, [255, 0, 0], 1) && near(turned[0], [255; 3], 1) && near(turned[1], [0, 204, 0], 1), &format!("it can be painted and inverted ({painted:?}, {back:?}, {turned:?})"));

        // ---------- style ----------
        self.pick_ids(&[g]);
        self.put_style(|s| {
            s.fx[style::STROKE] = style::Fx { on: true, color: [0.0; 3], size: 6.0, ..s.fx[style::STROKE] };
            s.fx[style::OVERLAY] = style::Fx { on: true, color: [1.0, 1.0, 0.0], opacity: 0.5, ..s.fx[style::OVERLAY] };
            s.fx[style::SHADOW] = style::Fx { on: true, size: 0.0, dist: 20.0, angle: 90.0, opacity: 1.0, ..s.fx[style::SHADOW] };
        });
        let px = [self.comp_px(36, 130), self.comp_px(70, 130), self.comp_px(173, 130), self.comp_px(150, 172), self.comp_px(185, 130)];
        let look = near(px[0], [0; 3], 2) && near(px[1], [255, 128, 0], 2) && near(px[2], [0; 3], 2) && near(px[3], [0; 3], 2) && near(px[4], [255; 3], 2);
        check(r, look, &format!("stroke, overlay and shadow follow the outline of the whole group behind its mask ({px:?})"));
        let _ = self.shot(&dir.join("group-style.png"));
        // A stroke inside the group, seen live and after.
        self.canvas.pick_only(self.at(a));
        self.set_color([0.0, 0.0, 1.0]);
        self.pointer_down(self.pen([70.0, 220.0], 1.0));
        self.pointer_move(self.pen([100.0, 220.0], 1.0));
        self.test_frame();
        let live = self.page_px();
        self.pointer_up(self.pen([100.0, 220.0], 1.0));
        self.test_frame();
        let done = self.page_px();
        for l in &mut self.canvas.layers {
            l.style.iter_mut().for_each(|s| s.free());
        }
        self.canvas.mark_all_dirty();
        let anew = self.page_px();
        let edge = self.comp_px(70, 197);
        check(r, biggest_diff(&live, &done) <= 1 && biggest_diff(&done, &anew) <= 1 && near(edge, [0; 3], 3), &format!("painting in the group changes its effects at once (live off by {}, made anew {}, {edge:?})", biggest_diff(&live, &done), biggest_diff(&done, &anew)));
        self.act(Action::Undo);
        // Moved as a whole.
        self.tool = Tool::Move;
        self.canvas.pick_only(self.at(g));
        let was = self.page_px();
        self.pointer_down(self.pen([60.0, 120.0], 0.8));
        self.pointer_move(self.pen([80.0, 150.0], 0.8));
        self.test_frame();
        let shown = self.page_px();
        self.pointer_up(self.pen([80.0, 150.0], 0.0));
        self.test_frame();
        let off = biggest_diff(&shown, &self.page_px());
        self.act(Action::Undo);
        check(r, off <= 1 && biggest_diff(&was, &self.page_px()) <= 1, &format!("a styled group moves with its mask and effects (preview off by {off})"));

        // ---------- idle ----------
        while self.canvas.style_idle_due() {
            self.canvas.style_idle(&mut self.gpu);
        }
        self.test_frame();
        let bytes = self.canvas.style_bytes();
        check(r, self.canvas.group_buffers() == 0 && bytes < 120_000, &format!("once nothing happens it keeps one picture of the group and small ones of its effects ({bytes} bytes)"));

        // ---------- copies ----------
        let was = self.page_px();
        let flat = self.one_step(Action::MergeDown).map(|s| biggest_diff(&s.0, &was));
        self.act(Action::Undo);
        let raster = self.one_step(Action::RasterizeStyle).map(|s| (biggest_diff(&s.0, &was), self.canvas.active_style().is_none()));
        self.act(Action::Undo);
        self.canvas.pick_only(self.at(g));
        self.act(Action::DuplicateLayer);
        let i = self.at(g);
        self.canvas.layers[i].visible = false;
        self.canvas.mark_all_dirty();
        let twin = biggest_diff(&was, &self.page_px());
        self.canvas.layers[i].visible = true;
        self.act(Action::Undo);
        check(r, flat.is_some_and(|d| d <= 1) && raster.is_some_and(|d| d.0 <= 1 && d.1) && twin <= 1, &format!("flattening keeps the look (off by {flat:?}), rasterizing the style too ({raster:?}), and a copy has mask and style (off by {twin})"));

        // ---------- files ----------
        for ext in ["fude", "psd", "ora"] {
            let p = dir.join(format!("group.{ext}"));
            if ext == "fude" {
                self.save_to(p.clone(), false);
                self.wait_saves(1);
            } else {
                self.export(p.clone(), ext);
                self.wait_saves(1);
            }
            self.open_path(p);
            self.test_frame();
            let off = biggest_diff(&was, &self.page_px());
            let g = self.canvas.layers.iter().find(|l| l.group);
            let kept = g.is_some_and(|l| l.mask.is_some() && l.style.as_ref().is_some_and(|s| s.set.fx.iter().filter(|f| f.on).count() == 3));
            let left = self.status_text().contains("Left out");
            check(r, off <= if ext == "fude" { 1 } else { 2 } && kept == (ext != "ora") && !left, &format!("a group with mask and style in a .{ext} file: off by {off}, kept {kept}"));
        }
        let _ = plain;
    }

    /// Several layers, groups and masks in one transform.
    fn together(&mut self, dir: &Path, r: &mut String, check: Check) {
        let [a, b, c] = self.three_layers();
        self.pick_ids(&[a, c]);
        let (was, n) = (self.page_px(), self.canvas.undo.len());
        let off = self.transform_picks(|x| (x.sx, x.sy) = (0.5, 0.5));
        // The box is 260 x 60 around (170, 130): halved, the squares are 30 wide.
        let px = [self.comp_px(106, 116), self.comp_px(133, 143), self.comp_px(206, 116), self.comp_px(41, 101), self.comp_px(141, 101)];
        let there = near(px[0], [255, 0, 0], 2) && near(px[1], [255, 0, 0], 2) && near(px[2], [0, 0, 255], 2) && near(px[3], [255; 3], 2) && near(px[4], [0, 204, 0], 2);
        let one = self.canvas.undo.len() == n + 1;
        self.act(Action::Undo);
        let back = biggest_diff(&was, &self.page_px());
        check(r, off == Some(0) && there && one && back == 0, &format!("two layers scale together around their common middle, in one step ({px:?}, preview off by {off:?}, undo {back})"));

        // A group, in perspective and bent.
        self.pick_ids(&[a, b, c]);
        self.act(Action::GroupLayer);
        let group = self.canvas.layers[self.canvas.active].id;
        for mode in [XMode::Perspective, XMode::Warp] {
            let was = self.page_px();
            let off = self.transform_picks(|x| {
                x.set_mode(mode);
                let p = &mut x.points_mut()[0];
                *p = [p[0] - 20.0, p[1] - 40.0];
            });
            let changed = biggest_diff(&was, &self.page_px());
            self.act(Action::Undo);
            let back = biggest_diff(&was, &self.page_px());
            check(r, off == Some(0) && changed > 200 && back == 0, &format!("a group in {mode:?}: preview off by {off:?}, undo {back}"));
        }

        // Only what is selected of them.
        self.pick_ids(&[a, b, c]);
        self.apply_selection(crate::raster::rect_poly([80.0, 80.0], [160.0, 180.0]), crate::raster::SelMode::Replace);
        let off = self.transform_picks(|x| x.center[1] += 60.0);
        let px = [self.comp_px(50, 110), self.comp_px(90, 110), self.comp_px(90, 170), self.comp_px(150, 170), self.comp_px(170, 110)];
        let there = near(px[0], [255, 0, 0], 2) && near(px[1], [255; 3], 2) && near(px[2], [255, 0, 0], 2) && near(px[3], [0, 204, 0], 2) && near(px[4], [0, 204, 0], 2);
        let sel = self.canvas.sel.as_ref().map(|s| (s.bounds.y0, s.bounds.y1));
        check(r, off == Some(0) && there && sel == Some((140, 240)), &format!("with a selection only its part of each layer moves, and it goes along ({px:?}, {sel:?})"));
        self.act(Action::Undo);
        self.act(Action::Deselect);

        // ---------- masks go along ----------
        let r8 = self.gpu.xform_mask_made();
        self.pick_ids(&[a]);
        self.apply_selection(crate::raster::rect_poly([40.0, 100.0], [70.0, 160.0]), crate::raster::SelMode::Replace);
        self.act(Action::AddMask);
        self.act(Action::Deselect);
        self.act(Action::EditMask(false));
        let half = [self.comp_px(50, 130), self.comp_px(85, 130)];
        self.tool = Tool::Move;
        let was = self.page_px();
        self.pointer_down(self.pen([50.0, 130.0], 0.8));
        self.pointer_move(self.pen([50.0, 200.0], 0.8));
        self.test_frame();
        let shown = self.page_px();
        self.pointer_up(self.pen([50.0, 200.0], 0.0));
        self.test_frame();
        let px = [self.comp_px(50, 200), self.comp_px(85, 200), self.comp_px(50, 130)];
        let same = biggest_diff(&shown, &self.page_px());
        self.act(Action::Undo);
        let back = biggest_diff(&was, &self.page_px());
        let ok = near(half[0], [255, 0, 0], 2) && near(half[1], [255; 3], 2) && near(px[0], [255, 0, 0], 2) && near(px[1], [255; 3], 2) && near(px[2], [255; 3], 2);
        check(r, ok && same == 0 && back == 0, &format!("a layer takes its mask along when it is moved ({half:?}, {px:?}, preview off by {same}, undo {back})"));
        let off = self.transform_picks(|x| x.rot = std::f32::consts::PI);
        let px = [self.comp_px(50, 130), self.comp_px(85, 130)];
        check(r, off == Some(0) && near(px[0], [255; 3], 2) && near(px[1], [255, 0, 0], 2) && !r8 && self.gpu.xform_mask_made(), &format!("and when it is turned; its pipeline is made then, not before ({px:?}, off by {off:?})"));
        self.act(Action::Undo);

        // ---------- shapes and files keep what they are drawn from ----------
        self.canvas.pick_only(self.at(group));
        self.snap = false;
        self.tool = Tool::Shape;
        self.shape = ShapeKind::Ellipse;
        self.vector.shapes = true;
        self.vector.look = Vector { fill_on: true, width: 6.0, ..Default::default() };
        self.pointer_down(self.pen([60.0, 200.0], 1.0));
        self.pointer_move(self.pen([140.0, 260.0], 1.0));
        self.test_frame();
        self.pointer_up(self.pen([140.0, 260.0], 1.0));
        self.vector.shapes = false;
        self.test_frame();
        let shape = self.canvas.layers[self.canvas.active].id;
        let file = dir.join("placed.png");
        let px: Vec<u8> = (0..60 * 40).flat_map(|i| [(i * 7 % 256) as u8, 90, (i % 60 * 4) as u8, 255]).collect();
        let _ = image::save_buffer(&file, &px, 60, 40, image::ExtendedColorType::Rgba8);
        self.place_file(&file);
        self.settled();
        let linked = self.canvas.layers[self.canvas.active].id;
        self.pick_ids(&[a, shape, linked]);
        let (was, n) = (self.page_px(), self.canvas.undo.len());
        let small = self.transform_picks(|x| (x.sx, x.sy, x.rot) = (0.4, 0.4, 0.5));
        let kept = self.canvas.layers[self.at(shape)].source.is_some() && self.canvas.layers[self.at(linked)].source.is_some();
        let one = self.canvas.undo.len() == n + 1;
        for _ in 0..2 {
            self.act(Action::Undo);
            self.settled();
            let back = biggest_diff(&was, &self.page_px());
            self.act(Action::Redo);
            self.settled();
            check(r, one && kept && small.is_some() && back == 0, &format!("a painted, a shape and a file layer turn together in one step and keep their sources (undo {back})"));
        }
    }
}
