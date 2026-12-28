//! Self test checks for working with many frames, light table, keyframes, camera, animated
//! masks, sound, sprite sheets and animations from files. `--part 13` runs only these and
//! the films.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::anim::{Cmd, MAX_FRAMES};
use crate::app::{Action, App, Dialog};
use crate::frameops::{Edit, Pick, Row};
use crate::frames::{Choice, Kind};
use crate::motion::{Ease, Pose};
use crate::timeline::Act;

const RED: [f32; 3] = [0.9, 0.1, 0.2];

impl App {
    pub(super) fn frame_tools(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.frame_edits(r, check);
        self.frame_mouse(dir, r, check);
        self.frame_scrub(r, check);
        self.light_table(dir, r, check);
        self.keyframes(dir, r, check);
        self.camera(dir, r, check);
        self.mask_frames(r, check);
        self.frame_sound(dir, r, check);
        self.sheets_and_imports(dir, r, check);
        self.stop_playing();
        self.timeline.open = false;
        self.timeline.picks.clear();
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        self.test_frame();
        self.fit_view();
    }

    /// Which of the drawings `base` each frame shows, as digits.
    fn order(&mut self, base: &[Vec<u8>]) -> String {
        self.frames_seen().iter().map(|p| base.iter().position(|b| b == p).map_or('?', |i| char::from(b'0' + i as u8))).collect()
    }

    /// Picks drawings of the active layer by number.
    fn pick_some(&mut self, which: std::ops::Range<usize>) {
        let layer = self.canvas.layers[self.canvas.active].id;
        self.timeline.picks = self.canvas.row_places(layer, Row::Cel)[which].iter().map(|k| Pick { layer, row: Row::Cel, key: k.0 }).collect();
    }

    fn frame_edits(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.film_doc(8);
        let base = self.frames_seen();
        let steps = self.canvas.undo.len();
        let bytes = self.canvas.anim_bytes();
        let mut bad = Vec::new();
        for (sel, e, want) in [
            (2..4, Edit::Move(3), "01564237"),
            (2..4, Edit::Move(-9), "23014567"),
            (2..4, Edit::CopyBy(4), "01234523"),
            (0..8, Edit::Reverse, "76543210"),
            (2..6, Edit::Reverse, "01543267"),
            (2..4, Edit::Hold(3), "012223334567"),
            (2..4, Edit::HoldBy(1), "0122334567"),
            (4..5, Edit::MoveRest(2), "0123334567"),
            (2..4, Edit::Delete(true), "014567"),
            (2..4, Edit::Delete(false), "01114567"),
        ] {
            self.pick_some(sel);
            self.time(Act::Edit(e));
            let now = self.order(&base);
            self.act(Action::Undo);
            let undone = self.order(&base);
            self.act(Action::Redo);
            let redone = self.order(&base);
            self.act(Action::Undo);
            if (now.as_str(), undone.as_str(), redone.as_str()) != (want, "01234567", want) {
                bad.push(format!("{e:?}: {now} instead of {want}, undone {undone}, redone {redone}"));
            }
        }
        check(r, bad.is_empty() && self.canvas.undo.len() == steps && self.canvas.anim_bytes() == bytes, &format!("frames: several at once move, copy, reverse, hold and go, one undo step each, without copying a pixel {bad:?}"));

        // Names, marks, and what does not work says so.
        self.pick_some(1..3);
        self.time(Act::Edit(Edit::Mark(5)));
        let picks = self.timeline.picks.clone();
        self.canvas.anim_name(&self.gpu, "Walk", &picks);
        let told = |app: &App| -> Vec<(Option<String>, u8)> { picks.iter().filter_map(|p| app.canvas.key_of(p)).map(|k| (k.name.as_deref().map(String::from), k.mark)).collect() };
        let named = told(self);
        self.act(Action::Undo);
        self.act(Action::Undo);
        let gone = told(self);
        self.pick_some(0..8);
        self.time(Act::Edit(Edit::Delete(true)));
        let all = self.status_text().to_string();
        self.pick_some(0..1);
        self.time(Act::Edit(Edit::Reverse));
        let one = self.status_text().to_string();
        check(
            r,
            named == [(Some("Walk 1".into()), 5), (Some("Walk 2".into()), 5)] && gone == [(None, 0), (None, 0)] && all.contains("only frame") && one.contains("two or more") && self.order(&base) == "01234567",
            &format!("frames: names and marks stay with the drawings and undo ({named:?}), deleting all and reversing one is refused ({all} / {one})"),
        );

        // Copied to another layer and into another picture, of another size.
        self.pick_some(1..4);
        self.time(Act::Copy);
        self.act(Action::NewLayer);
        self.cmd(Cmd::Animate);
        self.time(Act::Goto(5));
        self.time(Act::Paste);
        let places: Vec<u32> = self.canvas.row_places(self.canvas.layers[self.canvas.active].id, Row::Cel).iter().map(|k| k.1).collect();
        let picked = self.timeline.picks.len();
        self.new_document(100, 60, None);
        self.test_frame();
        self.cmd(Cmd::Animate);
        self.time(Act::Paste);
        // The squares 1 to 3 stand at 40, 72 and 104: the last one is outside.
        let small: Vec<bool> = (0..3).map(|f| {
            self.time(Act::Goto(f));
            let x = [44, 76, 99][f as usize];
            self.layer_px(x, 20)[3] == 255
        }).collect();
        check(r, places == [0, 5, 6, 7] && picked == 3 && small == [true, true, false], &format!("frames: copied ones paste on another layer ({places:?}) and into a smaller picture ({small:?})"));
    }

