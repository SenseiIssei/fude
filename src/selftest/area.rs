//! Self test checks for selections, transforms, cropping, colour tools and gestures.
//! `--part 14` runs only this.

use std::path::Path;

use crate::app::{Action, App, Dialog, Tool};
use crate::raster::{rect_poly, SelMode};
use crate::selcmd::Act;

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

impl App {
    pub(super) fn area_tools(&mut self, dir: &Path, r: &mut String, check: Check) {
        let (tool, color, bg, sel_opts, mode, merged) = (self.tool, self.color, self.bg, self.sel_opts, self.sel_mode, self.wand_merged);
        self.sel_mode = SelMode::Replace;
        self.wand_merged = false;
        self.area_commands(r, check);
        self.area_saved(dir, r, check);
        self.area_lasso(dir, r, check);
        self.area_refine(dir, r, check);
        self.area_range(dir, r, check);
        self.area_transform(dir, r, check);
        self.area_bend(dir, r, check);
        self.area_crop(dir, r, check);
        self.area_seams(dir, r, check);
        self.area_colour(dir, r, check);
        self.area_gradients(dir, r, check);
        self.area_palettes(dir, r, check);
        self.area_mixer(dir, r, check);
        self.area_shapes(dir, r, check);
        self.area_touch(dir, r, check);
        self.area_pixels(dir, r, check);
        (self.tool, self.color, self.bg, self.sel_opts, self.sel_mode, self.wand_merged) = (tool, color, bg, sel_opts, mode, merged);
    }

    /// A white page at a round zoom with an empty layer on it.
    pub(super) fn area_page(&mut self, w: u32, h: u32) {
        self.new_document(w, h, Some([1.0; 3]));
        self.test_frame();
        self.fit_view();
        self.finish_view_anim();
        self.area_do(Action::NewLayer);
    }

    pub(super) fn area_do(&mut self, a: Action) {
        self.actions.push(a);
        self.test_frame();
    }

    pub(super) fn area_drag(&mut self, pts: &[[f32; 2]]) {
        self.pointer_down(self.pen(pts[0], 0.8));
        for p in &pts[1..] {
            self.pointer_move(self.pen(*p, 0.8));
        }
        self.test_frame();
        self.pointer_up(self.pen(pts[pts.len() - 1], 0.8));
        self.test_frame();
    }

    /// The selection's value at a pixel, 0 without one.
    fn sel_at(&self, x: u32, y: u32) -> u8 {
        self.canvas.sel.as_ref().map_or(0, |s| s.mask[(y * self.canvas.w + x) as usize])
    }

    fn sel_count(&self) -> usize {
        self.canvas.sel.as_ref().map_or(0, |s| s.mask.iter().filter(|&&v| v > 127).count())
    }

    pub(super) fn sel_rect(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.apply_selection(rect_poly(a, b), SelMode::Replace);
        self.test_frame();
    }

    /// What the last undo step is called, and whether undo and redo go there and back.
    fn step_holds(&mut self, label: &str) -> bool {
        let named = self.canvas.undo.last().map(|e| e.label) == Some(label);
        let now = self.canvas.sel.as_ref().map(|s| s.mask.clone());
        self.area_do(Action::Undo);
        let back = self.canvas.sel.as_ref().map(|s| s.mask.clone());
        self.area_do(Action::Redo);
        named && back != now && self.canvas.sel.as_ref().map(|s| s.mask.clone()) == now
    }

