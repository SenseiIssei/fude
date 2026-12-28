//! Self test of text layers: typing on the canvas, frames, vertical text, text on a path,
//! balloons.

use std::path::Path as File;

use winit::keyboard::{ModifiersState, NamedKey};

use super::styles::biggest_diff;
use crate::app::{Action, App, ShapeKind, Tool};
use crate::pathui::Cmd;
use crate::source::Source;
use crate::text::Text;
use crate::vector::Vector;

/// Box around everything darker or lighter than white paper: left, top, right, bottom.
pub(super) fn ink(px: &[u8], w: usize, hit: impl Fn(&[u8]) -> bool) -> Option<[usize; 4]> {
    let mut b: Option<[usize; 4]> = None;
    for (i, p) in px.chunks_exact(4).enumerate().filter(|(_, p)| hit(p)) {
        let _ = p;
        let (x, y) = (i % w, i / w);
        let c = b.get_or_insert([x, y, x, y]);
        *c = [c[0].min(x), c[1].min(y), c[2].max(x), c[3].max(y)];
    }
    b
}

pub(super) fn painted(p: &[u8]) -> bool {
    p[..3].iter().any(|v| *v < 128)
}

impl App {
    fn text_layer(&self) -> Text {
        match self.canvas.active_source() {
            Some(Source::Text(t)) => t.clone(),
            _ => Text::default(),
        }
    }

    fn written(&self) -> (String, usize, usize) {
        self.text.state().map_or_else(Default::default, |(t, a, b)| (t.text.clone(), a, b))
    }

