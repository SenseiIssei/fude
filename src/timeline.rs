//! The timeline: a dock area under the picture with one row per animated layer, playback,
//! and the commands behind the keys. Closed by default; the animation itself is in anim.rs.

use std::time::{Duration, Instant};

use egui::{pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui};

use crate::anim::{Anim, Cmd, Ready, MAX_FPS, MAX_FRAMES};
use crate::app::{Action, App, Dialog, Pointer, Src};
use crate::frameops::{Clip, Edit, MARK_COLORS, Pick};
use crate::motion::{Ease, Pose};
use crate::onion::{Onion, MAX_SIDE};
use crate::sound::{Playing, Scrub, Sound, Waves};
use crate::theme::{self, th, Tip};
use crate::tracks::{Drag, Line, MAX_ROWS, ROW, RULER};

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
    /// On the picked frames, or on the one shown.
    Edit(Edit),
    /// Every frame of the row (false) or of all rows.
    PickAll(bool),
    Copy,
    Cut,
    Paste,
    /// Opens the window for the picked frames' names.
    Name,
    /// The playhead was let go.
    ScrubEnd,
    /// Puts a keyframe where the playhead is, or takes it away.
    Keyframe,
    /// Keyframe with this pose or curve on a layer, 0 for the camera.
    Pose(u64, Pose),
    Ease(u64, Ease),
    /// Layers where their keyframes put them, or where they were painted.
    ShowMotion,
    /// Adds a camera, or takes it away.
    Camera,
    /// Picks a sound file.
    Sound,
    NoSound,
    Mute,
    SoundAt(i32),
    Volume(u32),
}

/// Playback: when it began, on which frame, and the drawings ready as textures.
struct Player {
    t0: Instant,
    from: u32,
    ready: Ready,
    sound: Option<Playing>,
}

impl Player {
    /// The sound device takes a moment to start. One that never does holds nothing up.
    fn waits(&self) -> bool {
        self.sound.as_ref().is_some_and(|s| s.zero().is_none()) && self.t0.elapsed() < Duration::from_secs(1)
    }
}

