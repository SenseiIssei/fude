//! Self test of what the features do together: every tool on every kind of layer, a long
//! history over all of them, one file with everything in it, and what stays in memory.
//! `--part 8` runs only this.

use std::path::Path;

use super::styles::biggest_diff;
use crate::adjust::Adjust;
use crate::anim::Cmd;
use crate::app::{Action, App, FilterKind, Tool};
use crate::brush::Brush;
use crate::canvas::Op;
use crate::fill::Fill;
use crate::icc::{self, Intent};
use crate::raster::{rect_poly, SelMode};
use crate::style::{self, Style};
use crate::vector::{Path as Shape, Vector};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

/// Everything a document consists of, by name, so a difference can be named.
#[derive(Clone, Default)]
struct Look {
    parts: Vec<(String, u32)>,
    /// The picture of every frame.
    seen: Vec<Vec<u8>>,
    /// Pixels of placed files. Another profile draws them anew from the file, which rounds
    /// a little differently than turning the pixels did.
    files: Vec<Vec<u8>>,
    /// Guides, vanishing points and the centre of symmetry.
    aids: Vec<f32>,
}

impl Look {
    /// The first thing that is not the same, or None.
    fn differs(&self, o: &Look) -> Option<String> {
        for (a, b) in self.parts.iter().zip(&o.parts) {
            if a != b {
                return Some(if a.0 == b.0 { a.0.clone() } else { format!("{} / {}", a.0, b.0) });
            }
        }
        if self.parts.len() != o.parts.len() || self.seen.len() != o.seen.len() {
            return Some("number of parts".into());
        }
        if self.aids.len() != o.aids.len() || self.aids.iter().zip(&o.aids).any(|(a, b)| (a - b).abs() > 0.02) {
            return Some(format!("guides {:?} / {:?}", self.aids, o.aids));
        }
        if self.files.len() != o.files.len() {
            return Some("number of files".into());
        }
        if let Some((a, b)) = self.files.iter().zip(&o.files).find(|(a, b)| a.len() != b.len() || biggest_diff(a, b) > 2) {
            return Some(format!("pixels of a file, by {} of 255 at {} places", biggest_diff(a, b), a.iter().zip(b.iter()).filter(|(a, b)| a != b).count()));
        }
        let k = self.seen.iter().zip(&o.seen).position(|(a, b)| a.len() != b.len() || biggest_diff(a, b) > 1)?;
        Some(format!("picture of frame {k}, by {}", biggest_diff(&self.seen[k], &o.seen[k])))
    }
}

/// Small pseudo random numbers, the same on every run.
struct Dice(u32);

impl Dice {
    fn roll(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 12) % n
    }
}

const KINDS: [&str; 7] = ["pixels", "colour", "pattern", "file", "shape", "adjustment", "animated"];

fn glow() -> Style {
    let mut s = Style::default();
    s.fx[style::SHADOW].on = true;
    s.fx[style::STROKE].on = true;
    s.fx[style::STROKE].size = 3.0;
    s.fx[style::INNER_GLOW].on = true;
    s
}

fn square(a: [f32; 2], b: [f32; 2]) -> Vector {
    Vector { paths: vec![Shape::rect(a, b)], fill_on: true, fill: [0.6, 0.2, 0.3], ..Default::default() }
}

impl App {
    pub(super) fn seams(&mut self, dir: &Path, r: &mut String, check: Check) {
        let brush = self.brush.clone();
        super::set_frame_size(900, 640);
        self.brush = Brush { size: 24.0, smoothing: 0.0, ..Brush::base("Test") };
        self.seam_history(r, check);
        self.seam_selection(r, check);
        self.seam_tools(dir, r, check);
        self.seam_tiles(r, check);
        self.seam_edges(dir, r, check);
        self.seam_walk(dir, r, check);
        self.seam_files(dir, r, check);
        self.seam_horizon(r, check);
        self.seam_aids(r, check);
        self.seam_aids_file(dir, r, check);
        self.seam_memory(dir, r, check);
        self.joined(dir, r, check);
        super::set_frame_size(super::W, super::H);
        self.brush = brush;
        self.canvas.wrap = false;
        self.tool = Tool::Brush;
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        self.test_frame();
    }

    fn page(&mut self, w: u32, h: u32) {
        self.new_document(w, h, Some([1.0; 3]));
        self.test_frame();
        self.finish_view_anim();
        self.fit_view();
        self.finish_view_anim();
    }

    fn still_file(&self, dir: &Path) -> std::path::PathBuf {
        let p = dir.join("seam.png");
        if !p.exists() {
            let px: Vec<u8> = (0..60u32).flat_map(|y| (0..80u32).flat_map(move |x| [(x * 3) as u8, (y * 4) as u8, 90, 255])).collect();
            let _ = image::save_buffer(&p, &px, 80, 60, image::ExtendedColorType::Rgba8);
        }
        p
    }

    /// A new active layer of a kind.
    fn seam_layer(&mut self, kind: &str, dir: &Path) {
        match kind {
            "colour" => self.canvas.add_fill(&self.gpu, Fill::Color([0.2, 0.4, 0.6])),
            "pattern" => self.canvas.add_fill(&self.gpu, Fill::new(2, [0.8, 0.1, 0.1], [0.1, 0.7, 0.9])),
            "file" => {
                let p = self.still_file(dir);
                self.place_file(&p);
            }
            "shape" => {
                self.canvas.add_vector(&self.gpu, square([40.0, 30.0], [120.0, 100.0]));
            }
            "adjustment" => self.canvas.add_adjust(&self.gpu, Adjust::new(0, [0.0; 3], [1.0; 3])),
            _ => {
                self.act(Action::NewLayer);
                self.fill_rect([40.0, 30.0], [120.0, 100.0], [0.3, 0.5, 0.2]);
                if kind == "animated" {
                    self.cmd(Cmd::New);
                    self.fill_rect([60.0, 40.0], [130.0, 90.0], [0.7, 0.5, 0.2]);
                }
            }
        }
        self.test_frame();
    }

    /// One pen stroke through the real input path.
    pub(super) fn drag(&mut self, pts: &[[f32; 2]]) {
        let Some((first, rest)) = pts.split_first() else { return };
        self.pointer_down(self.pen(*first, 0.8));
        for p in rest {
            self.pointer_move(self.pen(*p, 0.8));
        }
        self.test_frame();
        self.pointer_up(self.pen(*pts.last().unwrap_or(first), 0.8));
        self.test_frame();
    }

