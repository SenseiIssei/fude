//! The text tool: writing on the canvas itself, with a caret, a selection and the input
//! method for Japanese, and the settings of a text in the options bar.

use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use egui::{Color32, CornerRadius, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, vec2};
use unicode_segmentation::UnicodeSegmentation;
use winit::keyboard::{Key, NamedKey};

use crate::app::{App, Dialog, Drag, Tool};
use crate::balloon::{self, Balloon, Tail};
use crate::canvas::Op;
use crate::fonts::{self, Open};
use crate::gpu::Tex;
use crate::source::Source;
use crate::text::{Laid, Look, Text, Track, above};
use crate::theme::{self, Tip, th};

type P = [f32; 2];

/// A text being changed. All of it is one history step.
struct Edit {
    /// Its layer; a new text gets one with the first letter.
    id: Option<u64>,
    new: bool,
    /// The layer's source and pixels from before.
    source: Option<Box<Source>>,
    tex: Option<(Tex, [i32; 2])>,
    t: Text,
    fonts: Open,
    laid: Laid,
    /// The caret, and where the selection began.
    at: usize,
    from: usize,
    /// The caret is at the end of a line, not at the start of the next one.
    early: bool,
    /// Where on the line up and down aim at.
    aim: Option<P>,
    /// A look picked with nothing selected: for what is typed next.
    next: Option<Look>,
    /// What the input method is composing.
    composing: Range<usize>,
    /// Steps back and forward within the writing: text, caret, selection.
    undo: Vec<(Text, usize, usize)>,
    redo: Vec<(Text, usize, usize)>,
    /// The last change was typing: the next letter belongs to the same step.
    typing: bool,
    due: bool,
    /// Only the settings changed: no caret, ends once the mouse lets go.
    quiet: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
    /// Selecting from where the press was.
    Mark,
    /// Selecting whole words.
    Words(usize, usize),
    Move,
    /// A side or corner of the frame.
    Frame(i8, i8),
    /// The tip or the bend of a balloon's tail.
    Tip(usize),
    Bend(usize),
    /// Where the text starts on its path.
    Slide,
}

/// A drag with the text tool.
pub struct TextDrag {
    kind: Option<Grip>,
    start: P,
    end: P,
    /// The text when the drag began.
    from: Option<Text>,
}

pub struct TextTool {
    /// How the next text looks. Its colour is the foreground colour.
    pub look: Look,
    /// The rest of the settings for the next text; its words are not used.
    pub base: Text,
    edit: Option<Edit>,
    /// Time and place of the last press, for double clicks, and how many there were.
    last: Option<(Instant, P, u32)>,
    /// The font list: what is searched for, and small pictures of the fonts on show.
    find: String,
    faces: Vec<(usize, Option<egui::TextureHandle>)>,
    /// The panel with everything that does not fit the bar.
    pub(crate) more: bool,
}

/// Pictures kept of the font list.
const FACES: usize = 48;
/// Steps kept while writing.
const STEPS: usize = 100;

impl TextTool {
    pub fn load(s: &crate::settings::Settings) -> Self {
        let name = |k: &str, or: &str| -> Arc<str> { Some(s.text(k)).filter(|t| !t.is_empty()).unwrap_or(or).into() };
        let look = Look { font: name("text_family", fonts::DEFAULT), face: name("text_face", "Regular"), size: s.f32("text_size", 48.0).clamp(1.0, 2000.0), ..Default::default() };
        Self { look, base: Text::default(), edit: None, last: None, find: String::new(), faces: Vec::new(), more: false }
    }

    pub fn save(&self, s: &mut crate::settings::Settings) {
        s.set("text_family", &self.look.font);
        s.set("text_face", &self.look.face);
        s.set("text_size", self.look.size);
    }

    /// Another document: what is being written belongs to the old one.
    pub fn forget(&mut self) {
        self.edit = None;
    }

    /// Something is being written.
    pub fn on(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| !e.quiet)
    }

    /// The text being written, caret and start of the selection (for the self test).
    pub fn state(&self) -> Option<(&Text, usize, usize)> {
        self.edit.as_ref().map(|e| (&e.t, e.at, e.from))
    }

    pub fn laid(&self) -> Option<&Laid> {
        self.edit.as_ref().map(|e| &e.laid)
    }
}

/// What the layer of a text is called.
pub fn layer_name(t: &str) -> String {
    let line = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    // The interface has no letters for Chinese and Japanese names, and loads none for them.
    if line.is_empty() || crate::ui::wants_cjk(line) {
        return "Text".into();
    }
    let short: String = line.chars().take(24).collect();
    if short.len() < line.len() { format!("{}...", short.trim_end()) } else { short }
}

impl Edit {
    fn range(&self) -> Range<usize> {
        self.at.min(self.from)..self.at.max(self.from)
    }

    fn lay(&mut self) {
        self.laid = self.t.lay(&mut self.fonts);
        self.due = true;
    }

    /// Remembers the text for a step back, once for a word being typed.
    fn step(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push((self.t.clone(), self.at, self.from));
            if self.undo.len() > STEPS {
                self.undo.remove(0);
            }
        }
        self.typing = typing;
        self.redo.clear();
    }

    fn put_caret(&mut self, at: usize, keep: bool) {
        self.at = at;
        if !keep {
            self.from = at;
        }
        (self.early, self.aim, self.next, self.typing) = (false, None, None, false);
    }

    /// What typed text looks like.
    fn look(&self) -> Look {
        let r = self.range();
        self.next.clone().unwrap_or_else(|| {
            let mut l = if r.is_empty() { self.t.look_at(self.at) } else { self.t.look_at(r.start + 1) }.clone();
            l.gap = 0.0;
            l
        })
    }

    /// Puts `s` in place of what is selected.
    fn write(&mut self, s: &str) {
        let (r, look) = (self.range(), self.look());
        self.t.delete(r.clone());
        self.t.insert(r.start, s, &look);
        let typing = self.typing;
        self.put_caret(r.start + s.len(), false);
        self.typing = typing;
        self.lay();
    }

    fn back(&mut self, at: usize) -> usize {
        self.t.text[..at].grapheme_indices(true).next_back().map_or(0, |g| g.0)
    }

    fn on(&mut self, at: usize) -> usize {
        self.t.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }

    /// The start of the word before, or the end of the one after.
    fn word(&self, at: usize, on: bool) -> usize {
        let words = || self.t.text.split_word_bound_indices().filter(|w| !w.1.trim().is_empty());
        if on {
            words().map(|w| w.0 + w.1.len()).find(|&e| e > at).unwrap_or(self.t.text.len())
        } else {
            words().map(|w| w.0).take_while(|&s| s < at).last().unwrap_or(0)
        }
    }

    /// The word around a place.
    fn word_at(&self, at: usize) -> (usize, usize) {
        self.t.text.split_word_bound_indices().map(|(i, w)| (i, i + w.len())).find(|w| at < w.1).unwrap_or((self.t.text.len(), self.t.text.len()))
    }

    /// The caret one line on or back.
    fn line_step(&mut self, on: bool, keep: bool) {
        let Some((p, _, k)) = self.laid.caret(self.at, self.early) else { return };
        let aim = *self.aim.get_or_insert(p);
        let to = if on { k + 1 } else { k.wrapping_sub(1) };
        let (at, early) = match self.laid.on_line(to, aim) {
            Some(q) => q,
            None => (if on { self.t.text.len() } else { 0 }, false),
        };
        let aim = self.aim;
        self.put_caret(at, keep);
        (self.aim, self.early) = (aim, early);
    }

    /// Drops what the input method shows so far.
    fn uncompose(&mut self) {
        let r = std::mem::take(&mut self.composing);
        if !r.is_empty() {
            self.t.delete(r.clone());
            self.put_caret(r.start, false);
        }
    }
}

