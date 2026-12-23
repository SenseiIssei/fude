//! Self test checks for the time lapse. `FUDE_SELFTEST=lapse` runs only these.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::anim::Cmd;
use crate::app::{Action, App, Tool};
use crate::frames::{Kind, load_tools};
use crate::lapse::Replay;
use crate::timeline::Act;

impl App {
    pub(super) fn time_lapse(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let keep = (self.brush.clone(), self.brush_idx, self.eraser.clone(), self.color);
        self.lapse_steps(r, check);
        self.lapse_cost(r, check);
        self.lapse_files(dir, r, check);
        self.canvas.lapse = None;
        (self.brush, self.brush_idx, self.eraser, self.color) = keep;
        self.tool = Tool::Brush;
    }

    /// Plays the recording up to `part` and returns the picture and its size.
    fn replayed(&mut self, part: f32) -> (Vec<u8>, [u32; 2]) {
        self.canvas.lapse_flush(&self.gpu, true);
        let Some(data) = self.canvas.lapse_data() else { return (Vec::new(), [0, 0]) };
        let mut p = Replay::new(&self.gpu, data);
        let (loaded, on) = (&mut self.tools_loaded, &mut self.tools_on);
        while !p.run(&mut self.gpu, part, Instant::now() + Duration::from_millis(5), &mut |gpu, t| load_tools(gpu, loaded, on, t)) {}
        (p.canvas.read_composite(&mut self.gpu), [p.canvas.w, p.canvas.h])
    }

    /// How far the replayed picture is from the document: pixels off and the largest
    /// difference.
    fn lapse_off(&mut self) -> (usize, u8) {
        let doc = self.canvas.read_composite(&mut self.gpu);
        let (px, size) = self.replayed(1.0);
        if size != [self.canvas.w, self.canvas.h] || px.len() != doc.len() {
            return (usize::MAX, 255);
        }
        let d = doc.iter().zip(&px).map(|(a, b)| a.abs_diff(*b));
        (d.clone().filter(|&d| d > 0).count(), d.max().unwrap_or(0))
    }

    fn act(&mut self, a: Action) {
        self.actions.push(a);
        self.test_frame();
    }

    fn preset(&mut self, name: &str) {
        let i = self.brushes.iter().position(|b| b.name == name).unwrap_or(0);
        self.brush_idx = i;
        self.brush = self.brushes[i].clone();
        self.brush.size = self.brush.size.min(24.0);
    }