    fn seam_look(&mut self) -> Look {
        // A placed file is drawn from its picture a moment after some steps.
        self.settled();
        let c = &self.canvas;
        let mut parts = vec![(format!("size {} x {}", c.w, c.h), 0), (format!("profile {}", icc::name_of(&c.profile)), 0)];
        parts.push(("assistants".into(), crc32fast::hash(format!("{:?}", c.assists).as_bytes())));
        let sel = c.sel.as_ref().filter(|s| s.mask.iter().any(|&v| v != 0)).map_or(0, |s| crc32fast::hash(&s.mask));
        parts.push(("selection".into(), sel));
        parts.push(("timeline".into(), c.anim.as_ref().map_or(0, |a| crc32fast::hash(format!("{} {} {}", a.start, a.end, a.fps).as_bytes()))));
        let mut files = Vec::new();
        for (i, l) in c.layers.iter().enumerate() {
            let mut add = |what: &str, crc: u32| parts.push((format!("{what} of layer {i} ({})", l.name), crc));
            add("place and settings", crc32fast::hash(format!("{} {:?} {}", l.id, l.props(), l.group).as_bytes()));
            add("adjustment", crc32fast::hash(format!("{:?}", l.adjust).as_bytes()));
            add("fill", l.fill.as_ref().map_or(0, |f| crc32fast::hash(&f.encode())));
            add("style", l.style.as_ref().map_or(0, |s| crc32fast::hash(&s.set.encode())));
            add("source", l.source.as_ref().map_or(0, |s| crc32fast::hash(&s.encode())));
            add("mask", c.read_mask(&self.gpu, i).map_or(0, |m| crc32fast::hash(&m)));
            let drawings = l.track.as_ref().map(|t| t.keys.iter().map(|k| k.at).collect::<Vec<_>>());
            add("drawings", crc32fast::hash(format!("{drawings:?}").as_bytes()));
            if matches!(l.source.as_deref(), Some(crate::source::Source::File(_))) {
                files.push(c.read_layer(&self.gpu, i));
            } else if l.track.is_none() && l.pixels() {
                add("pixels", crc32fast::hash(&c.read_layer(&self.gpu, i)));
            }
        }
        let mut seen = Vec::new();
        match self.canvas.anim.as_ref().map(|a| (a.frame, a.end)) {
            Some((at, end)) => {
                for f in 0..=end.min(5) {
                    self.canvas.anim_goto(&self.gpu, f);
                    for i in 0..self.canvas.layers.len() {
                        if self.canvas.layers[i].track.is_some() {
                            let px = self.canvas.read_layer(&self.gpu, i);
                            parts.push((format!("drawing {f} of layer {i}"), crc32fast::hash(&px)));
                        }
                    }
                    seen.push(self.canvas.read_composite(&mut self.gpu));
                }
                self.canvas.anim_goto(&self.gpu, at);
            }
            None => seen.push(self.canvas.read_composite(&mut self.gpu)),
        }
        let a = &self.canvas.aids;
        let aids = a.guides.iter().flat_map(|g| [g.0 as u8 as f32, g.1]).chain(a.vps.into_iter().flatten()).chain(a.sym_center.into_iter().flatten()).collect();
        Look { parts, seen, files, aids }
    }

    /// Goes back to `from` steps and forward again, twice, comparing with `log`: what the
    /// document looked like at each number of steps. The first difference.
    fn seam_replay(&mut self, log: &[(usize, Look, String)]) -> Option<String> {
        for round in 0..2 {
            for dir in ["undo", "redo"] {
                let mut left: Vec<&(usize, Look, String)> = log.iter().collect();
                if dir == "undo" {
                    left.reverse();
                }
                for (n, look, what) in left {
                    for _ in 0..400 {
                        let at = self.canvas.undo.len();
                        if at == *n || (dir == "undo") == (at < *n) {
                            break;
                        }
                        let a = if dir == "undo" { Action::Undo } else { Action::Redo };
                        self.actions.push(a);
                        self.run_actions();
                    }
                    if self.canvas.undo.len() != *n {
                        return Some(format!("round {round}, {dir}: at step {} instead of {n}", self.canvas.undo.len()));
                    }
                    if let Some(d) = look.differs(&self.seam_look()) {
                        return Some(format!("round {round}, {dir} to after \"{what}\" (step {n}): {d}"));
                    }
                }
            }
        }
        None
    }

    /// Steps made of several parts come back in the right order, again and again.
    fn seam_history(&mut self, r: &mut String, check: Check) {
        self.page(160, 120);
        for k in 0..3 {
            self.act(Action::NewLayer);
            self.fill_rect([10.0 + 20.0 * k as f32, 10.0], [60.0 + 20.0 * k as f32, 90.0], [0.2 + 0.3 * k as f32, 0.4, 0.9 - 0.3 * k as f32]);
        }
        self.canvas.active = 2;
        self.act(Action::GroupLayer);
        self.canvas.active = 2;
        self.act(Action::MoveLayerUp);
        let mut bad = Vec::new();
        for a in [
            Action::DeleteLayer,
            Action::DuplicateLayer,
            Action::Ungroup,
            Action::FlattenImage,
            Action::MergeVisible,
            Action::Reorient(1),
            Action::ResizeImage { w: 90, h: 70 },
            Action::ResizeCanvas { w: 200, h: 90, dx: 20, dy: -10 },
        ] {
            self.canvas.active = self.canvas.layers.iter().position(|l| l.group).unwrap_or(0);
            let name = format!("{a:?}");
            let before = (self.canvas.undo.len(), self.seam_look(), "before".to_string());
            self.act(a);
            let after = (self.canvas.undo.len(), self.seam_look(), name.clone());
            if after.0 != before.0 + 1 {
                bad.push(format!("{name}: {} steps", after.0 as i32 - before.0 as i32));
            }
            let start = before.0;
            if let Some(d) = self.seam_replay(&[before, after]) {
                bad.push(format!("{name}: {d}"));
            }
            while self.canvas.undo.len() > start {
                self.act(Action::Undo);
            }
        }
        check(r, bad.is_empty(), &format!("seams: whole layer steps undo and redo twice over ({bad:?})"));
    }

