//! Self test of features from different corners at once: hair tips and pixel art, keyframes
//! under styles, filters and crops, locks before the newer commands, and one file with all
//! of it. Runs with part 8.

use std::path::Path;

use super::styles::biggest_diff;
use crate::anim::Cmd;
use crate::app::{Action, App, Tool};
use crate::brush::{Brush, TIP_HAIRS};
use crate::canvas::{lock, XMode};
use crate::motion::Pose;
use crate::raster::{rect_poly, SelMode};
use crate::sensors::Dynamics;
use crate::style;
use crate::timeline::Act;

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

const RED: [f32; 3] = [0.9, 0.1, 0.1];

impl App {
    pub(super) fn joined(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.joined_pixels(r, check);
        self.joined_motion(dir, r, check);
        self.joined_locks(r, check);
        self.joined_file(dir, r, check);
        self.timeline.open = false;
    }

    /// The picture now, and drawn again from nothing.
    fn drawn_twice(&mut self) -> u8 {
        let now = self.canvas.read_composite(&mut self.gpu);
        for l in &mut self.canvas.layers {
            l.style.iter_mut().for_each(|s| s.free());
        }
        self.canvas.mark_all_dirty();
        biggest_diff(&now, &self.canvas.read_composite(&mut self.gpu))
    }

    fn joined_pixels(&mut self, r: &mut String, check: Check) {
        let old = self.brush.clone();
        let hairs = Brush { size: 60.0, tip: TIP_HAIRS, hardness: 0.6, smoothing: 0.0, size_pressure: 0.0, dy: Dynamics { hair: [0.4, 0.2], noise: 0.6, wet: 0.8, air: 20.0, ..Default::default() }, ..Brush::base("Test") };
        let half = |px: &[u8]| (px.chunks_exact(4).filter(|p| p[3] > 0).count(), px.chunks_exact(4).filter(|p| p[3] > 0 && p[3] < 255).count());
        let mut seen = Vec::new();
        for on in [true, false] {
            self.new_document(300, 200, None);
            self.test_frame();
            self.fit_view();
            self.brush = hairs.clone();
            self.tool = Tool::Brush;
            self.set_color([0.0; 3]);
            if on {
                self.act(Action::PixelMode);
                self.brush.size = 9.0;
            }
            self.drag(&[[40.0, 100.0], [150.0, 100.0], [260.0, 100.0]]);
            self.test_frame();
            seen.push(half(&self.canvas.read_layer(&self.gpu, self.canvas.active)));
            if on {
                self.act(Action::PixelMode);
            }
        }
        // Nine pixels high, 221 long.
        let ok = (1900..2100).contains(&seen[0].0) && seen[0].1 == 0 && seen[1].0 > 300 && seen[1].1 > 100;
        check(r, ok, &format!("a hair tip draws whole pixels in pixel art mode and hairs outside of it (painted, half covered: {seen:?})"));
        self.brush = old;
    }

    /// A red block with keyframes, inside a group with a style, below a filter layer.
    fn joined_motion(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.new_document(256, 192, Some([1.0; 3]));
        self.test_frame();
        self.act(Action::NewLayer);
        self.fill_rect([40.0, 60.0], [80.0, 90.0], RED);
        let id = self.canvas.layers[self.canvas.active].id;
        self.act(Action::GroupLayer);
        self.put_style(|s| s.fx[style::SHADOW] = style::Fx { on: true, size: 0.0, dist: 20.0, angle: 90.0, opacity: 1.0, color: [0.0; 3], ..s.fx[style::SHADOW] });
        let at = self.canvas.index_of(id).unwrap_or(0);
        self.canvas.pick_only(at);
        self.cmd(Cmd::Animate);
        self.cmd(Cmd::Range(0, 4));
        self.time(Act::Pose(id, Pose::default()));
        self.time(Act::Goto(4));
        self.time(Act::Pose(id, Pose { x: 100.0, ..Default::default() }));
        let mut off = Vec::new();
        let mut shadow = Vec::new();
        for f in [0, 2, 4, 1] {
            self.time(Act::Goto(f));
            // Below the block, at its middle.
            shadow.push((self.comp_px(60 + 25 * f as i32, 100)[0], self.comp_px(60 + 25 * ((f as i32 + 2) % 5), 100)[0]));
            off.push(self.drawn_twice());
        }
        check(r, off.iter().all(|o| *o <= 1) && shadow.iter().all(|s| s.0 < 20 && s.1 > 235), &format!("the shadow of a group follows what keyframes move in it (off by {off:?}, {shadow:?})"));

        self.canvas.active = self.canvas.layers.len() - 1;
        self.act(Action::NewAdjust(crate::fxlayer::FIRST as u8));
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        let mut off = Vec::new();
        for f in [0, 4, 2] {
            self.time(Act::Goto(f));
            off.push(self.drawn_twice());
        }
        check(r, off.iter().all(|o| *o <= 1), &format!("a filter layer above keyframes misses nothing from frame to frame (off by {off:?})"));
        self.act(Action::DeleteLayer);

        // Transforms of the group would lift the block from the wrong place.
        let g = self.canvas.layers.iter().position(|l| l.group).unwrap_or(0);
        self.canvas.pick_only(g);
        self.time(Act::Goto(4));
        self.act(Action::Transform);
        let said = self.status_text().to_string();
        check(r, self.canvas.xform.is_none() && said.contains("Show motion"), &format!("a group with a moved layer is not transformed ({said})"));

        // Cropping by whole pixels takes every frame, its motion and its mask along.
        let style = self.canvas.layers[g].style.take();
        self.canvas.mark_all_dirty();
        let before: Vec<Vec<u8>> = self.frames_seen();
        let quad = [[30.0, 20.0], [230.0, 20.0], [230.0, 170.0], [30.0, 170.0]];
        let done = self.canvas.crop_quad(&mut self.gpu, quad, 200, 150, "Crop");
        let after = self.frames_seen();
        let mut worst = 0;
        for (a, b) in before.iter().zip(&after) {
            for y in 0..150usize {
                let k = ((y + 20) * 256 + 30) * 4;
                worst = worst.max(biggest_diff(&a[k..k + 800], &b[y * 800..y * 800 + 800]));
            }
        }
        let depth = self.canvas.depth.name();
        check(r, done && before.len() == 5 && after.len() == 5 && worst <= 2, &format!("a crop takes all frames and their motion along in {depth} ({} frames, off by {worst})", after.len()));
        self.act(Action::Undo);
        let undone = self.frames_seen().iter().zip(&before).map(|(a, b)| biggest_diff(a, b)).max().unwrap_or(255);
        check(r, undone <= 1, &format!("and undo brings them back (off by {undone})"));
        self.canvas.layers[g].style = style;
        let _ = self.shot(&dir.join("joined.png"));
    }