    fn lapse_steps(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fit_view();
        self.tool = Tool::Brush;
        self.set_color([0.2, 0.3, 0.7]);
        self.test_stroke(20.0, 10.0, 240.0, 5.0);
        self.act(Action::Undo);
        self.act(Action::Redo);
        check(r, self.canvas.lapse.is_none(), "time lapse: off until asked for");

        // Starts in the middle of the work.
        self.act(Action::LapseRecord);
        let mut bad: Vec<String> = Vec::new();
        let mut done = 0;
        let mut see = |app: &mut App, what: &str| {
            done += 1;
            let off = app.lapse_off();
            if off.0 > 0 {
                bad.push(format!("{what} {off:?}"));
            }
        };
        see(self, "start");
        for i in 0..self.brushes.len() {
            let name = self.brushes[i].name.clone();
            self.preset(&name);
            self.set_color([0.1 + i as f32 * 0.03, 0.8 - i as f32 * 0.03, 0.4]);
            self.test_stroke(20.0 + (i * 13 % 150) as f32, 10.0, 240.0, 12.0);
            see(self, &name);
        }
        // Every way a dab can vary.
        self.brush.smudge = false;
        self.brush.opacity_pressure = 0.8;
        self.brush.hue_jitter = 0.5;
        self.brush.sat_jitter = 0.4;
        self.brush.bg_jitter = 0.5;
        self.test_stroke(60.0, 20.0, 230.0, 30.0);
        see(self, "dynamics");
        (self.brush.hue_jitter, self.brush.sat_jitter, self.brush.bg_jitter) = (0.0, 0.0, 0.0);
        self.tool = Tool::Eraser;
        self.test_stroke(90.0, 20.0, 230.0, 10.0);
        see(self, "eraser");
        self.tool = Tool::Brush;
        (self.sym_x, self.sym_radial) = (true, true);
        self.test_stroke(60.0, 100.0, 180.0, 10.0);
        (self.sym_x, self.sym_radial) = (false, false);
        see(self, "symmetry");
        for _ in 0..5 {
            self.act(Action::Undo);
        }
        see(self, "undo");
        for _ in 0..3 {
            self.act(Action::Redo);
        }
        see(self, "redo");
        self.clone_src = Some([60.0, 60.0]);
        self.clone_off = None;
        self.tool = Tool::Clone;
        self.test_stroke(130.0, 60.0, 200.0, 5.0);
        see(self, "clone");
        self.tool = Tool::Heal;
        self.test_stroke(150.0, 60.0, 200.0, 5.0);
        see(self, "heal");
        self.tool = Tool::Brush;
        self.act(Action::NewLayer);
        self.apply_selection(crate::raster::ellipse_poly([40.0, 30.0], [200.0, 170.0]), crate::raster::SelMode::Replace);
        self.preset("Smudge");
        self.brush.smudge = false;
        self.test_stroke(100.0, 10.0, 240.0, 60.0);
        see(self, "selection");
        self.act(Action::AddMask);
        self.act(Action::Deselect);
        self.act(Action::EditMask(true));
        self.set_color([0.0; 3]);
        self.test_stroke(80.0, 30.0, 220.0, 30.0);
        see(self, "mask");
        self.act(Action::InvertMask);
        self.act(Action::Undo);
        self.act(Action::EditMask(false));
        see(self, "mask undone");
        self.mark(9);
        self.act(Action::Invert);
        self.act(Action::NewAdjust(0));
        self.act(Action::GroupLayer);
        self.dialog = crate::app::Dialog::None;
        see(self, "adjustment in a group");
        self.act(Action::Undo);
        self.act(Action::Undo);
        self.act(Action::Undo);
        see(self, "undone again");
        self.act(Action::DuplicateLayer);
        self.act(Action::ToggleClip);
        self.act(Action::StepLayer(false));
        self.test_stroke(40.0, 30.0, 220.0, 20.0);
        self.act(Action::DeleteLayer);
        see(self, "layer deleted");
        self.act(Action::Undo);
        self.act(Action::Undo);
        see(self, "stroke in a layer that came back");
        self.act(Action::ResizeCanvas { w: 220, h: 200, dx: -10, dy: 4 });
        self.test_stroke(40.0, 30.0, 200.0, 20.0);
        see(self, "canvas size");
        self.act(Action::Reorient(1));
        see(self, "turned");
        for _ in 0..4 {
            self.act(Action::Undo);
        }
        see(self, "size undone");
        self.act(Action::NewLayer);
        self.mark(3);
        self.act(Action::MergeDown);
        see(self, "merged");
        // Frames: painting on one, looking at another, undoing on the first.
        self.act(Action::NewLayer);
        self.mark(2);
        self.cmd(Cmd::New);
        self.test_stroke(70.0, 30.0, 220.0, 20.0);
        self.time(Act::Goto(0));
        see(self, "other frame");
        self.act(Action::Undo);
        self.act(Action::Undo);
        see(self, "undo on a frame");
        self.act(Action::Redo);
        self.act(Action::Redo);
        see(self, "redo on a frame");
        let n = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes());
        check(r, bad.is_empty(), &format!("time lapse: played again, the picture is the same after each of {done} kinds of work ({} KB, off: {bad:?})", n / 1024));