impl App {
    // ---------- beginning and ending ----------

    fn text_edit(&mut self, id: Option<u64>, t: Text, quiet: bool) {
        let mut e = Edit {
            id,
            new: id.is_none(),
            source: None,
            tex: None,
            t,
            fonts: Open::default(),
            laid: Laid::default(),
            at: 0,
            from: 0,
            early: false,
            aim: None,
            next: None,
            composing: 0..0,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            due: false,
            quiet,
        };
        e.laid = e.t.lay(&mut e.fonts);
        if let Some(i) = id.and_then(|id| self.canvas.index_of(id)) {
            self.canvas.active = i;
            e.source = self.canvas.layers[i].source.clone();
        }
        if let Some(f) = e.laid.missing.clone().filter(|_| !quiet) {
            self.say(format!("The font {f} is not installed. Another one stands in for it"));
        }
        self.text.edit = Some(e);
        self.window.request_redraw();
    }

    /// A new text with the settings of the bar, `at` a document point.
    fn text_new(&self, at: P) -> Text {
        let mut t = Text { m: [1.0, 0.0, 0.0, 1.0, at[0], at[1]], ..self.text.base.clone() };
        t.text.clear();
        t.runs = vec![crate::text::Run { len: 0, look: Look { color: self.color, gap: 0.0, ..self.text.look.clone() } }];
        (t.frame, t.track) = (None, None);
        t
    }

    /// Starts writing at a point, as a click does.
    pub(crate) fn text_begin(&mut self, at: P) {
        let t = self.text_new(at);
        self.text_edit(None, t, false);
    }

    /// Draws a changed text, at most once per frame. Ends the writing when its layer is
    /// not the active one any more.
    pub(crate) fn tend_text(&mut self) {
        let Some(e) = &self.text.edit else { return };
        let active = self.canvas.layers.get(self.canvas.active).map(|l| l.id);
        if (self.tool != Tool::Text && !e.quiet) || e.id.is_some_and(|id| Some(id) != active) {
            self.text_done();
            return;
        }
        self.draw_text();
    }

    fn draw_text(&mut self) {
        let Some(e) = &mut self.text.edit else { return };
        if !std::mem::take(&mut e.due) {
            return;
        }
        let blank = e.t.text.trim().is_empty() && e.t.balloon.is_none();
        if e.id.is_none() && blank {
            return;
        }
        let i = match e.id {
            Some(id) => match self.canvas.index_of(id) {
                Some(i) => i,
                None => return,
            },
            None => {
                let id = self.canvas.add_temp_layer(&self.gpu, "Text");
                e.id = Some(id);
                self.canvas.active
            }
        };
        let px = crate::vector::render_all(&e.t.shapes(&mut e.fonts, &e.laid), self.canvas.full());
        let tex = self.canvas.drawn_tex(&self.gpu, px);
        let old = self.canvas.swap_pixels(&self.gpu, i, tex);
        if !e.new && e.tex.is_none() {
            e.tex = Some(old);
        }
        // Whoever saves now gets what is on show.
        self.canvas.layers[i].source = Some(Box::new(Source::Text(e.t.clone())));
        self.window.request_redraw();
    }

    /// Ends the writing: one history step, or none when nothing changed.
    pub(crate) fn text_done(&mut self) {
        let Some(e) = &mut self.text.edit else { return };
        e.uncompose();
        e.due |= e.new;
        self.draw_text();
        let Some(mut e) = self.text.edit.take() else { return };
        self.window.request_redraw();
        let Some((id, i)) = e.id.and_then(|id| Some((id, self.canvas.index_of(id)?))) else { return };
        let name = layer_name(&e.t.text);
        if e.new {
            if e.t.text.trim().is_empty() && e.t.balloon.is_none() {
                self.canvas.drop_temp_layer(id);
                return;
            }
            self.canvas.layers[i].name = name;
            self.canvas.push_history("Text", vec![Op::Remove { id }]);
            if self.persist {
                self.save_settings();
            }
            return;
        }
        if self.canvas.layers[i].source == e.source {
            if let Some(t) = e.tex.take() {
                self.canvas.swap_pixels(&self.gpu, i, t);
            }
            return;
        }
        let mut ops = Vec::new();
        // The layer keeps the name of its text, until somebody names it.
        if let Some(Source::Text(old)) = e.source.as_deref() {
            if layer_name(&old.text) == self.canvas.layers[i].name && name != self.canvas.layers[i].name {
                ops.push(Op::Props { id, props: self.canvas.layers[i].props() });
                self.canvas.layers[i].name = name;
            }
        }
        ops.push(Op::Source { id, source: e.source, tex: e.tex });
        self.canvas.push_history(if e.quiet { "Text settings" } else { "Edit text" }, ops);
    }

    /// Says why a text layer cannot be changed right now, when a lock or keyframes are in
    /// the way.
    fn text_held(&mut self, id: u64) -> bool {
        let Some(i) = self.canvas.index_of(id) else { return false };
        let why = if self.canvas.locked(i, crate::canvas::lock::PIXELS) {
            crate::canvas::LOCKED_PIXELS
        } else if self.canvas.any_moved(&[i]) {
            crate::posed::MOVED
        } else {
            return false;
        };
        self.say(why);
        true
    }

    /// Changes the text being written, or the whole text of the active layer. `f` gets the
    /// part that is meant.
    fn text_change(&mut self, f: impl FnOnce(&mut Text, Range<usize>)) {
        if self.text.edit.is_none() {
            let Some(Source::Text(t)) = self.canvas.active_source() else { return };
            let (t, id) = (t.clone(), self.canvas.layers[self.canvas.active].id);
            if self.text_held(id) {
                return;
            }
            self.text_edit(Some(id), t, true);
        }
        let Some(e) = &mut self.text.edit else { return };
        e.uncompose();
        let r = if e.quiet { 0..e.t.text.len() } else { e.range() };
        if !e.quiet {
            // A slider being dragged is one step.
            e.step(true);
        }
        f(&mut e.t, r);
        e.lay();
        self.window.request_redraw();
    }

    /// Changes how the selected part looks, or what is typed next.
    pub(crate) fn text_look(&mut self, f: &dyn Fn(&mut Look)) {
        f(&mut self.text.look);
        if let Some(e) = self.text.edit.as_mut().filter(|e| !e.quiet && e.range().is_empty() && !e.t.text.is_empty()) {
            let mut l = e.look();
            f(&mut l);
            e.next = Some(l);
            self.window.request_redraw();
            return;
        }
        self.text_change(|t, r| t.apply(r, f));
    }

    /// The foreground colour changed: the selected letters take it.
    pub(crate) fn text_color(&mut self, c: [f32; 3]) {
        if self.text.on() {
            self.text_look(&|l| l.color = c);
        }
    }

    // ---------- pen and mouse ----------

