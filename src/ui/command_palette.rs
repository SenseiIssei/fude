//! The command palette (search for every command).

use egui::{Align2, Color32, CornerRadius, FontId, pos2, Sense, vec2};

use crate::app::{Action, App};
use crate::theme::{self, th};

/// Command palette: what is typed and which row is highlighted.
#[derive(Default)]
pub struct CmdPalette {
    pub query: String,
    pub sel: usize,
}

impl App {
    /// Every command in one searchable list (Ctrl+Shift+P): what the keymap knows plus the
    /// menu entries without a key.
    pub(crate) fn palette_entries(&self) -> Vec<(&'static str, String, String, crate::keys::Target)> {
        use crate::keys::Target;
        use Action as A;
        let mut v: Vec<(&'static str, String, String, Target)> = self
            .keymap
            .cmds
            .iter()
            .enumerate()
            .filter(|(_, c)| !matches!(c.target, Target::Act(A::CommandPalette)))
            .map(|(i, c)| (c.group, c.label.to_string(), self.keymap.keys(i).replace("Plus", "+"), c.target.clone()))
            .collect();
        for n in crate::ui::Dock::saved_names(&self.settings) {
            v.push(("View", format!("Workspace: {n}"), String::new(), Target::Act(A::Workspace(n))));
        }
        v
    }

    pub(super) fn command_palette(&mut self, ctx: &egui::Context) {
        let Some(mut st) = self.ui.cmd.take() else { return };
        let t = th();
        let entries = self.palette_entries();
        let q = st.query.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let mut hits: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let hay = format!("{} {}", e.0, e.1).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .map(|(i, _)| i)
            .collect();
        // Names that begin with what was typed come first: a filter before the layer of its kind.
        if !q.is_empty() {
            hits.sort_by_key(|&i| !entries[i].1.to_lowercase().starts_with(q.trim()));
        }
        let (up, down, enter, esc) = ctx.input(|i| {
            (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape))
        });
        let last = hits.len().saturating_sub(1);
        if down {
            st.sel = (st.sel + 1).min(last);
        }
        if up {
            st.sel = st.sel.saturating_sub(1);
        }
        st.sel = st.sel.min(last);
        let mut run = if enter { hits.get(st.sel).copied() } else { None };
        let mut close = esc;
        let screen = ctx.content_rect();
        let w = 560.0f32.min(screen.width() - 40.0);
        let at = pos2(screen.center().x - w * 0.5, screen.top() + 40.0);
        let area = egui::Area::new(egui::Id::unique("command-palette")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(t.panel).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                ui.set_width(w);
                let te = ui.add(egui::TextEdit::singleline(&mut st.query).hint_text("Type a command").desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)));
                te.request_focus();
                if te.changed() {
                    st.sel = 0;
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (row, &i) in hits.iter().enumerate() {
                        let e = &entries[i];
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                        let on = row == st.sel;
                        let p = ui.painter();
                        let bg = if on { t.select } else if resp.hovered() { t.hover } else { Color32::TRANSPARENT };
                        p.rect_filled(r, CornerRadius::same(theme::RADIUS), bg);
                        p.text(pos2(r.min.x + 8.0, r.center().y), Align2::LEFT_CENTER, e.0, FontId::proportional(theme::SMALL), t.text_dim);
                        p.text(pos2(r.min.x + 64.0, r.center().y), Align2::LEFT_CENTER, &e.1, FontId::proportional(theme::BODY), t.text);
                        if !e.2.is_empty() {
                            p.text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, &e.2, FontId::proportional(theme::SMALL), t.text_dim);
                        }
                        if on && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            run = Some(i);
                        }
                    }
                    if hits.is_empty() {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("No command matches").color(t.text_dim));
                    }
                });
            });
        });
        if ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() {
            close = true;
        }
        if let Some(i) = run {
            let target = entries[i].3.clone();
            self.run_command(target);
            close = true;
        }
        if !close {
            self.ui.cmd = Some(st);
        }
    }
}