        // Stopped, changed, and on again: goes on with the picture as it is then.
        self.act(Action::LapseRecord);
        let n = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes());
        self.mark(12);
        let quiet = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes()) == n;
        self.act(Action::LapseRecord);
        self.act(Action::Undo);
        self.test_stroke(120.0, 30.0, 180.0, 20.0);
        let off = self.lapse_off();
        check(r, quiet && off.0 == 0, &format!("time lapse: can pause and go on, also with undo across the pause (quiet {quiet}, off {off:?})"));
    }

    /// What recording costs on a picture of a usual size.
    fn lapse_cost(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(2400, 1500, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fit_view();
        self.tool = Tool::Brush;
        self.brush_idx = 0;
        self.brush = self.brushes[0].clone();
        let run = |app: &mut App| {
            let mut ms: Vec<f32> = (0..12).map(|i| app.test_stroke(100.0 + i as f32 * 100.0, 100.0, 2300.0, 60.0)).collect();
            let _ = app.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            ms.sort_by(f32::total_cmp);
            ms[6]
        };
        run(self);
        let off = run(self);
        self.act(Action::LapseRecord);
        let start = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes());
        let on = run(self);
        let each = (self.canvas.lapse.as_ref().map_or(0, |l| l.bytes()) - start) / 12;
        let undo = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes());
        self.act(Action::Undo);
        let undo = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes()) - undo;
        let t0 = Instant::now();
        let same = self.lapse_off();
        let ms = t0.elapsed().as_millis();
        check(
            r,
            each < 24 * 1024 && undo < 64 && same.0 == 0 && on < off * 1.5 + 5.0,
            &format!("time lapse: a long stroke takes {each} bytes, undoing it {undo}; a stroke {off:.1} ms without and {on:.1} ms with recording; playing 12 again {ms} ms (off {same:?})"),
        );
    }

    /// Files keep the recording, and the exports paint it again.
    fn lapse_files(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fit_view();
        self.act(Action::LapseRecord);
        self.preset("Smudge");
        self.brush.smudge = false;
        for i in 0..4 {
            self.set_color([0.2 * i as f32, 0.5, 0.3]);
            self.test_stroke(30.0 + i as f32 * 40.0, 20.0, 230.0, 10.0);
        }
        self.act(Action::NewLayer);
        self.mark(4);
        let path = dir.join("lapse.fude");
        let data = self.collect_doc();
        let saved = crate::io::save_fude(&path, &data);
        drop(data);
        let n = self.canvas.lapse.as_ref().map_or(0, |l| l.bytes());
        self.new_document(64, 64, None);
        self.test_frame();
        let gone = self.canvas.lapse.is_none();
        self.open_path(path);
        self.test_frame();
        let (on, m) = (self.canvas.lapse_on(), self.canvas.lapse.as_ref().map_or(0, |l| l.bytes()));
        self.test_stroke(100.0, 20.0, 230.0, 50.0);
        self.act(Action::Undo);
        self.act(Action::Redo);
        let off = self.lapse_off();
        check(r, saved.is_ok() && gone && on && n == m && off.0 == 0, &format!("time lapse: a .fude file keeps it and it goes on without a break ({n} and {m} bytes, off {off:?})"));

        let doc = self.canvas.read_composite(&mut self.gpu);
        let steps = (self.canvas.undo.len(), self.canvas.layers.len());
        let half = self.replayed(0.5).0;
        let start = self.replayed(0.0).0;
        let _ = std::fs::remove_dir_all(dir.join("lapse"));
        self.start_export(dir.join("lapse.png"), Kind::Png, 100, Some(2));
        let said = self.wait_export();
        let mut want = doc.clone();
        crate::io::unpremultiply(&mut want);
        let frame = |n: u32| image::open(dir.join(format!("lapse/lapse_{n:04}.png"))).map(|i| i.into_rgba8().into_raw()).unwrap_or_default();
        // 2 s at 24, and the last picture 2 s long.
        let files = std::fs::read_dir(dir.join("lapse")).map_or(0, |d| d.count());
        let film = (frame(47) != want || frame(40) != want, frame(48) == want, frame(1) != want);
        let kept = self.canvas.read_composite(&mut self.gpu) == doc && steps == (self.canvas.undo.len(), self.canvas.layers.len());
        check(
            r,
            said.starts_with("Exported") && files == 95 && film == (true, true, true) && kept && half != doc && start != half,
            &format!("time lapse: exported, it ends with the finished picture and leaves the document alone ({files} files, {film:?}, {kept}, {said})"),
        );
        let mut sizes = Vec::new();
        for (kind, name) in [(Kind::Gif, "lapse.gif"), (Kind::Apng, "lapse_film.png")] {
            self.start_export(dir.join(name), kind, 50, Some(3));
            let said = self.wait_export();
            sizes.push(if said.starts_with("Exported") { std::fs::metadata(dir.join(name)).map_or(0, |m| m.len()) } else { 0 });
        }
        check(r, sizes.iter().all(|&s| s > 1000), &format!("time lapse: GIF and APNG are written at half size ({sizes:?} bytes)"));

        // Cancelled half way.
        self.start_export(dir.join("lapse_not.gif"), Kind::Gif, 100, Some(60));
        self.test_frame();
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        self.test_frame();
        std::thread::sleep(Duration::from_millis(100));
        check(r, !self.exporting() && !dir.join("lapse_not.gif").exists(), "time lapse: closing the window cancels the export and leaves no file");
        self.act(Action::LapseExport);
        for _ in 0..20 {
            self.test_frame();
        }
        let _ = self.shot(&dir.join("lapse_dialog.png"));
        self.dialog = crate::app::Dialog::None;
        self.act(Action::LapseDelete);
        check(r, self.canvas.lapse.is_none(), "time lapse: deleting the recording frees it");
    }
}