    /// The text layer under a point, topmost first.
    fn text_under(&self, d: P) -> Option<(u64, Text)> {
        let tol = 4.0 * self.ppp() / self.view.zoom;
        (0..self.canvas.layers.len()).rev().filter(|&i| self.canvas.shows(i)).find_map(|i| {
            let l = &self.canvas.layers[i];
            let Some(Source::Text(t)) = l.source.as_deref() else { return None };
            // The layer is as big as its paint, or as the picture.
            let (x, y) = (d[0] - l.origin[0] as f32, d[1] - l.origin[1] as f32);
            if x < -tol || y < -tol || x > l.tex.w as f32 + tol || y > l.tex.h as f32 + tol {
                return None;
            }
            let laid = t.lay(&mut Open::default());
            inside(t, &laid, d, tol).then(|| (l.id, t.clone()))
        })
    }

    /// A press with the text tool, `raw` before snapping.
    pub(crate) fn text_press(&mut self, raw: P, snapped: P) {
        let tol = 8.0 * self.ppp() / self.view.zoom;
        let now = Instant::now();
        let clicks = match self.text.last {
            Some((t, p, n)) if now.duration_since(t).as_millis() < 450 && near(p, raw, tol) => n % 3 + 1,
            _ => 1,
        };
        self.text.last = Some((now, raw, clicks));
        let (shift, ctrl) = (self.mods.shift_key(), self.mods.control_key());
        if self.text.edit.as_ref().is_some_and(|e| e.quiet) {
            self.text_done();
        }
        let mut kind = None;
        if let Some(e) = &mut self.text.edit {
            e.uncompose();
            if let Some(g) = grip(e, raw, tol) {
                kind = Some(g);
            } else if ctrl {
                kind = Some(Grip::Move);
            } else if inside(&e.t, &e.laid, raw, tol) {
                let (at, early) = e.laid.nearest(e.t.to_text(raw));
                kind = Some(match clicks {
                    2 => {
                        let (a, b) = e.word_at(at);
                        (e.at, e.from) = (b, a);
                        Grip::Words(a, b)
                    }
                    3 => {
                        let l = &e.laid.lines[e.laid.line_of(at, early)];
                        (e.from, e.at) = (l.start, l.end);
                        Grip::Words(l.start, l.end)
                    }
                    _ => {
                        e.put_caret(at, shift);
                        e.early = early;
                        Grip::Mark
                    }
                });
            } else {
                // Beside the text: that is the end of it, and nothing new begins.
                self.text_done();
                self.drag_src = None;
                return;
            }
        } else if let Some((id, t)) = self.text_under(raw) {
            if self.text_held(id) {
                self.drag_src = None;
                return;
            }
            self.text_edit(Some(id), t, false);
            if let Some(e) = &mut self.text.edit {
                let (at, early) = e.laid.nearest(e.t.to_text(raw));
                e.put_caret(at, false);
                e.early = early;
            }
            kind = Some(Grip::Mark);
        } else if let Some(track) = self.track_under(raw, tol) {
            let mut t = self.text_new([0.0, 0.0]);
            (t.track, t.vertical) = (Some(track), false);
            self.text_edit(None, t, false);
            self.say("Text on the path. Drag its first letter to move it along");
            self.drag_src = None;
            return;
        } else if self.canvas.layers.is_empty() {
            self.say(self.no_pixels_msg());
            self.drag_src = None;
            return;
        }
        if kind.is_some() {
            if let Some(e) = self.text.edit.as_mut().filter(|_| !matches!(kind, Some(Grip::Mark | Grip::Words(..)))) {
                e.step(false);
            }
        }
        let from = self.text.edit.as_ref().map(|e| e.t.clone());
        let start = if kind.is_none() { snapped } else { raw };
        self.drag = Drag::Text(Box::new(TextDrag { kind, start, end: start, from }));
    }

    /// The path of the active shape under a point, to write on.
    fn track_under(&self, d: P, tol: f32) -> Option<Track> {
        let v = self.canvas.active_vector().filter(|_| !self.canvas.active_hidden())?;
        use crate::vector::Hit;
        let k = match v.hit(d, tol, None)? {
            Hit::Anchor(k, _) | Hit::Seg(k, ..) | Hit::Handle(k, ..) => k,
        };
        let mut t = Track { path: v.paths[k].clone(), start: 0.0, flip: false };
        t.start = crate::text::along(&t, d);
        Some(t)
    }

    pub(crate) fn text_move(&mut self, raw: P) {
        let Drag::Text(d) = &mut self.drag else { return };
        d.end = raw;
        let (Some(kind), Some(from), start) = (d.kind, d.from.clone(), d.start) else { return };
        let Some(e) = &mut self.text.edit else { return };
        let p = e.t.to_text(raw);
        let by = [raw[0] - start[0], raw[1] - start[1]];
        match kind {
            Grip::Mark => {
                let (at, early) = e.laid.nearest(p);
                if at != e.at {
                    e.put_caret(at, true);
                }
                e.early = early;
                return;
            }
            Grip::Words(a, b) => {
                let (x, y) = e.word_at(e.laid.nearest(p).0);
                (e.from, e.at) = if x < a { (b, x) } else { (a, y.max(b)) };
                return;
            }
            Grip::Move => {
                e.t.m = from.m;
                e.t.map(&|q| [q[0] + by[0], q[1] + by[1]]);
            }
            Grip::Frame(x, y) => {
                let (Some(f), q) = (from.frame, from.to_text(raw)) else { return };
                let (mut a, mut b) = ([0.0, 0.0], f);
                for (k, s) in [x, y].into_iter().enumerate() {
                    if s < 0 {
                        a[k] = q[k].min(b[k] - 8.0);
                    } else if s > 0 {
                        b[k] = q[k].max(a[k] + 8.0);
                    }
                }
                let o = from.to_doc(a);
                e.t.frame = Some([b[0] - a[0], b[1] - a[1]]);
                (e.t.m[4], e.t.m[5]) = (o[0], o[1]);
            }
            Grip::Tip(k) => {
                if let Some(t) = e.t.balloon.as_mut().and_then(|b| b.tails.get_mut(k)) {
                    t.tip = p;
                }
            }
            Grip::Bend(k) => {
                let Some((a, z)) = e.laid.area() else { return };
                if let Some(t) = e.t.balloon.as_mut().and_then(|b| b.tails.get_mut(k)) {
                    let c = [(a[0] + z[0]) * 0.5, (a[1] + z[1]) * 0.5];
                    let d = [t.tip[0] - c[0], t.tip[1] - c[1]];
                    let l = (d[0] * d[0] + d[1] * d[1]).max(1.0);
                    t.bend = ((d[0] * (p[1] - c[1]) - d[1] * (p[0] - c[0])) / l * 3.0).clamp(-1.0, 1.0);
                }
            }
            Grip::Slide => {
                if let Some(t) = &mut e.t.track {
                    t.start = crate::text::along(t, p);
                }
            }
        }
        e.lay();
        self.window.request_redraw();
    }

    pub(crate) fn text_release(&mut self, d: TextDrag) {
        if d.kind.is_some() {
            return;
        }
        let tol = 6.0 * self.ppp() / self.view.zoom;
        let (a, b) = ([d.start[0].min(d.end[0]), d.start[1].min(d.end[1])], [d.start[0].max(d.end[0]), d.start[1].max(d.end[1])]);
        if b[0] - a[0] < tol || b[1] - a[1] < tol {
            self.text_begin(d.start);
            return;
        }
        let mut t = self.text_new(a);
        t.frame = Some([b[0] - a[0], b[1] - a[1]]);
        self.text_edit(None, t, false);
    }