    pub(super) fn text_layers(&mut self, dir: &File, r: &mut String, check: &mut dyn FnMut(&mut String, bool, &str)) {
        const W: usize = 600;
        self.new_document(W as u32, 400, Some([1.0; 3]));
        self.test_frame();
        self.snap = false;
        self.set_color([0.0; 3]);
        self.tool = Tool::Text;
        self.text.look.size = 60.0;
        (self.text.look.font, self.text.look.face) = ("Arial".into(), "Regular".into());
        let paper = self.seen();
        let layers = self.canvas.layers.len();
        let steps = self.canvas.undo.len();

        // ---------- typing ----------
        self.path_drag(&[[60.0, 100.0]]);
        let empty = self.canvas.layers.len() == layers && self.text.on();
        self.type_text("Helo");
        self.type_key(NamedKey::ArrowLeft);
        self.type_text("l");
        self.type_key(NamedKey::End);
        self.type_key(NamedKey::Enter);
        self.type_text("World");
        self.test_frame();
        let first = self.written();
        let live = ink(&self.seen(), W, painted).unwrap_or_default();
        // Shortcuts are letters while writing, and Ctrl+Z is a step inside the text.
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.written().0;
        self.actions.push(Action::Redo);
        self.test_frame();
        let again = self.written().0;
        self.type_key(NamedKey::Escape);
        self.test_frame();
        let t = self.text_layer();
        let one = self.canvas.undo.len() == steps + 1 && self.canvas.layers.len() == layers + 1 && self.canvas.layers[self.canvas.active].name == "Hello";
        let look = self.seen();
        let same = ink(&look, W, painted).unwrap_or_default() == live;
        self.actions.push(Action::Undo);
        self.test_frame();
        let gone = biggest_diff(&paper, &self.seen());
        self.actions.push(Action::Redo);
        self.test_frame();
        let redone = biggest_diff(&look, &self.seen());
        let ok = empty && first == ("Hello\nWorld".into(), 11, 11) && back != again && again == "Hello\nWorld" && t.text == again && one && same && gone == 0 && redone == 0;
        check(r, ok, &format!("typing on the canvas makes one text layer and one undo step ({empty}, {first:?}, {back:?}, {again:?}, {one}, {same}, {gone}, {redone})"));
        // Two lines from (60, 100) on, 60 px high letters.
        let ok = (55..75).contains(&live[0]) && (45..65).contains(&live[1]) && (180..260).contains(&live[2]) && (160..180).contains(&live[3]);
        check(r, ok, &format!("the letters stand where the click was, the second line below ({live:?})"));

        // ---------- selection, colour and style of a part ----------
        self.path_drag(&[[70.0, 85.0]]);
        let on = self.text.on();
        self.type_key(NamedKey::Home);
        self.mods = ModifiersState::SHIFT;
        for _ in 0..2 {
            self.type_key(NamedKey::ArrowRight);
        }
        self.mods = ModifiersState::empty();
        let marked = self.written();
        self.set_color([1.0, 0.0, 0.0]);
        self.test_frame();
        self.text_bold(true);
        self.text_look(&|l| l.size = 80.0);
        self.test_frame();
        let _ = self.shot(&dir.join("text-edit.png"));
        self.type_key(NamedKey::Escape);
        self.test_frame();
        let t = self.text_layer();
        let px = self.seen();
        let red = ink(&px, W, |p| p[0] > 200 && p[1] < 60).unwrap_or_default();
        let black = ink(&px, W, |p| p[0] < 60).unwrap_or_default();
        let ok = on && marked == ("Hello\nWorld".into(), 2, 0) && t.runs.len() == 2 && t.runs[0].len == 2 && &*t.runs[0].look.face == "Bold" && t.runs[0].look.size == 80.0 && t.runs[1].look.size == 60.0;
        check(r, ok && red[2] < 175 && black[0] < 80 && black[3] > 160, &format!("a click goes on writing; colour, size and style of two selected letters ({on}, {marked:?}, {:?}, red {red:?})", t.runs.iter().map(|r| r.len).collect::<Vec<_>>()));
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = biggest_diff(&look, &self.seen());
        check(r, undone == 0 && self.text_layer().runs.len() == 1, &format!("the whole edit is one undo step ({undone})"));

        // ---------- input method ----------
        self.set_color([0.0; 3]);
        self.path_drag(&[[60.0, 300.0]]);
        self.text_ime(Some(("にほ", Some((6, 6)))), None);
        self.test_frame();
        let composing = (self.written(), ink(&self.seen()[W * 4 * 240..], W, painted).is_some());
        self.text_ime(Some(("", None)), None);
        self.text_ime(None, Some("日本語"));
        self.text_ime(Some(("か", Some((3, 3)))), None);
        self.text_ime(Some(("", None)), None);
        let out = self.written();
        self.type_key(NamedKey::Backspace);
        self.type_key(NamedKey::Escape);
        self.test_frame();
        let t = self.text_layer().text;
        let ok = composing == (("にほ".into(), 6, 6), true) && out == ("日本語".into(), 9, 9) && t == "日本" && self.canvas.layers[self.canvas.active].name == "Text";
        check(r, ok, &format!("Japanese through the input method: composed text shows in place, only what is chosen stays ({composing:?}, {out:?}, {t:?})"));

        // ---------- frame ----------
        self.new_document(W as u32, 400, Some([1.0; 3]));
        self.test_frame();
        self.tool = Tool::Text;
        self.text.look.size = 30.0;
        self.path_drag(&[[100.0, 50.0], [200.0, 150.0], [300.0, 350.0]]);
        self.type_text("Several words that need more than one line in this box");
        self.test_frame();
        let lines = self.text.laid().map_or(0, |l| l.lines.len());
        let b = ink(&self.seen(), W, painted).unwrap_or_default();
        // Pull the right side: fewer lines.
        self.path_drag(&[[300.0, 200.0], [400.0, 200.0], [500.0, 200.0]]);
        let wider = (self.text.laid().map_or(0, |l| l.lines.len()), self.text.state().and_then(|s| s.0.frame));
        let c = ink(&self.seen(), W, painted).unwrap_or_default();
        self.text_base(&|t| t.align = 2);
        self.test_frame();
        let right = ink(&self.seen(), W, painted).unwrap_or_default();
        self.text_base(&|t| t.align = 3);
        self.test_frame();
        let full = ink(&self.seen(), W, painted).unwrap_or_default();
        let _ = self.shot(&dir.join("text-frame.png"));
        let ok = lines >= 4 && b[0] >= 99 && b[2] <= 301 && wider.0 < lines && wider.1 == Some([400.0, 300.0]) && c[2] > 301 && c[2] <= 501;
        check(r, ok && right[2].abs_diff(499) < 5 && full[0] < 105 && full[2].abs_diff(499) < 5, &format!("a frame breaks the lines, its side can be pulled, right and justified ({lines} lines {b:?}, then {wider:?} {c:?}, {right:?}, {full:?})"));
        self.text_base(&|t| (t.align, t.leading) = (0, 2.0));
        self.test_frame();
        let far = ink(&self.seen(), W, painted).unwrap_or_default();
        self.text_base(&|t| t.leading = 1.0);
        self.type_key(NamedKey::Home);
        self.mods = ModifiersState::CONTROL;
        self.type_text("a");
        self.mods = ModifiersState::empty();
        let all = self.written();
        self.text_look(&|l| l.track = 600.0);
        self.test_frame();
        let spaced = self.text.laid().map_or(0, |l| l.lines.len());
        check(r, far[3] > c[3] + 20 && all.1.abs_diff(all.2) == all.0.len() && spaced > wider.0, &format!("line spacing and letter spacing ({} against {}, {all:?}, {spaced} lines)", far[3], c[3]));
        self.type_key(NamedKey::Escape);
        self.test_frame();

        // ---------- how long a letter takes ----------
        self.new_document(2400, 1500, Some([1.0; 3]));
        self.test_frame();
        self.text.look.track = 0.0;
        self.path_drag(&[[100.0, 100.0], [1000.0, 700.0], [2300.0, 1400.0]]);
        self.type_text(&"Some more words to fill the page. ".repeat(20));
        self.test_frame();
        let mut ms: Vec<f32> = (0..20)
            .map(|_| {
                let t = std::time::Instant::now();
                self.type_text("a");
                self.tend_text();
                t.elapsed().as_secs_f32() * 1000.0
            })
            .collect();
        ms.sort_by(f32::total_cmp);
        check(r, ms[10] < 40.0, &format!("a letter typed into a text of 700 is on the layer after {:.1} ms (middle of 20)", ms[10]));
        self.type_key(NamedKey::Escape);
        self.test_frame();

        // ---------- upright Japanese, outline ----------
        self.new_document(W as u32, 400, Some([1.0; 3]));
        self.test_frame();
        self.text_base(&|t| t.vertical = true);
        self.text.look.track = 0.0;
        self.path_drag(&[[400.0, 40.0]]);
        self.type_text("縦書き、");
        self.type_key(NamedKey::Enter);
        self.type_text("二行ー");
        self.type_key(NamedKey::Escape);
        self.test_frame();
        let b = ink(&self.seen(), W, painted).unwrap_or_default();
        let _ = self.shot(&dir.join("text-vertical.png"));
        let ok = b[3] - b[1] > 80 && b[0] < 385 && b[2] < 420 && b[1] >= 38;
        check(r, ok, &format!("Japanese in columns from right to left ({b:?})"));
        self.text_base(&|t| t.vertical = false);
        self.test_frame();
        let flat = ink(&self.seen(), W, painted).unwrap_or_default();
        self.text_base(&|t| (t.edge, t.edge_color) = (5.0, [1.0, 0.0, 0.0]));
        self.test_frame();
        self.tend_text();
        self.test_frame();
        let edge = ink(&self.seen(), W, |p| p[1] < 128).unwrap_or_default();
        self.text.base.edge = 0.0;
        self.tool = Tool::Brush;
        self.test_frame();
        self.tool = Tool::Text;
        let ok = flat[2] - flat[0] > flat[3] - flat[1] && edge[0] + 3 <= flat[0] && flat[2] + 3 <= edge[2];
        check(r, ok && !self.text.on(), &format!("the settings change a finished text: back to lines, with an outline ({flat:?}, {edge:?})"));

        // ---------- saving, copies, transforms ----------
        let kept = self.canvas.active_source().cloned();
        let look = self.seen();
        let path = dir.join("text.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
        self.open_path(path);
        self.test_frame();
        let d = biggest_diff(&look, &self.seen());
        check(r, saved && kept.is_some() && self.canvas.active_source().cloned() == kept && d == 0, &format!("text stays text in the .fude file ({d}/255)"));
        self.new_document(W as u32, 400, Some([1.0; 3]));
        self.test_frame();
        self.tool = Tool::Text;
        self.path_drag(&[[200.0, 200.0]]);
        self.type_text("Big");
        self.type_key(NamedKey::Escape);
        self.test_frame();
        let small = ink(&self.seen(), W, painted).unwrap_or_default();
        self.actions.push(Action::Transform);
        self.test_frame();
        if let Some(x) = &mut self.canvas.xform {
            (x.sx, x.sy) = (3.0, 3.0);
        }
        self.canvas.update_transform();
        self.test_frame();
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let (t, big) = (self.text_layer(), self.seen());
        let b = ink(&big, W, painted).unwrap_or_default();
        // As sharp as if it had been written that large.
        let soft = big.chunks_exact(4).filter(|p| (40..215).contains(&p[0])).count();
        let ok = t.text == "Big" && (t.runs[0].look.size - 90.0).abs() < 0.1 && (b[2] - b[0]).abs_diff((small[2] - small[0]) * 3) < 8;
        check(r, ok && soft < 1400, &format!("a transformed text stays text and sharp (size {}, {small:?} to {b:?}, {soft} soft px)", t.runs[0].look.size));

        // ---------- shapes, pixels ----------
        self.actions.push(Action::Path(Cmd::ToShapes));
        self.test_frame();
        let shape = self.canvas.active_vector().is_some();
        let d = biggest_diff(&big, &self.seen());
        self.actions.push(Action::Undo);
        self.test_frame();
        let text = !self.text_layer().text.is_empty();
        self.actions.push(Action::RasterizeLayer);
        self.test_frame();
        let plain = self.canvas.active_source().is_none() && biggest_diff(&big, &self.seen()) == 0;
        check(r, shape && d <= 1 && text && plain, &format!("text becomes shapes ({d}/255 apart) or pixels, and undo makes it text again"));

        // ---------- on a path ----------
        self.new_document(W as u32, 400, Some([1.0; 3]));
        self.test_frame();
        self.tool = Tool::Shape;
        self.shape = ShapeKind::Ellipse;
        self.vector.shapes = true;
        self.vector.look = Vector { fill_on: false, line_on: true, width: 1.0, ..Default::default() };
        self.path_drag(&[[150.0, 50.0], [300.0, 200.0], [450.0, 350.0]]);
        self.tool = Tool::Text;
        self.text.look.size = 40.0;
        // The leftmost point of the circle.
        self.path_drag(&[[150.0, 200.0]]);
        let on = self.text.state().is_some_and(|s| s.0.track.is_some());
        self.type_text("around the circle");
        self.type_key(NamedKey::Escape);
        self.test_frame();
        let base = self.canvas.active;
        self.canvas.layers[base - 1].visible = false;
        self.canvas.mark_all_dirty();
        let _ = self.shot(&dir.join("text-path.png"));
        let px = self.seen();
        let far: Vec<f32> = px.chunks_exact(4).enumerate().filter(|(_, p)| painted(p)).map(|(i, _)| ((i % W) as f32 - 300.0).hypot((i / W) as f32 - 200.0)).collect();
        let (lo, hi) = far.iter().fold((f32::MAX, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
        check(r, on && far.len() > 500 && lo > 135.0 && hi < 195.0, &format!("text runs along a circle of 150 px (ink from {lo:.0} to {hi:.0})"));

        // ---------- balloon ----------
        self.new_document(W as u32, 400, Some([0.5; 3]));
        self.test_frame();
        self.text.look.size = 24.0;
        let white = |p: &[u8]| p[0] > 240;
        let mut sizes = Vec::new();
        for kind in 0..crate::balloon::KINDS.len() as u8 {
            self.path_drag(&[[300.0, 200.0]]);
            self.text_balloon(kind);
            self.type_text("Hi");
            self.test_frame();
            let a = ink(&self.seen(), W, white).unwrap_or_default();
            self.type_text(" there, how are you?");
            self.test_frame();
            let b = ink(&self.seen(), W, white).unwrap_or_default();
            self.text_tail();
            // The window with all settings, once faded in.
            self.text.more = kind == 0;
            for _ in 0..12 {
                self.test_frame();
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            self.test_frame();
            let c = ink(&self.seen(), W, white).unwrap_or_default();
            let _ = self.shot(&dir.join(format!("balloon{kind}.png")));
            self.text.more = false;
            self.type_key(NamedKey::Escape);
            self.test_frame();
            self.actions.push(Action::Undo);
            self.test_frame();
            sizes.push((a[2] - a[0], b[2] - b[0], b[3], c[3]));
        }
        let ok = sizes.iter().all(|s| s.0 > 20 && s.1 > s.0 + 100 && s.3 > s.2 + 20);
        check(r, ok, &format!("every balloon grows with its text and gets a tail (width before, after, bottom without and with tail: {sizes:?})"));
        self.set_color([0.0; 3]);
    }
}