    /// Selections around steps that change the size of the picture or move the selection.
    fn seam_selection(&mut self, r: &mut String, check: Check) {
        let mut bad = Vec::new();
        let steps: [(&str, fn(&mut App)); 6] = [
            ("crop", |a| a.act(Action::CropToSelection)),
            ("image size", |a| a.act(Action::ResizeImage { w: 100, h: 60 })),
            ("canvas size", |a| a.act(Action::ResizeCanvas { w: 200, h: 140, dx: 10, dy: 10 })),
            ("turn", |a| a.act(Action::Reorient(1))),
            ("mirror", |a| a.act(Action::Reorient(4))),
            ("transform", |a| {
                a.act(Action::Transform);
                if let Some(x) = &mut a.canvas.xform {
                    x.center[0] += 15.0;
                }
                a.canvas.update_transform();
                a.act(Action::TransformApply);
            }),
        ];
        for (name, f) in steps {
            self.page(160, 120);
            self.act(Action::NewLayer);
            self.fill_rect([20.0, 20.0], [90.0, 80.0], [0.8, 0.2, 0.1]);
            let mut log = vec![(self.canvas.undo.len(), self.seam_look(), "start".to_string())];
            self.apply_selection(rect_poly([20.0, 20.0], [60.0, 60.0]), SelMode::Replace);
            log.push((self.canvas.undo.len(), self.seam_look(), "select".to_string()));
            self.apply_selection(rect_poly([50.0, 30.0], [90.0, 80.0]), SelMode::Add);
            log.push((self.canvas.undo.len(), self.seam_look(), "add".to_string()));
            f(self);
            log.push((self.canvas.undo.len(), self.seam_look(), name.to_string()));
            self.apply_selection(rect_poly([10.0, 10.0], [40.0, 40.0]), SelMode::Replace);
            log.push((self.canvas.undo.len(), self.seam_look(), "select again".to_string()));
            if let Some(d) = self.seam_replay(&log) {
                bad.push(format!("{name}: {d}"));
            }
        }
        check(r, bad.is_empty(), &format!("seams: selections come back around crop, size, turn, mirror and transform ({bad:?})"));

        // Quick mask stays usable when the picture changes size.
        let mut bad = Vec::new();
        for a in [Action::Reorient(1), Action::ResizeImage { w: 100, h: 60 }, Action::ResizeCanvas { w: 200, h: 140, dx: 10, dy: 10 }] {
            self.page(160, 120);
            self.act(Action::QuickMask);
            let name = format!("{a:?}");
            self.act(a);
            self.set_color([0.0; 3]);
            self.tool = Tool::Brush;
            for when in ["after", "undone"] {
                if self.canvas.qm_on != self.canvas.sel.is_some() {
                    bad.push(format!("{name} {when}: on {}, film {}", self.canvas.qm_on, self.canvas.sel.is_some()));
                }
                self.act(Action::Undo);
            }
            if self.canvas.qm_on {
                self.act(Action::QuickMask);
            }
        }
        check(r, bad.is_empty(), &format!("seams: quick mask and its film stay together through size changes ({bad:?})"));

        // In quick mask nothing changes the layer behind the film.
        let mut bad = Vec::new();
        for a in [
            Action::Filter(FilterKind::Blur),
            Action::LevelsDialog,
            Action::CurvesDialog,
            Action::Tint(1),
            Action::ClearLayer,
            Action::FillFg,
            Action::FillBg,
            Action::Cut,
            Action::Invert,
            Action::Desaturate,
            Action::Liquify,
            Action::Transform,
            Action::ContentFill,
            Action::FlipLayerH,
        ] {
            self.page(160, 120);
            self.act(Action::NewLayer);
            self.fill_rect([20.0, 20.0], [90.0, 80.0], [0.8, 0.2, 0.1]);
            self.apply_selection(rect_poly([30.0, 30.0], [60.0, 60.0]), SelMode::Replace);
            self.act(Action::QuickMask);
            let before = self.canvas.read_layer(&self.gpu, self.canvas.active);
            self.status.clear();
            let name = format!("{a:?}");
            self.act(a);
            let open = !matches!(self.dialog, crate::app::Dialog::None) || self.canvas.xform.is_some();
            let same = self.canvas.read_layer(&self.gpu, self.canvas.active) == before;
            if !same || open || self.status.is_empty() {
                bad.push(format!("{name}: same {same}, window {open}, says {:?}", self.status));
            }
            self.seam_close();
        }
        check(r, bad.is_empty(), &format!("seams: quick mask leaves the layer behind it alone and says why ({bad:?})"));
    }

    /// Closes whatever window or drag is open without applying it.
    fn seam_close(&mut self) {
        if self.liquify.is_some() {
            self.liquify_done(false);
        }
        if self.canvas.xform.is_some() {
            self.act(Action::TransformCancel);
        }
        self.filter_done(None);
        self.dialog = crate::app::Dialog::None;
        if self.canvas.qm_on {
            self.act(Action::QuickMask);
        }
        self.test_frame();
    }