    /// The box being dragged for a new text.
    pub(crate) fn text_box(&self) -> Option<(P, P)> {
        match &self.drag {
            Drag::Text(d) if d.kind.is_none() => Some((d.start, d.end)),
            _ => None,
        }
    }

    // ---------- keys ----------

    /// A key while writing, before every shortcut. True when it took the key.
    pub(crate) fn text_key(&mut self, key: &Key, typed: Option<&str>, altgr: bool) -> bool {
        if !self.text.on() || self.tool != Tool::Text || !matches!(self.dialog, Dialog::None) || self.palette.is_some() {
            return false;
        }
        let (ctrl, shift, alt) = (self.mods.control_key() && !altgr, self.mods.shift_key(), self.mods.alt_key() && !altgr);
        let Some(e) = &mut self.text.edit else { return false };
        // The input method has the keys while it composes.
        if !e.composing.is_empty() {
            return true;
        }
        let column = e.t.vertical && e.t.track.is_none();
        let r = e.range();
        match key {
            Key::Named(NamedKey::Escape) => self.text_done(),
            Key::Named(NamedKey::Enter) if ctrl => self.text_done(),
            Key::Named(NamedKey::Enter) => {
                e.step(false);
                e.write("\n");
            }
            Key::Named(NamedKey::Tab) => {
                e.step(false);
                e.write("\t");
            }
            Key::Named(k @ (NamedKey::Backspace | NamedKey::Delete)) => {
                let on = *k == NamedKey::Delete;
                let r = if !r.is_empty() {
                    r
                } else {
                    let at = e.at;
                    let to = match (ctrl, on) {
                        (true, _) => e.word(at, on),
                        (_, true) => e.on(at),
                        _ => e.back(at),
                    };
                    at.min(to)..at.max(to)
                };
                if !r.is_empty() {
                    e.step(false);
                    e.t.delete(r.clone());
                    e.put_caret(r.start, false);
                    e.lay();
                }
            }
            Key::Named(k @ (NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                if alt {
                    return self.text_nudge(*k);
                }
                // Along the line, or across the lines? Columns go from right to left.
                let (along, on) = match (k, column) {
                    (NamedKey::ArrowLeft, false) | (NamedKey::ArrowUp, true) => (true, false),
                    (NamedKey::ArrowRight, false) | (NamedKey::ArrowDown, true) => (true, true),
                    (NamedKey::ArrowUp, false) | (NamedKey::ArrowRight, true) => (false, false),
                    _ => (false, true),
                };
                if !along {
                    e.line_step(on, shift);
                } else {
                    let to = if ctrl {
                        e.word(e.at, on)
                    } else if !r.is_empty() && !shift {
                        if on { r.end } else { r.start }
                    } else if on {
                        e.on(e.at)
                    } else {
                        e.back(e.at)
                    };
                    e.put_caret(to, shift);
                }
            }
            Key::Named(k @ (NamedKey::Home | NamedKey::End)) => {
                let end = *k == NamedKey::End;
                let l = &e.laid.lines.get(e.laid.line_of(e.at, e.early)).map_or(0..0, |l| l.start..l.end);
                let to = match (ctrl, end) {
                    (true, true) => e.t.text.len(),
                    (true, false) => 0,
                    (_, true) => l.end,
                    _ => l.start,
                };
                e.put_caret(to, shift);
                e.early = end && !ctrl;
            }
            Key::Character(c) if ctrl => {
                match c.to_lowercase().as_str() {
                    "a" => {
                        (e.from, e.at) = (0, e.t.text.len());
                        e.typing = false;
                    }
                    "c" | "x" => {
                        if !r.is_empty() {
                            let s = e.t.text[r.clone()].to_string();
                            if c.eq_ignore_ascii_case("x") {
                                e.step(false);
                                e.write("");
                            }
                            self.text_copy(s);
                        }
                    }
                    "v" => self.text_paste(),
                    "z" if shift => self.text_redo(),
                    "z" => self.text_undo(),
                    "y" => self.text_redo(),
                    "b" => {
                        let on = !self.text_now().is_some_and(|l| self.bold_of(&l));
                        self.text_bold(on);
                    }
                    "i" => {
                        let on = !self.text_now().is_some_and(|l| self.slant_of(&l));
                        self.text_slant(on);
                    }
                    "u" => {
                        let on = !self.text_now().is_some_and(|l| l.under);
                        self.text_look(&|l| l.under = on);
                    }
                    _ => return false,
                }
            }
            _ if alt => return false,
            _ => {
                let s: String = match (typed, key) {
                    (Some(s), _) => s.chars().filter(|c| !c.is_control()).collect(),
                    (None, Key::Named(NamedKey::Space)) => " ".into(),
                    (None, Key::Character(c)) => c.to_string(),
                    _ => return false,
                };
                if s.is_empty() {
                    return matches!(key, Key::Character(_));
                }
                e.step(true);
                e.write(&s);
                // A space ends the step: going back goes word by word.
                if s == " " {
                    e.typing = false;
                }
            }
        }
        self.window.request_redraw();
        true
    }

    /// Alt with an arrow: kerning at the caret, spacing of the selection, distance of the lines.
    fn text_nudge(&mut self, k: NamedKey) -> bool {
        let Some(e) = &self.text.edit else { return false };
        let (r, at) = (e.range(), e.at);
        let column = e.t.vertical && e.t.track.is_none();
        let by = match (k, column) {
            (NamedKey::ArrowLeft, false) | (NamedKey::ArrowUp, true) => -20.0,
            (NamedKey::ArrowRight, false) | (NamedKey::ArrowDown, true) => 20.0,
            _ => {
                let more = matches!((k, column), (NamedKey::ArrowDown, false) | (NamedKey::ArrowLeft, true));
                self.text_change(|t, _| t.leading = (t.leading + if more { 0.05 } else { -0.05 }).clamp(0.1, 10.0));
                return true;
            }
        };
        if !r.is_empty() {
            self.text_look(&|l| l.track = (l.track + by).clamp(-1000.0, 5000.0));
        } else if at > 0 {
            let from = self.text.edit.as_mut().map_or(0, |e| e.back(at));
            self.text_change(|t, _| t.apply(from..at, &|l| l.gap = (l.gap + by).clamp(-1000.0, 5000.0)));
        }
        true
    }

    /// What the input method composes (None: it is done) or has ready.
    pub(crate) fn text_ime(&mut self, preedit: Option<(&str, Option<(usize, usize)>)>, commit: Option<&str>) {
        if !self.text.on() || self.ctx.egui_wants_keyboard_input() {
            return;
        }
        let Some(e) = &mut self.text.edit else { return };
        if e.composing.is_empty() && (commit.is_some_and(|s| !s.is_empty()) || preedit.is_some_and(|p| !p.0.is_empty())) {
            e.step(false);
        }
        let was = !e.composing.is_empty();
        e.uncompose();
        if let Some(s) = commit.filter(|s| !s.is_empty()) {
            e.write(s);
        } else if let Some((s, caret)) = preedit.filter(|p| !p.0.is_empty()) {
            let start = e.range().start;
            e.write(s);
            e.composing = start..start + s.len();
            if let Some((_, c)) = caret.filter(|c| s.is_char_boundary(c.1)) {
                (e.at, e.from) = (start + c, start + c);
            }
        } else if was {
            e.lay();
        }
        self.window.request_redraw();
    }

    /// Types for the self test, the way the keyboard does.
    pub(crate) fn type_text(&mut self, s: &str) {
        for c in s.chars() {
            let c = c.to_string();
            self.text_key(&Key::Character(c.as_str().into()), Some(&c), false);
        }
    }

    pub(crate) fn type_key(&mut self, k: NamedKey) -> bool {
        self.text_key(&Key::Named(k), None, false)
    }

    fn text_copy(&mut self, s: String) {
        if self.persist {
            if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(s)) {
                self.say(format!("Copy failed: {e}"));
            }
        } else {
            self.text.find = s;
        }
    }