    /// Smooth, border, colours, moving and transforming the selection.
    fn area_commands(&mut self, r: &mut String, check: Check) {
        self.area_page(300, 200);
        self.fill_rect([20.0, 20.0], [80.0, 60.0], [0.8, 0.2, 0.1]);
        self.fill_rect([80.0, 20.0], [120.0, 60.0], [0.78, 0.22, 0.12]);
        self.fill_rect([200.0, 100.0], [240.0, 140.0], [0.8, 0.2, 0.1]);

        self.sel_rect([20.0, 20.0], [60.0, 60.0]);
        self.area_do(Action::Sel(Act::Smooth(6.0)));
        let ok = self.sel_at(20, 20) < 128 && self.sel_at(40, 40) == 255 && self.step_holds("Smooth selection");
        check(r, ok, "smoothing rounds the selection's corners, one step to undo");

        self.sel_rect([20.0, 20.0], [60.0, 60.0]);
        self.area_do(Action::Sel(Act::Border(6.0)));
        let v = [self.sel_at(18, 40), self.sel_at(21, 40), self.sel_at(40, 40), self.sel_at(14, 40)];
        check(r, v[0] > 127 && v[1] > 127 && v[2] == 0 && v[3] == 0 && self.step_holds("Selection border"), &format!("border leaves a band over the edge ({v:?})"));

        self.wand_tolerance = 12;
        self.sel_rect([25.0, 25.0], [35.0, 35.0]);
        self.area_do(Action::Sel(Act::Colours { touching: true }));
        let near = self.sel_count();
        let held = self.step_holds("Grow by colour");
        self.sel_rect([25.0, 25.0], [35.0, 35.0]);
        self.area_do(Action::Sel(Act::Colours { touching: false }));
        let all = self.sel_count();
        check(r, near == 100 * 40 && all == 100 * 40 + 1600 && held, &format!("growing by colour takes what touches ({near}), similar colours take everything ({all})"));
        self.wand_tolerance = 24;

        // A drag inside the selection moves it, the pixels stay.
        self.tool = Tool::RectSel;
        self.sel_rect([20.0, 20.0], [60.0, 60.0]);
        self.area_drag(&[[40.0, 40.0], [70.0, 60.0], [100.0, 80.0]]);
        let ok = self.sel_count() == 1600 && self.sel_at(81, 61) == 255 && self.sel_at(119, 99) == 255 && self.sel_at(40, 40) == 0;
        let still = self.layer_px(30, 30)[3] == 255 && self.layer_px(110, 90)[3] == 0;
        check(r, ok && still && self.step_holds("Move selection"), "dragging inside a selection moves only the selection");
        self.area_drag(&[[100.0, 80.0]]);
        check(r, self.canvas.sel.is_none(), "a click inside it still drops the selection");

        // Transform: twice as wide, then a quarter turn.
        self.sel_rect([100.0, 80.0], [140.0, 120.0]);
        self.area_do(Action::Sel(Act::Transform));
        let open = self.canvas.xform.is_some();
        if let Some(x) = &mut self.canvas.xform {
            (x.sx, x.rot) = (2.0, std::f32::consts::FRAC_PI_2);
        }
        self.canvas.update_transform();
        let shown = self.sel_shown([140.0, 80.0]);
        self.area_do(Action::TransformApply);
        let n = self.sel_count();
        let ok = open && (n as i32 - 3200).abs() < 20 && self.sel_at(120, 62) == 255 && self.sel_at(102, 100) == 255 && self.sel_at(95, 100) == 0;
        check(r, ok && self.step_holds("Transform selection"), &format!("the selection is transformed on its own ({n} pixels)"));
        check(r, (shown[0] - 140.0).abs() < 0.01 && (shown[1] - 140.0).abs() < 0.01, &format!("its outline follows while it is dragged ({shown:?})"));
        check(r, self.layer_px(110, 90)[3] == 0 && self.layer_px(210, 110)[3] == 255, "the pixels did not take part");
        self.area_do(Action::Sel(Act::Transform));
        if let Some(x) = &mut self.canvas.xform {
            x.center[0] += 30.0;
        }
        let steps = self.canvas.undo.len();
        self.area_do(Action::TransformCancel);
        check(r, self.sel_count() == n && self.canvas.undo.len() == steps, "cancelling leaves the selection as it was");

        // From a mask and from a group.
        self.sel_rect([200.0, 20.0], [260.0, 80.0]);
        self.area_do(Action::AddMask);
        self.area_do(Action::Deselect);
        self.area_do(Action::Sel(Act::FromMask));
        let mask = self.sel_count();
        self.area_do(Action::DeleteMask);
        self.area_do(Action::Deselect);
        self.area_do(Action::GroupLayer);
        self.area_do(Action::Sel(Act::FromGroup));
        let group = self.sel_count();
        check(r, mask == 3600 && group == 100 * 40 + 1600, &format!("selections come from a layer mask ({mask}) and from a whole group ({group})"));
    }

