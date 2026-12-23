//! The timeline: a dock area under the picture with one row per animated layer, playback,
//! and the commands behind the keys. Closed by default; the animation itself is in anim.rs.

use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

use crate::anim::{Anim, Cmd, Ready, MAX_FPS, MAX_FRAMES};
use crate::app::{Action, App, Dialog, Pointer, Src};
use crate::onion::{Onion, MAX_SIDE};
use crate::theme::{self, th, Tip};

/// What the timeline can be asked to do, by key, menu or button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// Shows or hides the timeline.
    Show,
    Play,
    Goto(u32),
    /// One frame on (true) or back, round the ends of the animation.
    Step(bool),
    /// To the next or previous drawing of the active layer.
    Drawing(bool),
    First,
    Last,
    Loop,
    /// Onion skin of the active layer on or off.
    Onion,
    /// How onion skins look.
    Skins(Onion),
    Cmd(Cmd),
}

/// Playback: when it began, on which frame, and the drawings ready as textures.
struct Player {
    t0: Instant,
    from: u32,
    ready: Ready,
}

#[derive(Clone, Copy)]
enum Drag {
    Scrub,
    /// Layer, the drawing's first frame, the frame pressed and the one under the pointer.
    Key(u64, u32, u32, u32),
    /// Layer, the drawing's first frame and how long it stays now.
    Hold(u64, u32, u32),
}

#[derive(Default)]
pub struct Timeline {
    pub open: bool,
    play: Option<Player>,
    drag: Option<Drag>,
    /// Frame rate, start, end, hold and the onion skin's numbers while being typed or
    /// dragged.
    edit: [Option<u32>; 7],
    /// The frame last scrolled to.
    seen: u32,
    /// The numbers (hold, range, speed) on a row of their own, when they do not fit beside
    /// the buttons; and how wide they were last time.
    two_rows: bool,
    numbers_w: f32,
}

impl Timeline {
    pub fn new(open: bool) -> Timeline {
        Timeline { open, ..Default::default() }
    }
}

const CELL: f32 = 14.0;
/// Height of a header row.
const HEAD: f32 = 34.0;
const ROW: f32 = 22.0;
const RULER: f32 = 18.0;
const NAMES: f32 = 132.0;
const MAX_ROWS: usize = 6;

/// Frame shown `n` frames after `from`; None when a run without loop is over.
fn frame_after(a: &Anim, from: u32, n: u64) -> Option<u32> {
    let len = (a.end + 1 - a.start) as u64;
    let at = (from - a.start) as u64 + n;
    if !a.looped && at >= len {
        return None;
    }
    Some(a.start + (at % len) as u32)
}

/// Commands that only change the view leave playback running.
fn keeps_playing(a: &Action) -> bool {
    use Action as A;
    matches!(
        a,
        A::Time(Act::Play | Act::Loop | Act::Show) | A::Fit | A::ActualSize | A::ZoomIn | A::ZoomOut | A::RotateBy(_) | A::ResetRotation | A::FlipView | A::ToggleUi | A::ToggleDock | A::FocusMode | A::Theme(_)
    )
}

impl App {
    pub fn playing(&self) -> bool {
        self.timeline.play.is_some()
    }

    pub(crate) fn stop_playing(&mut self) {
        self.timeline.play = None;
        self.canvas.skins.paused = false;
    }

    /// Editing stops playback on the frame shown.
    pub(crate) fn play_yields_to(&mut self, a: &Action) {
        if self.playing() && !keeps_playing(a) {
            self.stop_playing();
        }
    }

    pub(crate) fn play_yields_to_press(&mut self, p: &Pointer) {
        if self.playing() && matches!(p.src, Src::Pen | Src::Mouse(winit::event::MouseButton::Left)) && !self.view_keys_down() {
            self.stop_playing();
        }
    }