    pub(crate) fn text_paste(&mut self) {
        // The self test leaves the clipboard of the machine alone.
        let s = if self.persist { arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok() } else { Some(std::mem::take(&mut self.text.find)) };
        let Some(s) = s.filter(|s| !s.is_empty()) else {
            self.say("The clipboard holds no text");
            return;
        };
        let s: String = s.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
        if let Some(e) = &mut self.text.edit {
            e.step(false);
            e.write(&s);
        }
    }

    pub(crate) fn text_undo(&mut self) {
        let Some(e) = &mut self.text.edit else { return };
        if let Some((t, at, from)) = e.undo.pop() {
            e.redo.push((std::mem::replace(&mut e.t, t), e.at, e.from));
            e.put_caret(at, false);
            e.from = from;
            e.lay();
        }
        self.window.request_redraw();
    }

    pub(crate) fn text_redo(&mut self) {
        let Some(e) = &mut self.text.edit else { return };
        if let Some((t, at, from)) = e.redo.pop() {
            e.undo.push((std::mem::replace(&mut e.t, t), e.at, e.from));
            e.put_caret(at, false);
            e.from = from;
            e.lay();
        }
        self.window.request_redraw();
    }

    // ---------- the bar ----------

    /// The text the bar is about: the one being written, or the active layer.
    fn text_seen(&self) -> Option<&Text> {
        match &self.text.edit {
            Some(e) => Some(&e.t),
            None => match self.canvas.active_source() {
                Some(Source::Text(t)) => Some(t),
                _ => None,
            },
        }
    }

    /// The look the bar shows: of the selection, or what would be typed.
    fn text_now(&self) -> Option<Look> {
        if let Some(e) = self.text.edit.as_ref().filter(|e| !e.quiet) {
            return Some(e.look());
        }
        self.text_seen().map(|t| t.runs[0].look.clone())
    }

    fn bold_of(&self, l: &Look) -> bool {
        l.bold || fonts::family(&l.font).is_some_and(|f| f.face(&l.face).weight >= 600)
    }

    fn slant_of(&self, l: &Look) -> bool {
        l.slant || fonts::family(&l.font).is_some_and(|f| f.face(&l.face).italic)
    }

    /// Bold on or off: the family's own bold where it has one, else a made one.
    pub(crate) fn text_bold(&mut self, on: bool) {
        self.text_look(&|l| {
            let Some(f) = fonts::family(&l.font) else { return };
            let now = f.face(&l.face);
            let to = f.near((if on { 700 } else { 400 }, now.italic));
            let real = (to.weight >= 600) == on && to.italic == now.italic;
            if real {
                l.face = to.style.as_str().into();
            }
            l.bold = on && !real;
        });
    }

    pub(crate) fn text_slant(&mut self, on: bool) {
        self.text_look(&|l| {
            let Some(f) = fonts::family(&l.font) else { return };
            let to = f.near((f.face(&l.face).weight, on));
            if to.italic == on {
                l.face = to.style.as_str().into();
            }
            l.slant = on && !to.italic;
        });
    }

    /// A size typed or dragged in document pixels.
    pub(crate) fn text_bar(&mut self, ui: &mut Ui) {
        let w = self.window.clone();
        fonts::prepare(move || w.request_redraw());
        let Some(list) = fonts::ready() else {
            ui.label("Looking for fonts...");
            return;
        };
        let look = self.text_now().unwrap_or_else(|| self.text.look.clone());
        self.font_button(ui, &look, list);
        if let Some(f) = fonts::family(&look.font) {
            let now = f.face(&look.face).style.clone();
            egui::ComboBox::from_id_salt("text face").selected_text(now.as_str()).width(92.0).show_ui(ui, |ui| {
                for face in &f.faces {
                    if ui.selectable_label(face.style == now, &face.style).clicked() {
                        let s: Arc<str> = face.style.as_str().into();
                        self.text_look(&|l| (l.face, l.bold, l.slant) = (s.clone(), false, false));
                    }
                }
            });
        }
        let mut size = look.size;
        if ui.add(egui::DragValue::new(&mut size).range(1.0..=2000.0).speed(0.5).max_decimals(1).suffix(" px")).tip("Size of the letters").changed() {
            self.text_look(&|l| l.size = size);
        }
        let mut b = look.color.map(|v| (v * 255.0).round() as u8);
        let seen = self.text_seen().is_some();
        if ui.add_enabled_ui(seen, |ui| theme::swatch_rim(ui.color_edit_button_srgb(&mut b))).inner.tip("New text takes the foreground colour").changed() {
            let c = b.map(|v| v as f32 / 255.0);
            self.text_look(&|l| l.color = c);
        }
        let (bold, slant) = (self.bold_of(&look), self.slant_of(&look));
        if ui.selectable_label(bold, egui::RichText::new("B").strong()).tip("Bold (Ctrl+B while writing)").clicked() {
            self.text_bold(!bold);
        }
        if ui.selectable_label(slant, egui::RichText::new("I").italics()).tip("Italic (Ctrl+I while writing)").clicked() {
            self.text_slant(!slant);
        }
        if ui.selectable_label(look.under, egui::RichText::new("U").underline()).tip("Underlined (Ctrl+U while writing)").clicked() {
            self.text_look(&|l| l.under = !look.under);
        }
        ui.separator();
        let base = self.text_seen().unwrap_or(&self.text.base).clone();
        for (k, n) in ["Left", "Centre", "Right", "Justify"].into_iter().enumerate() {
            let tip = if base.vertical { ["Lines begin at the top", "In the middle", "Lines end at the bottom", "Lines fill the frame"][k] } else { ["Lines begin at the left", "In the middle", "Lines end at the right", "Lines fill the frame"][k] };
            if align_button(ui, base.align == k as u8, k, base.vertical).tip(tip).clicked() {
                self.text_base(&|t| t.align = k as u8);
            }
            let _ = n;
        }
        if ui.selectable_label(base.vertical, "Vertical").tip("Columns from right to left, for Japanese").clicked() {
            self.text_base(&|t| t.vertical = !base.vertical);
        }
        ui.separator();
        self.text_more(ui, &look, &base);
        if self.text.on() {
            if ui.button("Done").tip("Esc or Ctrl+Enter, or a click beside the text").clicked() {
                self.text_done();
            }
        } else if !seen {
            theme::hint(ui, "Click to write, drag for a frame, click a path to write on it");
        }
        // One history step per drag of a slider or colour, written once it is let go.
        if self.text.edit.as_ref().is_some_and(|e| e.quiet) && !ui.input(|i| i.pointer.any_down()) {
            self.text_done();
        }
    }