    /// Saved selections: undo, resizing, the file formats.
    fn area_saved(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.area_page(120, 80);
        self.fill_rect([5.0, 5.0], [50.0, 50.0], [0.2, 0.5, 0.7]);
        self.sel_rect([10.0, 20.0], [40.0, 50.0]);
        self.area_do(Action::Sel(Act::SaveAs("Hair".into())));
        self.sel_rect([30.0, 20.0], [70.0, 50.0]);
        self.area_do(Action::Sel(Act::SaveAs("Fl\u{fc}gel".into())));
        self.area_do(Action::Sel(Act::Load(0, SelMode::Intersect)));
        let both = self.sel_count();
        self.area_do(Action::Sel(Act::Load(0, SelMode::Replace)));
        let one = self.sel_count();
        check(r, self.canvas.saved.len() == 2 && both == 300 && one == 900, &format!("saved selections come back and combine ({one}, {both})"));
        self.area_do(Action::Sel(Act::Delete(0)));
        let gone = self.canvas.saved.len() == 1;
        self.area_do(Action::Undo);
        self.area_do(Action::Sel(Act::Rename(0, "Fur".into())));
        let names: Vec<String> = self.canvas.saved.iter().map(|s| s.name.clone()).collect();
        check(r, gone && names == ["Fur", "Fl\u{fc}gel"], &format!("deleting one can be undone, renaming works ({names:?})"));

        let _ = self.area_window(dir, Act::Saved, "saved_selections.png");
        let open = matches!(self.dialog, Dialog::Saved(_));
        self.dialog = Dialog::None;
        check(r, open, "the window with the saved selections opens");

        let want: Vec<Vec<u8>> = (0..2).filter_map(|k| self.canvas.saved_mask(k)).collect();
        let file = dir.join("saved.fude");
        self.save_to(file.clone(), false);
        self.wait_saves(1);
        let psd = dir.join("saved.psd");
        let doc = self.collect_doc();
        let merged = self.canvas.read_composite_raw(&mut self.gpu);
        let wrote = crate::io::export_psd(&psd, &doc, merged);
        for (p, what) in [(file, "fude"), (psd, "Photoshop")] {
            self.new_document(16, 16, None);
            self.open_path(p);
            self.test_frame();
            let names: Vec<String> = self.canvas.saved.iter().map(|s| s.name.clone()).collect();
            let got: Vec<Vec<u8>> = (0..self.canvas.saved.len()).filter_map(|k| self.canvas.saved_mask(k)).collect();
            check(r, wrote.is_ok() && names == ["Fur", "Fl\u{fc}gel"] && got == want, &format!("a {what} file keeps them with their names ({names:?})"));
        }

        // A turn, twice the size and a crop take them along; undo brings all back.
        self.area_do(Action::Reorient(1));
        self.area_do(Action::Sel(Act::Load(0, SelMode::Replace)));
        let turned = (self.sel_count(), self.sel_at(80 - 21, 11), self.canvas.w);
        self.area_do(Action::ResizeImage { w: 160, h: 240 });
        self.area_do(Action::Sel(Act::Load(0, SelMode::Replace)));
        let big = self.sel_count();
        self.area_do(Action::ResizeCanvas { w: 100, h: 240, dx: -60, dy: 0 });
        self.area_do(Action::Sel(Act::Load(0, SelMode::Replace)));
        let cut = self.sel_at(119 - 61, 40);
        check(r, turned == (900, 255, 80) && (big as i32 - 3600).abs() < 60 && cut == 255, &format!("they turn, scale and move with the picture ({turned:?}, {big}, {cut})"));
        while !self.canvas.undo.is_empty() {
            self.area_do(Action::Undo);
        }
        let got: Vec<Vec<u8>> = (0..2).filter_map(|k| self.canvas.saved_mask(k)).collect();
        check(r, got == want, "undo gives them their old size back");
    }

    /// Opens a window with an action and takes a picture of it.
    fn area_window(&mut self, dir: &Path, a: Act, name: &str) -> Result<(), String> {
        self.area_do(Action::Sel(a));
        (0..15).for_each(|_| drop(self.test_frame()));
        self.shot(&dir.join(name))
    }

    /// Magnetic lasso and selection brush on a disc.
    fn area_lasso(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.area_page(300, 240);
        self.apply_selection(crate::raster::ellipse_poly([80.0, 50.0], [220.0, 190.0]), SelMode::Replace);
        self.set_color([0.1, 0.3, 0.6]);
        self.area_do(Action::FillFg);
        self.area_do(Action::Deselect);
        let want = self.canvas.alpha_mask(&self.gpu, self.canvas.active);
        let off = |app: &App| app.canvas.sel.as_ref().map_or(usize::MAX, |s| s.mask.iter().zip(&want).filter(|(a, b)| (**a > 127) != (**b > 127)).count());
        let at = |deg: f32, r: f32| [150.0 + r * deg.to_radians().cos(), 120.0 + r * deg.to_radians().sin()];

        self.tool = Tool::MagLasso;
        self.sel_opts.mag_width = 12.0;
        // Drawn with a hand that is off by up to 6 pixels.
        self.pointer_down(self.pen(at(0.0, 74.0), 0.8));
        for k in 1..=36 {
            let p = self.pen(at(k as f32 * 10.0, if k == 36 { 70.0 } else if k % 2 == 0 { 76.0 } else { 64.0 }), 0.8);
            self.last_pen_at(p.pos);
            self.pointer_move(p);
            self.test_frame();
            if k == 20 {
                let _ = self.shot(&dir.join("magnetic_lasso.png"));
            }
        }
        self.pointer_up(self.pen(at(360.0, 70.0), 0.8));
        self.test_frame();
        if self.mag.is_some() {
            self.shortcut_test(winit::keyboard::NamedKey::Enter);
            self.test_frame();
        }
        let n = off(self);
        check(r, n < 500 && self.mag.is_none(), &format!("the magnetic lasso follows the edge of a disc ({n} of 15394 pixels off)"));
        self.area_do(Action::Deselect);
        self.area_drag(&[at(0.0, 70.0)]);
        let started = self.mag.is_some();
        self.shortcut_test(winit::keyboard::NamedKey::Backspace);
        check(r, started && self.mag.is_none() && self.canvas.sel.is_none(), "Backspace on the first anchor ends it without a selection");

        self.tool = Tool::SelBrush;
        self.sel_opts = crate::selbrush::Opts { size: 50.0, ..Default::default() };
        self.area_drag(&[[120.0, 100.0], [180.0, 100.0], [180.0, 145.0], [120.0, 145.0]]);
        let n = off(self);
        check(r, n < 260 && self.step_holds("Selection brush"), &format!("the selection brush fills the disc to its edge ({n} pixels off)"));
        let _ = self.shot(&dir.join("selection_brush.png"));
        let before = self.sel_opts.size;
        self.area_do(Action::BrushSize(true));
        check(r, self.sel_opts.size > before, "the brush size keys work on it");
        // Both tools are on their keys a second time.
        self.tool = Tool::Brush;
        let mut seen = Vec::new();
        for t in [Tool::Wand, Tool::Wand, Tool::Lasso, Tool::Lasso, Tool::Lasso] {
            self.run_command(crate::keys::Target::Tool(t));
            seen.push(self.tool);
        }
        check(r, seen == [Tool::Wand, Tool::SelBrush, Tool::Lasso, Tool::PolyLasso, Tool::MagLasso], &format!("the keys of wand and lasso go through their tools ({seen:?})"));
    }