    fn joined_locks(&mut self, r: &mut String, check: Check) {
        self.new_document(200, 150, Some([1.0; 3]));
        self.test_frame();
        self.act(Action::NewLayer);
        self.fill_rect([40.0, 40.0], [120.0, 100.0], RED);
        self.act(Action::Invert);
        self.act(Action::Undo);
        let i = self.canvas.active;
        self.canvas.layers[i].tags.lock = lock::PIXELS;
        let was = self.canvas.read_layer(&self.gpu, i);
        let steps = self.canvas.undo.len();
        let mut let_in = Vec::new();
        for (a, name) in [
            (Action::LastFilter, "last filter"),
            (Action::AutoLevels(0), "auto tone"),
            (Action::AutoLevels(2), "auto colour"),
            (Action::Fade, "fade"),
            (Action::Transform, "transform"),
            (Action::Xf(crate::xformui::Act::Begin(XMode::Mesh)), "mesh"),
            (Action::Xf(crate::xformui::Act::Begin(XMode::Puppet)), "puppet"),
            (Action::ContentFill, "content fill"),
        ] {
            self.act(a);
            if !self.status_text().contains("locked") || self.canvas.xform.is_some() || !matches!(self.dialog, crate::app::Dialog::None) {
                let_in.push(name);
            }
            self.dialog = crate::app::Dialog::None;
            self.canvas.cancel_transform();
            self.say("");
        }
        let same = self.canvas.read_layer(&self.gpu, i) == was && self.canvas.undo.len() == steps;
        check(r, let_in.is_empty() && same, &format!("locked pixels stay as they are for the newer commands too (let in: {let_in:?}, same {same})"));
        self.canvas.layers[i].tags.lock = 0;
    }

    /// Text, a filter layer, a masked and styled group, keyframes, a saved selection and a
    /// comp in one file.
    fn joined_file(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.new_document(256, 192, Some([1.0, 0.98, 0.9]));
        self.test_frame();
        self.tool = Tool::Text;
        self.text.look.size = 40.0;
        self.set_color([0.1, 0.1, 0.4]);
        self.path_drag(&[[20.0, 120.0]]);
        self.type_text("Abc");
        self.type_key(winit::keyboard::NamedKey::Escape);
        self.test_frame();
        self.act(Action::NewLayer);
        self.fill_rect([40.0, 40.0], [100.0, 80.0], RED);
        let id = self.canvas.layers[self.canvas.active].id;
        self.cmd(Cmd::Animate);
        self.cmd(Cmd::Range(0, 3));
        self.time(Act::Pose(id, Pose::default()));
        self.time(Act::Goto(3));
        self.time(Act::Pose(id, Pose { x: 60.0, y: 30.0, turn: 20.0, opacity: 0.7, ..Default::default() }));
        self.act(Action::GroupLayer);
        self.apply_selection(rect_poly([0.0, 0.0], [170.0, 192.0]), SelMode::Replace);
        self.act(Action::Sel(crate::selcmd::Act::SaveAs("Left".into())));
        self.act(Action::AddMask);
        self.act(Action::Deselect);
        self.put_style(|s| s.fx[style::STROKE] = style::Fx { on: true, color: [0.0; 3], size: 3.0, ..s.fx[style::STROKE] });
        self.canvas.active = self.canvas.layers.len() - 1;
        self.act(Action::NewAdjust(crate::fxlayer::FIRST as u8));
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
        let what = |a: &App| {
            let c = &a.canvas;
            let text = c.layers.iter().filter(|l| matches!(l.source.as_deref(), Some(crate::source::Source::Text(_)))).count();
            let fx = c.layers.iter().filter(|l| l.adjust.is_some()).count();
            let masks = c.layers.iter().filter(|l| l.group && l.mask.is_some()).count();
            (c.layers.len(), text, fx, masks, c.saved.len(), c.layers.iter().filter(|l| l.track.as_ref().is_some_and(|t| t.motion.is_some())).count())
        };
        let (had, before) = (what(self), self.frames_seen());
        let path = dir.join("joined.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
        self.open_path(path);
        self.test_frame();
        let (has, after) = (what(self), self.frames_seen());
        let off = before.iter().zip(&after).map(|(a, b)| biggest_diff(a, b)).max().unwrap_or(255);
        check(r, saved && had == has && had.1 == 1 && had.2 == 1 && had.3 == 1 && had.4 == 1 && had.5 == 1 && after.len() == 4 && off <= 1, &format!("text, a filter, a masked group with a style, keyframes and a saved selection in one file ({had:?}, {has:?}, off by {off})"));
    }
}