    /// A setting of the whole text, also for the next one.
    pub(crate) fn text_base(&mut self, f: &dyn Fn(&mut Text)) {
        f(&mut self.text.base);
        self.text_change(|t, _| f(t));
    }

    /// Spacing, outline and balloon, behind a button.
    fn text_more(&mut self, ui: &mut Ui, look: &Look, base: &Text) {
        let r = ui.selectable_label(self.text.more, "Spacing, outline, balloon");
        if r.clicked() {
            self.text.more = !self.text.more;
        }
        if !self.text.more {
            return;
        }
        let mut open = true;
        let (closed, _) = crate::ui::tool_dialog(&ui.ctx().clone(), "text more", "Text", 300.0, egui::Align2::RIGHT_TOP, vec2(-24.0, 70.0), true, |ui| {
            egui::Grid::new("text more grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                let num = |ui: &mut Ui, name: &str, tip: &str, v: f32, r: std::ops::RangeInclusive<f32>, step: f64, unit: &str| -> Option<f32> {
                    let mut x = v;
                    ui.label(name);
                    let c = ui.add(egui::DragValue::new(&mut x).range(r).speed(step).max_decimals(1).suffix(unit)).tip(tip).changed();
                    ui.end_row();
                    c.then_some(x)
                };
                if let Some(v) = num(ui, "Line spacing", "Distance of the lines (Alt+Up and Down while writing)", base.leading * 100.0, 10.0..=1000.0, 0.5, " %") {
                    self.text_base(&|t| t.leading = v / 100.0);
                }
                if let Some(v) = num(ui, "Letter spacing", "Room between all letters, in thousandths of the size (Alt+Left and Right with a selection)", look.track, -1000.0..=5000.0, 1.0, "") {
                    self.text_look(&|l| l.track = v);
                }
                if let Some(v) = num(ui, "Raised by", "Above the line", look.rise, -2000.0..=2000.0, 0.5, " px") {
                    self.text_look(&|l| l.rise = v);
                }
                if let Some(v) = num(ui, "Outline", "A line around the letters, behind them", base.edge, 0.0..=200.0, 0.1, " px") {
                    self.text_base(&|t| t.edge = v);
                }
                if base.edge > 0.0 {
                    ui.label("Outline colour");
                    if let Some(c) = color(ui, base.edge_color) {
                        self.text_base(&|t| t.edge_color = c);
                    }
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                let (mut kern, mut strike) = (look.kern, look.strike);
                if ui.checkbox(&mut kern, "Kerning").tip("Pairs like AV move together as the font wants. Alt+Left and Right at the caret set a pair by hand").changed() {
                    self.text_look(&|l| l.kern = kern);
                }
                if ui.checkbox(&mut strike, "Struck through").changed() {
                    self.text_look(&|l| l.strike = strike);
                }
            });
            if let Some(tr) = &base.track {
                let mut flip = tr.flip;
                if ui.checkbox(&mut flip, "On the other side of the path").changed() {
                    self.text_change(|t, _| if let Some(t) = &mut t.track { t.flip = flip });
                }
            }
            ui.separator();
            self.balloon_part(ui, base);
        });
        open &= !closed;
        self.text.more = open;
    }

    fn balloon_part(&mut self, ui: &mut Ui, base: &Text) {
        let now = base.balloon.clone();
        ui.horizontal(|ui| {
            ui.label("Balloon");
            egui::ComboBox::from_id_salt("balloon kind").selected_text(now.as_ref().map_or("None", |b| balloon::KINDS[b.kind as usize])).width(120.0).show_ui(ui, |ui| {
                if ui.selectable_label(now.is_none(), "None").clicked() {
                    self.text_base(&|t| t.balloon = None);
                }
                for (k, n) in balloon::KINDS.iter().enumerate() {
                    if ui.selectable_label(now.as_ref().is_some_and(|b| b.kind == k as u8), *n).clicked() {
                        self.text_balloon(k as u8);
                    }
                }
            });
        });
        let Some(b) = now else { return };
        let change = |app: &mut Self, f: &dyn Fn(&mut Balloon)| {
            app.text_base(&|t| if let Some(b) = &mut t.balloon { f(b) })
        };
        ui.horizontal(|ui| {
            if let Some(c) = color(ui, b.fill) {
                change(self, &|b| b.fill = c);
            }
            ui.label("Fill");
            if let Some(c) = color(ui, b.line) {
                change(self, &|b| b.line = c);
            }
            ui.label("Line");
            let mut w = b.width;
            if ui.add(egui::DragValue::new(&mut w).range(0.0..=200.0).speed(0.1).max_decimals(1).suffix(" px")).changed() {
                change(self, &|b| b.width = w);
            }
        });
        let mut pad = b.pad;
        if ui.add(egui::Slider::new(&mut pad, 0.0..=200.0).max_decimals(0).clamping(egui::SliderClamping::Never).text("Room around the text")).changed() {
            change(self, &|b| b.pad = pad.max(0.0));
        }
        ui.horizontal(|ui| {
            if ui.button("Add tail").tip("Drag its tip on the canvas to who is speaking").clicked() {
                self.text_tail();
            }
            if ui.add_enabled(!b.tails.is_empty(), egui::Button::new("Remove tail")).clicked() {
                self.text_change(|t, _| if let Some(b) = &mut t.balloon { b.tails.pop(); });
            }
        });
        if let Some(t) = b.tails.last() {
            let mut w = t.width * 100.0;
            if ui.add(egui::Slider::new(&mut w, 2.0..=80.0).max_decimals(0).suffix(" %").text("Width of the tail")).changed() {
                self.text_change(|t, _| if let Some(b) = &mut t.balloon { b.tails.iter_mut().for_each(|t| t.width = w / 100.0) });
            }
        }
    }

    /// Puts the text into a balloon, or changes the kind it has.
    pub(crate) fn text_balloon(&mut self, kind: u8) {
        self.text_base(&|t| {
            let size = t.runs.first().map_or(48.0, |r| r.look.size);
            let b = t.balloon.get_or_insert_with(|| Balloon { width: (size * 0.08).clamp(1.0, 20.0), pad: size * 0.5, ..Default::default() });
            b.kind = kind;
        });
        self.text.base.balloon = None;
        // Text in a balloon is centred, unless it was set otherwise.
        self.text_change(|t, _| if t.balloon.as_ref().is_some_and(|b| b.tails.is_empty()) && t.align == 0 && t.frame.is_none() {
            let was = t.lay(&mut Open::default()).area();
            t.align = 1;
            let now = t.lay(&mut Open::default()).area();
            if let (Some(a), Some(b)) = (was, now) {
                let (p, q) = (t.to_doc(a.0), t.to_doc(b.0));
                (t.m[4], t.m[5]) = (t.m[4] + p[0] - q[0], t.m[5] + p[1] - q[1]);
            }
        });
    }

    /// One more tail, below the balloon.
    pub(crate) fn text_tail(&mut self) {
        self.text_change(|t, _| {
            let area = t.lay(&mut Open::default()).area();
            let size = t.runs[0].look.size;
            if let (Some(b), Some((a, z))) = (&mut t.balloon, area) {
                let n = b.tails.len() as f32;
                b.tails.push(Tail { tip: [(a[0] + z[0]) * 0.5 + size * (1.5 + n * 1.5), z[1] + b.pad * 2.0 + size * 2.2], width: 0.18, bend: 0.0 });
            }
        });
        if self.text.edit.is_some() {
            self.text_done_quiet();
        }
    }

    fn text_done_quiet(&mut self) {
        if self.text.edit.as_ref().is_some_and(|e| e.quiet) {
            self.text_done();
        }
    }

    /// The font with its list: search, and every name in its own letters.
    fn font_button(&mut self, ui: &mut Ui, look: &Look, list: &'static [fonts::Family]) {
        let r = ui.add(egui::Button::new(&*look.font).min_size(vec2(150.0, 0.0)).truncate()).tip("Font");
        let id = egui::Popup::default_response_id(&r);
        let was = egui::Popup::is_id_open(ui.ctx(), id);
        if r.clicked() && !was {
            self.text.find.clear();
        }
        let shown = egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(300.0);
            let s = ui.add(egui::TextEdit::singleline(&mut self.text.find).hint_text("Search fonts").desired_width(f32::INFINITY));
            if !was {
                s.request_focus();
            }
            let key = self.text.find.trim().to_lowercase();
            let hits: Vec<usize> = (0..list.len()).filter(|&k| key.is_empty() || list[k].name.to_lowercase().contains(&key) || list[k].local.to_lowercase().contains(&key)).collect();
            if hits.is_empty() {
                theme::hint(ui, "No font of that name is installed");
            }
            let mut picked = (s.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))).then(|| hits.first().copied()).flatten();
            let mut area = egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]);
            if !was {
                let at = hits.iter().position(|&k| list[k].name.eq_ignore_ascii_case(&look.font)).unwrap_or(0);
                area = area.vertical_scroll_offset((at as f32 - 3.0).max(0.0) * (28.0 + ui.spacing().item_spacing.y));
            }
            // New pictures per frame: a few, so that scrolling stays smooth.
            let mut fresh = 0;
            area.show_rows(ui, 28.0, hits.len(), |ui, rows| {
                for &k in &hits[rows] {
                    let f = &list[k];
                    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), egui::Sense::click());
                    let on = f.name.eq_ignore_ascii_case(&look.font);
                    if on || r.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), if on { th().accent.gamma_multiply(0.35) } else { th().text.gamma_multiply(0.08) });
                    }
                    let left = rect.left_center() + vec2(6.0, 0.0);
                    match self.font_face(ui.ctx(), k, f, &mut fresh) {
                        Some(t) => {
                            let size = t.resolution_vec2() / ui.ctx().pixels_per_point();
                            let to = Rect::from_min_size(egui::pos2(left.x, left.y - size.y * 0.5), size);
                            ui.painter().image(t.id(), to, Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)), th().text);
                        }
                        None => {
                            ui.painter().text(left, egui::Align2::LEFT_CENTER, &f.name, egui::FontId::proportional(13.0), th().text);
                        }
                    }
                    if r.tip(&f.name).clicked() {
                        picked = Some(k);
                    }
                }
            });
            if fresh > 2 {
                ui.ctx().request_repaint();
            }
            if let Some(k) = picked {
                let (n, now): (Arc<str>, _) = (list[k].name.as_str().into(), look.face.clone());
                let face: Arc<str> = list[k].face(&now).style.as_str().into();
                self.text_look(&|l| (l.font, l.face) = (n.clone(), face.clone()));
                egui::Popup::close_id(ui.ctx(), id);
            }
        });
        // Japanese in the search box: the big font for it, only as long as it is needed.
        let want = shown.is_some() && crate::ui::wants_cjk(&self.text.find);
        if want != self.ui.cjk_font {
            self.ui.cjk_font = want;
            crate::ui::setup_fonts(ui.ctx(), want);
            ui.ctx().request_repaint();
        }
        if shown.is_none() && !self.text.faces.is_empty() {
            self.text.faces = Vec::new();
        }
    }

    /// The name of a family in its own letters, as a small picture. None as long as there
    /// is none, or for good when the font has no Latin letters.
    fn font_face(&mut self, ctx: &egui::Context, k: usize, f: &fonts::Family, fresh: &mut u32) -> Option<egui::TextureHandle> {
        if let Some(t) = self.text.faces.iter().find(|t| t.0 == k) {
            return t.1.clone();
        }
        *fresh += 1;
        if *fresh > 2 {
            return None;
        }
        let ppp = ctx.pixels_per_point();
        let (w, h) = ((280.0 * ppp) as i32, (26.0 * ppp) as i32);
        let mut open = Open::default();
        let look = Look { font: f.name.as_str().into(), face: "Regular".into(), size: 16.0 * ppp, color: [1.0; 3], ..Default::default() };
        let known = open.get(&look.font, &look.face).is_some_and(|i| f.name.chars().all(|c| open.fonts[i].1.charmap().map_unicode(c as u32).is_some_and(|g| g.to_u32() != 0)));
        let tex = known.then(|| {
            let mut t = Text { m: [1.0, 0.0, 0.0, 1.0, 0.0, h as f32 * 0.7], ..Default::default() };
            t.insert(0, &f.name, &look);
            let (r, px) = t.render(&mut open, crate::canvas::IRect::new(0, 0, w, h))?;
            // Symbol fonts and the like: an empty picture says nothing.
            let mut img = egui::ColorImage::filled([w as usize, h as usize], Color32::TRANSPARENT);
            for (y, row) in px.chunks_exact(r.w() as usize * 4).enumerate() {
                let at = (r.y0 as usize + y) * w as usize + r.x0 as usize;
                for (to, p) in img.pixels_mut()[at..].iter_mut().zip(row.chunks_exact(4)) {
                    *to = Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]);
                }
            }
            Some(ctx.load_texture("font", img, egui::TextureOptions::LINEAR))
        });
        if self.text.faces.len() >= FACES {
            self.text.faces.remove(0);
        }
        let tex = tex.flatten();
        self.text.faces.push((k, tex.clone()));
        tex
    }

    // ---------- over the canvas ----------

    /// Caret, selection, frame and handles. Also tells the input method where the text is.
    pub(crate) fn text_overlay(&self, p: &egui::Painter, to: &dyn Fn(P) -> Pos2) {
        let Some(e) = self.text.edit.as_ref().filter(|e| !e.quiet) else { return };
        let (t, accent) = (&e.t, th().accent);
        let at = |q: P| to(t.to_doc(q));
        let line = |a: Pos2, b: Pos2, w: f32| {
            p.line_segment([a, b], Stroke::new(w + 2.0, Color32::from_black_alpha(90)));
            p.line_segment([a, b], Stroke::new(w, accent));
        };
        let dot = |c: Pos2| {
            let r = Rect::from_center_size(c, vec2(7.0, 7.0));
            p.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
            p.rect_stroke(r, CornerRadius::same(1), Stroke::new(1.0, accent), StrokeKind::Outside);
        };
        if let Some(f) = t.frame.filter(|_| t.track.is_none()) {
            let c = [[0.0, 0.0], [f[0], 0.0], f, [0.0, f[1]]].map(at);
            for k in 0..4 {
                line(c[k], c[(k + 1) % 4], 1.0);
            }
            frame_grips(f).iter().for_each(|g| dot(at(g.0)));
            if e.laid.cut {
                // More text than room: a red plus in the corner.
                let r = Rect::from_center_size(c[2] + vec2(14.0, 0.0), vec2(11.0, 11.0));
                p.rect_filled(r, CornerRadius::same(1), Color32::WHITE);
                p.rect_stroke(r, CornerRadius::same(1), Stroke::new(1.0, Color32::RED), StrokeKind::Outside);
                p.line_segment([r.left_center() + vec2(2.0, 0.0), r.right_center() - vec2(2.0, 0.0)], Stroke::new(1.0, Color32::RED));
                p.line_segment([r.center_top() + vec2(0.0, 2.0), r.center_bottom() - vec2(0.0, 2.0)], Stroke::new(1.0, Color32::RED));
            }
        } else if let Some(tr) = &t.track {
            p.add(Shape::line(tr.path.flat(0.0).into_iter().map(at).collect(), Stroke::new(1.0, accent)));
            if let Some(l) = e.laid.lines.first() {
                dot(at(l.at));
            }
        } else {
            for l in &e.laid.lines {
                let end = l.spots.iter().map(|s| s.b).max_by(|a, b| (a[0] * l.dir[0] + a[1] * l.dir[1]).total_cmp(&(b[0] * l.dir[0] + b[1] * l.dir[1]))).unwrap_or(l.at);
                p.line_segment([at(l.at), at(end)], Stroke::new(1.0, accent.gamma_multiply(0.6)));
            }
        }
        for q in e.laid.marked(&e.range()) {
            p.add(Shape::convex_polygon(q.map(at).to_vec(), accent.gamma_multiply(0.4), Stroke::NONE));
        }
        if !e.composing.is_empty() {
            for q in e.laid.marked(&e.composing) {
                line(at(q[3]), at(q[2]), 1.0);
            }
        }
        if let (Some(b), Some((a, z))) = (&t.balloon, e.laid.area()) {
            for tail in &b.tails {
                let m = bend_grip(tail, a, z);
                p.line_segment([at(m), at(tail.tip)], Stroke::new(1.0, accent.gamma_multiply(0.7)));
                dot(at(tail.tip));
                p.circle_filled(at(m), 4.0, Color32::WHITE);
                p.circle_stroke(at(m), 4.0, Stroke::new(1.0, accent));
            }
        }
        let Some((c, d, k)) = e.laid.caret(e.at, e.early) else { return };
        let l = &e.laid.lines[k];
        let u = above(d);
        let size = if e.t.text.is_empty() || l.spots.is_empty() { (l.up, l.down) } else { (l.up, l.down) };
        let (a, b) = (at([c[0] + u[0] * size.0, c[1] + u[1] * size.0]), at([c[0] - u[0] * size.1, c[1] - u[1] * size.1]));
        // It stands still: a blinking one would keep the program awake.
        line(a, b, 1.6);
        if !self.ctx.egui_wants_keyboard_input() {
            let r = Rect::from_two_pos(a, b);
            p.ctx().output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: egui::IMEPurpose::Normal, rect: r, cursor_rect: r, should_interrupt_composition: false }));
        }
    }
}

