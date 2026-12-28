//! The panel for motion: numbers of the pose on the frame shown, the curve to the next
//! keyframe, and the camera's frame over the picture.

use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::app::{Action, App};
use crate::motion::Ease;
use crate::theme::{self, Tip, th};
use crate::timeline::Act;

/// Size of the curve's box, and how much of the way over and under it can be reached.
const BOX: f32 = 120.0;
const OVER: f32 = 0.35;

impl App {
    pub(crate) fn motion_panel(&mut self, ui: &mut Ui, frame: u32) {
        const LABEL_W: f32 = 56.0;
        ui.style_mut().visuals.widgets = ui.ctx().global_style().visuals.widgets.clone();
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.set_width(250.0);
        let has_camera = self.canvas.anim.as_ref().is_some_and(|a| a.more.camera.is_some());
        ui.horizontal(|ui| {
            let name = self.canvas.active_layer().map_or(String::new(), |l| l.name.clone());
            if ui.selectable_label(!self.timeline.camera, "Layer").on_hover_text(name).clicked() {
                self.timeline.camera = false;
            }
            if ui.selectable_label(self.timeline.camera, "Camera").tip("What films and other exports show of the picture").clicked() {
                self.timeline.camera = true;
            }
        });
        let id = self.motion_target();
        let camera = id == 0;
        let now = self.canvas.pose_of(id);
        let trial = self.canvas.posed.trial.filter(|t| t.0 == id).map(|t| t.1);
        let mut p = trial.unwrap_or(now);
        let (mut busy, mut touched) = (false, false);
        let mut field = |ui: &mut Ui, v: &mut f32, scale: f32, speed: f32, unit: &str, tip: &str| {
            let mut n = *v * scale;
            let r = ui.add(egui::DragValue::new(&mut n).speed(speed).max_decimals(1).suffix(unit));
            if r.changed() {
                *v = n / scale;
                touched = true;
            }
            busy |= r.dragged() || r.has_focus();
            r.tip(tip);
        };
        let row = |ui: &mut Ui, name: &str, f: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(LABEL_W, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(LABEL_W);
                    ui.label(name);
                });
                f(ui);
            });
        };
        row(ui, "Place", &mut |ui| {
            field(ui, &mut p.x, 1.0, 1.0, " px", "To the right, from where it was painted");
            field(ui, &mut p.y, 1.0, 1.0, " px", "Down, from where it was painted");
        });
        row(ui, "Turn", &mut |ui| field(ui, &mut p.turn, 1.0, 0.5, "\u{b0}", "Clockwise. More than 360 turns more than once"));
        let was = p;
        if camera {
            row(ui, "Zoom", &mut |ui| field(ui, &mut p.w, 100.0, 0.5, " %", "200 shows half the width of the picture"));
            p.h = p.w;
        } else {
            let uneven = &mut self.timeline.uneven;
            row(ui, "Size", &mut |ui| {
                field(ui, &mut p.w, 100.0, 0.5, " %", "Width. Below zero mirrors");
                field(ui, &mut p.h, 100.0, 0.5, " %", "Height. Below zero mirrors");
                let mut linked = !*uneven;
                ui.checkbox(&mut linked, "Linked").tip("Width and height change together");
                *uneven = !linked;
            });
            if !self.timeline.uneven {
                if p.w != was.w && was.w != 0.0 {
                    p.h = was.h * p.w / was.w;
                } else if p.h != was.h && was.h != 0.0 {
                    p.w = was.w * p.h / was.h;
                }
            }
            row(ui, "Opacity", &mut |ui| field(ui, &mut p.opacity, 100.0, 0.5, " %", "Together with the opacity in the layers panel"));
        }
        // The picture follows while a number is dragged, the keyframe comes when it is let go.
        if touched {
            self.canvas.posed.trial = p.sane().map(|p| (id, p));
            ui.ctx().request_repaint();
        }
        if let (Some(p), false) = (self.canvas.posed.trial.filter(|t| t.0 == id), busy) {
            self.canvas.posed.trial = None;
            if p.1 != now {
                self.actions.push(Action::Time(Act::Pose(id, p.1)));
            }
        }

        let motion = self.canvas.motion_of(id);
        let here = motion.is_some_and(|m| m.keys.iter().any(|k| k.at == frame));
        let ease = motion.filter(|m| !m.keys.is_empty()).map(|m| m.keys[m.index_at(frame)].ease);
        ui.horizontal(|ui| {
            if ui.button(if here { "Delete keyframe" } else { "Add keyframe" }).clicked() {
                self.actions.push(Action::Time(Act::Keyframe));
            }
            if !camera {
                let mut show = !self.canvas.posed.off;
                if ui.checkbox(&mut show, "Show motion").tip("Off: layers stand where they were painted, to paint on them").changed() {
                    self.actions.push(Action::Time(Act::ShowMotion));
                }
            } else if has_camera && ui.button("Delete camera").clicked() {
                self.actions.push(Action::Time(Act::Camera));
            }
        });
        let Some(ease) = ease else {
            theme::hint(ui, "Change a number and a keyframe is made on this frame. Go to another frame, change it again, and the way between is worked out.");
            return;
        };
        ui.separator();
        ui.label("Way to the next keyframe");
        ui.horizontal_top(|ui| {
            self.curve_box(ui, id, ease);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for (name, e) in Ease::PRESETS {
                    if ui.selectable_label(e == ease, name).clicked() {
                        self.actions.push(Action::Time(Act::Ease(id, e)));
                    }
                }
            });
        });
    }

    /// The curve with its two handles.
    fn curve_box(&mut self, ui: &mut Ui, id: u64, ease: Ease) {
        let t = th();
        let (r, resp) = ui.allocate_exact_size(vec2(BOX, BOX * (1.0 + 2.0 * OVER)), Sense::drag());
        let area = r.shrink2(vec2(6.0, BOX * OVER));
        let to = |x: f32, y: f32| pos2(area.min.x + x * area.width(), area.max.y - y * area.height());
        let e = self.timeline.curve.map_or(ease, Ease::Curve);
        let mut c = e.points();
        let p = ui.painter_at(r);
        p.rect_filled(r, CornerRadius::same(theme::RADIUS), t.chrome);
        p.rect_stroke(area, CornerRadius::ZERO, Stroke::new(1.0, t.line), StrokeKind::Middle);
        if let Some(q) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.drag_started()) {
            let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(q);
            // The handle nearer to where the drag began, all the way.
            let start = ease.points();
            let first = to(start[0], start[1]).distance(from) <= to(start[2], start[3]).distance(from);
            let k = if first { 0 } else { 2 };
            c[k] = ((q.x - area.min.x) / area.width()).clamp(0.0, 1.0);
            c[k + 1] = ((area.max.y - q.y) / area.height()).clamp(-OVER, 1.0 + OVER);
            self.timeline.curve = Some(c);
        }
        if resp.drag_stopped() {
            if let Some(c) = self.timeline.curve.take() {
                self.actions.push(Action::Time(Act::Ease(id, Ease::Curve(c))));
            }
        }
        let line: Vec<Pos2> = (0..=40).map(|i| i as f32 / 40.0).map(|x| to(x, e.at(x))).collect();
        p.add(Shape::line(line, Stroke::new(2.0, t.accent)));
        for (a, b) in [(to(0.0, 0.0), to(c[0], c[1])), (to(1.0, 1.0), to(c[2], c[3]))] {
            p.line_segment([a, b], Stroke::new(1.0, t.text_dim));
            p.circle(b, 4.0, t.text, Stroke::new(1.0, t.panel));
        }
    }

    /// The camera's frame over the picture, while the timeline is open.
    pub(crate) fn camera_guide(&self, painter: &egui::Painter, to: &dyn Fn([f32; 2]) -> Pos2) {
        if !self.timeline.open || self.playing() {
            return;
        }
        let Some(q) = self.canvas.camera_quad() else { return };
        let q = q.map(to);
        for (w, col) in [(3.0, Color32::from_black_alpha(120)), (1.5, th().accent)] {
            painter.add(Shape::closed_line(q.to_vec(), Stroke::new(w, col)));
        }
        // Which way is up.
        let mid = q[0].lerp(q[1], 0.5);
        painter.rect_filled(Rect::from_center_size(mid, vec2(6.0, 6.0)), CornerRadius::same(1), th().accent);
    }
}