    /// Every tool and pixel command on every kind of layer, plain, with a style and a
    /// mask, clipped, and in tile mode: it either changes the picture in one step that
    /// undoes exactly, or it changes nothing and says why.
    fn seam_tools(&mut self, dir: &Path, r: &mut String, check: Check) {
        let line = [[50.0, 40.0], [70.0, 60.0], [90.0, 60.0], [110.0, 80.0]];
        let tools: [(&str, fn(&mut App, &[[f32; 2]])); 24] = [
            ("brush", |a, p| a.seam_tool(Tool::Brush, p)),
            ("eraser", |a, p| a.seam_tool(Tool::Eraser, p)),
            ("smudge", |a, p| {
                a.brush.smudge = true;
                a.seam_tool(Tool::Brush, p);
                a.brush.smudge = false;
            }),
            ("clone", |a, p| a.seam_tool(Tool::Clone, p)),
            ("heal", |a, p| a.seam_tool(Tool::Heal, p)),
            ("dodge", |a, p| a.seam_tool(Tool::Tone, p)),
            ("fill", |a, p| a.seam_tool(Tool::Fill, &p[..1])),
            ("lasso fill", |a, p| a.seam_tool(Tool::LassoFill, p)),
            ("gradient", |a, p| a.seam_tool(Tool::Gradient, p)),
            ("shape", |a, p| a.seam_tool(Tool::Shape, p)),
            ("move", |a, p| a.seam_tool(Tool::Move, p)),
            ("transform", |a, _| {
                a.act(Action::Transform);
                a.wait_until(|a| a.canvas.xform.is_some() || !a.status.is_empty());
                if let Some(x) = &mut a.canvas.xform {
                    x.center[0] += 12.0;
                    a.canvas.update_transform();
                    a.act(Action::TransformApply);
                }
            }),
            ("liquify", |a, _| {
                a.act(Action::Liquify);
                if a.liquify.is_some() {
                    a.drag(&[[60.0, 60.0], [70.0, 60.0], [85.0, 60.0]]);
                    a.liquify_done(true);
                }
            }),
            ("filter", |a, _| {
                a.act(Action::Filter(FilterKind::Blur));
                a.filter_done(Some("Blur"));
            }),
            ("levels", |a, _| {
                a.act(Action::LevelsDialog);
                if let crate::app::Dialog::Levels { v, .. } = &mut a.dialog {
                    v[2] = 2.0;
                    a.update_filter_preview();
                    a.filter_done(Some("Levels"));
                }
            }),
            ("invert", |a, _| a.act(Action::Invert)),
            ("desaturate", |a, _| a.act(Action::Desaturate)),
            ("flip", |a, _| a.act(Action::FlipLayerH)),
            ("clear", |a, _| a.act(Action::ClearLayer)),
            ("fill with colour", |a, _| a.act(Action::FillFg)),
            ("cut", |a, _| a.act(Action::Cut)),
            ("apply mask", |a, _| a.act(Action::ApplyMask)),
            ("rasterize style", |a, _| a.act(Action::RasterizeStyle)),
            ("content fill", |a, _| {
                a.act(Action::ContentFill);
                if let crate::app::Dialog::ContentFill(mut s) = std::mem::replace(&mut a.dialog, crate::app::Dialog::None) {
                    a.content_fill_start(&mut s);
                    for _ in 0..2000 {
                        if a.content_fill_poll(&mut s) || !a.status.is_empty() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                }
            }),
        ];
        let mut bad = Vec::new();
        let mut n = 0;
        for kind in KINDS {
            for mode in ["plain", "styled", "clipped", "tiled", "selected"] {
                self.page(160, 120);
                self.canvas.wrap = false;
                self.act(Action::NewLayer);
                self.fill_rect([30.0, 20.0], [140.0, 110.0], [0.9, 0.8, 0.3]);
                self.seam_layer(kind, dir);
                match mode {
                    "styled" => {
                        self.canvas.apply_style(Some(glow()), "Layer style");
                        self.apply_selection(rect_poly([20.0, 20.0], [100.0, 100.0]), SelMode::Replace);
                        self.act(Action::AddMask);
                        self.act(Action::Deselect);
                        self.act(Action::EditMask(false));
                    }
                    "clipped" => self.act(Action::ToggleClip),
                    "tiled" => self.canvas.wrap = true,
                    "selected" => self.apply_selection(rect_poly([45.0, 35.0], [100.0, 70.0]), SelMode::Replace),
                    _ => {}
                }
                self.test_frame();
                let before = self.seam_look();
                for (name, f) in tools {
                    n += 1;
                    let start = self.canvas.undo.len();
                    self.set_color([0.1, 0.2, 0.9]);
                    self.shape_fill = true;
                    self.shape = crate::app::ShapeKind::Rect;
                    self.clone_src = Some([70.0, 50.0]);
                    self.clone_off = None;
                    self.status.clear();
                    f(self, &line);
                    self.seam_settle();
                    let after = self.seam_look();
                    let steps = self.canvas.undo.len() as i32 - start as i32;
                    let changed = after.differs(&before);
                    let said = !self.status.is_empty();
                    if steps == 0 && (changed.is_some() || !said) {
                        bad.push(format!("{kind} {mode} {name}: no step, changed {changed:?}, says {:?}", self.status));
                    }
                    while self.canvas.undo.len() > start {
                        self.act(Action::Undo);
                    }
                    if let Some(d) = before.differs(&self.seam_look()) {
                        bad.push(format!("{kind} {mode} {name}: undo leaves {d}"));
                    } else if steps > 0 {
                        for _ in 0..steps {
                            self.act(Action::Redo);
                        }
                        if let Some(d) = after.differs(&self.seam_look()) {
                            bad.push(format!("{kind} {mode} {name}: redo leaves {d}"));
                        }
                        for _ in 0..steps {
                            self.act(Action::Undo);
                        }
                    }
                }
            }
        }
        self.canvas.wrap = false;
        let more = bad.len().saturating_sub(60);
        bad.truncate(60);
        check(r, bad.is_empty(), &format!("seams: {n} times a tool on a kind of layer: one clean step or a word why not ({more} more, {bad:#?})"));
    }

    fn seam_tool(&mut self, t: Tool, p: &[[f32; 2]]) {
        self.tool = t;
        self.drag(p);
    }

    /// A window that is still open after a command ends without a change.
    fn seam_settle(&mut self) {
        if !matches!(self.dialog, crate::app::Dialog::None) || self.canvas.xform.is_some() || self.liquify.is_some() {
            self.seam_close();
        }
    }

    /// Tile mode: a stroke over the edge goes on at the other side, with every brush.
    fn seam_tiles(&mut self, r: &mut String, check: Check) {
        let mut got = Vec::new();
        let plain = self.brush.clone();
        for name in ["brush", "dual brush", "smudge", "clone", "heal", "dodge", "fill", "wand", "picker"] {
            self.page(160, 120);
            self.act(Action::NewLayer);
            for k in 0..10 {
                let g = 0.3 + 0.05 * k as f32;
                self.fill_rect([k as f32 * 16.0, 0.0], [k as f32 * 16.0 + 16.0, 120.0], [g, 0.4, 0.8 - g * 0.5]);
            }
            self.canvas.wrap = true;
            self.clone_src = Some([80.0, 60.0]);
            self.clone_off = None;
            self.set_color([0.0; 3]);
            let before = self.canvas.read_layer(&self.gpu, self.canvas.active);
            self.brush = plain.clone();
            self.status.clear();
            let mut line = vec![[150.0, 60.0], [157.0, 60.0], [164.0, 60.0], [172.0, 60.0]];
            let tool = match name {
                "dual brush" => {
                    self.brush.dual = crate::dual::Dual { on: true, tip: 0, size: 1.0, scatter: 0.0, ..Default::default() };
                    Tool::Brush
                }
                "smudge" => {
                    self.brush.smudge = true;
                    Tool::Brush
                }
                "clone" => Tool::Clone,
                "heal" => Tool::Heal,
                "dodge" => Tool::Tone,
                "fill" => {
                    line = vec![[170.0, 60.0]];
                    Tool::Fill
                }
                "wand" => {
                    line = vec![[170.0, 60.0]];
                    Tool::Wand
                }
                "picker" => {
                    line = vec![[170.0, 60.0]];
                    Tool::Picker
                }
                _ => Tool::Brush,
            };
            self.seam_tool(tool, &line);
            let after = self.canvas.read_layer(&self.gpu, self.canvas.active);
            let at = (60 * 160 + 8) * 4;
            let ok = match name {
                "wand" => self.canvas.sel.as_ref().is_some_and(|s| s.mask[60 * 160 + 8] == 255),
                "picker" => self.color != [0.0; 3],
                _ => before[at..at + 4] != after[at..at + 4],
            };
            if !ok {
                got.push(format!("{name} ({})", self.status));
            }
        }
        self.brush = plain;
        self.canvas.wrap = false;
        check(r, got.is_empty(), &format!("seams: tile mode works over the edge with every tool (not: {got:?})"));
    }

    /// What hangs over the edge of the picture or is tied to a place in it, when the
    /// picture changes; and work that ends after another document was opened.
    fn seam_edges(&mut self, dir: &Path, r: &mut String, check: Check) {
        let mut bad = Vec::new();
        for kind in ["file", "shape"] {
            self.page(160, 120);
            self.seam_layer(kind, dir);
            // Half of it off to the right, then the picture grows there.
            self.act(Action::Transform);
            self.wait_until(|a| a.canvas.xform.is_some());
            if let Some(x) = &mut self.canvas.xform {
                x.center[0] = 160.0;
            }
            self.canvas.update_transform();
            self.act(Action::TransformApply);
            self.act(Action::ResizeCanvas { w: 260, h: 120, dx: 0, dy: 0 });
            self.settled();
            let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
            let (y, w) = (60, 260);
            let a = |x: usize| px[(y * w + x) * 4 + 3];
            if a(145) < 200 || a(175) < 200 {
                bad.push(format!("{kind}: {} left, {} right of the old edge", a(145), a(175)));
            }
        }
        check(r, bad.is_empty(), &format!("seams: files and shapes over the edge are whole again when the picture grows ({bad:?})"));

        // A pattern stays under the paint it was under.
        self.page(160, 120);
        self.seam_layer("pattern", dir);
        let before = self.canvas.read_composite(&mut self.gpu);
        self.apply_selection(rect_poly([13.0, 7.0], [113.0, 87.0]), SelMode::Replace);
        self.act(Action::CropToSelection);
        let after = self.canvas.read_composite(&mut self.gpu);
        let cut: Vec<u8> = (7..87).flat_map(|y| before[(y * 160 + 13) * 4..(y * 160 + 113) * 4].iter().copied()).collect();
        let off = if cut.len() == after.len() { biggest_diff(&cut, &after) } else { 255 };
        check(r, off <= 2, &format!("seams: cropping leaves a pattern where it was (off by {off})"));

        self.page(160, 120);
        self.act(Action::AddAssist(crate::assist::Kind::Ruler));
        let at = |a: &App| a.canvas.assists[0].p[0];
        let was = at(self);
        self.act(Action::ResizeCanvas { w: 200, h: 140, dx: 20, dy: 5 });
        let moved = at(self);
        self.act(Action::Reorient(2));
        let turned = at(self);
        self.act(Action::Undo);
        self.act(Action::Undo);
        let ok = moved == [was[0] + 20.0, was[1] + 5.0] && turned == [200.0 - moved[0], 140.0 - moved[1]] && at(self) == was;
        check(r, ok, &format!("seams: assistants follow the picture and undo ({was:?}, {moved:?}, {turned:?})"));

        // Merging never drops the other frames of a layer without a word.
        let mut bad = Vec::new();
        for a in [Action::MergeVisible, Action::FlattenImage, Action::MergeDown] {
            self.page(160, 120);
            self.seam_layer("animated", dir);
            self.act(Action::GroupLayer);
            let (n, layers) = (self.canvas.undo.len(), self.canvas.layers.len());
            self.status.clear();
            self.act(a.clone());
            if self.canvas.undo.len() != n || self.canvas.layers.len() != layers || self.status.is_empty() {
                bad.push(format!("{a:?}: {:?}", self.status));
            }
        }
        check(r, bad.is_empty(), &format!("seams: merging an animated layer says why not ({bad:?})"));

        // The time lapse knows smudging and cloning over the edge.
        self.page(160, 120);
        self.act(Action::NewLayer);
        for k in 0..10 {
            self.fill_rect([k as f32 * 16.0, 0.0], [k as f32 * 16.0 + 16.0, 120.0], [0.3 + 0.05 * k as f32, 0.4, 0.2]);
        }
        self.act(Action::LapseRecord);
        self.canvas.wrap = true;
        let line = [[150.0, 60.0], [157.0, 62.0], [164.0, 64.0], [172.0, 66.0]];
        self.brush.smudge = true;
        self.seam_tool(Tool::Brush, &line);
        self.brush.smudge = false;
        self.clone_src = Some([80.0, 60.0]);
        self.clone_off = None;
        self.seam_tool(Tool::Clone, &line.map(|p| [p[0], p[1] + 30.0]));
        self.canvas.wrap = false;
        self.seam_tool(Tool::Brush, &[[100.0, 20.0], [155.0, 20.0]]);
        let off = self.lapse_off();
        check(r, off.1 <= 2, &format!("seams: a time lapse of tile mode plays back the same picture ({off:?})"));

        // An export that ends while the document is being saved does not let a second save
        // write to the same file.
        self.saving = true;
        self.export_job(dir.join("none.png"), |_| Ok(None));
        self.wait_saves(1);
        let still = self.saving;
        self.saving = false;
        // A save that ends after another picture was opened says nothing about that one.
        self.path = Some(dir.join("first.fude"));
        self.save_to(dir.join("first.fude"), false);
        self.page(100, 80);
        self.act(Action::NewLayer);
        let dirty = self.is_dirty();
        self.wait_saves(1);
        let same = self.saved_revision == 0 && dirty && self.is_dirty();
        check(r, still && same, &format!("seams: saves and exports that end late change nothing they should not ({still}, {same})"));
    }

    /// Long random walks over everything, then all the way back and forth twice.
    fn seam_walk(&mut self, dir: &Path, r: &mut String, check: Check) {
        let seeds: Vec<u32> = std::env::var("FUDE_SEEDS").ok().map(|s| s.split(',').filter_map(|v| v.parse().ok()).collect()).unwrap_or_else(|| (1..=6).collect());
        let mut bad = Vec::new();
        for seed in seeds {
            if let Some(b) = self.seam_walk_one(dir, seed) {
                bad.push(format!("walk {seed}: {b}"));
            }
        }
        check(r, bad.is_empty(), &format!("seams: random walks over all kinds of layers go back and forth exactly ({bad:#?})"));
    }

    fn seam_walk_one(&mut self, dir: &Path, seed: u32) -> Option<String> {
        let mut d = Dice(seed.wrapping_mul(7919));
        self.page(160, 120);
        for k in KINDS {
            self.seam_layer(k, dir);
        }
        self.act(Action::Perspective(1 + (seed % 3) as u8));
        self.canvas.aids.guides = vec![(true, 40.0), (false, 77.0)];
        self.canvas.aids.sym_center = Some([33.0, 21.0]);
        let mut last = self.seam_look();
        let mut log = vec![(self.canvas.undo.len(), last.clone(), "start".to_string())];
        let mut trail = Vec::new();
        for _ in 0..30 {
            self.canvas.active = d.roll(self.canvas.layers.len() as u32) as usize;
            self.canvas.edit_mask = false;
            let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
            let (x, y) = (d.roll(100) as f32 / 100.0 * w, d.roll(100) as f32 / 100.0 * h);
            let line = [[x, y], [w * 0.5, h * 0.4], [w * 0.7, h * 0.7]];
            self.set_color([d.roll(10) as f32 / 10.0, 0.4, 0.6]);
            let k = d.roll(40);
            let what = match k {
                0..=2 => {
                    self.seam_tool(Tool::Brush, &line);
                    "brush"
                }
                3 => {
                    self.seam_tool(Tool::Eraser, &line);
                    "eraser"
                }
                4 | 5 => {
                    self.apply_selection(rect_poly([x * 0.5, y * 0.5], [x * 0.5 + 50.0, y * 0.5 + 40.0]), if k == 4 { SelMode::Replace } else { SelMode::Add });
                    "select"
                }
                6 => {
                    self.act(Action::Deselect);
                    "deselect"
                }
                7 => {
                    self.act(Action::ResizeImage { w: 120 + d.roll(60), h: 90 + d.roll(60) });
                    "image size"
                }
                8 => {
                    let (nw, nh) = (120 + d.roll(60), 90 + d.roll(60));
                    self.act(Action::ResizeCanvas { w: nw, h: nh, dx: d.roll(30) as i32 - 15, dy: d.roll(30) as i32 - 15 });
                    "canvas size"
                }
                9 | 10 => {
                    self.act(Action::Reorient(1 + d.roll(5) as u8));
                    "turn"
                }
                11 => {
                    self.act(Action::DuplicateLayer);
                    "duplicate"
                }
                12 => {
                    self.act(Action::DeleteLayer);
                    "delete"
                }
                13 => {
                    self.act(Action::MergeDown);
                    "merge down"
                }
                14 => {
                    self.act(Action::GroupLayer);
                    "group"
                }
                15 => {
                    self.act(Action::Ungroup);
                    "ungroup"
                }
                16 | 17 => {
                    self.act(if k == 16 { Action::MoveLayerUp } else { Action::MoveLayerDown });
                    "move layer"
                }
                18 => {
                    self.act(Action::AddMask);
                    "add mask"
                }
                19 => {
                    self.act(Action::ApplyMask);
                    "apply mask"
                }
                20 => {
                    self.act(Action::ToggleClip);
                    "clip"
                }
                21 => {
                    self.canvas.apply_style(Some(glow()), "Layer style");
                    "style"
                }
                22 | 23 => {
                    self.status.clear();
                    self.act(Action::Transform);
                    self.wait_until(|a| a.canvas.xform.is_some() || !a.status.is_empty());
                    if let Some(x) = &mut self.canvas.xform {
                        x.center[0] += 10.0;
                        x.rot = 0.3;
                        self.canvas.update_transform();
                        self.act(Action::TransformApply);
                    }
                    "transform"
                }
                24 => {
                    self.act(Action::FlipLayerV);
                    "flip"
                }
                25 => {
                    let p = icc::builtin(d.roll(3) as usize);
                    self.set_profile(p, Some((Intent::Relative, true)));
                    self.test_frame();
                    "convert profile"
                }
                26 => {
                    self.act(Action::RasterizeLayer);
                    "rasterize"
                }
                27 => {
                    self.act(Action::RasterizeStyle);
                    "rasterize style"
                }
                28 => {
                    self.cmd(Cmd::New);
                    "new frame"
                }
                29 => {
                    self.cmd(Cmd::Delete);
                    "delete frame"
                }
                30 => {
                    self.time(crate::timeline::Act::Step(true));
                    ""
                }
                31 => {
                    self.seam_tool(Tool::Move, &line);
                    "move"
                }
                32 => {
                    self.act(Action::Invert);
                    "invert"
                }
                33 => {
                    self.act(Action::InvertSel);
                    "invert selection"
                }
                34 => {
                    self.act(Action::CropToSelection);
                    "crop"
                }
                35 => {
                    self.act(Action::EditMask(true));
                    self.seam_tool(Tool::Brush, &line);
                    "paint on the mask"
                }
                36 => {
                    self.seam_layer(KINDS[d.roll(7) as usize], dir);
                    "new layer"
                }
                37 => {
                    self.act(Action::QuickMask);
                    self.seam_tool(Tool::Brush, &line);
                    self.act(Action::QuickMask);
                    "quick mask"
                }
                38 => {
                    self.act(Action::MergeVisible);
                    "merge visible"
                }
                _ => {
                    self.act(Action::ClearLayer);
                    "clear"
                }
            };
            self.seam_settle();
            while d.roll(3) == 0 && self.canvas.compact_idle(&self.gpu) {}
            trail.push(what);
            let now = self.seam_look();
            // Effects kept from before must be what they are when worked out again.
            self.canvas.layers.iter_mut().filter_map(|l| l.style.as_mut()).for_each(|s| s.free());
            self.canvas.full_dirty = true;
            if let Some(x) = now.differs(&self.seam_look()) {
                return Some(format!("after \"{what}\" the picture on screen is old: {x} ({trail:?})"));
            }
            let n = self.canvas.undo.len();
            if n == log.last().map_or(0, |l| l.0) {
                if let Some(x) = now.differs(&last) {
                    return Some(format!("\"{what}\" changed {x} without a step ({trail:?})"));
                }
            } else {
                log.push((n, now.clone(), what.to_string()));
            }
            last = now;
        }
        self.seam_replay(&log).map(|s| format!("{s} ({trail:?})"))
    }

    /// A document with everything fude knows in it.
    fn seam_everything(&mut self, dir: &Path) {
        self.page(240, 180);
        self.act(Action::LapseRecord);
        for k in KINDS {
            self.seam_layer(k, dir);
            self.canvas.apply_style(Some(glow()), "Layer style");
        }
        let file = self.canvas.layers.iter().position(|l| matches!(l.source.as_deref(), Some(crate::source::Source::File(_)))).unwrap_or(0);
        for i in [1, file, file + 1] {
            self.canvas.active = i;
            self.apply_selection(rect_poly([10.0, 10.0], [150.0, 120.0]), SelMode::Replace);
            self.act(Action::AddMask);
            self.act(Action::Deselect);
            self.act(Action::ToggleClip);
        }
        self.canvas.active = file;
        self.act(Action::GroupLayer);
        self.canvas.active = file + 1;
        self.act(Action::GroupLayer);
        self.canvas.active = 0;
        self.act(Action::NewLayer);
        self.tool = Tool::Brush;
        self.set_color([0.7, 0.1, 0.3]);
        self.drag(&[[30.0, 150.0], [120.0, 160.0], [200.0, 120.0]]);
        self.canvas.layers[1].opacity = 0.7;
        self.canvas.layers[1].blend = 3;
        self.act(Action::AddAssist(crate::assist::Kind::Ellipse));
        self.act(Action::Perspective(2));
        self.canvas.aids.guides = vec![(true, 31.0), (false, 90.5), (true, 200.0)];
        self.canvas.aids.sym_center = Some([77.25, 60.0]);
        self.canvas.wrap = true;
        self.set_profile(icc::builtin(2), Some((Intent::Relative, true)));
        self.test_frame();
    }

    /// As `seam_look`, without what a file does not keep.
    fn file_look(&mut self) -> Look {
        let mut l = self.seam_look();
        let groups: Vec<String> = self
            .canvas
            .layers
            .iter()
            .map(|l| {
                let p = l.props();
                format!("{:?} {} {:?}", (p.0, p.1, p.2, p.3, p.4, p.5, p.7), l.group, self.canvas.index_of(l.parent).filter(|_| l.parent != 0))
            })
            .collect();
        l.parts.retain(|p| p.0 != "selection" && !p.0.starts_with("place and settings"));
        l.parts.extend(groups.into_iter().map(|g| (g, 0)));
        l.parts.push((format!("guides {} {:?} {}", self.canvas.aids.persp, self.canvas.aids.vps, self.canvas.wrap), 0));
        l.parts.push((format!("time lapse {}", self.canvas.lapse_on()), 0));
        l
    }

    /// Where the painted rectangle of `seam_aids` lies: left, top, right, bottom.
    fn painted(&mut self) -> [f32; 4] {
        let i = self.canvas.active;
        let (w, mask) = (self.canvas.w as usize, self.canvas.alpha_mask(&self.gpu, i));
        let mut b = [f32::MAX, f32::MAX, 0.0, 0.0f32];
        for (k, _) in mask.iter().enumerate().filter(|(_, v)| **v > 127) {
            let (x, y) = ((k % w) as f32, (k / w) as f32);
            b = [b[0].min(x), b[1].min(y), b[2].max(x + 1.0), b[3].max(y + 1.0)];
        }
        b
    }

    /// What of the aids is not where the rectangle's sides and corners are: guides on all
    /// four sides, vanishing points on two corners, the centre of symmetry on a third.
    fn aids_off(&mut self) -> Option<String> {
        let b = self.painted();
        let a = &self.canvas.aids;
        let near = |x: f32, y: f32| (x - y).abs() < 0.6;
        let side = |vertical: bool| {
            let mut v: Vec<f32> = a.guides.iter().filter(|g| g.0 == vertical).map(|g| g.1).collect();
            v.sort_by(f32::total_cmp);
            v
        };
        let (x, y) = (side(true), side(false));
        let lines = x.len() == 2 && y.len() == 2 && near(x[0], b[0]) && near(x[1], b[2]) && near(y[0], b[1]) && near(y[1], b[3]);
        let corner = |p: [f32; 2]| (near(p[0], b[0]) || near(p[0], b[2])) && (near(p[1], b[1]) || near(p[1], b[3]));
        let c = a.sym_center.unwrap_or_default();
        // The centre lies across from the first point and beside the second.
        let [p, q, _] = a.vps;
        let across = !near(c[0], p[0]) && !near(c[1], p[1]) && near(c[0], q[0]) != near(c[1], q[1]);
        // The two points were side by side: a quarter turn puts one above the other.
        let horizon = a.upright() == near(p[0], q[0]);
        (!(lines && corner(p) && corner(q) && corner(c) && across && horizon)).then(|| format!("rectangle {b:?}, {a:?}"))
    }

    /// Guides, vanishing points and the centre of symmetry stay on the picture when it is
    /// cropped, resized, turned or mirrored, and come back with undo.
    fn seam_aids(&mut self, r: &mut String, check: Check) {
        self.page(200, 120);
        self.act(Action::NewLayer);
        self.fill_rect([40.0, 30.0], [130.0, 100.0], [0.1, 0.3, 0.6]);
        self.canvas.aids = crate::aids::Aids {
            guides: vec![(true, 40.0), (false, 30.0), (true, 130.0), (false, 100.0)],
            persp: 2,
            vps: [[40.0, 30.0], [130.0, 30.0], [0.0; 2]],
            sym_center: Some([130.0, 100.0]),
        };
        let mut bad: Vec<String> = self.aids_off().map(|b| format!("start: {b}")).into_iter().collect();
        let steps = [
            Action::ResizeCanvas { w: 260, h: 170, dx: 31, dy: 17 },
            Action::Reorient(1),
            Action::ResizeImage { w: 340, h: 520 },
            Action::Reorient(3),
            Action::Reorient(4),
            Action::ResizeCanvas { w: 480, h: 300, dx: -9, dy: -13 },
            Action::Reorient(5),
            Action::ResizeImage { w: 240, h: 300 },
            Action::Reorient(2),
            Action::Reorient(1),
        ];
        let first = self.canvas.undo.len();
        let mut log = vec![self.canvas.aids.clone()];
        for a in steps {
            self.act(a.clone());
            bad.extend(self.aids_off().map(|b| format!("{a:?}: {b}")));
            log.push(self.canvas.aids.clone());
        }
        // Crop to exactly the rectangle: the guides end up on the edges of the picture. Its
        // soft rim from the scaling is left out, so the layer's own outline will not do.
        self.act(Action::SelectLayerPixels);
        let rim = self.canvas.sel.as_ref().map(|s| s.bounds);
        let b = self.painted();
        self.apply_selection(rect_poly([b[0], b[1]], [b[2], b[3]]), SelMode::Replace);
        self.act(Action::CropToSelection);
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        bad.extend(self.aids_off().map(|b| format!("crop: {b}")));
        let edges = self.canvas.aids.guides.iter().all(|&(v, at)| at.abs() < 0.6 || (at - if v { w } else { h }).abs() < 0.6);
        check(r, bad.is_empty() && edges, &format!("seams: guides, vanishing points and the centre of symmetry stay on the picture when it is cropped, resized, turned and mirrored ({edges}, {w} x {h}, rectangle {b:?}, with its rim {rim:?}, {bad:?})"));

        // All the way back and forth, twice.
        let last = self.canvas.undo.len();
        let end = self.canvas.aids.clone();
        let mut bad = Vec::new();
        for _ in 0..2 {
            while self.canvas.undo.len() > first {
                self.act(Action::Undo);
                bad.extend(self.aids_off().map(|b| format!("undo to {}: {b}", self.canvas.undo.len())));
            }
            let back = self.canvas.aids == log[0];
            while self.canvas.undo.len() < last {
                self.act(Action::Redo);
                bad.extend(self.aids_off().map(|b| format!("redo to {}: {b}", self.canvas.undo.len())));
            }
            let near = self.canvas.aids.guides.iter().zip(&end.guides).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 0.02);
            if !back || !near {
                bad.push(format!("not the same: back {back}, forth {near}"));
            }
        }
        check(r, bad.is_empty(), &format!("seams: undo and redo take guides, vanishing points and the centre of symmetry along ({bad:?})"));

        // A guide set after the crop is not lost by its undo, it goes with the picture.
        self.page(200, 120);
        self.act(Action::ResizeCanvas { w: 100, h: 80, dx: -50, dy: -20 });
        self.canvas.aids.guides.push((true, 10.0));
        self.act(Action::Undo);
        let undone = self.canvas.aids.guides.clone();
        self.act(Action::Redo);
        let redone = self.canvas.aids.guides.clone();
        // One vanishing point: strokes keep to the turned horizon.
        self.act(Action::Perspective(1));
        let level = self.canvas.aids.upright();
        self.act(Action::Reorient(1));
        let turned = self.canvas.aids.upright();
        self.act(Action::Undo);
        let ok = undone == [(true, 60.0)] && redone == [(true, 10.0)] && !level && turned && !self.canvas.aids.upright();
        check(r, ok, &format!("seams: a guide set after a crop survives its undo, the horizon turns with the picture ({undone:?}, {redone:?}, {level}, {turned})"));
        self.act(Action::Perspective(0));
        self.canvas.aids = Default::default();
    }