fn near(a: P, b: P, tol: f32) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) <= tol
}

fn color(ui: &mut Ui, c: [f32; 3]) -> Option<[f32; 3]> {
    let mut b = c.map(|v| (v * 255.0).round() as u8);
    theme::swatch_rim(ui.color_edit_button_srgb(&mut b)).changed().then(|| b.map(|v| v as f32 / 255.0))
}

/// Corners and middles of the sides of a frame, and what they move.
fn frame_grips(f: P) -> [(P, i8, i8); 8] {
    let (x, y) = (f[0], f[1]);
    [([0.0, 0.0], -1, -1), ([x, 0.0], 1, -1), ([x, y], 1, 1), ([0.0, y], -1, 1), ([x * 0.5, 0.0], 0, -1), ([x, y * 0.5], 1, 0), ([x * 0.5, y], 0, 1), ([0.0, y * 0.5], -1, 0)]
}

/// Where a tail is taken to bend it: on the way to its tip.
fn bend_grip(t: &Tail, a: P, z: P) -> P {
    let c = [(a[0] + z[0]) * 0.5, (a[1] + z[1]) * 0.5];
    let d = [t.tip[0] - c[0], t.tip[1] - c[1]];
    [c[0] + d[0] * 0.72 - d[1] * t.bend / 3.0, c[1] + d[1] * 0.72 + d[0] * t.bend / 3.0]
}

