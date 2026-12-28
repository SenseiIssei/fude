//! Self test of working on several layers, of groups with masks and styles, and of the
//! rest of the layers panel (part 11).

use std::path::Path;

use super::styles::{biggest_diff, near};
use crate::app::{Action, App, ShapeKind, Tool};
use crate::canvas::XMode;
use crate::style::{self, Style};
use crate::stylemore::{self as more, Bevel, More, Paint};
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
        self.more_styles(dir, r, check);
        self.objects(dir, r, check);
        self.panel_parts(dir, r, check);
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
        check(r, self.canvas.group_buffers() == 0 && bytes < 30_000 + 10_000 * self.canvas.depth.bytes() as u64, &format!("once nothing happens it keeps one picture of the group and small ones of its effects ({bytes} bytes)"));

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

    /// Lets the effects settle as they do when nothing happens.
    fn style_rest(&mut self) {
        while self.canvas.style_idle_due() {
            self.canvas.style_idle(&mut self.gpu);
        }
        self.test_frame();
    }

    /// Bevel, satin, gradients and patterns in effects, several of a kind, and presets.
    fn more_styles(&mut self, dir: &Path, r: &mut String, check: Check) {
        let [a, _, _] = self.three_layers();
        self.pick_ids(&[a]);
        // The square goes from 40, 100 to 100, 160.
        let one = |s: &mut Style, k: usize, f: &dyn Fn(&mut More)| {
            let mut m = More::new(k);
            f(&mut m);
            *s = Style { more: vec![m], ..Default::default() };
        };

        // ---------- overlays ----------
        let run = |m: &mut More, align: bool| {
            let mut p = Paint::gradient([0.0; 3], [1.0; 3]);
            p.align = align;
            if let crate::fill::Fill::Gradient(g) = &mut p.fill {
                g.angle = 0.0;
            }
            m.paint = Some(Box::new(p));
        };
        self.put_style(|s| one(s, more::GRADIENT, &|m| run(m, true)));
        let on = [41, 70, 98, 110].map(|x| self.comp_px(x, 130));
        self.put_style(|s| one(s, more::GRADIENT, &|m| run(m, false)));
        let off = [41, 98].map(|x| self.comp_px(x, 130)[0]);
        let fits = on[0][0] < 12 && on[1][0].abs_diff(128) < 6 && on[2][0] > 243 && near(on[3], [255; 3], 0) && off[0].abs_diff(26) < 5 && off[1].abs_diff(63) < 5;
        check(r, fits, &format!("a gradient overlay runs over the layer's paint, or over the picture when not aligned ({on:?}, {off:?})"));
        self.put_style(|s| {
            one(s, more::PATTERN, &|m| {
                let mut p = Paint::pattern([0.0; 3], [0.0, 1.0, 0.0]);
                if let crate::fill::Fill::Pattern(t) = &mut p.fill {
                    t.tile = crate::fill::Tile::Drawn(3);
                }
                m.paint = Some(Box::new(p));
            })
        });
        // Checks of 8 px, counted from the corner of the paint.
        let px = [(44, 104), (52, 104), (44, 112), (52, 112), (36, 104)].map(|(x, y)| self.comp_px(x, y));
        let ok = near(px[0], [0; 3], 1) && near(px[1], [0, 255, 0], 1) && near(px[2], [0, 255, 0], 1) && near(px[3], [0; 3], 1) && near(px[4], [255; 3], 0);
        check(r, ok, &format!("a pattern overlay starts at the corner of the paint ({px:?})"));

        // ---------- bevel ----------
        let bevel = |kind: u8| {
            move |m: &mut More| {
                m.fx = style::Fx { on: true, blend: 0, color: [1.0; 3], opacity: 1.0, size: 10.0, angle: 90.0, ..m.fx };
                m.bevel = Some(Bevel { kind, dark_blend: 0, dark_opacity: 1.0, ..Default::default() });
            }
        };
        let mut looks = Vec::new();
        for k in 0..4u8 {
            self.put_style(|s| one(s, more::BEVEL, &bevel(k)));
            // Outside above, just inside the top, the middle, just inside the bottom, below, far away.
            looks.push([95, 104, 130, 156, 165, 200].map(|y| self.comp_px(70, y)));
            let _ = self.shot(&dir.join(format!("bevel-{k}.png")));
        }
        let red = |c: [u8; 4]| near(c, [255, 0, 0], 2);
        let white = |c: [u8; 4]| near(c, [255; 3], 2);
        let light = |c: [u8; 4]| c[0] > 250 && c[1] > 60;
        let dark = |c: [u8; 4]| c[0] < 190;
        let [outer, inner, emboss, pillow] = [looks[0], looks[1], looks[2], looks[3]];
        let far = looks.iter().all(|l| red(l[2]) && white(l[5]));
        let sides = red(outer[1]) && red(outer[3]) && dark(outer[4]) && light(inner[1]) && dark(inner[3]) && white(inner[0]) && white(inner[4]) && light(emboss[1]) && dark(emboss[3]) && dark(emboss[4]) && light(pillow[1]) && dark(pillow[3]) && dark(pillow[0]);
        check(r, far && sides, &format!("bevels are lit from above and dark below, each on its side of the edge ({looks:?})"));
        self.put_style(|s| {
            one(s, more::BEVEL, &|m| {
                bevel(1)(m);
                if let Some(b) = &mut m.bevel {
                    (b.down, b.hard) = (true, true);
                }
            })
        });
        let px = [104, 130, 156].map(|y| self.comp_px(70, y));
        check(r, dark(px[0]) && red(px[1]) && light(px[2]), &format!("pressed in and chiselled the light is on the other side ({px:?})"));

        // ---------- satin ----------
        self.put_style(|s| {
            one(s, more::SATIN, &|m| m.fx = style::Fx { on: true, blend: 0, color: [0.0, 0.0, 1.0], opacity: 1.0, size: 4.0, angle: 0.0, dist: 15.0, pos: 0, ..m.fx })
        });
        let px = [45, 70, 95, 110].map(|x| self.comp_px(x, 130));
        let ok = near(px[0], [0, 0, 255], 12) && near(px[1], [255, 0, 0], 12) && near(px[2], [0, 0, 255], 12) && near(px[3], [255; 3], 0);
        check(r, ok, &format!("satin shades where the shape and its shifted twins differ ({px:?})"));

        // ---------- strokes ----------
        self.put_style(|s| {
            *s = Style::default();
            s.fx[style::STROKE] = style::Fx { on: true, color: [0.0; 3], size: 5.0, ..s.fx[style::STROKE] };
            let mut m = More::new(style::STROKE);
            (m.fx.color, m.fx.size) = ([0.0, 1.0, 0.0], 12.0);
            s.more.push(m);
        });
        let px = [70, 37, 31, 24].map(|x| self.comp_px(x, 130));
        check(r, red(px[0]) && near(px[1], [0; 3], 2) && near(px[2], [0, 255, 0], 2) && white(px[3]), &format!("a second stroke lies below the first ({px:?})"));
        self.put_style(|s| {
            *s = Style::default();
            s.fx[style::STROKE] = style::Fx { on: true, size: 8.0, pos: style::CENTER, ..s.fx[style::STROKE] };
            let mut m = More::new(more::GRADIENT);
            run(&mut m, true);
            s.paint = m.paint;
        });
        let px = [37, 42, 70, 98, 103].map(|x| self.comp_px(x, 130));
        let ok = px[0][0] < 12 && px[1][0] < 16 && red(px[2]) && px[3][0] > 240 && px[3][1] > 240 && px[4][0] > 243;
        check(r, ok && near(self.comp_px(70, 97), [128; 3], 6), &format!("a stroke can be filled with a gradient, inside and outside alike ({px:?})"));

        // ---------- all together ----------
        self.put_style(|s| {
            *s = crate::stylelib::built_in(3);
            s.fx[style::STROKE] = style::Fx { on: true, size: 4.0, ..s.fx[style::STROKE] };
            for k in [more::SATIN, more::PATTERN, style::SHADOW, style::OVERLAY] {
                let mut m = More::new(k);
                m.fx.opacity = 0.4;
                s.more.push(m);
            }
        });
        self.style_rest();
        self.tool = Tool::Brush;
        self.brush = crate::brush::Brush { size: 24.0, smoothing: 0.0, ..crate::brush::Brush::base("Test") };
        self.set_color([1.0, 0.0, 0.0]);
        self.pointer_down(self.pen([70.0, 130.0], 1.0));
        self.pointer_move(self.pen([70.0, 200.0], 1.0));
        self.test_frame();
        let live = self.page_px();
        self.pointer_up(self.pen([70.0, 200.0], 1.0));
        self.test_frame();
        let done = self.page_px();
        self.style_rest();
        let rest = self.page_px();
        self.canvas.layers.iter_mut().for_each(|l| l.style.iter_mut().for_each(|s| s.free()));
        self.canvas.mark_all_dirty();
        let anew = self.page_px();
        let _ = self.shot(&dir.join("many-effects.png"));
        check(r, biggest_diff(&live, &done) <= 2 && biggest_diff(&rest, &anew) <= 1, &format!("many effects at once follow a stroke (live off by {}, made anew {})", biggest_diff(&live, &done), biggest_diff(&rest, &anew)));
        self.style_rest();
        let bytes = self.canvas.style_bytes();
        check(r, bytes < 400_000, &format!("and keep only their small pictures once nothing happens ({bytes} bytes)"));

        // ---------- files ----------
        let was = self.page_px();
        let list = |s: &App| -> Vec<(usize, bool, bool)> {
            let l = s.canvas.layers.iter().find_map(|l| l.style.as_ref());
            l.map(|s| s.set.items().filter(|i| i.fx.on).map(|i| (i.kind, i.paint.is_some(), i.bevel.is_some())).collect()).unwrap_or_default()
        };
        let have = list(self);
        for ext in ["fude", "psd"] {
            let p = dir.join(format!("effects.{ext}"));
            if ext == "fude" { self.save_to(p.clone(), false) } else { self.export(p.clone(), ext) }
            self.wait_saves(1);
            self.open_path(p);
            self.test_frame();
            let off = biggest_diff(&was, &self.page_px());
            let left = self.status_text().contains("Left out");
            check(r, off <= if ext == "fude" { 1 } else { 3 } && list(self) == have && !left, &format!("{} effects of all kinds in a .{ext} file: off by {off}, kept {}", have.len(), list(self) == have));
        }

        // ---------- presets ----------
        let i = self.canvas.layers.iter().position(|l| l.style.is_some()).unwrap_or(0);
        self.canvas.pick_only(i);
        let set = self.canvas.active_style().cloned().unwrap_or_default();
        self.act(Action::StyleDialog);
        self.style_lib.at = Some(dir.join("styles.fudestyles"));
        self.style_lib.name = " Mine ".into();
        let saved = self.style_lib.save(&set);
        self.style_lib.list = None;
        let back = self.style_lib.list().iter().any(|p| p.0 == "Mine" && p.1 == set);
        let gone = self.style_lib.remove(0).is_ok() && self.style_lib.list().is_empty();
        let _ = self.shot(&dir.join("style-window.png"));
        self.style_done(false);
        self.test_frame();
        check(r, saved == Ok("Mine".into()) && back && gone && self.style_lib.list.is_none(), "a style can be saved as a preset, comes back whole and can be deleted; the list goes with the window");
    }

    /// Waits until every object shows what it holds.
    fn settled_objects(&mut self) {
        self.wait_until(|a| a.canvas.file_layers().all(|(_, f)| !f.stale && f.embedded.as_ref().is_none_or(|c| c.stamp() == f.stamp)));
    }

    /// Layers in an object: made, moved, edited inside and put back, in files.
    fn objects(&mut self, dir: &Path, r: &mut String, check: Check) {
        use crate::object::Cmd;
        let [a, b, c] = self.three_layers();
        let steps = |s: &App| s.canvas.undo.len();
        let before = self.page_px();
        let n = steps(self);
        self.pick_ids(&[a, b]);
        self.act(Action::Object(Cmd::Make));
        self.test_frame();
        let whole = biggest_diff(&before, &self.page_px());
        let made = self.canvas.active_object().cloned();
        let ok = whole <= 1 && steps(self) == n + 1 && self.canvas.index_of(a).is_none() && self.canvas.index_of(b).is_none() && self.canvas.index_of(c).is_some() && made.is_some();
        check(r, ok, &format!("two layers become one object in one step and look the same (off by {whole})"));
        let Some(made) = made else { return };
        let page = self.canvas.w as usize * self.canvas.h as usize;
        check(r, (made.size[0] as usize * made.size[1] as usize) < page, &format!("which is only as big as its paint ({:?})", made.size));
        self.act(Action::Undo);
        self.test_frame();
        let back = self.page_px() == before && self.canvas.index_of(a).is_some() && self.canvas.index_of(b).is_some();
        self.act(Action::Redo);
        check(r, back, "undo brings the layers back");

        // ---------- scaled down and up again ----------
        let i = self.canvas.active;
        let place = |s: &App| s.canvas.layers.get(s.canvas.active).and_then(|l| if let Some(crate::source::Source::File(f)) = l.source.as_deref() { Some(f.pts.clone()) } else { None }).unwrap_or_default();
        let at = place(self);
        for k in [0.1f32, 1.0] {
            self.act(Action::Transform);
            self.wait_until(|a| a.canvas.xform.is_some());
            if let Some(x) = &mut self.canvas.xform {
                (x.sx, x.sy) = (k, k);
            }
            self.canvas.update_transform();
            self.test_frame();
            self.act(Action::TransformApply);
            self.test_frame();
        }
        let (off, same) = (biggest_diff(&before, &self.page_px()), place(self).iter().flatten().zip(at.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.01));
        check(r, off <= 2 && same, &format!("made a tenth as big and big again nothing is lost (off by {off})"));

        // ---------- a copy shares the contents, editing changes both ----------
        self.act(Action::DuplicateLayer);
        self.tool = Tool::Move;
        self.pointer_down(self.pen([70.0, 130.0], 0.8));
        self.pointer_move(self.pen([70.0, 170.0], 0.8));
        self.pointer_up(self.pen([70.0, 170.0], 0.8));
        self.test_frame();
        let shared = |s: &App| s.canvas.layers.iter().filter_map(|l| l.source.as_ref()?.contents()).map(|c| (c.id, c.rev)).collect::<Vec<_>>();
        let two = shared(self);
        let n = steps(self);
        let around = self.page_px();
        let (w, h) = (self.canvas.w, self.canvas.h);
        self.act(Action::Object(Cmd::Edit));
        self.test_frame();
        let inside = self.outer.len() == 1 && [self.canvas.w, self.canvas.h] == made.size && self.canvas.layers.len() == 2 && !self.is_dirty();
        let _ = self.shot(&dir.join("object-inside.png"));
        self.set_color([0.0, 0.0, 1.0]);
        self.act(Action::NewLayer);
        self.act(Action::FillFg);
        self.test_frame();
        let changed = self.is_dirty();
        self.act(Action::Save);
        let kept = !self.is_dirty() && self.outer.len() == 1;
        self.act(Action::Close);
        self.test_frame();
        let home = self.outer.is_empty() && (self.canvas.w, self.canvas.h) == (w, h) && !self.home;
        check(r, two.len() == 2 && two[0] == two[1] && inside && changed && kept && home, "a copy shares its object, which opens in place of the picture, is saved and left again");
        let now = shared(self);
        let blue = |s: &mut App, i: usize| {
            let p = s.canvas.layers.get(i).and_then(|l| l.source.as_deref()).map(|s| s.bounds()).unwrap_or(crate::canvas::IRect::EMPTY);
            s.comp_px((p.x0 + p.x1) / 2, (p.y0 + p.y1) / 2)
        };
        let (p, q) = (blue(self, i), blue(self, i + 1));
        let ok = now.len() == 2 && two.len() == 2 && near(p, [0, 0, 255], 2) && near(q, [0, 0, 255], 2) && now[0] == now[1] && now[0] == (two[0].0, two[0].1 + 1) && steps(self) == n + 1;
        check(r, ok, &format!("both layers show the change, as one step ({p:?}, {q:?})"));
        self.act(Action::Undo);
        self.test_frame();
        check(r, self.page_px() == around && shared(self) == two, "undo takes it back in both");
        self.act(Action::Redo);

        // ---------- thrown away, asked about, separated ----------
        self.act(Action::Object(Cmd::Edit));
        self.act(Action::ClearLayer);
        self.act(Action::Close);
        let asks = matches!(self.dialog, crate::app::Dialog::Confirm { .. });
        self.dialog = crate::app::Dialog::None;
        self.act(Action::Object(Cmd::Done(false)));
        check(r, asks && self.outer.is_empty() && shared(self) == now, "closing with changes asks first, and they can be thrown away");
        self.act(Action::Object(Cmd::Split));
        let apart = shared(self);
        check(r, apart.len() == 2 && apart[0].0 != apart[1].0, "a layer can get contents of its own");
        self.act(Action::Undo);

        // ---------- the recovery copy holds the change inside ----------
        self.act(Action::Object(Cmd::Edit));
        self.set_color([0.0, 1.0, 0.0]);
        self.act(Action::FillFg);
        let levels = self.levels();
        let held = crate::object::fold(levels);
        self.act(Action::Object(Cmd::Done(false)));
        let green = held.is_ok_and(|(d, _)| {
            let c = crate::object::all(&d.layers);
            let px = c.first().and_then(|c| c.picture().ok()).map(|p| p.fit(crate::depth::Depth::U8, &None)).unwrap_or_default();
            d.w == w && c.len() == 1 && px.get(..4).is_some_and(|p| near([p[0], p[1], p[2], p[3]], [0, 255, 0], 2))
        });
        check(r, green, "the recovery copy is the whole picture with the open object in it");

        // ---------- warped, in files ----------
        self.act(Action::Transform);
        self.wait_until(|a| a.canvas.xform.is_some());
        if let Some(x) = &mut self.canvas.xform {
            x.set_mode(XMode::Warp);
            x.mesh[5][0] += 12.0;
            x.mesh[10][1] -= 9.0;
        }
        self.canvas.update_transform();
        self.test_frame();
        self.act(Action::TransformApply);
        self.test_frame();
        let was = self.page_px();
        let at = place(self);
        for ext in ["fude", "psd"] {
            let p = dir.join(format!("object.{ext}"));
            if ext == "fude" { self.save_to(p.clone(), false) } else { self.export(p.clone(), ext) }
            self.wait_saves(1);
            self.open_path(p);
            self.settled_objects();
            self.test_frame();
            let off = biggest_diff(&was, &self.page_px());
            let both = shared(self);
            let k = self.canvas.layers.iter().rposition(|l| l.source.is_some()).unwrap_or(0);
            self.canvas.pick_only(k);
            let same = place(self).len() == 16 && place(self).iter().flatten().zip(at.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.01);
            self.act(Action::Object(Cmd::Edit));
            self.test_frame();
            let inner = self.canvas.layers.len();
            self.act(Action::Close);
            check(r, off <= if ext == "fude" { 1 } else { 3 } && both.len() == 2 && both[0] == both[1] && same && inner == 3, &format!("in a .{ext} file objects stay shared, warped and made of layers (off by {off}, {inner} layers, {both:?})"));
        }

        // ---------- files from disk ----------
        let png = dir.join("inside.png");
        let _ = std::fs::write(&png, crate::io::encode_png(&[[255, 0, 255, 255]; 64].concat(), 8, 8).unwrap_or_default());
        let (n, had) = (steps(self), self.canvas.layers.len());
        let ok = self.place_object(&png).is_ok() && self.place_object(&dir.join("object.psd")).is_ok() && self.place_object(&dir.join("object.fude")).is_ok();
        let _ = std::fs::remove_file(&png);
        self.test_frame();
        check(r, ok && self.canvas.layers.len() == had + 3 && steps(self) == n + 3, &format!("pictures, PSD and .fude files can be placed as objects ({})", self.status_text()));
        let still = self.page_px();
        self.act(Action::Transform);
        self.wait_until(|a| a.canvas.xform.is_some());
        self.act(Action::TransformCancel);
        self.test_frame();
        check(r, self.page_px() == still && self.files.as_ref().is_none_or(|f| !f.watches()), "and nothing on disk is watched for them");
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

    /// Where layer `id` has paint: left, top, right, bottom.
    fn paint_box(&self, id: u64) -> [i32; 4] {
        let r = self.canvas.paint_bounds(&self.gpu, self.at(id));
        [r.x0, r.y0, r.x1, r.y1]
    }

    /// The panel's filter, marks, locks, links and comps, aligning, stamps, and what of it
    /// files keep.
    fn panel_parts(&mut self, dir: &Path, r: &mut String, check: Check) {
        use crate::canvas::lock;
        use crate::layercmd::LayerCmd as L;
        let [a, b, c] = self.three_layers();
        let cmd = |l| Action::Layers(l);

        // ---------- align and distribute ----------
        self.pick_ids(&[b]);
        self.act(cmd(L::Align(1)));
        self.act(cmd(L::Align(5)));
        let one = self.paint_box(b);
        self.act(Action::Undo);
        self.act(Action::Undo);
        let back = self.paint_box(b);
        check(r, one == [170, 240, 230, 300] && back == [140, 100, 200, 160], &format!("one layer aligns with the canvas, a step each: {one:?}, taken back {back:?}"));
        self.canvas.pick_only(self.at(a));
        self.canvas.move_offset = Some((a, [-30, 70]));
        self.canvas.commit_move(&mut self.gpu);
        self.pick_ids(&[a, b, c]);
        let n = self.canvas.undo.len();
        self.act(cmd(L::Align(3)));
        let tops: Vec<i32> = [a, b, c].map(|i| self.paint_box(i)[1]).to_vec();
        let steps = self.canvas.undo.len() - n;
        self.act(cmd(L::Distribute(false)));
        let lefts: Vec<i32> = [a, b, c].map(|i| self.paint_box(i)[0]).to_vec();
        check(r, tops == [100; 3] && steps == 1 && lefts == [10, 125, 240], &format!("three layers align with each other in one step and spread evenly: tops {tops:?}, lefts {lefts:?}"));
        self.apply_selection(crate::raster::rect_poly([50.0, 50.0], [350.0, 250.0]), crate::raster::SelMode::Replace);
        self.act(cmd(L::Align(2)));
        let rights: Vec<i32> = [a, b, c].map(|i| self.paint_box(i)[2]).to_vec();
        self.act(Action::Deselect);
        check(r, rights == [350; 3], &format!("with a selection they align with it: rights {rights:?}"));

        // ---------- links and locks ----------
        let [a, b, c] = self.three_layers();
        self.pick_ids(&[a, c]);
        self.act(cmd(L::Link(true)));
        self.canvas.pick_only(self.at(a));
        self.canvas.move_offset = Some((a, [0, 40]));
        self.canvas.mark_all_dirty();
        let shown = self.page_px();
        self.canvas.commit_move(&mut self.gpu);
        let off = biggest_diff(&shown, &self.page_px());
        let ys = [a, b, c].map(|i| self.paint_box(i)[1]);
        check(r, ys == [140, 100, 140] && off == 0, &format!("linked layers move together, also while dragging: tops {ys:?}, shown off by {off}"));
        self.pick_ids(&[a]);
        self.act(cmd(L::Lock(lock::POSITION)));
        self.act(Action::Transform);
        let still = self.canvas.xform.is_none() && self.status_text().contains("locked in its place");
        self.tool = Tool::Move;
        self.drag(&[[60.0, 150.0], [160.0, 170.0]]);
        let place = self.paint_box(a);
        self.act(cmd(L::Lock(lock::PIXELS)));
        let was = self.page_px();
        self.tool = Tool::Brush;
        self.drag(&[[60.0, 150.0], [90.0, 180.0]]);
        self.act(Action::Invert);
        self.act(Action::ClearLayer);
        let same = biggest_diff(&was, &self.page_px()) == 0 && self.status_text().contains("pixels of this layer are locked");
        self.act(cmd(L::Lock(lock::ALL)));
        let n = self.canvas.layers.len();
        self.act(Action::DeleteLayer);
        let kept = self.canvas.layers.len() == n;
        for bit in [lock::ALL, lock::PIXELS, lock::POSITION] {
            self.act(cmd(L::Lock(bit)));
        }
        self.act(Action::Invert);
        let free = biggest_diff(&was, &self.page_px()) > 100;
        self.act(Action::Undo);
        check(r, still && place == [40, 140, 100, 200] && same && kept && free, &format!("a locked layer refuses moving ({still}, {place:?}), painting and commands ({same}) and deleting ({kept}); unlocked it takes them ({free})"));

        // ---------- the move tool picks what it is put on ----------
        self.canvas.pick_only(self.at(c));
        self.ui.layers.auto_pick = 1;
        self.tool = Tool::Move;
        self.drag(&[[170.0, 130.0], [170.0, 150.0]]);
        let (hit, y) = (self.canvas.layers[self.canvas.active].id == b, self.paint_box(b)[1]);
        let n = self.canvas.undo.len();
        self.canvas.pick_only(self.at(b));
        self.act(Action::GroupLayer);
        let g = self.canvas.layers[self.canvas.active].id;
        self.canvas.pick_only(self.at(c));
        self.ui.layers.auto_pick = 2;
        self.drag(&[[170.0, 150.0], [170.0, 170.0]]);
        let group = self.canvas.layers[self.canvas.active].id == g;
        self.ui.layers.auto_pick = 0;
        self.tool = Tool::Brush;
        check(r, hit && y == 120 && group && self.canvas.undo.len() == n + 2, &format!("with auto-select a drag takes the layer under the pen (top {y}), or its group ({group})"));

        // ---------- stamps ----------
        let was = self.page_px();
        self.canvas.pick_only(self.at(a));
        self.act(cmd(L::Stamp(true)));
        let below = biggest_diff(&was, &self.page_px());
        let i = self.canvas.active;
        let low = self.canvas.read_layer(&self.gpu, i);
        let px = |b: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&b[(y * 400 + x) * 4..][..4]).unwrap_or_default();
        let only = near(px(&low, 60, 150), [255, 0, 0], 2) && near(px(&low, 260, 150), [255; 3], 2);
        self.act(Action::Undo);
        self.act(cmd(L::Stamp(false)));
        let i = self.canvas.active;
        let all = biggest_diff(&was, &self.canvas.read_layer(&self.gpu, i));
        self.act(Action::Undo);
        let back = biggest_diff(&was, &self.page_px());
        check(r, below == 0 && only && all <= 1 && back == 0, &format!("stamps hold the picture of all (off by {all}) or of what is below ({only}), and change nothing (off by {below}, undone {back})"));

        // ---------- comps ----------
        self.ui.layers.comp_name = "Day".into();
        self.act(cmd(L::NewComp));
        let day = self.page_px();
        let (ia, ic) = (self.at(a), self.at(c));
        self.canvas.pick_only(ia);
        self.act(Action::Blend(1));
        self.canvas.layers[ic].visible = false;
        self.canvas.layers[ia].opacity = 0.5;
        let mut s = Style::default();
        s.fx[style::STROKE].on = true;
        self.canvas.apply_style(Some(s), "Layer style");
        self.canvas.mark_all_dirty();
        let night = self.page_px();
        self.act(cmd(L::NewComp));
        let n = self.canvas.undo.len();
        self.act(cmd(L::NextComp));
        let first = biggest_diff(&day, &self.page_px());
        let steps = self.canvas.undo.len() - n;
        self.act(cmd(L::NextComp));
        let second = biggest_diff(&night, &self.page_px());
        self.act(Action::Undo);
        let back = biggest_diff(&day, &self.page_px());
        self.act(Action::Redo);
        let names: Vec<String> = self.canvas.comps.iter().map(|c| c.name.clone()).collect();
        check(r, first == 0 && second == 0 && back == 0 && steps == 1 && names == ["Day", "Comp 2"], &format!("layer comps bring back two states, one step each: off by {first}, {second}, undone {back}, {names:?}"));

        // ---------- files ----------
        self.pick_ids(&[b, c]);
        self.act(cmd(L::Mark(5)));
        self.canvas.pick_only(self.at(b));
        self.act(cmd(L::Lock(lock::PIXELS)));
        self.act(cmd(L::Lock(lock::ALL)));
        // Over the paper its twin looks the same; over nothing, as in a group, it cannot.
        self.canvas.pick_only(self.at(c));
        self.act(Action::Blend(27));
        let tags = |a: &App| a.canvas.layers.iter().map(|l| (l.tags.mark, l.tags.lock, l.tags.link != 0)).collect::<Vec<_>>();
        let (want, was) = (tags(self), self.page_px());
        for ext in ["fude", "psd"] {
            let p = dir.join(format!("tags.{ext}"));
            if ext == "psd" { self.export(p.clone(), "psd") } else { self.save_to(p.clone(), false) }
            self.wait_saves(1);
            let said = ext != "psd" || self.status_text().contains("Grain Merge");
            self.open_path(p);
            self.test_frame();
            let got = tags(self);
            let off = biggest_diff(&was, &self.page_px());
            let comps = self.canvas.comps.len();
            let mode = self.canvas.layers.iter().any(|l| l.blend == if ext == "psd" { 19 } else { 27 });
            let links: Vec<u32> = self.canvas.layers.iter().map(|l| l.tags.link).filter(|&l| l != 0).collect();
            self.canvas.show_comp(0);
            let shows = if ext == "fude" { comps == 2 && biggest_diff(&day, &self.page_px()) == 0 } else { comps == 0 };
            if ext == "fude" {
                self.act(Action::Undo);
            }
            check(r, got == want && off <= if ext == "psd" { 3 } else { 1 } && mode && said && links.len() == 2 && links[0] == links[1] && shows, &format!("a .{ext} file keeps marks, locks, links{}: {got:?}, picture off by {off}, mode {mode}, named {said}", if ext == "fude" { " and comps" } else { ", Grain Merge becomes its twin" }));
        }

        // ---------- filter and previews ----------
        let [a, b, _] = self.three_layers();
        self.canvas.pick_only(self.at(b));
        self.act(cmd(L::Mark(1)));
        self.act(Action::GroupLayer);
        let i = self.canvas.active;
        self.canvas.layers[i].open = false;
        self.ui.layers.filter = true;
        self.test_frame();
        let whole = self.ui.layer_rows.len();
        let rows = |s: &mut App| {
            s.test_frame();
            s.ui.layer_rows.iter().map(|r| s.canvas.layers[r.0].id).collect::<Vec<_>>()
        };
        self.ui.layers.mark = 1;
        let marked = rows(self);
        self.ui.layers.mark = 0;
        self.ui.layers.find = " a ".into();
        let named = rows(self);
        self.ui.layers.find.clear();
        self.ui.layers.kind = 2;
        let groups = rows(self).len();
        self.ui.layers.kind = 0;
        check(r, marked == [b] && named.contains(&a) && !named.contains(&b) && groups == 1 && whole == self.canvas.layers.len() - 1, &format!("the filter finds by mark, name and kind, also in closed groups ({} marked, {} named, {groups} group, {whole} rows without it)", marked.len(), named.len()));
        let mut sizes = Vec::new();
        for k in [0, 2, 1] {
            self.ui.layers.set_size(k);
            self.test_frame();
            self.test_frame();
            sizes.push((self.thumbs.get(&a).map_or(0, |t| t.tex.h), self.ui.layer_rows.last().map_or(0.0, |r| r.1.height())));
            if k == 2 {
                self.pick_ids(&[a]);
                self.act(cmd(L::Lock(lock::POSITION)));
                let _ = self.shot(&dir.join("layers-large.png"));
            }
        }
        let _ = self.shot(&dir.join("layers-panel.png"));
        self.ui.layers.filter = false;
        check(r, sizes == [(28, 36.0), (88, 96.0), (44, 52.0)], &format!("previews in three sizes, made anew when it changes: {sizes:?}"));
    }
}