#[derive(Default)]
pub struct Timeline {
    pub open: bool,
    play: Option<Player>,
    pub(crate) drag: Option<Drag>,
    /// What is picked, and where a range begins.
    pub picks: Vec<Pick>,
    pub(crate) anchor: Option<Pick>,
    clip: Clip,
    /// The camera is picked instead of the active layer.
    pub camera: bool,
    /// Drawings kept as textures while the playhead is dragged.
    ready: Option<Ready>,
    pub(crate) waves: Waves,
    scrub: Scrub,
    /// Frame rate, start, end, hold, the onion skin's numbers and the volume while being
    /// typed or dragged.
    edit: [Option<u32>; 9],
    /// Width and height of a pose change together.
    pub(crate) uneven: bool,
    /// The curve being dragged.
    pub(crate) curve: Option<[f32; 4]>,
    /// The frame last scrolled to.
    pub(crate) seen: u32,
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

/// Height of a header row.
const HEAD: f32 = 34.0;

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
    /// Video memory of the drawings kept while the playhead is dragged.
    pub fn ready_bytes(&self) -> u64 {
        self.timeline.ready.as_ref().map_or(0, |r| r.bytes())
    }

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
        // The ear notices a gap, the eye does not: the frames follow the sound.
        if let Some(z) = p.sound.as_ref().and_then(|s| s.zero()) {
            let off = z.max(p.t0) - z.min(p.t0);
            if off > Duration::from_millis(12) {
                p.t0 = z;
            }
        }
        if let Some(e) = p.sound.as_ref().and_then(|s| s.error()) {
            p.sound = None;
            self.say(e);
            return;
        }
        // Without this the first frames would go by and come again once the sound is there.
        if p.waits() {
            return;
        }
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
        if p.waits() {
            return Some(Instant::now() + Duration::from_millis(5));
        }
        let n = (p.t0.elapsed().as_secs_f64() * a.fps as f64) as u64;
        Some(p.t0 + Duration::from_secs_f64((n + 1) as f64 / a.fps as f64) + Duration::from_micros(200))
    }

    /// When the first moment of the sound was heard, for the self test.
    pub(crate) fn heard_from(&self) -> Option<Instant> {
        self.timeline.play.as_ref()?.sound.as_ref()?.zero()
    }

    /// Video memory of the drawings kept ready while playing.
    pub fn play_bytes(&self) -> u64 {
        self.timeline.play.as_ref().map_or(0, |p| p.ready.bytes()) + self.timeline.ready.as_ref().map_or(0, |r| r.bytes())
    }

    /// The sound from the first frame on, going round with the frames.
    fn sound_from(&self, a: &Anim, f: u32) -> Option<Playing> {
        let clip = a.more.sound.as_ref()?.clip(a.start, a.fps)?;
        let len = (a.end + 1 - a.start) as f64 / a.fps as f64;
        Some(Playing::start(clip, f.saturating_sub(a.start) as f64 / a.fps as f64, a.looped.then_some(len)))
    }

    /// The sound at a frame, while going through them by hand.
    fn hear(&mut self, f: u32) {
        let Some(a) = self.canvas.anim.as_deref() else { return };
        let Some(clip) = a.more.sound.as_ref().and_then(|s| s.clip(a.start, a.fps)) else { return };
        let at = (f as f64 - a.start as f64) / a.fps as f64;
        self.timeline.scrub.hear(clip, at);
    }

    /// Runs a command that changes the timeline and says what went wrong.
    fn time_try(&mut self, r: Result<(), &'static str>) {
        match r {
            Ok(()) => self.say_frame(),
            Err(e) => self.say(e),
        }
    }

    /// What the motion panel and its keys mean: the camera or the active layer.
    pub(crate) fn motion_target(&self) -> u64 {
        if self.timeline.camera { 0 } else { self.canvas.active_layer().map_or(0, |l| l.id) }
    }

    /// The commands of the timeline that need more than the canvas.
    fn time_edit(&mut self, act: Act) {
        match act {
            Act::Edit(e) => {
                let picks = std::mem::take(&mut self.timeline.picks);
                match self.canvas.anim_edit(&self.gpu, e, &picks) {
                    Ok(now) => {
                        // Without a selection there is none afterwards either.
                        self.timeline.picks = if picks.is_empty() { picks } else { now };
                        self.say_frame();
                    }
                    Err(e) => {
                        self.timeline.picks = picks;
                        self.say(e);
                    }
                }
            }
            Act::PickAll(all) => {
                let shown = self.canvas.pick_shown();
                let rows = self.canvas.anim_rows();
                let rows = rows.into_iter().filter(|&(l, r)| all || if self.timeline.camera { l == 0 } else { shown.is_some_and(|p| (p.layer, p.row) == (l, r)) });
                self.timeline.picks = rows.flat_map(|(layer, row)| self.canvas.row_places(layer, row).into_iter().map(move |k| Pick { layer, row, key: k.0 })).collect();
            }
            Act::Copy | Act::Cut => {
                self.timeline.clip = self.canvas.anim_copy(&self.gpu, &self.timeline.picks);
                if act == Act::Cut {
                    self.time_edit(Act::Edit(Edit::Delete(false)));
                } else {
                    self.say("Frames copied");
                }
            }
            Act::Paste => match self.canvas.anim_paste(&self.gpu, &self.timeline.clip) {
                Ok(now) => self.timeline.picks = now,
                Err(e) => self.say(e),
            },
            Act::Name => {
                let p = self.timeline.picks.first().copied().or_else(|| self.canvas.pick_shown());
                let Some(k) = p.and_then(|p| self.canvas.key_of(&p)) else { return self.say("Only drawings have names") };
                self.dialog = Dialog::FrameName { name: k.name.as_deref().unwrap_or("").into() };
            }
            Act::Keyframe => {
                let id = self.motion_target();
                let shown = self.canvas.pose_of(id);
                let r = self.canvas.motion_edit(&self.gpu, id, "Keyframe", |m, f| match m.keys.iter().position(|k| k.at == f) {
                    Some(k) => {
                        m.keys.remove(k);
                    }
                    None => {
                        m.set(f, shown);
                    }
                });
                self.time_try(r);
            }
            Act::Pose(id, pose) => {
                let r = self.canvas.motion_set(&self.gpu, id, pose);
                self.time_try(r);
            }
            Act::Ease(id, ease) => {
                let r = self.canvas.motion_edit(&self.gpu, id, "Keyframe curve", |m, f| {
                    if !m.keys.is_empty() {
                        let k = m.index_at(f);
                        m.keys[k].ease = ease;
                    }
                });
                self.time_try(r);
            }
            Act::ShowMotion => {
                self.canvas.posed.off = !self.canvas.posed.off;
                self.say(if self.canvas.posed.off { "Layers stand where they were painted" } else { "Layers move with their keyframes" });
            }
            Act::Camera => {
                let on = self.canvas.anim.as_ref().is_some_and(|a| a.more.camera.is_some());
                let r = self.canvas.motion_edit(&self.gpu, 0, if on { "Delete camera" } else { "Camera" }, |m, f| {
                    if on {
                        m.keys.clear();
                    } else {
                        m.set(f, Pose::default());
                    }
                });
                self.timeline.camera = !on && r.is_ok();
                self.time_try(r);
            }
            Act::Sound => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Sound", &crate::sound::ENDINGS).pick_file() {
                    self.set_sound(p);
                }
            }
            Act::NoSound => {
                self.canvas.anim_doc_edit("Remove sound", |a| a.more.sound = None);
                self.timeline.waves = Waves::default();
            }
            Act::Mute | Act::SoundAt(_) | Act::Volume(_) => {
                let label = match act {
                    Act::Mute => "Mute sound",
                    Act::Volume(_) => "Sound volume",
                    _ => "Move sound",
                };
                self.canvas.anim_doc_edit(label, |a| {
                    let Some(s) = &mut a.more.sound else { return };
                    match act {
                        Act::Mute => s.muted = !s.muted,
                        Act::Volume(v) => s.volume = v.min(200),
                        Act::SoundAt(f) => s.at = f.clamp(-(MAX_FRAMES as i32) * 10, MAX_FRAMES as i32),
                        _ => {}
                    }
                });
            }
            _ => {}
        }
    }

    /// Lays a sound file under the animation, from its first frame on.
    pub(crate) fn set_sound(&mut self, path: std::path::PathBuf) {
        if let Err(e) = crate::mf::SoundReader::open(&path) {
            return self.say(format!("This sound cannot be used. {e}"));
        }
        self.canvas.anim_doc_edit("Sound", |a| {
            let at = a.start as i32;
            a.more.sound = Some(Sound { at, ..Sound::new(path) });
        });
        self.say("The document remembers where the sound file is. Keep both together");
    }

    pub(crate) fn time_act(&mut self, act: Act) {
        if act == Act::Show {
            self.timeline.open = !self.timeline.open;
            self.settings.set("timeline", self.timeline.open as u8);
            return;
        }
        if act == Act::ScrubEnd {
            self.timeline.ready = None;
            return;
        }
        // Not under a pen that is down or a dialog that shows a preview of this frame.
        if !self.pointer_idle() || self.canvas.preview.is_some() || !matches!(self.dialog, Dialog::None) {
            return;
        }
        if let Act::Cmd(c) = act {
            if matches!(c, Cmd::New | Cmd::Animate | Cmd::AnimateMask | Cmd::Duplicate) && !self.timeline.open {
                self.time_act(Act::Show);
            }
            match self.canvas.anim_cmd(&self.gpu, c) {
                Ok(()) => self.say_frame(),
                Err(e) => self.say(e),
            }
            return;
        }
        // Without frames the arrow keys do nothing.
        let Some(a) = self.canvas.anim.as_deref().cloned().filter(|_| self.canvas.animated()) else {
            if !matches!(act, Act::Step(_) | Act::First | Act::Last | Act::Goto(_) | Act::Drawing(_)) {
                self.say(crate::anim::NOT_ANIMATED);
            }
            return;
        };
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
                    let sound = self.sound_from(&a, from);
                    self.timeline.play = Some(Player { t0: Instant::now(), from, ready: Ready::default(), sound });
                } else {
                    self.say("Only one frame to play. New frame adds another");
                }
                return;
            }
            Act::Loop => {
                // The clock starts over, or a changed loop would jump to another frame.
                let sound = self.playing().then(|| self.sound_from(&Anim { looped: !a.looped, ..a.clone() }, a.frame)).flatten();
                if let Some(p) = &mut self.timeline.play {
                    (p.t0, p.from, p.sound) = (Instant::now(), a.frame, sound);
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
            act => return self.time_edit(act),
        };
        if matches!(self.timeline.drag, Some(Drag::Scrub)) {
            // Nothing is edited on the way, so what was packed stays right, and the textures
            // seen before are there again.
            let mut ready = self.timeline.ready.take().unwrap_or_else(|| {
                self.canvas.anim_stash(&self.gpu);
                Ready::default()
            });
            self.canvas.play_show(&self.gpu, to.min(MAX_FRAMES), &mut ready);
            self.timeline.ready = Some(ready);
        } else {
            self.timeline.ready = None;
            self.canvas.anim_goto(&self.gpu, to);
        }
        if to != a.frame {
            self.hear(to);
        }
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
        let e = |e| Action::Time(Act::Edit(e));
        self.item(ui, "Copy frames", "", Action::Time(Act::Copy));
        self.item(ui, "Cut frames", "", Action::Time(Act::Cut));
        self.item(ui, "Paste frames", "", Action::Time(Act::Paste));
        self.item(ui, "Select all frames of the layer", "", Action::Time(Act::PickAll(false)));
        self.item(ui, "Select all frames", "", Action::Time(Act::PickAll(true)));
        self.item(ui, "Reverse the selected frames", "", e(Edit::Reverse));
        self.item(ui, "Delete the selected frames", "", e(Edit::Delete(false)));
        self.item(ui, "Delete them and close the gap", "", e(Edit::Delete(true)));
        self.item(ui, "Name frames...", "", Action::Time(Act::Name));
        let now = self.timeline.picks.first().copied().or_else(|| self.canvas.pick_shown()).and_then(|p| self.canvas.key_of(&p)).map_or((0, false), |k| (k.mark, k.lit));
        self.item(ui, &tick(now.1, "On the light table"), "", e(Edit::Lit));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for m in 0..=MARK_COLORS.len() as u8 {
                let name = m.checked_sub(1).map_or("No colour", |m| MARK_COLORS[m as usize].0);
                let r = theme::draw_button(ui, 20.0, m == now.0, |p, r, col| match m.checked_sub(1) {
                    Some(m) => {
                        let [r8, g, b] = MARK_COLORS[m as usize].1;
                        p.rect_filled(r, CornerRadius::same(2), Color32::from_rgb(r8, g, b));
                    }
                    None => drop(p.line_segment([r.left_bottom(), r.right_top()], Stroke::new(1.5, col))),
                });
                if r.tip(name).clicked() {
                    self.actions.push(e(Edit::Mark(m)));
                    ui.close();
                }
            }
        });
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
        let masked = self.canvas.active_layer().and_then(|l| l.track.as_ref()).is_some_and(|t| t.mask.is_some());
        self.item(ui, if masked { "Stop animating the mask" } else { "Animate the mask" }, "", c(Cmd::AnimateMask));
        self.item(ui, "Keyframe here, or take it away", "", Action::Time(Act::Keyframe));
        self.item(ui, &tick(!self.canvas.posed.off, "Show motion"), "", Action::Time(Act::ShowMotion));
        let more = self.canvas.anim.as_deref().map(|a| (a.more.camera.is_some(), a.more.sound.is_some())).unwrap_or_default();
        self.item(ui, if more.0 { "Delete the camera" } else { "Add a camera" }, "", Action::Time(Act::Camera));
        self.item(ui, "Sound file...", "", Action::Time(Act::Sound));
        if more.1 {
            self.item(ui, "Remove the sound", "", Action::Time(Act::NoSound));
        }
    }

    /// The dock area between the picture and the status bar.
    pub(crate) fn timeline_panel(&mut self, ui: &mut Ui) {
        if !self.timeline.open {
            return;
        }
        let rows: Vec<Line> = self.timeline_lines();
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
        let hold = self.canvas.pick_shown().and_then(|p| self.canvas.row_places(p.layer, p.row).into_iter().find(|k| k.0 == p.key)).map(|k| k.2);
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
                let on = self.canvas.motion_of(self.motion_target()).is_some();
                let r = theme::draw_button(ui, 26.0, on, |p, r, col| glyph(p, r, Glyph::Motion, col)).tip("Motion: place, turn, size and opacity with keyframes");
                let open = egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.motion_panel(ui, a.frame)).is_some();
                if !open {
                    self.canvas.posed.trial = None;
                }
                let r = theme::draw_button(ui, 26.0, a.more.sound.is_some(), |p, r, col| glyph(p, r, Glyph::Sound, col)).tip("Sound");
                egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.sound_panel(ui, a));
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
                if let Some(n) = number(ui, &mut edit[3], h, 1..=MAX_FRAMES, "How many frames the drawing stays, or every one picked") {
                    if self.timeline.picks.len() > 1 {
                        self.actions.push(Action::Time(Act::Edit(Edit::Hold(n))));
                    } else {
                        cmd = Some(Cmd::SetHold(n));
                    }
                }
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
                self.tint_field(ui, &mut o.tint[k]);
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
        ui.separator();
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(LABEL_W, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(LABEL_W);
                ui.label("Light table");
            });
            if let Some(n) = number(ui, &mut self.timeline.edit[7], o.light, 0..=100, "Of the drawings put on the light table, in percent. 0 switches it off") {
                o.light = n;
            }
            self.tint_field(ui, &mut o.tint[2]);
            ui.checkbox(&mut o.plain, "Own colours").tip("Drawings on the light table keep their colours");
        });
        theme::hint(ui, "A drawing on the light table shows through on every frame of its layer. Right click it in the timeline to put it there.");
        if o != now {
            self.actions.push(Action::Time(Act::Skins(o)));
        }
    }

    /// A colour with its picker, and a button that takes the brush colour.
    fn tint_field(&mut self, ui: &mut Ui, c: &mut [u8; 3]) {
        theme::swatch_rim(ui.color_edit_button_srgb(c)).tip("Tint");
        if theme::icon_button(ui, theme::Icon::Tool(crate::app::Tool::Brush), 20.0, false, "Use the brush colour").clicked() {
            *c = self.color.map(|v| (v * 255.0).round() as u8);
        }
    }

    /// Sound file, volume and where it begins.
    fn sound_panel(&mut self, ui: &mut Ui, a: &Anim) {
        ui.style_mut().visuals.widgets = ui.ctx().global_style().visuals.widgets.clone();
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.set_min_width(220.0);
        if ui.button(if a.more.sound.is_some() { "Another file..." } else { "Sound file..." }).clicked() {
            self.actions.push(Action::Time(Act::Sound));
            ui.close();
        }
        let Some(s) = &a.more.sound else {
            theme::hint(ui, "A WAV or MP3 file under the frames. It plays along and goes into MP4 films.");
            return;
        };
        let name = s.path.file_name().unwrap_or_default().to_string_lossy();
        ui.add(egui::Label::new(egui::RichText::new(name).color(th().text_dim)).truncate()).on_hover_text(s.path.to_string_lossy());
        ui.horizontal(|ui| {
            ui.label("Volume");
            if let Some(v) = number(ui, &mut self.timeline.edit[8], s.volume, 0..=200, "In percent") {
                self.actions.push(Action::Time(Act::Volume(v)));
            }
            ui.label("%");
            let mut mute = s.muted;
            if ui.checkbox(&mut mute, "Mute").changed() {
                self.actions.push(Action::Time(Act::Mute));
            }
        });
        ui.label(format!("Starts at frame {}. Drag it in the timeline to move it.", s.at + 1));
        if ui.button("Remove the sound").clicked() {
            self.actions.push(Action::Time(Act::NoSound));
            ui.close();
        }
    }
}

fn tick(on: bool, name: &str) -> String {
    if on { format!("\u{2713} {name}") } else { name.into() }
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
pub(crate) enum Glyph {
    Motion,
    Sound,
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

pub(crate) fn glyph(p: &Painter, r: Rect, g: Glyph, col: Color32) {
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
        Glyph::Motion => {
            p.add(Shape::convex_polygon(vec![at(0.3, 0.45), at(0.55, 0.7), at(0.3, 0.95), at(0.05, 0.7)], col, Stroke::NONE));
            p.add(Shape::closed_line(vec![at(0.75, 0.05), at(0.95, 0.25), at(0.75, 0.45), at(0.55, 0.25)], s));
        }
        Glyph::Sound => {
            for (x, h) in [(0.1, 0.2), (0.3, 0.45), (0.5, 0.3), (0.7, 0.5), (0.9, 0.15)] {
                p.line_segment([at(x, 0.5 - h), at(x, 0.5 + h)], s);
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
