//! A second view of the same document beside the first (View, New view). Both draw the
//! same composite, so the layers are never copied. The pane under the pointer is the
//! active one: its view is `App::view`, so every tool and view command works there as
//! usual; the other keeps its own zoom, rotation and position here.

use egui::{pos2, Rect};

use crate::app::{App, View};

pub struct Split {
    /// The other pane's view.
    pub view: View,
    /// The active pane is the left one.
    pub left: bool,
}

/// The two panes of the canvas area, with a 2 point gap between them.
pub fn halves(full: Rect) -> [Rect; 2] {
    let cx = full.center().x.round();
    [Rect::from_min_max(full.min, pos2(cx - 1.0, full.max.y)), Rect::from_min_max(pos2(cx + 1.0, full.min.y), full.max)]
}

impl App {
    /// Lays out the canvas area: returns the active pane, and keeps the whole area for
    /// hit tests. Without a second view both are the whole area.
    pub(crate) fn split_layout(&mut self, full: Rect) -> Rect {
        self.canvas_all.set(full);
        let Some(s) = &self.split else { return full };
        let [l, r] = halves(full);
        if s.left { l } else { r }
    }

    /// The other pane, if there is one.
    pub(crate) fn split_other(&self) -> Option<(View, Rect)> {
        let s = self.split.as_ref()?;
        let [l, r] = halves(self.canvas_all.get());
        Some((s.view, if s.left { r } else { l }))
    }

    /// Makes the pane under `p` (points) the active one. Not while a drag is going on.
    pub(crate) fn split_follow(&mut self, p: egui::Pos2) -> bool {
        let Some((_, other)) = self.split_other() else { return false };
        if !other.contains(p) || !self.pointer_idle() {
            return false;
        }
        self.finish_view_anim();
        let s = self.split.as_mut().unwrap();
        std::mem::swap(&mut s.view, &mut self.view);
        s.left = !s.left;
        self.canvas_rect.set(other);
        self.window.request_redraw();
        true
    }

    /// View, New view: splits the canvas area in two, the new pane showing all of the
    /// picture. Again: back to one view, keeping the active pane's zoom.
    pub(crate) fn toggle_split(&mut self) {
        self.finish_view_anim();
        let full = self.canvas_all.get();
        let ppp = self.ppp();
        if !full.is_positive() {
            return;
        }
        let [l, r] = halves(full);
        let shift = |v: &mut View, from: Rect, to: Rect| {
            v.pan[0] += (to.center().x - from.center().x) * ppp;
            v.pan[1] += (to.center().y - from.center().y) * ppp;
        };
        if let Some(s) = self.split.take() {
            let active = if s.left { l } else { r };
            shift(&mut self.view, active, full);
            self.canvas_rect.set(full);
        } else {
            shift(&mut self.view, full, l);
            let z = ((r.width() * ppp / self.canvas.w as f32).min(r.height() * ppp / self.canvas.h as f32) * 0.92).max(0.01);
            let view = View { zoom: z, rot: 0.0, flip: false, pan: [r.center().x * ppp, r.center().y * ppp] };
            self.split = Some(Split { view, left: true });
            self.canvas_rect.set(l);
        }
        self.window.request_redraw();
    }
}

/// A rectangle in points as a scissor rectangle in pixels, inside a target of `size`.
pub fn scissor(r: Rect, ppp: f32, size: [u32; 2]) -> (u32, u32, u32, u32) {
    let x0 = (r.min.x * ppp).round().clamp(0.0, size[0] as f32) as u32;
    let y0 = (r.min.y * ppp).round().clamp(0.0, size[1] as f32) as u32;
    let x1 = (r.max.x * ppp).round().clamp(0.0, size[0] as f32) as u32;
    let y1 = (r.max.y * ppp).round().clamp(0.0, size[1] as f32) as u32;
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}
