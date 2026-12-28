//! The grid of the timeline: a row for the drawings of every animated layer, for its mask
//! and its keyframes, then the camera and the sound. Click picks a frame, Shift+click a
//! range, Ctrl+click adds one; dragging moves what is picked (Ctrl copies, Shift takes
//! everything after it along), dragging over empty places picks what it touches.

use egui::{Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::anim::{Anim, MAX_FRAMES};
use crate::app::{Action, App};
use crate::frameops::{Edit, MARK_COLORS, Pick, Row};
use crate::sound::PEAKS;
use crate::theme::{self, th};
use crate::timeline::{Act, Glyph, glyph};

pub const CELL: f32 = 14.0;
pub const ROW: f32 = 22.0;
pub const RULER: f32 = 18.0;
const NAMES: f32 = 132.0;
pub const MAX_ROWS: usize = 6;

/// What a drag in the grid is doing.
#[derive(Clone, Copy)]
pub enum Drag {
    Scrub,
    /// The picked places, from the frame pressed to the one under the pointer.
    Move { from: u32, to: u32, how: How },
    /// One drawing, its first frame and how long it stays now.
    Hold { pick: Pick, at: u32, n: u32 },
    /// Picks what the box from here to the pointer touches.
    Box { from: Pos2 },
    /// The sound, from the frame pressed to the one under the pointer.
    Sound { from: u32, to: u32 },
}

#[derive(Clone, Copy, PartialEq)]
pub enum How {
    Move,
    Copy,
    /// Together with everything after it.
    Rest,
}

/// A line of the grid.
#[derive(Clone, Copy, PartialEq)]
pub enum Line {
    Row(u64, Row),
    Sound,
}

impl App {
    /// The lines of the grid from the top.
    pub(crate) fn timeline_lines(&self) -> Vec<Line> {
        let mut v: Vec<Line> = self.canvas.anim_rows().into_iter().map(|(l, r)| Line::Row(l, r)).collect();
        if !v.is_empty() && self.canvas.anim.as_ref().is_some_and(|a| a.more.sound.is_some()) {
            v.push(Line::Sound);
        }
        v
    }

    /// Makes the layer, mask or camera of a line the one commands and the brush mean.
    fn enter_line(&mut self, l: Line) {
        let Line::Row(layer, row) = l else { return };
        self.timeline.camera = layer == 0;
        if let Some(i) = self.canvas.index_of(layer).filter(|_| layer != 0) {
            self.canvas.active = i;
            self.canvas.edit_mask = row == Row::Mask;
        }
    }

    pub(crate) fn timeline_grid(&mut self, ui: &mut Ui, lines: &[Line]) {
        let Some(a) = self.canvas.anim.as_deref().cloned().filter(|_| !lines.is_empty()) else { return };
        let t = th();
        let tall = lines.len() > MAX_ROWS;
        // Without this egui makes it at least 64 points high and the panel overflows.
        egui::ScrollArea::vertical().id_salt("timeline rows").min_scrolled_height(0.0).auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let height = RULER + lines.len() as f32 * ROW;
                let (names, resp) = ui.allocate_exact_size(vec2(NAMES, height), Sense::click());
                let p = ui.painter_at(names);
                for (k, &line) in lines.iter().enumerate() {
                    let r = Rect::from_min_size(names.min + vec2(0.0, RULER + k as f32 * ROW), vec2(NAMES, ROW));
                    let l = match line {
                        Line::Row(id, _) => self.canvas.index_of(id).map(|i| (i, &self.canvas.layers[i])),
                        Line::Sound => None,
                    };
                    let (name, inset, shown, on) = match (line, l) {
                        (Line::Row(_, Row::Cel), Some((i, l))) => (l.name.clone(), 6.0, l.visible, i == self.canvas.active && !self.canvas.on_mask_row()),
                        (Line::Row(_, Row::Mask), Some((i, l))) => ("Mask".into(), 18.0, l.visible && l.mask_on, i == self.canvas.active && self.canvas.on_mask_row()),
                        (Line::Row(_, Row::Motion), Some((_, l))) => ("Motion".into(), 18.0, l.visible && !self.canvas.posed.off, false),
                        (Line::Row(..), _) => ("Camera".into(), 6.0, true, self.timeline.camera),
                        (Line::Sound, _) => {
                            let s = a.more.sound.as_ref();
                            (s.and_then(|s| s.path.file_name()).map_or("Sound".into(), |n| n.to_string_lossy().into_owned()), 6.0, s.is_some_and(|s| !s.muted), false)
                        }
                    };
                    if on {
                        p.rect_filled(r, CornerRadius::same(theme::RADIUS), t.select);
                    }
                    let g = ui.painter().layout_job(egui::text::LayoutJob {
                        wrap: egui::text::TextWrapping::truncate_at_width(NAMES - 26.0 - inset),
                        ..egui::text::LayoutJob::simple_singleline(name, FontId::proportional(theme::SMALL), if shown { t.text } else { t.text_dim })
                    });
                    p.galley(pos2(r.min.x + inset, r.center().y - g.size().y * 0.5), g, t.text);
                    let mark = Rect::from_center_size(pos2(r.max.x - 12.0, r.center().y), vec2(12.0, 12.0));
                    let (g, on) = match line {
                        Line::Row(_, Row::Cel) => (Glyph::Onion, l.and_then(|l| l.1.track.as_ref()).is_some_and(|t| t.onion)),
                        Line::Row(id, Row::Motion) if id != 0 => (Glyph::Motion, !self.canvas.posed.off),
                        Line::Sound => (Glyph::Sound, shown),
                        _ => continue,
                    };
                    glyph(&p, mark, g, if on { t.accent } else { t.text_dim.gamma_multiply(0.6) });
                }
                if let Some(&line) = resp.interact_pointer_pos().filter(|_| resp.clicked()).and_then(|q| lines.get(((q.y - names.min.y - RULER) / ROW).max(0.0) as usize)) {
                    self.enter_line(line);
                    if resp.interact_pointer_pos().is_some_and(|q| q.x > names.max.x - 22.0) {
                        let act = match line {
                            Line::Row(_, Row::Cel) => Some(Act::Onion),
                            Line::Row(id, Row::Motion) if id != 0 => Some(Act::ShowMotion),
                            Line::Sound => Some(Act::Mute),
                            _ => None,
                        };
                        self.actions.extend(act.map(Action::Time));
                    }
                }
                let bar = if tall { 12.0 } else { 0.0 };
                egui::ScrollArea::horizontal().id_salt("timeline frames").auto_shrink([false, true]).max_width(ui.available_width() - bar).show(ui, |ui| {
                    self.timeline_frames(ui, lines, &a, height);
                });
            });
        });
    }

    fn timeline_frames(&mut self, ui: &mut Ui, lines: &[Line], a: &Anim, height: f32) {
        let t = th();
        let places: Vec<Vec<(u32, u32, u32)>> = lines.iter().map(|l| if let Line::Row(id, row) = l { self.canvas.row_places(*id, *row) } else { Vec::new() }).collect();
        // Room after the end to drag frames into.
        let last = places.iter().filter_map(|v| v.last()).map(|k| k.1).max().unwrap_or(0);
        let cols = a.end.max(last).max(a.frame) + 1 + 24;
        let width = (cols as f32 * CELL).max(ui.available_width());
        let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
        let x = |f: u32| rect.min.x + f as f32 * CELL;
        let frame_at = |q: Pos2| (((q.x - rect.min.x) / CELL).max(0.0) as u32).min(MAX_FRAMES);
        let line_at = |q: Pos2| {
            let n = ((q.y - rect.min.y - RULER) / ROW).floor();
            (n >= 0.0 && (n as usize) < lines.len()).then_some(n as usize)
        };
        if self.timeline.seen != a.frame {
            self.timeline.seen = a.frame;
            let at = Rect::from_min_size(pos2(x(a.frame) - CELL, rect.min.y), vec2(CELL * 3.0, height));
            ui.scroll_to_rect_animation(at, None, egui::style::ScrollAnimation::none());
        }

        // A press picks the row's layer and the frame; what a drag then does depends on
        // where it began and on the keys held.
        let press = resp.interact_pointer_pos();
        let mods = ui.input(|i| i.modifiers);
        if let Some(q) = press.filter(|_| resp.drag_started() || resp.clicked() || resp.secondary_clicked()) {
            // A drag starts where the button went down, not where it was noticed.
            let q = if resp.drag_started() { ui.input(|i| i.pointer.press_origin()).unwrap_or(q) } else { q };
            let f = frame_at(q);
            let mut go = Some(f);
            self.timeline.drag = Some(Drag::Scrub);
            match line_at(q).map(|n| (n, lines[n])) {
                None => {}
                Some((_, Line::Sound)) => {
                    self.timeline.drag = Some(Drag::Sound { from: f, to: f });
                    if resp.drag_started() {
                        go = None;
                    }
                }
                Some((n, Line::Row(layer, row))) => {
                    self.enter_line(lines[n]);
                    // Keyframes are moments, drawings last.
                    let hit = places[n].iter().find(|k| if row == Row::Motion { k.1 == f } else { (k.1..k.1 + k.2).contains(&f) });
                    let edge = places[n].iter().find(|k| row != Row::Motion && (x(k.1 + k.2) - q.x).abs() < 4.0 && f >= k.1);
                    if let (Some(k), true) = (edge, resp.drag_started()) {
                        self.timeline.drag = Some(Drag::Hold { pick: Pick { layer, row, key: k.0 }, at: k.1, n: k.2 });
                        go = Some(k.1);
                    } else if let Some(k) = hit {
                        let pick = Pick { layer, row, key: k.0 };
                        let had = self.timeline.picks.contains(&pick);
                        if resp.drag_started() {
                            if !had {
                                self.timeline.picks = vec![pick];
                            }
                            let how = if mods.command || mods.alt { How::Copy } else if mods.shift { How::Rest } else { How::Move };
                            self.timeline.drag = Some(Drag::Move { from: f, to: f, how });
                        } else if resp.secondary_clicked() {
                            if !had {
                                self.timeline.picks = vec![pick];
                            }
                        } else if mods.shift {
                            self.pick_range(lines, &places, pick);
                        } else if mods.command {
                            if had {
                                self.timeline.picks.retain(|p| *p != pick);
                            } else {
                                self.timeline.picks.push(pick);
                            }
                            self.timeline.anchor = Some(pick);
                        } else {
                            self.timeline.picks = vec![pick];
                            self.timeline.anchor = Some(pick);
                        }
                    } else {
                        if !mods.command {
                            self.timeline.picks.clear();
                        }
                        self.timeline.drag = Some(Drag::Box { from: q });
                    }
                }
            }
            self.actions.extend(go.map(|f| Action::Time(Act::Goto(f))));
            if !resp.drag_started() {
                self.timeline.drag = None;
            }
        }
        let mut boxed = None;
        if let (Some(q), true) = (press, resp.dragged()) {
            let f = frame_at(q);
            match &mut self.timeline.drag {
                Some(Drag::Scrub) if f != a.frame => self.actions.push(Action::Time(Act::Goto(f))),
                Some(Drag::Move { to, .. } | Drag::Sound { to, .. }) => *to = f,
                Some(Drag::Hold { at, n, .. }) => *n = (((q.x - x(*at)) / CELL).round() as i32).max(1) as u32,
                Some(Drag::Box { from }) => boxed = Some(Rect::from_two_pos(*from, q)),
                _ => {}
            }
        }
        if let Some(b) = boxed {
            self.timeline.picks.clear();
            for (n, line) in lines.iter().enumerate() {
                let Line::Row(layer, row) = *line else { continue };
                let y = rect.min.y + RULER + n as f32 * ROW;
                for k in &places[n] {
                    let to = if row == Row::Motion { k.1 + 1 } else { k.1 + k.2 };
                    if Rect::from_min_max(pos2(x(k.1), y + 2.0), pos2(x(to), y + ROW - 2.0)).intersects(b) {
                        self.timeline.picks.push(Pick { layer, row, key: k.0 });
                    }
                }
            }
        }
        if resp.drag_stopped() {
            let act = match self.timeline.drag.take() {
                Some(Drag::Move { from, to, how }) if from != to => {
                    let d = to as i32 - from as i32;
                    Some(Act::Edit(match how {
                        How::Move => Edit::Move(d),
                        How::Copy => Edit::CopyBy(d),
                        How::Rest => Edit::MoveRest(d),
                    }))
                }
                Some(Drag::Hold { pick, n, .. }) => {
                    // An edge of something not picked means only that one.
                    if !self.timeline.picks.contains(&pick) {
                        self.timeline.picks = vec![pick];
                    }
                    Some(Act::Edit(Edit::Hold(n)))
                }
                Some(Drag::Sound { from, to }) if from != to => a.more.sound.as_ref().map(|s| Act::SoundAt(s.at + to as i32 - from as i32)),
                Some(Drag::Scrub) => Some(Act::ScrubEnd),
                _ => None,
            };
            self.actions.extend(act.map(Action::Time));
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
        for (n, &line) in lines.iter().enumerate() {
            let y = rect.min.y + RULER + n as f32 * ROW;
            match line {
                Line::Sound => self.wave_row(&p, a, y, x(0), &seen),
                Line::Row(layer, Row::Motion) => self.motion_row(&p, a, layer, &places[n], y, x(0), &seen),
                Line::Row(layer, row) => self.cel_row(&p, a, (layer, row), &places[n], y, x(0), &seen),
            }
        }
        // Frames outside the range are dimmed, the playhead goes over everything.
        let dim = t.panel.gamma_multiply(0.6);
        p.rect_filled(Rect::from_min_max(rect.min, pos2(x(a.start), rect.max.y)), CornerRadius::ZERO, dim);
        p.rect_filled(Rect::from_min_max(pos2(x(a.end + 1), rect.min.y), rect.max), CornerRadius::ZERO, dim);
        if let Some(b) = boxed {
            p.rect(b, CornerRadius::ZERO, t.accent.gamma_multiply(0.15), Stroke::new(1.0, t.accent), StrokeKind::Inside);
        }
        let head = Rect::from_min_size(pos2(x(a.frame), rect.min.y), vec2(CELL, RULER));
        p.rect_filled(head.shrink(1.0), CornerRadius::same(3), t.accent);
        p.vline(head.center().x, head.max.y..=rect.max.y, Stroke::new(1.0, t.accent));
    }

    /// Picks everything between the last place clicked and this one, over all rows between.
    fn pick_range(&mut self, lines: &[Line], places: &[Vec<(u32, u32, u32)>], to: Pick) {
        let find = |p: Pick| {
            let n = lines.iter().position(|l| *l == Line::Row(p.layer, p.row))?;
            Some((n, places[n].iter().find(|k| k.0 == p.key)?.1))
        };
        let from = self.timeline.anchor.unwrap_or(to);
        let Some(b) = find(to) else { return };
        let a = find(from).unwrap_or(b);
        self.timeline.picks.clear();
        for n in a.0.min(b.0)..=a.0.max(b.0) {
            let Line::Row(layer, row) = lines[n] else { continue };
            let inside = places[n].iter().filter(|k| (a.1.min(b.1)..=a.1.max(b.1)).contains(&k.1));
            self.timeline.picks.extend(inside.map(|k| Pick { layer, row, key: k.0 }));
        }
    }

    /// Where a place is drawn while something is dragged, and whether it is lifted.
    fn dragged(&self, pick: Pick, at: u32, first: Option<u32>) -> (u32, bool) {
        let Some(Drag::Move { from, to, how }) = self.timeline.drag else { return (at, false) };
        let along = match how {
            How::Rest => first.is_some_and(|f| at >= f),
            _ => self.timeline.picks.contains(&pick),
        };
        if along && from != to { (at.saturating_add_signed(to as i32 - from as i32), true) } else { (at, false) }
    }

    #[allow(clippy::too_many_arguments)]
    fn cel_row(&self, p: &Painter, a: &Anim, (layer, row): (u64, Row), places: &[(u32, u32, u32)], y: f32, x0: f32, seen: &std::ops::RangeInclusive<u32>) {
        let t = th();
        let x = |f: u32| x0 + f as f32 * CELL;
        let Some(i) = self.canvas.index_of(layer) else { return };
        let l = &self.canvas.layers[i];
        let Some(tr) = &l.track else { return };
        let (Some(keys), live) = (tr.row(row), if row == Row::Mask { tr.mask.as_deref() } else { Some(&**tr) }) else { return };
        let active = i == self.canvas.active && (row == Row::Mask) == self.canvas.on_mask_row();
        let shown = places.partition_point(|k| k.1 <= a.frame).saturating_sub(1);
        let picked = |id: u32| self.timeline.picks.contains(&Pick { layer, row, key: id });
        let first = places.iter().find(|k| picked(k.0)).map(|k| k.1);
        let copying = matches!(self.timeline.drag, Some(Drag::Move { how: How::Copy, .. }));
        let mut shift = 0i64;
        let mut lifted = Vec::new();
        for (k, (key, &(id, at, n))) in keys.iter().zip(places).enumerate() {
            let (mut at, mut n) = ((at as i64 + shift).max(0) as u32, n);
            if let Some(Drag::Hold { pick, n: to, .. }) = self.timeline.drag {
                if pick == (Pick { layer, row, key: id }) {
                    shift = to as i64 - n as i64;
                    n = to;
                }
            }
            let (moved, up) = self.dragged(Pick { layer, row, key: id }, at, first);
            let draw = |at: u32, up: bool| {
                if at > *seen.end() || at + n < *seen.start() {
                    return;
                }
                let b = Rect::from_min_max(pos2(x(at) + 0.5, y + 2.0), pos2(x(at + n) - 0.5, y + ROW - 2.0));
                let on = active && k == shown;
                p.rect_filled(b, CornerRadius::same(3), if on { t.accent } else if active { t.pressed } else { t.raised });
                if key.mark > 0 {
                    let [r, g, bl] = MARK_COLORS[(key.mark as usize - 1).min(MARK_COLORS.len() - 1)].1;
                    p.rect_filled(Rect::from_min_max(pos2(b.min.x + 1.0, b.max.y - 4.0), pos2(b.max.x - 1.0, b.max.y - 1.0)), CornerRadius::same(1), Color32::from_rgb(r, g, bl));
                }
                let edge = if up || picked(id) { Stroke::new(if picked(id) { 2.0 } else { 1.0 }, if on { t.text } else { t.accent }) } else { Stroke::new(1.0, t.line) };
                p.rect_stroke(b, CornerRadius::same(3), edge, StrokeKind::Inside);
                // Filled dot: something is drawn. Ring: empty. The drawing being worked on
                // may have changed since it was packed, so it counts as drawn.
                let c = pos2(x(at) + CELL * 0.5, b.center().y);
                let col = if on { t.on_accent } else { t.text_dim };
                if key.cel.rect.is_empty() && !live.is_some_and(|t| t.changed(l.rev, key.id)) {
                    p.circle_stroke(c, 2.5, Stroke::new(1.0, col));
                } else {
                    p.circle_filled(c, 3.0, col);
                }
                if key.lit {
                    p.circle_stroke(c, 5.0, Stroke::new(1.5, if on { t.on_accent } else { t.accent }));
                }
                if let Some(name) = key.name.as_ref().filter(|_| n > 2) {
                    let r = Rect::from_min_max(pos2(x(at) + CELL, b.min.y), pos2(b.max.x - 3.0, b.max.y));
                    p.with_clip_rect(r.intersect(p.clip_rect())).text(r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(11.0), col);
                }
            };
            if up {
                lifted.push(k);
                if copying {
                    draw(at, false);
                }
                at = moved;
            }
            draw(at, up);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn motion_row(&self, p: &Painter, a: &Anim, layer: u64, places: &[(u32, u32, u32)], y: f32, x0: f32, seen: &std::ops::RangeInclusive<u32>) {
        let t = th();
        let x = |f: u32| x0 + (f as f32 + 0.5) * CELL;
        let picked = |id: u32| self.timeline.picks.contains(&Pick { layer, row: Row::Motion, key: id });
        let first = places.iter().find(|k| picked(k.0)).map(|k| k.1);
        let mid = y + ROW * 0.5;
        if let (Some(f), Some(l)) = (places.first(), places.last()) {
            p.hline(x(f.1)..=x(l.1), mid, Stroke::new(2.0, t.line));
        }
        let diamond = |at: u32, up: bool, id: u32| {
            if !seen.contains(&at) {
                return;
            }
            let (c, r) = (pos2(x(at), mid), 5.0);
            let fill = if picked(id) { t.accent } else if at == a.frame { t.text } else { t.text_dim };
            let edge = Stroke::new(1.0, if up { t.accent } else { t.panel });
            p.add(Shape::convex_polygon(vec![c - vec2(0.0, r), c + vec2(r, 0.0), c + vec2(0.0, r), c - vec2(r, 0.0)], fill, edge));
        };
        let copying = matches!(self.timeline.drag, Some(Drag::Move { how: How::Copy, .. }));
        for &(id, at, _) in places {
            let (to, up) = self.dragged(Pick { layer, row: Row::Motion, key: id }, at, first);
            if up && copying {
                diamond(at, false, id);
            }
            diamond(to, up, id);
        }
    }

    /// The sound's outline, a line per point of the screen.
    fn wave_row(&mut self, p: &Painter, a: &Anim, y: f32, x0: f32, seen: &std::ops::RangeInclusive<u32>) {
        let t = th();
        let Some(s) = &a.more.sound else { return };
        let window = self.window.clone();
        self.timeline.waves.want(&s.path, move || window.request_redraw());
        let moved = match self.timeline.drag {
            Some(Drag::Sound { from, to }) => to as i32 - from as i32,
            _ => 0,
        };
        let from = x0 + (s.at + moved) as f32 * CELL;
        let text = |s: &str| {
            p.text(pos2(p.clip_rect().min.x + 6.0, y + ROW * 0.5), Align2::LEFT_CENTER, s, FontId::proportional(11.0), t.text_dim);
        };
        let done = self.timeline.waves.with(|w| match w {
            Err(e) => text(e),
            Ok(o) => {
                // Points of the screen for a second of sound.
                let second = CELL * a.fps as f32;
                let body = Rect::from_min_max(pos2(from, y + 2.0), pos2(from + o.secs as f32 * second, y + ROW - 2.0));
                p.rect_filled(body.intersect(p.clip_rect()), CornerRadius::same(3), t.raised);
                let (lo, hi) = (body.min.x.max(x0 + *seen.start() as f32 * CELL), body.max.x.min(x0 + (*seen.end() + 1) as f32 * CELL));
                let col = if s.muted { t.text_dim.gamma_multiply(0.5) } else { t.accent };
                let peak = |x: f32| ((x - from) / second * PEAKS as f32).max(0.0) as usize;
                let mut at = lo;
                while at < hi {
                    let (i, j) = (peak(at), peak(at + 1.0));
                    let v = o.peaks.get(i..(j + 1).min(o.peaks.len()).max(i.min(o.peaks.len()))).unwrap_or(&[]).iter().copied().max().unwrap_or(0);
                    let h = (v as f32 / 255.0 * (ROW * 0.5 - 3.0)).max(0.5);
                    p.vline(at + 0.5, (y + ROW * 0.5 - h)..=(y + ROW * 0.5 + h), Stroke::new(1.0, col));
                    at += 1.0;
                }
            }
        });
        if done.is_none() {
            text("Reading the sound...");
        }
    }
}