/// The handle of a text under a document point.
fn grip(e: &Edit, d: P, tol: f32) -> Option<Grip> {
    let at = |q: P| near(e.t.to_doc(q), d, tol);
    if let (Some(b), Some((a, z))) = (&e.t.balloon, e.laid.area()) {
        for (k, t) in b.tails.iter().enumerate() {
            if at(t.tip) {
                return Some(Grip::Tip(k));
            }
            if at(bend_grip(t, a, z)) {
                return Some(Grip::Bend(k));
            }
        }
    }
    if e.t.track.is_some() {
        return e.laid.lines.first().filter(|l| at(l.at)).map(|_| Grip::Slide);
    }
    frame_grips(e.t.frame?).into_iter().find(|g| at(g.0)).map(|g| Grip::Frame(g.1, g.2))
}

/// Whether a document point is on a text: in its frame, its balloon or on its lines.
fn inside(t: &Text, laid: &Laid, d: P, tol: f32) -> bool {
    let p = t.to_text(d);
    let tol = tol / t.scale().max(1e-6);
    let within = |a: P, b: P, r: f32| p[0] >= a[0] - r && p[1] >= a[1] - r && p[0] <= b[0] + r && p[1] <= b[1] + r;
    if t.track.is_some() {
        return laid.lines.iter().any(|l| l.spots.iter().any(|s| {
            let m = [(s.a[0] + s.b[0]) * 0.5 - p[0], (s.a[1] + s.b[1]) * 0.5 - p[1]];
            m[0].hypot(m[1]) < l.up.max(near_len(s.a, s.b)) + tol
        }));
    }
    if t.frame.is_some_and(|f| within([0.0, 0.0], f, tol)) {
        return true;
    }
    laid.area().is_some_and(|(a, b)| within(a, b, tol.max(t.balloon.as_ref().map_or(0.0, |b| b.pad))))
}

fn near_len(a: P, b: P) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Lines as long as the text would be, turned for columns.
fn align_button(ui: &mut Ui, on: bool, k: usize, column: bool) -> egui::Response {
    theme::draw_button(ui, 22.0, on, |p, r, c| {
        let n = 4;
        for i in 0..n {
            let len = if k == 3 { 1.0 } else { [1.0, 0.6, 0.85, 0.5][i] };
            let from = [0.0, (1.0 - len) * 0.5, 1.0 - len, 0.0][k];
            let y = (i as f32 + 0.5) / n as f32;
            let at = |x: f32| if column { egui::pos2(r.right() - r.width() * y, r.top() + r.height() * x) } else { egui::pos2(r.left() + r.width() * x, r.top() + r.height() * y) };
            p.line_segment([at(from), at(from + len)], Stroke::new(theme::crisp_width(p.ctx().pixels_per_point()), c));
        }
    })
}
