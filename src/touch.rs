//! Fingers on the canvas: one moves the view, two move, zoom and turn it, a tap with two
//! takes back a step and one with three brings it back. While the pen is near, fingers and
//! the ball of the hand do nothing.

use std::time::{Duration, Instant};

use winit::event::TouchPhase;

use crate::app::{Action, App, Dialog, MAX_ZOOM, MIN_ZOOM, rot_label, wrap_pi, zoom_label};

type P = [f32; 2];

struct Finger {
    id: u64,
    down: P,
    now: P,
}

/// Longest time from the first finger down to the last one up in a tap.
const TAP: Duration = Duration::from_millis(280);

#[derive(Default)]
pub struct Touch {
    fingers: Vec<Finger>,
    /// Most fingers that were down in this gesture, and when it began.
    most: usize,
    began: Option<Instant>,
    /// The view follows; it is no tap any more.
    moving: bool,
    /// The pen came near, or it began outside: wait until all fingers are up.
    dead: bool,
}

impl App {
    pub(crate) fn on_touch(&mut self, phase: TouchPhase, id: u64, at: P) {
        if !self.touch_on {
            return;
        }
        let near = crate::pen::near() || !self.pointer_idle();
        self.touch.dead |= near && !self.touch.fingers.is_empty();
        match phase {
            TouchPhase::Started => {
                if self.touch.fingers.is_empty() {
                    self.touch = Touch { began: Some(Instant::now()), dead: near || self.home || !self.canvas_hit(at[0], at[1]), ..Default::default() };
                    if !self.touch.dead {
                        let ppp = self.ppp();
                        self.split_follow(egui::pos2(at[0] / ppp, at[1] / ppp));
                        self.finish_view_anim();
                    }
                }
                self.touch.fingers.retain(|f| f.id != id);
                self.touch.fingers.push(Finger { id, down: at, now: at });
                self.touch.most = self.touch.most.max(self.touch.fingers.len());
            }
            TouchPhase::Moved => self.touch_move(id, at),
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.touch.dead |= phase == TouchPhase::Cancelled;
                self.touch.fingers.retain(|f| f.id != id);
                if self.touch.fingers.is_empty() {
                    let t = std::mem::take(&mut self.touch);
                    let tap = !t.dead && !t.moving && t.began.is_some_and(|b| b.elapsed() <= TAP);
                    if tap && matches!(self.dialog, Dialog::None) {
                        match t.most {
                            2 => self.actions.push(Action::Undo),
                            3 => self.actions.push(Action::Redo),
                            _ => {}
                        }
                    }
                }
            }
        }
        self.window.request_redraw();
    }

    fn touch_move(&mut self, id: u64, at: P) {
        let slack = 9.0 * self.ppp();
        let Some(k) = self.touch.fingers.iter().position(|f| f.id == id) else { return };
        let old: Vec<P> = self.touch.fingers.iter().take(2).map(|f| f.now).collect();
        self.touch.fingers[k].now = at;
        if self.touch.dead {
            return;
        }
        if !self.touch.moving {
            let f = &self.touch.fingers[k];
            // Fingers wobble in a tap.
            self.touch.moving = (f.now[0] - f.down[0]).hypot(f.now[1] - f.down[1]) > slack;
            return;
        }
        if k > 1 {
            return;
        }
        let new: Vec<P> = self.touch.fingers.iter().take(2).map(|f| f.now).collect();
        let doc = self.doc_size();
        self.goal = None;
        let mid = |v: &[P]| [0, 1].map(|i| v.iter().map(|p| p[i]).sum::<f32>() / v.len() as f32);
        let hold = self.view.screen_to_doc(mid(&old), doc);
        if let ([a, b], [c, d]) = (&old[..], &new[..]) {
            let (v, w) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
            let (l, m) = (v[0].hypot(v[1]), w[0].hypot(w[1]));
            if l > 1.0 && m > 1.0 {
                self.view.zoom = (self.view.zoom * m / l).clamp(MIN_ZOOM, MAX_ZOOM);
                self.view.rot = wrap_pi(self.view.rot + wrap_pi(w[1].atan2(w[0]) - v[1].atan2(v[0])));
                self.show_osd(format!("{}, {}", zoom_label(self.view.zoom), rot_label(self.view.rot)));
            }
        }
        self.view.pin(hold, mid(&new), doc);
    }
}