    /// Steep perspectives whose horizon runs across the picture: every pixel has a value,
    /// also where the horizon hits one exactly.
    fn seam_horizon(&mut self, r: &mut String, check: Check) {
        let mut bad = Vec::new();
        for corner in [[330.0, 20.0], [331.0, 23.0], [300.0, 60.0], [260.0, 40.0], [345.0, 80.0], [290.0, 11.0]] {
            self.page(400, 300);
            self.act(Action::NewLayer);
            self.fill_rect([140.0, 110.0], [260.0, 190.0], [0.2, 0.6, 0.9]);
            self.act(Action::Transform);
            if self.wait_until(|a| a.canvas.xform.is_some()).is_none() {
                bad.push(format!("{corner:?}: no transform"));
                continue;
            }
            if let Some(x) = &mut self.canvas.xform {
                (x.sx, x.sy, x.rot) = (0.1, 0.1, 0.7);
                x.set_mode(crate::canvas::XMode::Perspective);
                x.points_mut()[1] = corner;
            }
            self.canvas.update_transform();
            self.test_frame();
            self.act(Action::TransformApply);
            self.settled();
            let (i, d) = (self.canvas.active, self.canvas.depth);
            let px = self.canvas.read_raw(&self.gpu, i);
            let none = px.chunks_exact(d.bytes()).filter(|p| !d.get(p).iter().all(|v| v.is_finite())).count();
            let some = px.chunks_exact(d.bytes()).any(|p| d.get(p)[3] > 0.5);
            if none > 0 || !some {
                bad.push(format!("{corner:?}: {none} pixels without a value, picture there {some}"));
            }
        }
        check(r, bad.is_empty(), &format!("seams: steep perspectives give every pixel a value ({bad:?})"));
    }