    /// Shows the frame that is due. Called at the start of every redraw.
    pub(crate) fn play_tick(&mut self) {
        let (Some(p), Some(a)) = (&mut self.timeline.play, self.canvas.anim.as_deref()) else { return };
        let n = (p.t0.elapsed().as_secs_f64() * a.fps as f64) as u64;
        match frame_after(a, p.from, n) {
            Some(f) if f != a.frame => self.canvas.play_show(&self.gpu, f, &mut p.ready),
            Some(_) => {}
            None => {
                let end = a.end;
                self.stop_playing();
                self.canvas.anim_goto(&self.gpu, end);
                self.say_frame();
            }
        }
    }

    /// After a frame is on screen: unpacks what comes next for a few milliseconds and says
    /// when the next frame is due. None while nothing plays.
    pub fn play_due(&mut self) -> Option<Instant> {
        let p = self.timeline.play.as_mut()?;
        let a = self.canvas.anim.as_deref()?;
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_millis(6) && self.canvas.play_prepare(&self.gpu, &mut p.ready) {}
        let n = (p.t0.elapsed().as_secs_f64() * a.fps as f64) as u64;
        Some(p.t0 + Duration::from_secs_f64((n + 1) as f64 / a.fps as f64) + Duration::from_micros(200))
    }

    /// Video memory of the drawings kept ready while playing.
    pub fn play_bytes(&self) -> u64 {
        self.timeline.play.as_ref().map_or(0, |p| p.ready.bytes())
    }

    pub(crate) fn time_act(&mut self, act: Act) {
        if act == Act::Show {
            self.timeline.open = !self.timeline.open;
            self.settings.set("timeline", self.timeline.open as u8);
            return;
        }
        // Not under a pen that is down or a dialog that shows a preview of this frame.
        if !self.pointer_idle() || self.canvas.preview.is_some() || !matches!(self.dialog, Dialog::None) {
            return;
        }
        if let Act::Cmd(c) = act {
            if matches!(c, Cmd::New | Cmd::Animate | Cmd::Duplicate) && !self.timeline.open {
                self.time_act(Act::Show);
            }
            match self.canvas.anim_cmd(&self.gpu, c) {
                Ok(()) => self.say_frame(),
                Err(e) => self.say(e),
            }
            return;
        }
        // Without frames the arrow keys do nothing.
        let Some(a) = self.canvas.anim.as_deref().cloned().filter(|_| self.canvas.animated()) else { return };
        let to = match act {
            Act::Play => {
                if self.playing() {
                    self.stop_playing();
                    self.say_frame();
                } else if a.end > a.start {
                    // The frame of the last command would stand still while the frames run.
                    self.status.clear();
                    self.canvas.anim_stash(&self.gpu);
                    let from = if a.frame < a.start || a.frame > a.end || (!a.looped && a.frame == a.end) { a.start } else { a.frame };
                    self.canvas.skins.paused = true;
                    self.timeline.play = Some(Player { t0: Instant::now(), from, ready: Ready::default() });
                } else {
                    self.say("Only one frame to play. New frame adds another");
                }
                return;
            }
            Act::Loop => {
                // The clock starts over, or a changed loop would jump to another frame.
                if let Some(p) = &mut self.timeline.play {
                    (p.t0, p.from) = (Instant::now(), a.frame);
                }
                if let Some(a) = &mut self.canvas.anim {
                    a.looped = !a.looped;
                }
                return;
            }
            Act::Onion => {
                let i = self.canvas.active;
                let Some(on) = self.canvas.active_layer().and_then(|l| l.track.as_ref()).map(|t| !t.onion) else {
                    self.say("The active layer has no frames");
                    return;
                };
                self.canvas.set_onion(i, on);
                self.say(if on { "Onion skin on" } else { "Onion skin off" });
                return;
            }
            Act::Skins(o) => {
                if let Some(a) = &mut self.canvas.anim {
                    a.onion = o;
                }
                return;
            }
            Act::Goto(f) => f,
            Act::First => a.start,
            Act::Last => a.end,
            Act::Step(true) => if a.frame >= a.end { a.start } else { a.frame + 1 },
            Act::Step(false) => if a.frame <= a.start { a.end } else { a.frame - 1 },
            Act::Drawing(on) => {
                let Some(t) = self.canvas.active_layer().and_then(|l| l.track.as_ref()) else {
                    self.say("The active layer has no frames");
                    return;
                };
                let next = if on { t.keys.iter().find(|k| k.at > a.frame) } else { t.keys.iter().rev().find(|k| k.at < a.frame) };
                match next {
                    Some(k) => k.at,
                    None => return,
                }
            }
            Act::Show | Act::Cmd(_) => return,
        };
        self.canvas.anim_goto(&self.gpu, to);
        self.say_frame();
    }