    /// Where the pen was last, as the overlay sees it.
    fn last_pen_at(&mut self, p: [f32; 2]) {
        if let Some(l) = &mut self.last_pen {
            (l.x, l.y) = (p[0], p[1]);
        }
        let ppp = self.ppp();
        self.test_events.push(egui::Event::PointerMoved(egui::pos2(p[0] / ppp, p[1] / ppp)));
    }

    /// Refine edge on strands of hair: selection, mask and new layer.
    fn area_refine(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.area_page(240, 160);
        self.fill_rect([0.0, 0.0], [240.0, 160.0], [0.8, 0.85, 0.95]);
        self.fill_rect([40.0, 30.0], [120.0, 130.0], [0.2, 0.1, 0.05]);
        for y in (34..126).step_by(8) {
            self.fill_rect([120.0, y as f32], [150.0, y as f32 + 2.0], [0.2, 0.1, 0.05]);
        }
        self.sel_rect([40.0, 30.0], [135.0, 130.0]);
        let score = |m: &dyn Fn(u32, u32) -> u8| {
            let on = (34..126).step_by(8).filter(|&y| m(145, y) > 200).count();
            let gaps = (38..120).step_by(8).filter(|&y| m(128, y) < 50).count();
            (on, gaps)
        };
        let rough = score(&|x, y| self.sel_at(x, y));
        self.area_do(Action::Sel(Act::Refine));
        let wait = |app: &mut App| {
            for _ in 0..400 {
                app.test_frame();
                if !matches!(&app.dialog, Dialog::Refine(s) if s.busy()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        wait(self);
        // The pen goes over the hair.
        if let Dialog::Refine(s) = &mut self.dialog {
            s.size = 20.0;
        }
        for x in [126.0, 140.0, 154.0] {
            self.area_drag(&[[x, 30.0], [x, 130.0]]);
        }
        wait(self);
        let _ = self.shot(&dir.join("refine_edge.png"));
        let film = self.canvas.film.is_some();
        let Dialog::Refine(s) = std::mem::replace(&mut self.dialog, Dialog::None) else {
            check(r, false, "the refine edge window opens");
            return;
        };
        let mut s = *s;
        self.refine_apply(&s);
        self.test_frame();
        let fine = score(&|x, y| self.sel_at(x, y));
        check(r, film && rough == (0, 0) && fine == (12, 11) && self.step_holds("Refine edge"), &format!("refine edge finds the strands and the gaps ({rough:?} to {fine:?})"));

        let n = self.canvas.layers.len();
        s.to = crate::refine::To::Mask;
        self.refine_apply(&s);
        let mask = self.canvas.layers[self.canvas.active].mask.is_some();
        self.area_do(Action::Undo);
        let none = self.canvas.layers[self.canvas.active].mask.is_none();
        s.to = crate::refine::To::Layer;
        self.refine_apply(&s);
        self.test_frame();
        let made = self.canvas.layers.len() == n + 1;
        let c = self.layer_px(145, 34);
        let below = self.canvas.active > 0 && !self.canvas.layers[self.canvas.active - 1].visible;
        self.area_do(Action::Undo);
        let back = self.canvas.layers.len() == n && self.canvas.layers[self.canvas.active].visible;
        check(r, mask && none, "the result can become the layer's mask");
        check(r, made && below && back && c[2] < 60, &format!("or a layer of its own with clean colours, one step to undo ({c:?})"));
        self.canvas.film_look(crate::selfilm::Look::Off);
        check(r, self.canvas.film.is_none(), "nothing of the preview stays in memory");
    }

    /// Colour families and the preview on the canvas.
    fn area_range(&mut self, dir: &Path, r: &mut String, check: Check) {
        use crate::colour_range::{Range, What};
        use crate::selfilm::Look;
        self.area_page(180, 60);
        for (k, c) in [[0.9, 0.1, 0.1], [0.1, 0.8, 0.15], [0.5, 0.5, 0.5]].into_iter().enumerate() {
            self.fill_rect([k as f32 * 60.0, 0.0], [k as f32 * 60.0 + 60.0, 60.0], c);
        }
        let got: Vec<usize> = [What::Reds, What::Greens, What::Blues]
            .into_iter()
            .map(|what| {
                self.colour_range_select(&Range { what, ..Default::default() }, SelMode::Replace);
                let n = self.sel_count();
                self.area_do(Action::Deselect);
                n
            })
            .collect();
        check(r, got == [3600, 3600, 0], &format!("colour range picks reds and greens by their hue ({got:?})"));
        self.area_do(Action::ColourRange);
        let mut px = Vec::new();
        for look in [Look::Off, Look::Black, Look::White, Look::Mask, Look::Red] {
            if let Dialog::ColourRange(s) = &mut self.dialog {
                s.range.what = What::Reds;
                (s.look, s.redraw) = (look, true);
            }
            self.test_frame();
            let _ = self.shot(&dir.join(format!("range_{look:?}.png")));
            let img = image::open(dir.join(format!("range_{look:?}.png"))).map(|i| i.to_rgb8());
            let at = |app: &App, d: [f32; 2]| {
                let s = app.view.doc_to_screen(d, app.doc_size());
                img.as_ref().map_or([0; 3], |i| i.get_pixel(s[0] as u32, s[1] as u32).0)
            };
            px.push([at(self, [40.0, 50.0]), at(self, [150.0, 50.0])]);
        }
        let near = |a: [u8; 3], b: [u8; 3]| (0..3).all(|k| a[k].abs_diff(b[k]) < 12);
        let ok = near(px[1][0], px[0][0]) && near(px[1][1], [0; 3]) && near(px[2][1], [255; 3]) && near(px[3][0], [255; 3]) && near(px[3][1], [0; 3]) && px[4][1][0] > px[4][1][1] + 60;
        check(r, ok, &format!("the canvas shows the range on black, white, as mask and red film ({px:?})"));
        self.dialog = Dialog::None;
        self.canvas.film_look(Look::Off);
        self.test_frame();
    }

    fn area_begin(&mut self, mode: crate::canvas::XMode) {
        self.area_do(Action::Xf(crate::xformui::Act::Begin(mode)));
    }

    /// Pixels of the active layer that hold something.
    pub(super) fn layer_count(&mut self) -> usize {
        let i = self.canvas.active;
        let d = self.canvas.depth;
        self.canvas.read_raw(&self.gpu, i).chunks_exact(d.bytes()).filter(|p| d.get(p)[3] > 0.5).count()
    }

    /// Numbers, the reference point, doing it again and how pixels are read.
    fn area_transform(&mut self, dir: &Path, r: &mut String, check: Check) {
        use crate::canvas::{Sampling, XMode};
        use crate::xformui::Act as Xf;
        let old = (self.canvas.sampling, self.xform_opts);
        self.area_page(300, 200);
        self.fill_rect([40.0, 40.0], [80.0, 60.0], [0.8, 0.2, 0.1]);
        self.area_begin(XMode::Free);
        if let Some(x) = &mut self.canvas.xform {
            // Around the top left corner: that one stays.
            x.pivot = [-20.0, -10.0];
            x.around_pivot(|x| (x.sx, x.sy) = (2.0, 3.0));
        }
        self.canvas.update_transform();
        let at = self.canvas.xform.as_ref().map(|x| x.pivot_now()).unwrap_or_default();
        let _ = self.shot(&dir.join("transform_numbers.png"));
        self.area_do(Action::TransformApply);
        let n = self.layer_count();
        let ok = at == [40.0, 40.0] && n.abs_diff(80 * 60) < 8 && self.layer_px(41, 41)[3] == 255 && self.layer_px(118, 98)[3] == 255 && self.layer_px(122, 98)[3] == 0;
        check(r, ok, &format!("scaling goes by the reference point ({n} pixels, {at:?})"));

        // Dragging the reference point, then turning around it.
        self.xform_opts.point = true;
        self.area_begin(XMode::Free);
        self.area_drag(&[[80.0, 70.0], [150.0, 90.0], [160.0, 70.0]]);
        let p = self.canvas.xform.as_ref().map(|x| (x.pivot_now(), x.center)).unwrap_or_default();
        self.mods = winit::keyboard::ModifiersState::SHIFT;
        self.area_drag(&[[160.0, 130.0], [120.0, 120.0], [100.0, 70.0]]);
        self.mods = Default::default();
        let q = self.canvas.xform.as_ref().map(|x| (x.pivot_now(), x.center, x.rot.to_degrees())).unwrap_or_default();
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 1.0;
        let ok = near(p.0, [160.0, 70.0]) && near(p.1, [80.0, 70.0]) && near(q.0, [160.0, 70.0]) && near(q.1, [160.0, -10.0]) && (q.2.abs() - 90.0).abs() < 0.1;
        check(r, ok, &format!("the reference point can be dragged and the box turns around it ({p:?} {q:?})"));
        self.area_do(Action::TransformCancel);
        self.xform_opts.point = false;

        // Again: the same way once more, and on a copy.
        self.area_page(300, 200);
        self.fill_rect([20.0, 20.0], [40.0, 40.0], [0.1, 0.4, 0.8]);
        self.area_begin(XMode::Free);
        if let Some(x) = &mut self.canvas.xform {
            x.center[0] += 50.0;
        }
        self.canvas.update_transform();
        self.area_do(Action::TransformApply);
        self.area_do(Action::Xf(Xf::Again));
        let again = [self.layer_px(130, 30)[3], self.layer_px(80, 30)[3], self.layer_px(30, 30)[3]];
        let layers = self.canvas.layers.len();
        self.area_do(Action::Xf(Xf::AgainCopy));
        let copy = [self.layer_px(180, 30)[3], self.layer_px(130, 30)[3]];
        let ok = again == [255, 0, 0] && copy == [255, 0] && self.canvas.layers.len() == layers + 1 && self.canvas.xform.is_none();
        check(r, ok, &format!("transform again repeats the last one, also on a copy ({again:?} {copy:?})"));

        // Ways to read pixels.
        let mut seen = Vec::new();
        for (s, name, _) in Sampling::ALL {
            self.area_page(64, 64);
            self.fill_rect([20.0, 20.0], [22.0, 40.0], [0.0, 0.0, 0.0]);
            self.fill_rect([22.0, 20.0], [24.0, 40.0], [1.0, 1.0, 1.0]);
            self.canvas.sampling = s;
            self.area_begin(XMode::Free);
            if let Some(x) = &mut self.canvas.xform {
                x.sx = 8.0;
            }
            self.canvas.update_transform();
            self.area_do(Action::TransformApply);
            let row: Vec<u8> = (8..36).map(|x| self.layer_px(x, 30)[0]).collect();
            // The step from black to white, how steep it is.
            let steep = row.windows(2).map(|v| v[1].abs_diff(v[0])).max().unwrap_or(0);
            seen.push((s, name, steep));
        }
        let of = |s| seen.iter().find(|v| v.0 == s).map_or(0, |v| v.2);
        let (n, l, c, b) = (of(Sampling::Nearest), of(Sampling::Lanczos), of(Sampling::Bicubic), of(Sampling::Bilinear));
        let ok = n > 250 && n > l && l >= c && c > b && b > 0;
        check(r, ok, &format!("nearest keeps pixels hard, bicubic and Lanczos are sharper than bilinear ({seen:?})"));
        self.canvas.sampling = Sampling::Nearest;
        self.area_page(16, 16);
        self.fill_rect([0.0, 0.0], [1.0, 16.0], [0.9, 0.1, 0.1]);
        self.area_do(Action::ResizeImage { w: 48, h: 48 });
        let row: Vec<u8> = (0..12).map(|x| self.layer_px(x, 5)[3]).collect();
        check(r, row[..3] == [255; 3] && row[3..] == [0; 9], &format!("image size reads pixels the same way ({row:?})"));
        (self.canvas.sampling, self.xform_opts) = old;
    }

    /// Mesh, cage and puppet through the pen, with a selection, and again.
    fn area_bend(&mut self, dir: &Path, r: &mut String, check: Check) {
        use crate::canvas::XMode;
        for (mode, name) in [(XMode::Mesh, "mesh"), (XMode::Cage, "cage"), (XMode::Puppet, "puppet")] {
            self.area_page(300, 200);
            self.fill_rect([50.0, 80.0], [250.0, 120.0], [0.2, 0.5, 0.3]);
            let before = self.layer_count();
            self.area_begin(mode);
            // Nothing pulled: nothing changes.
            let steps = self.canvas.undo.len();
            self.area_do(Action::TransformApply);
            let same = self.canvas.undo.len() == steps && self.layer_count() == before;
            self.area_begin(mode);
            match mode {
                XMode::Puppet => {
                    for x in [60.0, 150.0, 240.0] {
                        self.area_drag(&[[x, 100.0]]);
                    }
                    self.area_drag(&[[240.0, 100.0], [235.0, 80.0], [225.0, 50.0]]);
                }
                XMode::Mesh => self.area_drag(&[[250.0, 80.0], [250.0, 60.0], [250.0, 30.0]]),
                _ => {
                    self.area_drag(&[[250.0, 80.0], [250.0, 60.0], [250.0, 30.0]]);
                    self.area_drag(&[[250.0, 120.0], [250.0, 100.0], [250.0, 70.0]]);
                }
            }
            let pts = self.canvas.xform.as_ref().map_or(0, |x| x.points().len());
            let _ = self.shot(&dir.join(format!("bend_{name}.png")));
            self.area_do(Action::TransformApply);
            let n = self.layer_count();
            let left = self.layer_px(60, 100)[3];
            let up = (30..75).any(|y| self.layer_px(238, y)[3] == 255);
            let label = self.canvas.undo.last().map(|e| e.label);
            self.area_do(Action::Undo);
            let back = self.layer_count() == before && self.layer_px(238, 60)[3] == 0;
            self.area_do(Action::Redo);
            let ok = same && left == 255 && up && back && label == Some("Transform") && n.abs_diff(before) < before / 3;
            check(r, ok, &format!("{name}: pulled pixels follow, the far end stays, undo works ({pts} points, {before} to {n} pixels, untouched {same}, up {up})"));
            // The same bend on other pixels.
            self.area_page(300, 200);
            self.fill_rect([50.0, 100.0], [250.0, 140.0], [0.2, 0.5, 0.3]);
            self.area_do(Action::Xf(crate::xformui::Act::Again));
            let m = self.layer_count();
            let up = (50..95).any(|y| self.layer_px(238, y)[3] == 255);
            check(r, up && m.abs_diff(n) < 60, &format!("{name}: transform again bends other pixels the same way ({n}, {m})"));
        }
        // With a selection: what is not selected stays, the selection follows.
        self.area_page(300, 200);
        self.fill_rect([50.0, 60.0], [250.0, 140.0], [0.2, 0.5, 0.3]);
        self.sel_rect([150.0, 60.0], [250.0, 140.0]);
        self.area_begin(XMode::Mesh);
        if let Some(b) = self.canvas.xform.as_mut().and_then(|x| x.bend.as_mut()) {
            b.regrid(3, 3, [100.0, 80.0]);
            b.start_move();
            b.move_all([30.0, 0.0]);
        }
        self.canvas.update_transform();
        self.area_do(Action::TransformApply);
        let got = [self.layer_px(100, 100)[3], self.layer_px(165, 100)[3], self.layer_px(200, 100)[3], self.layer_px(275, 100)[3]];
        let sel = [self.sel_at(165, 100), self.sel_at(200, 100), self.sel_at(275, 100)];
        check(r, got == [255, 0, 255, 255] && sel == [0, 255, 255], &format!("a bend moves only what is selected and takes the selection along ({got:?} {sel:?})"));
        // The selection alone.
        self.sel_rect([100.0, 60.0], [200.0, 140.0]);
        self.area_do(Action::Sel(Act::Transform));
        self.area_begin(XMode::Mesh);
        self.area_drag(&[[200.0, 60.0], [215.0, 45.0], [230.0, 30.0]]);
        self.area_do(Action::TransformApply);
        check(r, self.sel_at(222, 40) > 127 && self.sel_at(150, 100) == 255 && self.layer_px(222, 40)[3] == 0, "a selection can be bent by itself");
        check(r, self.canvas.xform.is_none(), "no transform is left open");
    }

    /// The crop tool: ratio, turning, perspective, content.
    fn area_crop(&mut self, dir: &Path, r: &mut String, check: Check) {
        let opts = self.crop_opts;
        self.area_page(300, 200);
        self.fill_rect([100.0, 50.0], [200.0, 150.0], [0.8, 0.3, 0.1]);
        self.tool = Tool::Crop;
        self.crop_opts = crate::crop::Opts { ratio: Some([1.0, 1.0]), ..Default::default() };
        self.test_frame();
        self.area_drag(&[[90.0, 40.0], [150.0, 100.0], [210.0, 130.0]]);
        let size = self.crop.as_ref().map(|c| c.out_size(9999));
        let _ = self.shot(&dir.join("crop.png"));
        self.shortcut_test(winit::keyboard::NamedKey::Enter);
        self.test_frame();
        let ok = size == Some([120, 120]) && (self.canvas.w, self.canvas.h) == (120, 120) && self.layer_px(10, 10)[3] == 255 && self.layer_px(9, 9)[3] == 0;
        check(r, ok, &format!("a square crop drawn with the pen ({size:?})"));
        self.area_do(Action::Undo);
        check(r, (self.canvas.w, self.canvas.h) == (300, 200) && self.layer_px(100, 50)[3] == 255, "undo brings the whole picture back");

        // Straightened along the edge of a turned rectangle.
        self.area_page(300, 200);
        let a = 10f32.to_radians();
        let turn = |x: f32, y: f32| [150.0 + x * a.cos() - y * a.sin(), 100.0 + x * a.sin() + y * a.cos()];
        self.apply_selection(vec![turn(-60.0, -40.0), turn(60.0, -40.0), turn(60.0, 40.0), turn(-60.0, 40.0)], SelMode::Replace);
        self.set_color([0.1, 0.1, 0.7]);
        self.area_do(Action::FillFg);
        self.area_do(Action::Deselect);
        let before = self.layer_count();
        self.tool = Tool::Crop;
        self.crop_opts = Default::default();
        self.test_frame();
        if let Some(c) = &mut self.crop {
            c.level = true;
        }
        self.area_drag(&[turn(-60.0, -40.0), turn(0.0, -40.0), turn(60.0, -40.0)]);
        let rot = self.crop.as_ref().map_or(0.0, |c| c.rot.to_degrees());
        let _ = self.shot(&dir.join("crop_straighten.png"));
        self.crop_apply();
        self.test_frame();
        let (cx, cy) = (self.canvas.w as i32 / 2, self.canvas.h as i32 / 2);
        let edge: Vec<u8> = [-50, 0, 50].iter().map(|x| self.layer_px(cx + x, cy - 38)[3]).collect();
        let over: Vec<u8> = [-50, 0, 50].iter().map(|x| self.layer_px(cx + x, cy - 42)[3]).collect();
        let n = self.layer_count();
        let ok = (rot - 10.0).abs() < 0.2 && edge == [255; 3] && over == [0; 3] && n.abs_diff(before) < 60;
        check(r, ok, &format!("straightening along a line levels the picture ({rot:.2} degrees, {edge:?} {over:?}, {before} to {n} pixels)"));
        self.area_do(Action::Undo);

        // A trapezoid pulled straight.
        self.area_page(300, 200);
        let q = [[100.0, 40.0], [200.0, 40.0], [240.0, 160.0], [60.0, 160.0]];
        self.apply_selection(q.to_vec(), SelMode::Replace);
        self.area_do(Action::FillFg);
        self.area_do(Action::Deselect);
        self.tool = Tool::Crop;
        self.test_frame();
        if let Some(c) = &mut self.crop {
            c.quad = Some(q);
        }
        let _ = self.shot(&dir.join("crop_perspective.png"));
        self.crop_apply();
        self.test_frame();
        let (w, h) = (self.canvas.w, self.canvas.h);
        let n = self.layer_count();
        check(r, w == 180 && n as u32 > w * h * 98 / 100 && self.canvas.undo.last().map(|e| e.label) == Some("Perspective crop"), &format!("a perspective crop fills the picture ({w} x {h}, {n} pixels)"));

        // Down to what is there.
        self.new_document(120, 90, None);
        self.test_frame();
        self.fill_rect([30.0, 20.0], [70.0, 60.0], [0.5, 0.5, 0.5]);
        self.area_do(Action::CropToContent);
        check(r, (self.canvas.w, self.canvas.h) == (40, 40), &format!("crop to content cuts off what is empty ({} x {})", self.canvas.w, self.canvas.h));
        self.crop_opts = opts;
        self.tool = Tool::Brush;
        self.test_frame();
        check(r, self.crop.is_none(), "the box goes with the tool");
    }

    /// Content-aware scale: a thing keeps its shape, whole picture and one layer.
    fn area_seams(&mut self, dir: &Path, r: &mut String, check: Check) {
        let wait = |app: &mut App| {
            for _ in 0..2000 {
                app.test_frame();
                if !matches!(&app.dialog, Dialog::Seam(s) if s.working()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        self.area_page(300, 160);
        self.fill_rect([100.0, 40.0], [160.0, 120.0], [0.9, 0.2, 0.1]);
        self.sel_rect([100.0, 40.0], [160.0, 120.0]);
        self.area_do(Action::Sel(Act::SaveAs("Thing".into())));
        self.area_do(Action::SeamScale);
        // The window fades in.
        (0..15).for_each(|_| drop(self.test_frame()));
        let _ = self.shot(&dir.join("seam_scale.png"));
        let Dialog::Seam(mut s) = std::mem::replace(&mut self.dialog, Dialog::None) else {
            check(r, false, "the content-aware scale window opens");
            return;
        };
        (s.w, s.h) = (180, 160);
        self.seam_start(&mut s);
        let began = s.working();
        self.dialog = Dialog::Seam(s);
        wait(self);
        let n = self.layer_count();
        let saved = self.canvas.saved_mask(0).map_or(0, |m| m.iter().filter(|v| **v > 127).count());
        let ok = began && self.canvas.w == 180 && n == 60 * 80 && saved == 60 * 80;
        check(r, ok, &format!("content-aware scale narrows the picture around a thing ({} px wide, {n} pixels, {saved} in the saved selection)", self.canvas.w));
        self.area_do(Action::Undo);
        check(r, self.canvas.w == 300 && self.layer_count() == n, "undo gives the old size back");

        // One layer only, taller.
        self.area_do(Action::Deselect);
        self.fill_rect([160.0, 40.0], [220.0, 120.0], [0.5, 0.5, 0.5]);
        self.area_do(Action::SeamScale);
        if let Dialog::Seam(mut s) = std::mem::replace(&mut self.dialog, Dialog::None) {
            (s.whole, s.w, s.h) = (false, 90, 80);
            self.seam_start(&mut s);
            self.dialog = Dialog::Seam(s);
        }
        wait(self);
        let n = self.layer_count();
        check(r, self.canvas.w == 300 && n == 90 * 80 && self.step_label("Content-aware scale"), &format!("one layer is scaled inside the picture ({n} pixels)"));
        // Cancelled while it works.
        let steps = self.canvas.undo.len();
        self.area_do(Action::SeamScale);
        if let Dialog::Seam(mut s) = std::mem::replace(&mut self.dialog, Dialog::None) {
            (s.w, s.h) = (150, 80);
            self.seam_start(&mut s);
        }
        self.test_frame();
        check(r, self.canvas.undo.len() == steps && self.canvas.w == 300, "closing the window stops the work");
    }

    pub(super) fn step_label(&self, l: &str) -> bool {
        self.canvas.undo.last().map(|e| e.label) == Some(l)
    }
}