    /// Setting and moving guides, vanishing points and the centre of symmetry with the pen
    /// is something to save, touching them is not, and the file has them again.
    fn seam_aids_file(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.page(200, 120);
        let (file, plain) = (dir.join("aids.fude"), dir.join("no-aids.fude"));
        let (rulers, snap, tool) = (self.show_rulers, self.snap, self.tool);
        (self.show_rulers, self.snap) = (true, false);
        self.tool = Tool::Move;
        self.test_frame();
        self.save_to(plain.clone(), false);
        self.wait_saves(1);
        // As "Save as" does: only a save of the open file counts as saved.
        self.path = Some(file.clone());
        let mut bad = Vec::new();
        // On the ruler at the left: a press there pulls out a guide.
        let ppp = self.ppp();
        let ruler = {
            let c = self.canvas_rect.get();
            [(c.min.x + crate::app::RULER * 0.5) * ppp, c.center().y * ppp]
        };
        let on_ruler = |p: super::Pointer| super::Pointer { pos: ruler, ..p };
        for step in ["pull out", "touch", "move", "pull out and back", "point", "touch point", "centre", "clear"] {
            let before = self.canvas.aids.clone();
            let p = |a: &App, x: f32, y: f32| a.pen([x, y], 0.8);
            let way = match step {
                "pull out" => vec![on_ruler(p(self, 0.0, 0.0)), p(self, 60.0, 50.0), p(self, 80.0, 50.0)],
                "touch" => vec![p(self, 80.0, 50.0)],
                "move" => vec![p(self, 80.0, 50.0), p(self, 120.0, 60.0), p(self, 140.0, 60.0)],
                "pull out and back" => vec![on_ruler(p(self, 0.0, 0.0)), p(self, 60.0, 50.0), on_ruler(p(self, 0.0, 0.0))],
                "point" | "touch point" => {
                    if step == "point" {
                        self.act(Action::Perspective(1));
                        self.save_to(file.clone(), false);
                        self.wait_saves(1);
                    }
                    let [x, y] = self.canvas.aids.vps[0];
                    let mut way = vec![p(self, x, y)];
                    if step == "point" {
                        way.push(p(self, x + 25.0, y + 10.0));
                    }
                    way
                }
                "centre" => {
                    self.act(Action::SymCenter);
                    vec![p(self, 33.0, 44.0)]
                }
                _ => {
                    self.act(Action::ClearGuides);
                    Vec::new()
                }
            };
            if let (Some(&a), Some(&b)) = (way.first(), way.last()) {
                self.pointer_down(a);
                way[1..].iter().for_each(|&p| self.pointer_move(p));
                self.pointer_up(b);
                self.test_frame();
            }
            let changes = !matches!(step, "touch" | "pull out and back" | "touch point");
            if self.is_dirty() != changes || (before != self.canvas.aids) != changes {
                bad.push(format!("{step}: to save {}, {:?}", self.is_dirty(), self.canvas.aids));
            }
            let want = self.canvas.aids.clone();
            self.save_to(file.clone(), false);
            self.wait_saves(1);
            if self.is_dirty() {
                bad.push(format!("{step}: still to save"));
            }
            // A picture with other guides first, so nothing is left over from it.
            self.page(100, 80);
            self.canvas.aids.guides.push((false, 5.0));
            self.canvas.aids.sym_center = Some([1.0, 2.0]);
            self.open_path(file.clone());
            self.fit_view();
            self.test_frame();
            if self.canvas.aids != want || self.is_dirty() {
                bad.push(format!("{step}: opened {:?}, to save {}", self.canvas.aids, self.is_dirty()));
            }
        }
        // A file without any, as older versions wrote it.
        self.canvas.aids.guides.push((false, 5.0));
        self.open_path(plain);
        if self.canvas.aids != Default::default() {
            bad.push(format!("a file without guides has {:?}", self.canvas.aids));
        }
        check(r, bad.is_empty(), &format!("seams: guides, vanishing points and the centre of symmetry are saved, a change asks to be saved ({bad:?})"));
        (self.show_rulers, self.snap, self.tool) = (rulers, snap, tool);
        self.page(200, 120);
    }