    fn say_frame(&mut self) {
        if let Some(a) = self.canvas.anim.as_deref().filter(|_| self.canvas.animated()) {
            self.say(format!("Frame {} of {}", a.frame + 1, a.end + 1));
        }
    }

    /// The Animation submenu.
    pub(crate) fn animation_menu(&mut self, ui: &mut Ui) {
        let c = |c| Action::Time(Act::Cmd(c));
        let animated = self.canvas.active_layer().is_some_and(|l| l.track.is_some());
        self.item(ui, "New frame", "", c(Cmd::New));
        self.item(ui, "Duplicate frame", "", c(Cmd::Duplicate));
        self.item(ui, "Delete frame", "", c(Cmd::Delete));
        self.item(ui, "Move frame earlier", "", c(Cmd::Swap(false)));
        self.item(ui, "Move frame later", "", c(Cmd::Swap(true)));
        self.item(ui, "Hold frame longer", "", c(Cmd::Hold(true)));
        self.item(ui, "Hold frame shorter", "", c(Cmd::Hold(false)));
        ui.separator();
        self.item(ui, "Play or stop", "", Action::Time(Act::Play));
        self.item(ui, "Next frame", "", Action::Time(Act::Step(true)));
        self.item(ui, "Previous frame", "", Action::Time(Act::Step(false)));
        self.item(ui, "Next drawing", "", Action::Time(Act::Drawing(true)));
        self.item(ui, "Previous drawing", "", Action::Time(Act::Drawing(false)));
        self.item(ui, "First frame", "", Action::Time(Act::First));
        self.item(ui, "Last frame", "", Action::Time(Act::Last));
        ui.separator();
        self.item(ui, "Onion skin", "", Action::Time(Act::Onion));
        self.item(ui, if animated { "Stop animating the layer" } else { "Animate the layer" }, "", c(Cmd::Animate));
    }

