//! The history list.

use egui::{Align2, Color32, CornerRadius, FontId, pos2, Sense, Ui, vec2};

use crate::app::{Action, App};
use crate::theme::{self, th};

impl App {
    /// Every step that can be undone, oldest at the top; a click goes back or forward to it.
    pub(super) fn history_panel(&mut self, ui: &mut Ui) {
        let done: Vec<&'static str> = self.canvas.undo.iter().map(|e| e.label).collect();
        let undone: Vec<&'static str> = self.canvas.redo.iter().rev().map(|e| e.label).collect();
        let mut target: Option<isize> = None;
        egui::ScrollArea::vertical().id_salt("history").auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            let row = |ui: &mut Ui, text: &str, state: u8| -> bool {
                // state: 0 done, 1 current, 2 undone
                let w = ui.available_width();
                let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
                let p = ui.painter();
                let t = th();
                let bg = if state == 1 {
                    t.select
                } else if resp.hovered() {
                    t.hover
                } else {
                    Color32::TRANSPARENT
                };
                p.rect_filled(r, CornerRadius::same(theme::RADIUS), bg);
                let col = if state == 2 { t.text_faint } else { t.text };
                p.circle_filled(pos2(r.min.x + 12.0, r.center().y), 3.0, if state == 1 { t.accent } else { t.text_faint });
                p.text(pos2(r.min.x + 24.0, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(theme::SMALL), col);
                resp.clicked()
            };
            let n = done.len() as isize;
            if row(ui, "Opened or created", if n == 0 { 1 } else { 0 }) {
                target = Some(0);
            }
            for (k, l) in done.iter().enumerate() {
                let state = if k as isize == n - 1 { 1 } else { 0 };
                if row(ui, l, state) {
                    target = Some(k as isize + 1);
                }
            }
            for (k, l) in undone.iter().enumerate() {
                if row(ui, l, 2) {
                    target = Some(n + k as isize + 1);
                }
            }
        });
        if let Some(t) = target {
            let n = done.len() as isize;
            if t < n {
                for _ in 0..(n - t) {
                    self.actions.push(Action::Undo);
                }
            } else {
                for _ in 0..(t - n) {
                    self.actions.push(Action::Redo);
                }
            }
        }
    }
}