    fn seam_files(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.seam_everything(dir);
        let want = self.file_look();
        let kinds = self.canvas.layers.len();
        let file = dir.join("everything.fude");
        // Idle layers are kept small; the file must not notice.
        while self.canvas.compact_idle(&self.gpu) {}
        let mut bad = Vec::new();
        for round in ["first", "second"] {
            self.save_to(file.clone(), false);
            self.wait_saves(1);
            self.page(64, 64);
            self.open_path(file.clone());
            self.test_frame();
            if let Some(d) = want.differs(&self.file_look()) {
                bad.push(format!("{round} time: {d} ({})", self.status));
            }
        }
        check(r, bad.is_empty() && self.canvas.animated(), &format!("seams: a file with {kinds} layers of every kind, styles, masks, groups, frames, guides, profile and recording opens as it was, twice ({bad:?})"));

        // What belongs to one document does not show up in the next.
        self.canvas.aids.guides = vec![(true, 20.0)];
        self.canvas.aids.sym_center = Some([10.0, 10.0]);
        self.page(200, 100);
        check(
            r,
            self.canvas.aids.persp == 0 && self.canvas.aids.guides.is_empty() && self.canvas.aids.sym_center.is_none() && self.canvas.assists.is_empty(),
            &format!("seams: a new picture starts without the guides of the last one (perspective {}, guides {}, centre {:?})", self.canvas.aids.persp, self.canvas.aids.guides.len(), self.canvas.aids.sym_center),
        );
    }