    /// The dock area between the picture and the status bar.
    pub(crate) fn timeline_panel(&mut self, ui: &mut Ui) {
        if !self.timeline.open {
            return;
        }
        let rows: Vec<usize> = (0..self.canvas.layers.len()).rev().filter(|&i| self.canvas.layers[i].track.is_some()).collect();
        let shown = rows.len().clamp(1, MAX_ROWS) as f32;
        // Header, ruler, rows and the scroll bar.
        let h = HEAD * if self.timeline.two_rows { 2.0 } else { 1.0 } + RULER + shown * ROW + 12.0;
        let t = th();
        let r = egui::Panel::bottom("timeline")
            .resizable(false)
            .exact_size(h)
            .frame(egui::Frame::new().fill(t.panel).inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 0 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                let top = ui.max_rect().expand2(vec2(8.0, 0.0));
                ui.painter().with_clip_rect(top).hline(top.x_range(), top.min.y + 0.5, Stroke::new(1.0, t.line));
                ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                self.timeline_header(ui);
                self.timeline_grid(ui, &rows);
            })
            .response
            .rect;
        self.ui.area_rects.push((crate::ui::AREA_TIMELINE, r));
    }

    fn timeline_header(&mut self, ui: &mut Ui) {
        let doc = self.canvas.anim.as_deref().cloned().filter(|_| self.canvas.animated());
        let hold = doc.as_ref().and_then(|a| {
            let t = self.canvas.active_layer()?.track.as_ref()?;
            Some(t.hold(t.index_at(a.frame), a.end))
        });
        let two = self.timeline.two_rows;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), HEAD), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let play = if self.playing() { Glyph::Pause } else { Glyph::Play };
            let buttons = [
                (Glyph::First, "First frame", Act::First),
                (Glyph::Back, "Previous frame", Act::Step(false)),
                (play, "Play or stop", Act::Play),
                (Glyph::Next, "Next frame", Act::Step(true)),
                (Glyph::Last, "Last frame", Act::Last),
                (Glyph::Loop, "Play in a loop", Act::Loop),
                (Glyph::New, "New frame", Act::Cmd(Cmd::New)),
                (Glyph::Copy, "Duplicate frame", Act::Cmd(Cmd::Duplicate)),
                (Glyph::Delete, "Delete frame", Act::Cmd(Cmd::Delete)),
            ];
            for (k, (g, name, act)) in buttons.into_iter().enumerate() {
                if k == 6 {
                    ui.add_space(8.0);
                }
                let on = act == Act::Loop && doc.as_ref().is_some_and(|a| a.looped);
                let r = theme::draw_button(ui, 26.0, on, |p, r, col| glyph(p, r, g, col)).tip(self.ka(name, Action::Time(act)));
                if k == 0 && self.ui.area_req == Some(crate::ui::AREA_TIMELINE) {
                    self.ui.area_req = None;
                    r.request_focus();
                }
                if r.clicked() {
                    self.actions.push(Action::Time(act));
                }
            }
            if let Some(a) = &doc {
                let on = self.canvas.active_layer().and_then(|l| l.track.as_ref()).is_some_and(|t| t.onion);
                ui.add_space(8.0);
                let r = theme::draw_button(ui, 26.0, on, |p, r, col| glyph(p, r, Glyph::Onion, col)).tip(self.ka("Onion skin of the layer", Action::Time(Act::Onion)));
                if r.clicked() {
                    self.actions.push(Action::Time(Act::Onion));
                }
                let r = theme::icon_button(ui, theme::Icon::ChevronDown, 20.0, false, "Onion skin settings");
                egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.onion_settings(ui, a.onion));
            }
            ui.add_space(8.0);
            let Some(a) = &doc else {
                // Cut to the room there is, the whole sentence on hover.
                let hint = "New frame turns the active layer into an animated one. Every other layer stays as it is.";
                ui.add(egui::Label::new(egui::RichText::new(hint).color(th().text_dim)).truncate()).on_hover_text(hint);
                return;
            };
            // Room for the numbers beside the buttons? Decided from last frame's width.
            let room = ui.available_width();
            let fits = room >= self.timeline.numbers_w + 8.0;
            if two != !fits && self.timeline.numbers_w > 0.0 {
                self.timeline.two_rows = !fits;
                ui.ctx().request_repaint();
            }
            if !two {
                self.timeline_numbers(ui, a, hold);
            }
        });
        if two {
            if let Some(a) = &doc {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), HEAD), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.timeline_numbers(ui, a, hold);
                });
            }
        }
    }

    /// Hold, range and speed, then the frame and time where there is room for them.
    fn timeline_numbers(&mut self, ui: &mut Ui, a: &crate::anim::Anim, hold: Option<u32>) {
        {
            let x0 = ui.cursor().min.x;
            ui.spacing_mut().item_spacing.x = 4.0;
            let edit = &mut self.timeline.edit;
            let mut cmd = None;
            if let Some(h) = hold {
                ui.label("Hold");
                cmd = number(ui, &mut edit[3], h, 1..=MAX_FRAMES, "How many frames the drawing stays").map(Cmd::SetHold);
            }
            ui.label("Range");
            if let Some(v) = number(ui, &mut edit[1], a.start + 1, 1..=a.end + 1, "First frame that plays and exports") {
                cmd = Some(Cmd::Range(v - 1, a.end));
            }
            ui.label("to");
            if let Some(v) = number(ui, &mut edit[2], a.end + 1, a.start + 1..=MAX_FRAMES, "Last frame that plays and exports") {
                cmd = Some(Cmd::Range(a.start, v - 1));
            }
            ui.label("Frames per second");
            if let Some(v) = number(ui, &mut edit[0], a.fps, 1..=MAX_FPS, "Speed of the animation") {
                cmd = Some(Cmd::Fps(v));
            }
            if let Some(c) = cmd {
                self.actions.push(Action::Time(Act::Cmd(c)));
            }
            let w = ui.min_rect().max.x.max(ui.cursor().min.x) - x0;
            if (w - self.timeline.numbers_w).abs() > 0.5 {
                self.timeline.numbers_w = w;
                ui.ctx().request_repaint();
            }
            // Only where it fits: in a narrow window the status bar says the frame anyway.
            let text = format!("Frame {}   {:.2} s", a.frame + 1, a.frame.saturating_sub(a.start) as f32 / a.fps as f32);
            let font = egui::TextStyle::Body.resolve(ui.style());
            let need = ui.painter().layout_no_wrap(text.clone(), font, th().text_dim).size().x + 16.0;
            if ui.available_width() >= need {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(text).color(th().text_dim));
                });
            }
        }
    }

    fn onion_settings(&mut self, ui: &mut Ui, now: Onion) {
        // One column for the names, so the fields line up.
        const LABEL_W: f32 = 60.0;
        let mut o = now;
        // A menu draws its widgets without frames; the number fields keep theirs.
        ui.style_mut().visuals.widgets = ui.ctx().global_style().visuals.widgets.clone();
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (k, name) in ["Before", "After"].into_iter().enumerate() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(LABEL_W, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(LABEL_W);
                    ui.label(name);
                });
                if let Some(n) = number(ui, &mut self.timeline.edit[4 + k], o.count[k], 0..=MAX_SIDE, "How many drawings show") {
                    o.count[k] = n;
                }
                let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                let [red, green, blue] = o.tint[k];
                ui.painter().rect_filled(r.shrink(2.0), CornerRadius::same(theme::RADIUS), Color32::from_rgb(red, green, blue));
                if resp.tip("Tint. Click to use the brush colour").clicked() {
                    o.tint[k] = self.color.map(|v| (v * 255.0).round() as u8);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(LABEL_W, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(LABEL_W);
                    ui.label("Opacity");
                });
            if let Some(n) = number(ui, &mut self.timeline.edit[6], o.opacity, 5..=100, "Of the nearest drawing, in percent") {
                o.opacity = n;
            }
            ui.label("%");
        });
        if o != now {
            self.actions.push(Action::Time(Act::Skins(o)));
        }
    }

    fn timeline_grid(&mut self, ui: &mut Ui, rows: &[usize]) {
        let Some(a) = self.canvas.anim.as_deref().cloned().filter(|_| !rows.is_empty()) else { return };
        let t = th();
        let tall = rows.len() > MAX_ROWS;
        // Without this egui makes it at least 64 points high and the panel overflows.
        egui::ScrollArea::vertical().id_salt("timeline rows").min_scrolled_height(0.0).auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let height = RULER + rows.len() as f32 * ROW;
                let (names, resp) = ui.allocate_exact_size(vec2(NAMES, height), Sense::click());
                let p = ui.painter_at(names);
                for (k, &i) in rows.iter().enumerate() {
                    let l = &self.canvas.layers[i];
                    let r = Rect::from_min_size(names.min + vec2(0.0, RULER + k as f32 * ROW), vec2(NAMES, ROW));
                    if i == self.canvas.active {
                        p.rect_filled(r, CornerRadius::same(theme::RADIUS), t.select);
                    }
                    let g = ui.painter().layout_job(egui::text::LayoutJob {
                        wrap: egui::text::TextWrapping::truncate_at_width(NAMES - 32.0),
                        ..egui::text::LayoutJob::simple_singleline(l.name.clone(), FontId::proportional(theme::SMALL), if l.visible { t.text } else { t.text_dim })
                    });
                    p.galley(pos2(r.min.x + 6.0, r.center().y - g.size().y * 0.5), g, t.text);
                    let on = l.track.as_ref().is_some_and(|t| t.onion);
                    glyph(&p, Rect::from_center_size(pos2(r.max.x - 12.0, r.center().y), vec2(12.0, 12.0)), Glyph::Onion, if on { t.accent } else { t.text_dim.gamma_multiply(0.6) });
                }
                if let Some(&i) = resp.interact_pointer_pos().filter(|_| resp.clicked()).and_then(|q| rows.get(((q.y - names.min.y - RULER) / ROW).max(0.0) as usize)) {
                    self.canvas.active = i;
                    self.canvas.edit_mask = false;
                    if resp.interact_pointer_pos().is_some_and(|q| q.x > names.max.x - 22.0) {
                        self.actions.push(Action::Time(Act::Onion));
                    }
                }
                let bar = if tall { 12.0 } else { 0.0 };
                egui::ScrollArea::horizontal().id_salt("timeline frames").auto_shrink([false, true]).max_width(ui.available_width() - bar).show(ui, |ui| {
                    self.timeline_frames(ui, rows, &a, height);
                });
            });
        });
    }

    fn timeline_frames(&mut self, ui: &mut Ui, rows: &[usize], a: &Anim, height: f32) {
        let t = th();
        // Room after the end to drag frames into.
        let last = rows.iter().filter_map(|&i| self.canvas.layers[i].track.as_ref()).filter_map(|t| t.keys.last()).map(|k| k.at).max().unwrap_or(0);
        let cols = a.end.max(last).max(a.frame) + 1 + 24;
        let width = (cols as f32 * CELL).max(ui.available_width());
        let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
        let x = |f: u32| rect.min.x + f as f32 * CELL;
        let frame_at = |q: Pos2| (((q.x - rect.min.x) / CELL).max(0.0) as u32).min(MAX_FRAMES);
        if self.timeline.seen != a.frame {
            self.timeline.seen = a.frame;
            let at = Rect::from_min_size(pos2(x(a.frame) - CELL, rect.min.y), vec2(CELL * 3.0, height));
            ui.scroll_to_rect_animation(at, None, egui::style::ScrollAnimation::none());
        }

        // A press picks the row's layer and the frame; what a drag then does depends on
        // where it began.
        let press = resp.interact_pointer_pos();
        if let Some(q) = press.filter(|_| resp.drag_started() || resp.clicked() || resp.secondary_clicked()) {
            // A drag starts where the button went down, not where it was noticed.
            let q = if resp.drag_started() { ui.input(|i| i.pointer.press_origin()).unwrap_or(q) } else { q };
            let f = frame_at(q);
            let row = ((q.y - rect.min.y - RULER) / ROW).floor();
            let mut go = f;
            self.timeline.drag = Some(Drag::Scrub);
            if let Some(&i) = (row >= 0.0).then(|| rows.get(row as usize)).flatten() {
                self.canvas.active = i;
                self.canvas.edit_mask = false;
                let l = &self.canvas.layers[i];
                if let Some(tr) = &l.track {
                    let k = tr.index_at(f);
                    let (at, n) = (tr.keys[k].at, tr.hold(k, a.end));
                    if (x(at + n) - q.x).abs() < 4.0 && f >= at {
                        self.timeline.drag = Some(Drag::Hold(l.id, at, n));
                        go = at;
                    } else if (at..at + n).contains(&f) {
                        self.timeline.drag = Some(Drag::Key(l.id, at, f, f));
                    }
                }
            }
            self.actions.push(Action::Time(Act::Goto(go)));
            if !resp.drag_started() {
                self.timeline.drag = None;
            }
        }
        if let (Some(q), true) = (press, resp.dragged()) {
            let f = frame_at(q);
            match &mut self.timeline.drag {
                Some(Drag::Scrub) if f != a.frame => self.actions.push(Action::Time(Act::Goto(f))),
                Some(Drag::Key(_, _, _, to)) => *to = f,
                Some(Drag::Hold(_, at, n)) => *n = (((q.x - x(*at)) / CELL).round() as i32).max(1) as u32,
                _ => {}
            }
        }
        if resp.drag_stopped() {
            let cmd = match self.timeline.drag.take() {
                Some(Drag::Key(_, at, from, to)) => Some(Cmd::Move(at, (at + to).saturating_sub(from))),
                Some(Drag::Hold(_, _, n)) => Some(Cmd::SetHold(n)),
                _ => None,
            };
            self.actions.extend(cmd.map(|c| Action::Time(Act::Cmd(c))));
        }
        resp.context_menu(|ui| self.animation_menu(ui));

        let clip = ui.clip_rect().intersect(rect);
        let p = ui.painter_at(clip);
        let seen = frame_at(clip.left_top())..=frame_at(clip.right_top()) + 1;
        // Ruler: a tick per frame, a number every five.
        let ruler = Rect::from_min_size(rect.min, vec2(width, RULER));
        p.rect_filled(ruler, CornerRadius::ZERO, t.chrome);
        for f in seen.clone() {
            let five = f == 0 || (f + 1) % 5 == 0;
            p.vline(x(f), (ruler.max.y - if five { 6.0 } else { 3.0 })..=ruler.max.y, Stroke::new(1.0, t.line));
            if five {
                p.text(pos2(x(f) + 3.0, ruler.min.y + 1.0), Align2::LEFT_TOP, f + 1, FontId::proportional(10.0), t.text_dim);
            }
        }
        for (r, &i) in rows.iter().enumerate() {
            let l = &self.canvas.layers[i];
            let Some(tr) = &l.track else { continue };
            let y = rect.min.y + RULER + r as f32 * ROW;
            let active = i == self.canvas.active;
            let shown = tr.index_at(a.frame);
            let mut shift = 0i64;
            for (k, key) in tr.keys.iter().enumerate() {
                let (mut at, mut n) = (key.at, tr.hold(k, a.end));
                at = (at as i64 + shift) as u32;
                let mut lifted = false;
                match self.timeline.drag {
                    Some(Drag::Hold(id, from, to)) if id == l.id && from == key.at => {
                        shift = to as i64 - n as i64;
                        n = to;
                    }
                    Some(Drag::Key(id, from, f0, f1)) if id == l.id && from == key.at => {
                        at = (from + f1).saturating_sub(f0);
                        lifted = f0 != f1;
                    }
                    _ => {}
                }
                if at > *seen.end() || at + n < *seen.start() {
                    continue;
                }
                let b = Rect::from_min_max(pos2(x(at) + 0.5, y + 2.0), pos2(x(at + n) - 0.5, y + ROW - 2.0));
                let on = active && k == shown;
                p.rect_filled(b, CornerRadius::same(3), if on { t.accent } else if active { t.pressed } else { t.raised });
                p.rect_stroke(b, CornerRadius::same(3), Stroke::new(1.0, if lifted { t.accent } else { t.line }), StrokeKind::Inside);
                // Filled dot: something is drawn. Ring: empty. The drawing being worked on
                // may have changed since it was packed, so it counts as drawn.
                let c = pos2(x(at) + CELL * 0.5, b.center().y);
                let col = if on { t.on_accent } else { t.text_dim };
                if key.cel.rect.is_empty() && !tr.changed(l.rev, key.id) {
                    p.circle_stroke(c, 2.5, Stroke::new(1.0, col));
                } else {
                    p.circle_filled(c, 3.0, col);
                }
            }
        }
        // Frames outside the range are dimmed, the playhead goes over everything.
        let dim = t.panel.gamma_multiply(0.6);
        p.rect_filled(Rect::from_min_max(rect.min, pos2(x(a.start), rect.max.y)), CornerRadius::ZERO, dim);
        p.rect_filled(Rect::from_min_max(pos2(x(a.end + 1), rect.min.y), rect.max), CornerRadius::ZERO, dim);
        let head = Rect::from_min_size(pos2(x(a.frame), rect.min.y), vec2(CELL, RULER));
        p.rect_filled(head.shrink(1.0), CornerRadius::same(3), t.accent);
        p.vline(head.center().x, head.max.y..=rect.max.y, Stroke::new(1.0, t.accent));
    }
}