    fn drag_keys(&mut self, a: egui::Pos2, b: egui::Pos2, modifiers: egui::Modifiers) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        self.test_events.push(egui::Event::ModifiersChanged(modifiers));
        self.test_events.push(egui::Event::PointerMoved(a));
        self.test_frame();
        self.test_events.push(button(a, true));
        self.test_frame();
        if a != b {
            for i in 1..=5 {
                self.test_events.push(egui::Event::PointerMoved(a + (b - a) * (i as f32 / 5.0)));
                self.test_frame();
            }
        }
        self.test_events.push(button(b, false));
        self.test_frame();
        self.test_events.push(egui::Event::ModifiersChanged(Default::default()));
        self.test_frame();
    }

    fn frame_mouse(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.film_doc(8);
        let base = self.frames_seen();
        self.timeline.open = true;
        self.time(Act::First);
        for _ in 0..10 {
            self.test_frame();
        }
        let Some(area) = self.ui.area_rects.iter().find(|a| a.0 == crate::ui::AREA_TIMELINE).map(|a| a.1) else {
            return check(r, false, "frames: the timeline shows");
        };
        let at = |f: f32, y: f32| egui::pos2(area.min.x + 8.0 + 132.0 + f * 14.0, area.min.y + 34.0 + 18.0 + y);
        let (plain, shift, ctrl) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT, egui::Modifiers::COMMAND | egui::Modifiers::CTRL);
        let picked = |app: &App| -> Vec<u32> {
            let mut v: Vec<u32> = app.timeline.picks.iter().filter_map(|p| app.canvas.key_of(p)).map(|k| k.at).collect();
            v.sort_unstable();
            v
        };
        let mut seen = Vec::new();
        for (f, m) in [(1.5, plain), (4.5, shift), (2.5, ctrl), (6.5, ctrl)] {
            self.drag_keys(at(f, 11.0), at(f, 11.0), m);
            seen.push(picked(self));
        }
        let _ = self.shot(&dir.join("frames-picked.png"));
        check(r, seen == [vec![1], vec![1, 2, 3, 4], vec![1, 3, 4], vec![1, 3, 4, 6]], &format!("frames: click picks one, Shift a range, Ctrl adds and takes away ({seen:?})"));
        let mut got = Vec::new();
        for (sel, m) in [(2..4, plain), (2..4, ctrl), (3..4, shift)] {
            self.pick_some(sel);
            self.drag_keys(at(3.5, 11.0), at(6.5, 11.0), m);
            got.push(self.order(&base));
            self.act(Action::Undo);
        }
        // From a free place over two drawings.
        self.drag_keys(at(9.5, 18.0), at(6.5, 5.0), plain);
        let boxed = picked(self);
        check(
            r,
            got == ["01564237", "01234237", "01222234567"] && boxed == [6, 7],
            &format!("frames: dragging moves, with Ctrl copies, with Shift takes the rest along, a box picks ({got:?}, {boxed:?})"),
        );
        self.time(Act::Edit(Edit::Lit));
        self.pick_some(1..3);
        self.time(Act::Edit(Edit::Mark(2)));
        let picks = self.timeline.picks.clone();
        self.canvas.anim_name(&self.gpu, "Step", &picks);
        let _ = self.shot(&dir.join("frames-marked.png"));
        self.timeline.picks.clear();
        // The frame window.
        self.time(Act::Name);
        for _ in 0..10 {
            self.test_frame();
        }
        let open = matches!(self.dialog, Dialog::FrameName { .. });
        let _ = self.shot(&dir.join("frames-name.png"));
        self.dialog = Dialog::None;
        self.test_frame();
        check(r, open, "frames: the name window opens");
    }

    /// Dragging along the ruler of a large document: the second time over must not unpack.
    fn frame_scrub(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(2000, 1400, Some([1.0; 3]));
        self.test_frame();
        self.act(Action::NewLayer);
        for k in 0..24u32 {
            if k > 0 {
                self.cmd(Cmd::New);
            }
            let x = 60.0 + k as f32 * 50.0;
            self.fill_rect([x, 100.0], [x + 700.0, 1300.0], [0.03 * k as f32, 0.5, 0.4]);
        }
        let mut times = Vec::new();
        let mut held = 0;
        self.timeline.drag = Some(crate::tracks::Drag::Scrub);
        for _ in 0..2 {
            for f in 0..24 {
                let t = Instant::now();
                self.time_act(Act::Goto(f));
                times.push(t.elapsed().as_secs_f32() * 1000.0);
                held = held.max(self.ready_bytes());
                self.test_frame();
            }
        }
        times.sort_by(f32::total_cmp);
        let (mid, most) = (times[times.len() / 2], times[times.len() - 2]);
        self.timeline.drag = None;
        self.time(Act::ScrubEnd);
        let after = self.ready_bytes();
        check(r, mid < 16.0 && held > 0 && held <= 64 << 20 && after == 0, &format!("frames: scrubbing 2000 x 1400 takes {mid:.1} ms a frame, at most {most:.1}, holds {} MB at most and {after} bytes afterwards", held >> 20));
    }

    fn light_table(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0; 3]));
        self.test_frame();
        self.act(Action::NewLayer);
        self.mark(0);
        for k in 1..6 {
            self.cmd(Cmd::New);
            self.mark(k);
        }
        self.time(Act::Goto(5));
        let plain = self.picture();
        self.pick_some(1..2);
        self.time(Act::Edit(Edit::Lit));
        self.timeline.picks.clear();
        // Square 1 far away, without onion skins; square 2 is not on the table.
        let on = [self.seen_px(52, 20), self.seen_px(84, 20)];
        let green = on[0][1] as i32 - on[0][0] as i32;
        let mut o = self.canvas.anim.as_ref().map(|a| a.onion).unwrap_or_default();
        o.tint[2] = [255, 0, 255];
        self.time(Act::Skins(o));
        let violet = self.seen_px(52, 20);
        o.light = 0;
        self.time(Act::Skins(o));
        let off = self.seen_px(52, 20);
        o.light = 80;
        (o.plain, o.tint[0]) = (true, [10, 200, 240]);
        self.time(Act::Skins(o));
        let own = self.seen_px(52, 20);
        let _ = self.shot(&dir.join("light-table.png"));
        let same = self.picture() == plain;
        // Saved and opened with its colours.
        let path = dir.join("light.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
        self.open_path(path);
        self.test_frame();
        let kept = self.canvas.anim.as_ref().map(|a| a.onion) == Some(o) && self.canvas.layers[self.canvas.active].track.as_ref().is_some_and(|t| t.keys.iter().map(|k| k.lit).collect::<Vec<_>>() == [false, true, false, false, false, false]);
        check(
            r,
            green > 8 && on[0][1] > on[0][2] + 8 && on[1] == [255; 4] && violet[0] > violet[1] + 30 && off == [255; 4] && own[0] > own[1] && own[1] < 200 && same && saved && kept,
            &format!("light table: a picked drawing shines through in its colour ({on:?}, {violet:?}), off {off:?}, untinted {own:?}, never in the picture ({same}), kept in the file ({kept})"),
        );
    }

    fn keyframes(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0; 3]));
        self.test_frame();
        self.act(Action::NewLayer);
        self.fill_rect([20.0, 20.0], [60.0, 50.0], RED);
        self.cmd(Cmd::Animate);
        let id = self.canvas.layers[self.canvas.active].id;
        self.cmd(Cmd::Range(0, 10));
        let bytes = self.canvas.anim_bytes();
        self.time(Act::Pose(id, Pose::default()));
        self.time(Act::Goto(10));
        self.time(Act::Pose(id, Pose { x: 100.0, y: 20.0, opacity: 0.5, ..Default::default() }));
        self.time(Act::Goto(5));
        // Half way: 50 to the right, 10 down, three quarters there.
        let (left, mid) = (self.comp_px(30, 25), [self.comp_px(71, 31), self.comp_px(108, 58), self.comp_px(69, 31), self.comp_px(111, 58)]);
        let want = [0, 1, 2].map(|k| ((RED[k] * 0.75 + 0.25) * 255.0) as i32);
        let near = |p: [u8; 4], w: [i32; 3]| (0..3).all(|k| (p[k] as i32 - w[k]).abs() <= 2);
        let inside = near(mid[0], want) && near(mid[1], want) && mid[2] == [255; 4] && mid[3] == [255; 4] && left == [255; 4];
        let grown = self.canvas.anim_bytes() - bytes;
        check(r, inside && grown == 0, &format!("keyframes: half way between two the layer is half way, edges sharp ({mid:?}, {want:?}), {grown} bytes of pixels more"));

        // Every point of a turned, stretched and mirrored layer is where the numbers say.
        let pose = Pose { x: 40.0, y: 30.0, turn: 30.0, w: -1.5, h: 2.0, opacity: 1.0 };
        self.time(Act::Pose(id, pose));
        let pivot = self.canvas.motion_of(id).map_or([0.0; 2], |m| m.pivot);
        let mut wrong = Vec::new();
        for (p, inn) in [([22.0, 22.0], true), ([58.0, 22.0], true), ([58.0, 48.0], true), ([22.0, 48.0], true), ([40.0, 35.0], true), ([18.0, 35.0], false), ([62.0, 35.0], false), ([40.0, 18.0], false), ([40.0, 52.0], false)] {
            let q = pose.forward(pivot, p);
            let c = self.comp_px(q[0] as i32, q[1] as i32);
            if (c[1] < 128) != inn {
                wrong.push((p, q, c));
            }
        }
        // The same at the place the pivot says, 90 degrees: a 40 x 30 block becomes 30 x 40.
        self.time(Act::Pose(id, Pose { turn: 90.0, ..Default::default() }));
        let turned = [(26, 16), (54, 54), (23, 35), (57, 35), (40, 13), (40, 57)].map(|(x, y)| self.comp_px(x, y)[1] < 128);
        let _ = self.shot(&dir.join("motion.png"));
        check(r, wrong.is_empty() && turned == [true, true, false, false, false, false], &format!("keyframes: turned, stretched and mirrored points are where they belong {wrong:?} {turned:?}"));

        // Curves: Jump stays, the brush is refused, motion hidden the layer is as painted.
        for _ in 0..2 {
            self.act(Action::Undo);
        }
        self.time(Act::First);
        self.time(Act::Ease(id, Ease::Hold));
        self.time(Act::Goto(9));
        let stays = self.comp_px(30, 25)[1] < 60;
        self.time(Act::First);
        self.time(Act::Ease(id, Ease::PRESETS[2].1));
        self.time(Act::Goto(5));
        let x = self.canvas.pose_of(id).x;
        self.fill_rect([0.0, 0.0], [9.0, 9.0], RED);
        let said = self.status_text().to_string();
        let whole = self.posed_bytes();
        self.time(Act::ShowMotion);
        let still = self.comp_px(30, 25)[1] < 60;
        let free = self.posed_bytes();
        self.time(Act::ShowMotion);
        check(
            r,
            stays && (x - 31.5).abs() < 1.0 && said.contains("Show motion") && still && whole > 0 && free == 0,
            &format!("keyframes: a jump stays, a slow start is at {x:.1} half way, painting there is refused ({said}), motion can be hidden ({whole} and {free} bytes of video memory)"),
        );

        // Style, mask and clipping go along; saved, opened, undone.
        let before = self.look();
        let path = dir.join("motion.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
        self.open_path(path);
        self.test_frame();
        let same = self.look() == before;
        let i = self.canvas.layers.iter().position(|l| l.track.is_some()).unwrap_or(0);
        self.canvas.active = i;
        self.time(Act::Goto(5));
        self.act(Action::AddMask);
        self.canvas.edit_mask = true;
        let on = self.canvas.active_moved();
        self.time(Act::ShowMotion);
        self.hide_line([30.0, 10.0], [30.0, 60.0]);
        self.time(Act::ShowMotion);
        let p = self.canvas.pose_of(self.canvas.layers[i].id);
        let (dx, dy) = (p.x.round() as i32, p.y.round() as i32);
        let masked = [self.comp_px(30 + dx, 35 + dy)[1], self.comp_px(50 + dx, 35 + dy)[1]];
        check(r, saved && same && on && masked[0] == 255 && masked[1] < 128, &format!("keyframes: kept in the file ({same}), the layer's mask moves along ({masked:?})"));

        // Turned and cropped with the picture.
        self.canvas.edit_mask = false;
        self.time(Act::Goto(10));
        let pic = self.canvas.read_composite(&mut self.gpu);
        self.act(Action::Reorient(2));
        let now = self.canvas.read_composite(&mut self.gpu);
        let back: Vec<u8> = now.chunks_exact(4).rev().flatten().copied().collect();
        let off = pic.iter().zip(&back).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        check(r, off < 40 && now != pic, &format!("keyframes: turning the picture by 180 degrees turns the motion ({off} values off)"));
    }

    fn posed_bytes(&mut self) -> u64 {
        self.test_frame();
        self.canvas.posed.bytes()
    }

    fn camera(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.film_doc(4);
        let whole = self.frames_seen();
        self.time(Act::Camera);
        self.time(Act::First);
        // Twice as near, at the upper left quarter; then all of it.
        self.time(Act::Pose(0, Pose { x: -64.0, y: -48.0, w: 2.0, h: 2.0, ..Default::default() }));
        self.time(Act::Ease(0, Ease::Hold));
        self.time(Act::Goto(3));
        self.time(Act::Pose(0, Pose::default()));
        let _ = self.shot(&dir.join("camera.png"));
        let shown = self.frames_seen() == whole;
        let _ = std::fs::remove_dir_all(dir.join("cam"));
        self.start_export(dir.join("cam.png"), Kind::Png, 200, None);
        let said = self.wait_export();
        let open = |n: u32| image::open(dir.join(format!("cam/cam_{n:04}.png"))).map(|i| i.into_rgba8()).unwrap_or_default();
        let (near, far) = (open(1), open(4));
        // At 200 % and twice as near one canvas pixel is four: compare the middles.
        let want = image::RgbaImage::from_raw(256, 192, whole[0].clone()).unwrap_or_default();
        let off = (0..96u32).flat_map(|y| (0..128u32).map(move |x| (x, y))).filter(|&(x, y)| near.get_pixel_checked(x * 4 + 2, y * 4 + 2).is_none_or(|p| p.0[3].abs_diff(want.get_pixel(x, y).0[3]) > 130 || want.get_pixel(x, y).0[3] == 255 && p.0.iter().zip(want.get_pixel(x, y).0).any(|(a, b)| a.abs_diff(b) > 60))).count();
        let last = image::RgbaImage::from_raw(256, 192, whole[3].clone()).unwrap_or_default();
        let off2 = (0..192u32).flat_map(|y| (0..256u32).map(move |x| (x, y))).filter(|&(x, y)| far.get_pixel_checked(x * 2, y * 2).is_none_or(|p| p.0[3].abs_diff(last.get_pixel(x, y).0[3]) > 130)).count();
        check(
            r,
            said.starts_with("Exported") && shown && near.dimensions() == (512, 384) && off == 0 && off2 == 0,
            &format!("camera: exports show what it sees ({off} and {off2} places wrong), the picture itself stays ({shown}, {said})"),
        );
        self.time(Act::Camera);
        let gone = self.canvas.motion_of(0).is_none();
        self.act(Action::Undo);
        check(r, gone && self.canvas.motion_of(0).is_some(), "camera: taken away and undone");
    }

    /// A black stroke of the pen, 20 wide, on the mask.
    fn hide_line(&mut self, a: [f32; 2], b: [f32; 2]) {
        self.fit_view();
        self.tool = crate::app::Tool::Brush;
        self.brush = self.brushes[self.brushes.iter().position(|b| b.name == "Hard Round").unwrap_or(0)].clone();
        (self.brush.size, self.brush.hardness, self.brush.smoothing) = (20.0, 1.0, 0.0);
        self.set_color([0.0; 3]);
        self.pressure_line(a, b, 1.0);
    }

    fn mask_frames(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0; 3]));
        self.test_frame();
        self.act(Action::NewLayer);
        self.fill_rect([0.0, 0.0], [256.0, 192.0], RED);
        self.act(Action::AddMask);
        self.canvas.edit_mask = true;
        self.cmd(Cmd::AnimateMask);
        // Each mask drawing hides another place.
        let hide = |app: &mut App, k: i32| {
            app.canvas.edit_mask = true;
            let x = k as f32 * 32.0 + 12.0;
            app.hide_line([x, 6.0], [x, 40.0]);
        };
        hide(self, 0);
        self.cmd(Cmd::New);
        hide(self, 1);
        self.cmd(Cmd::New);
        hide(self, 2);
        let seen = |app: &mut App| -> Vec<[bool; 3]> {
            (0..3).map(|f| {
                app.time(Act::Goto(f));
                [12, 44, 76].map(|x| app.comp_px(x, 20)[1] == 255)
            }).collect()
        };
        let now = seen(self);
        let rows = self.canvas.anim_rows().len();
        let one = [[true, false, false], [false, true, false], [false, false, true]];
        let before = self.look();
        let path = std::env::temp_dir().join(format!("fude-mask-{}.fude", std::process::id()));
        let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
        self.open_path(path.clone());
        self.test_frame();
        let _ = std::fs::remove_file(&path);
        let same = self.look() == before;
        let alone = now == one;
        let steps = |app: &mut App, a: Action, n: usize| (0..n).for_each(|_| app.act(a.clone()));
        // Back to a still mask, and turned with the picture.
        self.canvas.active = self.canvas.layers.iter().position(|l| l.mask.is_some()).unwrap_or(0);
        self.canvas.edit_mask = true;
        self.time(Act::Goto(1));
        self.cmd(Cmd::AnimateMask);
        let still = self.canvas.layers[self.canvas.active].track.as_ref().is_none_or(|t| t.mask.is_none());
        let shows = [12, 44, 76].map(|x| self.comp_px(x, 20)[1] == 255);
        steps(self, Action::Undo, 1);
        self.act(Action::Reorient(2));
        self.time(Act::Goto(2));
        let turned = [12, 44, 76].map(|x| self.comp_px(255 - x, 171)[1] == 255);
        check(
            r,
            alone && rows == 2 && saved && same && still && shows == one[1] && turned == one[2],
            &format!("animated masks: every frame hides its own place ({now:?}, {rows} rows), in the file ({same}), back to still {shows:?}, turned {turned:?}"),
        );
    }

    fn frame_sound(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::sound::{HEARD, QUIET};
        QUIET.store(true, Ordering::Relaxed);
        // One second of silence, then a second of a tone, in stereo.
        let tone: Vec<i16> = (0..44100 * 2).flat_map(|n| {
            let v = if n < 44100 { 0 } else { ((n as f32 * 440.0 * std::f32::consts::TAU / 44100.0).sin() * 12000.0) as i16 };
            [v, v]
        }).collect();
        let path = dir.join("tone.wav");
        let _ = std::fs::write(&path, crate::sound::wav(44100, 2, &tone));
        self.film_doc(5);
        self.cmd(Cmd::Fps(10));
        self.cmd(Cmd::Range(0, 14));
        self.timeline.open = true;
        self.set_sound(path.clone());
        let said = self.status_text().to_string();
        let t = Instant::now();
        while !self.timeline.waves.done() && t.elapsed().as_secs() < 5 {
            self.test_frame();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let _ = self.shot(&dir.join("sound.png"));
        // The three little windows of the timeline.
        self.time(Act::Camera);
        for _ in 0..5 {
            self.test_frame();
        }
        let area = self.ui.area_rects.iter().find(|a| a.0 == crate::ui::AREA_TIMELINE).map_or(egui::Rect::ZERO, |a| a.1);
        let mut open = Vec::new();
        for (x, name) in [(313.0, "onion"), (339.0, "motion"), (367.0, "sound")] {
            self.click(egui::pos2(area.min.x + x, area.min.y + 17.0));
            // Faded in all the way.
            for _ in 0..12 {
                self.test_frame();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let _ = self.shot(&dir.join(format!("panel-{name}.png")));
            open.push(egui::Popup::is_any_open(&self.ctx));
            // Beside it, on the status bar.
            self.click(egui::pos2(area.center().x, area.max.y + 10.0));
            self.test_frame();
            open.push(egui::Popup::is_any_open(&self.ctx));
        }
        self.act(Action::Undo);
        check(r, open == [true, false, true, false, true, false], &format!("frames: the windows for onion skin, motion and sound open and close ({open:?})"));
        self.time(Act::Goto(12));
        let before = HEARD.load(Ordering::Relaxed);
        self.time_act(Act::Goto(11));
        let t = Instant::now();
        while HEARD.load(Ordering::Relaxed) == before && t.elapsed().as_secs() < 3 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let scrubbed = HEARD.load(Ordering::Relaxed) - before;
        // Played from the start: after a second about ten frames went by, with the sound.
        self.time(Act::First);
        let before = HEARD.load(Ordering::Relaxed);
        self.time(Act::Play);
        let t = Instant::now();
        let mut early = 0;
        while t.elapsed().as_secs() < 4 && self.heard_from().is_none_or(|z| z.elapsed().as_millis() < 1050) {
            self.test_frame();
            if self.heard_from().is_none() && t.elapsed().as_millis() < 900 {
                early = early.max(self.canvas.anim.as_ref().map_or(0, |a| a.frame));
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        let frame = self.canvas.anim.as_ref().map_or(0, |a| a.frame);
        let played = HEARD.load(Ordering::Relaxed) - before;
        self.stop_playing();
        check(
            r,
            said.contains("remembers") && self.timeline.waves.done() && scrubbed > 0 && (9..=11).contains(&frame) && early == 0 && played > 20_000,
            &format!("sound: outline, heard while scrubbing ({scrubbed} samples) and playing ({played}, frame {frame} after a second of it, {early} before it)"),
        );

        // In the film: silence, then the tone from the eleventh frame on.
        let film = dir.join("tone.mp4");
        let said = self.film_as(&film, |_| {});
        if !said.contains("Media Feature Pack") {
            let mut px = Vec::new();
            let mut err = None;
            match crate::mf::SoundReader::open(&film) {
                Ok(mut s) => while s.read(&mut px).unwrap_or(false) {},
                Err(e) => err = Some(e),
            }
            let loud = |a: f32, b: f32| {
                let v = &px[((a * 48000.0) as usize * 2).min(px.len())..((b * 48000.0) as usize * 2).min(px.len())];
                v.iter().map(|v| v.unsigned_abs() as f32).sum::<f32>() / v.len().max(1) as f32
            };
            let (a, b) = (loud(0.1, 0.9), loud(1.1, 1.4));
            let secs = px.len() as f32 / 2.0 / 48000.0;
            self.time(Act::Mute);
            let quiet = dir.join("quiet.mp4");
            let said2 = self.film_as(&quiet, |_| {});
            let none = crate::mf::SoundReader::open(&quiet).is_err();
            check(r, said.starts_with("Exported") && a < 60.0 && b > 4000.0 && (secs - 1.5).abs() < 0.12 && said2.starts_with("Exported") && none, &format!("sound: in the MP4 at its place ({a:.0}, then {b:.0}, {secs:.2} seconds, {err:?}), muted there is none ({none})"));
        }
        // Kept in the file, and a file that is gone says so.
        let doc = self.canvas.anim.as_ref().and_then(|a| a.more.sound.clone());
        let fude = dir.join("tone.fude");
        let _ = crate::io::save_fude(&fude, &self.collect_doc());
        self.open_path(fude);
        self.test_frame();
        let same = self.canvas.anim.as_ref().and_then(|a| a.more.sound.clone()) == doc && doc.is_some();
        // The folder was moved: the file is found beside the document.
        if let Some(s) = self.canvas.anim.as_mut().and_then(|a| a.more.sound.as_mut()) {
            s.path = dir.join("old folder").join("tone.wav");
        }
        let fude = dir.join("tone-moved.fude");
        let _ = crate::io::save_fude(&fude, &self.collect_doc());
        self.open_path(fude);
        self.test_frame();
        let same = same && self.canvas.anim.as_ref().and_then(|a| a.more.sound.as_ref()).is_some_and(|s| s.path == path);
        self.set_sound(dir.join("not there.wav"));
        let said = self.status_text().to_string();
        check(r, same && said.contains("cannot be used"), &format!("sound: kept in the file ({same}), a missing one gives a message ({said})"));
    }

    fn wait_import(&mut self) -> String {
        let t = Instant::now();
        while self.importing() && t.elapsed().as_secs() < 30 {
            self.test_frame();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.test_frame();
        self.status_text().to_string()
    }

    fn sheets_and_imports(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.film_doc(5);
        self.time(Act::Goto(2));
        self.cmd(Cmd::SetHold(3));
        self.cmd(Cmd::Fps(10));
        let want = self.frames_seen();
        let mut c = Choice::new(Kind::Sheet, 100, None);
        (c.sheet.cols, c.sheet.gap) = (3, 2);
        self.start_export_as(dir.join("sheet.png"), c);
        let said = self.wait_export();
        let img = image::open(dir.join("sheet.png")).map(|i| i.into_rgba8()).unwrap_or_default();
        let json = std::fs::read_to_string(dir.join("sheet.json")).unwrap_or_default();
        let right = [0usize, 1, 2, 5, 6].iter().enumerate().filter(|(n, f)| {
            let (x, y) = (*n as u32 % 3 * 258, *n as u32 / 3 * 194);
            x + 256 <= img.width() && y + 192 <= img.height() && image::imageops::crop_imm(&img, x, y, 256, 192).to_image().into_raw() == want[**f]
        }).count();
        check(
            r,
            said.starts_with("Exported") && img.dimensions() == (3 * 258 - 2, 2 * 194 - 2) && right == 5 && json.matches("\"filename\"").count() == 5 && json.contains("\"duration\": 300"),
            &format!("sprite sheet: every drawing at its place ({right} of 5, {:?}), times in the JSON file ({said})", img.dimensions()),
        );

        // Written and read again: GIF, APNG, picture files and a film.
        for (kind, name) in [(Kind::Gif, "in.gif"), (Kind::Apng, "in-a.png"), (Kind::Mp4, "in.mp4")] {
            self.start_export(dir.join(name), kind, 100, None);
            self.wait_export();
        }
        let _ = std::fs::remove_dir_all(dir.join("in-seq"));
        self.start_export(dir.join("in-seq.png"), Kind::Png, 100, None);
        self.wait_export();
        let seq: Vec<_> = (1..=7).rev().map(|n| dir.join(format!("in-seq/in-seq_{n:04}.png"))).collect();
        let mut bad = Vec::new();
        for (files, name) in [(vec![dir.join("in.gif")], "GIF"), (vec![dir.join("in-a.png")], "APNG"), (seq, "files"), (vec![dir.join("in.mp4")], "MP4")] {
            if !files[0].exists() {
                // Windows without the codecs writes no film.
                continue;
            }
            self.new_document(256, 192, None);
            self.test_frame();
            self.import_animation(files);
            let said = self.wait_import();
            let got = self.frames_seen();
            // Both on white, where a film has it.
            let on_white = |v: &[u8]| -> Vec<u8> { v.chunks_exact(4).flat_map(|p| [0, 1, 2, 3].map(|k| if k == 3 { 255 } else { ((p[k] as u32 * p[3] as u32 + 255 * (255 - p[3] as u32)) / 255) as u8 })).collect() };
            let doc = self.canvas.anim.as_deref().cloned();
            let fps = doc.as_ref().map_or(0, |a| a.fps);
            // Colours of a GIF are the nearest of its table, those of a film close.
            let most = match name {
                "GIF" | "MP4" => 3.0,
                _ => 0.0,
            };
            let off = got.iter().zip(&want).map(|(a, b)| super::film::apart(&on_white(a), b, [255; 3])).fold(0.0, f32::max);
            let steps = self.canvas.undo.len();
            self.act(Action::Undo);
            let undone = !self.canvas.animated();
            self.act(Action::Redo);
            let again = self.frames_seen() == got;
            if got.len() != 7 || off > most || fps != if name == "files" { 12 } else { 10 } || steps != 1 || !undone || !again {
                bad.push(format!("{name}: {} frames at {fps}, off by {off:.2}, {steps} steps, undone {undone}, redone {again}, {said}", got.len()));
            }
        }
        check(r, bad.is_empty(), &format!("import: GIF, animated PNG, picture files and MP4 come back as they were {bad:?}"));

        // Into a running animation at the playhead, and what is no animation.
        self.film_doc(3);
        self.time(Act::Goto(2));
        self.import_animation(vec![dir.join("in.gif")]);
        self.wait_import();
        let first = self.canvas.layers[self.canvas.active].track.as_ref().map(|t| t.keys.iter().map(|k| k.at).collect::<Vec<_>>());
        let end = self.canvas.anim.as_ref().map(|a| a.end);
        self.import_animation(vec![dir.join("sheet.png")]);
        let one = self.wait_import();
        let _ = std::fs::write(dir.join("broken.gif"), b"GIF89a\x10\0\x10\0\0\0\0,");
        self.import_animation(vec![dir.join("broken.gif")]);
        let broken = self.wait_import();
        self.import_animation(vec![dir.join("in.gif")]);
        self.dialog = Dialog::None;
        let stopped = self.wait_import();
        check(
            r,
            first.as_deref() == Some(&[0, 2, 3, 4, 8, 9]) && end == Some(9) && one.contains("one picture") && broken.contains("ends too early") && stopped == "Import cancelled" && MAX_FRAMES == 10_000,
            &format!("import: goes in at the playhead ({first:?}, {end:?}), a still picture, a broken file and cancelling say so ({one} / {broken} / {stopped})"),
        );
    }
}