    /// Graphics memory really handed out.
    fn gpu_bytes(&mut self) -> u64 {
        for _ in 0..3 {
            self.test_frame();
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
        self.gpu.device.generate_allocator_report().map_or(0, |r| r.total_allocated_bytes)
    }

    fn seam_memory(&mut self, dir: &Path, r: &mut String, check: Check) {
        let mut left = Vec::new();
        let mut full = 0;
        for _ in 0..4 {
            self.seam_everything(dir);
            self.act(Action::Reorient(1));
            full = self.gpu_bytes();
            self.go_home();
            let b = self.gpu_bytes();
            let c = &self.canvas;
            let kept = c.undo.len() + c.redo.len() + self.thumbs.len().saturating_sub(c.layers.len()) + c.style_tmp.is_some() as usize + c.lapse.is_some() as usize + c.anim.is_some() as usize;
            left.push((b >> 10, kept, crate::ui::private_bytes() >> 20));
        }
        let ok = left.iter().all(|l| l.1 == 0) && left[3].0 <= left[1].0 + 64 && self.files.is_none();
        check(r, ok, &format!("seams: closing a document gives its memory back ({} KB open; after closing KB on the card, things kept, MB private: {left:?})", full >> 10));

        // Deleted animated layers count towards the history limit with their drawings. The
        // newest step always stays, so the limit has room for one in every depth.
        self.page(400, 300);
        let limit = (self.canvas.depth.bits() as u64 / 8) << 22;
        self.canvas.undo_budget = limit;
        let mut most = 0;
        for k in 0..12u32 {
            self.act(Action::NewLayer);
            for f in 0..4u32 {
                if f > 0 {
                    self.cmd(Cmd::New);
                }
                let mut d = Dice(k * 10 + f + 1);
                let px: Vec<u8> = (0..400 * 300).flat_map(|_| [d.roll(256) as u8, d.roll(256) as u8, d.roll(256) as u8, 255]).collect();
                let i = self.canvas.active;
                let px = crate::depth::Depth::U8.converted(px, self.canvas.depth);
                self.canvas.upload_layer(&self.gpu, i, &px);
            }
            self.act(Action::DeleteLayer);
            let held: u64 = self
                .canvas
                .undo
                .iter()
                .flat_map(|e| e.ops.iter())
                .map(|o| match o {
                    Op::Insert { layer, .. } => layer.tex.bytes() + layer.track.as_ref().map_or(0, |t| t.keys.iter().map(|k| k.cel.bytes()).sum::<u64>()),
                    _ => 0,
                })
                .sum();
            most = most.max(held);
        }
        check(r, most > 0 && most <= limit, &format!("seams: deleted animated layers stay within the history limit of {} MB ({} KB)", limit >> 20, most >> 10));
        self.canvas.undo_budget = self.undo_mb as u64 * 1024 * 1024;
    }
}