/// A number box that reports once, when it is let go or left.
fn number(ui: &mut Ui, slot: &mut Option<u32>, now: u32, range: std::ops::RangeInclusive<u32>, tip: &str) -> Option<u32> {
    let mut v = slot.unwrap_or(now);
    let r = ui.add(egui::DragValue::new(&mut v).range(range).speed(0.15));
    if r.changed() {
        *slot = Some(v);
    }
    let busy = r.dragged() || r.has_focus();
    r.tip(tip);
    slot.take_if(|_| !busy).filter(|v| *v != now)
}

#[derive(Clone, Copy)]
enum Glyph {
    First,
    Back,
    Play,
    Pause,
    Next,
    Last,
    Loop,
    New,
    Copy,
    Delete,
    Onion,
}

fn glyph(p: &Painter, r: Rect, g: Glyph, col: Color32) {
    let ppp = p.ctx().pixels_per_point();
    let s = Stroke::new(theme::crisp_width(ppp), col);
    let at = |x: f32, y: f32| pos2(r.min.x + r.width() * x, r.min.y + r.height() * y);
    let tri = |a: Pos2, b: Pos2, c: Pos2| {
        p.add(Shape::convex_polygon(vec![a, b, c], col, Stroke::NONE));
    };
    match g {
        Glyph::Play => tri(at(0.2, 0.05), at(0.95, 0.5), at(0.2, 0.95)),
        Glyph::Pause => {
            for x in [0.18, 0.6] {
                p.rect_filled(Rect::from_min_max(at(x, 0.1), at(x + 0.24, 0.9)), CornerRadius::ZERO, col);
            }
        }
        Glyph::Next | Glyph::Last => {
            tri(at(0.1, 0.15), at(0.7, 0.5), at(0.1, 0.85));
            p.line_segment([at(0.85, 0.15), at(0.85, 0.85)], s);
            if matches!(g, Glyph::Last) {
                p.line_segment([at(1.05, 0.15), at(1.05, 0.85)], s);
            }
        }
        Glyph::Back | Glyph::First => {
            tri(at(0.9, 0.15), at(0.3, 0.5), at(0.9, 0.85));
            p.line_segment([at(0.15, 0.15), at(0.15, 0.85)], s);
            if matches!(g, Glyph::First) {
                p.line_segment([at(-0.05, 0.15), at(-0.05, 0.85)], s);
            }
        }
        Glyph::Loop => {
            p.rect_stroke(Rect::from_min_max(at(0.05, 0.22), at(0.95, 0.8)), CornerRadius::same(4), s, StrokeKind::Middle);
            tri(at(0.45, 0.02), at(0.75, 0.22), at(0.45, 0.42));
        }
        Glyph::Onion => {
            p.circle_stroke(at(0.36, 0.5), r.width() * 0.34, s);
            p.circle_filled(at(0.66, 0.5), r.width() * 0.34, col);
        }
        Glyph::New | Glyph::Copy | Glyph::Delete => {
            p.rect_stroke(Rect::from_min_max(at(0.08, 0.1), at(0.92, 0.9)), CornerRadius::same(2), s, StrokeKind::Middle);
            match g {
                Glyph::New => {
                    p.line_segment([at(0.5, 0.3), at(0.5, 0.7)], s);
                    p.line_segment([at(0.3, 0.5), at(0.7, 0.5)], s);
                }
                Glyph::Copy => {
                    p.circle_filled(at(0.5, 0.5), r.width() * 0.16, col);
                }
                _ => {
                    p.line_segment([at(0.3, 0.5), at(0.7, 0.5)], s);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_runs_round_the_range_or_stops() {
        let mut a = Anim { fps: 12, frame: 0, start: 2, end: 5, ..Default::default() };
        assert_eq!([0, 1, 3, 4, 9].map(|n| frame_after(&a, 2, n)), [2, 3, 5, 2, 3].map(Some));
        assert_eq!(frame_after(&a, 4, 2), Some(2));
        a.looped = false;
        assert_eq!([0, 3, 4].map(|n| frame_after(&a, 2, n)), [Some(2), Some(5), None]);
    }
}
