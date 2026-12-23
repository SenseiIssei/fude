//! The title bar with the window buttons.

use egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, pos2, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App};
use crate::theme::{self, Icon, th, Tip};
use super::{AREA_MENU, draw_logo, TITLE_H};

impl App {
    /// Tells the window frame which parts of the title bar drag the window. Open menus,
    /// pop-ups and floating windows over the bar count as fude's own controls.
    pub(super) fn publish_caption(&mut self, ctx: &egui::Context) {
        let Some((bar, max, mut controls)) = self.ui.caption.take() else {
            crate::frame::set_caption(crate::frame::Caption::default());
            return;
        };
        let screen = ctx.content_rect();
        ctx.memory(|m| {
            for l in m.layer_ids() {
                if l.order == egui::Order::Background || !m.areas().is_visible(&l) {
                    continue;
                }
                if let Some(r) = m.area_rect(l.id) {
                    // A modal's backdrop covers everything; the bar still drags above it.
                    let backdrop = r.width() >= screen.width() * 0.95 && r.height() >= screen.height() * 0.95;
                    if r.intersects(bar) && !backdrop {
                        controls.push(r);
                    }
                }
            }
        });
        let k = ctx.pixels_per_point();
        let px = |r: Rect| Rect::from_min_max((r.min.to_vec2() * k).to_pos2(), (r.max.to_vec2() * k).to_pos2());
        crate::frame::set_caption(crate::frame::Caption { bar: px(bar), max: px(max), controls: controls.into_iter().map(px).collect() });
    }

    /// Minimize, maximize or restore, close: drawn like the caption buttons of Windows 11,
    /// in the theme's colours, close turns red.
    fn window_buttons(&mut self, ui: &mut Ui, h: f32) -> (Rect, Vec<Rect>) {
        let t = th();
        let (native_hover, native_down) = crate::frame::max_state();
        let maxed = crate::frame::is_maximized();
        let mut max = Rect::NOTHING;
        let mut own = Vec::new();
        ui.spacing_mut().item_spacing.x = 0.0;
        for k in 0..3 {
            let (r, resp) = ui.allocate_exact_size(vec2(46.0, h), Sense::click());
            let hov = resp.hovered() || (k == 1 && native_hover);
            let down = resp.is_pointer_button_down_on() || (k == 1 && native_down);
            let (bg, fg) = match k {
                0 if down => (Color32::from_rgb(241, 112, 122), Color32::WHITE),
                0 if hov => (Color32::from_rgb(196, 43, 28), Color32::WHITE),
                _ if down => (t.pressed, t.text),
                _ if hov => (t.hover, t.text),
                _ => (Color32::TRANSPARENT, t.text),
            };
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::ZERO, bg);
            // Thin glyphs as in Windows, on whole pixels at every interface size.
            let ppp = ui.ctx().pixels_per_point();
            let px = |v: f32| (v * ppp).round().max(1.0) / ppp;
            let st = Stroke::new(px(1.0), fg);
            let c = theme::crisp_pos(ppp, r.center(), st.width);
            let g = px(5.0);
            let two = px(2.0);
            match k {
                0 => {
                    p.line_segment([c + vec2(-g, -g), c + vec2(g, g)], st);
                    p.line_segment([c + vec2(-g, g), c + vec2(g, -g)], st);
                }
                1 if maxed => {
                    let back = Rect::from_min_max(c + vec2(-g + two, -g), c + vec2(g, g - two));
                    let front = Rect::from_min_max(c + vec2(-g, -g + two), c + vec2(g - two, g));
                    p.line_segment([back.left_top() + vec2(0.0, two), back.left_top()], st);
                    p.line_segment([back.left_top(), back.right_top()], st);
                    p.line_segment([back.right_top(), back.right_bottom()], st);
                    p.line_segment([back.right_bottom(), back.right_bottom() - vec2(two, 0.0)], st);
                    p.rect_stroke(front, CornerRadius::same(1), st, StrokeKind::Middle);
                }
                1 => {
                    p.rect_stroke(Rect::from_center_size(c, vec2(2.0 * g, 2.0 * g)), CornerRadius::same(1), st, StrokeKind::Middle);
                }
                _ => {
                    p.line_segment([c + vec2(-g, 0.0), c + vec2(g, 0.0)], st);
                }
            }
            theme::focus_ring(ui, &resp);
            let tip = match k {
                0 => "Close   Alt+F4",
                1 if maxed => "Restore down   Win+Down",
                1 => "Maximize   Win+Up",
                _ => "Minimize   Win+Down",
            };
            let clicked = resp.tip(tip).clicked();
            if k == 1 {
                max = r;
            } else {
                own.push(r);
            }
            if clicked {
                match k {
                    0 => self.actions.push(Action::Quit),
                    1 => crate::frame::toggle_maximized(),
                    _ => crate::frame::minimize(),
                }
            }
        }
        (max, own)
    }

    pub(super) fn top_bar(&mut self, ui: &mut Ui) {
        let t = th();
        let mut controls = Vec::new();
        let mut max = Rect::NOTHING;
        let bar = ui.horizontal(|ui| {
            ui.set_min_height(TITLE_H);
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            draw_logo(ui.painter(), r);
            ui.add_space(2.0);
            let full = ui.max_rect();
            let menus_end = egui::MenuBar::new()
                .ui(ui, |ui| {
                    self.menus(ui);
                    ui.cursor().min.x
                })
                .inner;
            controls.push(Rect::from_min_max(full.min - vec2(8.0, 0.0), pos2(menus_end, full.max.y)));
            // Command search in the middle of the bar, like the search in Visual Studio,
            // never over the name and buttons at the right.
            let name_w = if self.home {
                0.0
            } else {
                let name = self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into());
                ui.painter().layout_no_wrap(format!("{name}  \u{25CF}"), FontId::proportional(theme::SMALL), t.text_dim).size().x + 12.0
            };
            let right_lim = full.max.x - (3.0 * 46.0 + 8.0 + 28.0 + name_w + 16.0);
            let w = 340.0f32.min(right_lim - menus_end - 32.0);
            if w > 140.0 {
                let x0 = (full.center().x - w * 0.5).max(menus_end + 16.0).min(right_lim - w);
                let r = Rect::from_min_size(pos2(x0, full.center().y - 11.0), vec2(w, 22.0));
                let resp = ui.interact(r, ui.scope_id().with("command-search"), Sense::click());
                controls.push(r);
                let p = ui.painter();
                p.rect_filled(r, CornerRadius::same(theme::RADIUS), if resp.hovered() { t.hover } else { t.raised });
                p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, if resp.hovered() { t.accent } else { t.line }), StrokeKind::Inside);
                theme::icon(p, Rect::from_center_size(pos2(r.min.x + 14.0, r.center().y), vec2(13.0, 13.0)), Icon::Search, t.text_dim);
                p.text(pos2(r.min.x + 28.0, r.center().y), Align2::LEFT_CENTER, "Search commands", FontId::proportional(theme::SMALL), t.text_dim);
                p.text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, "Ctrl+Shift+P", FontId::proportional(11.0), t.text_faint);
                if resp.on_hover_cursor(CursorIcon::Text).clicked() {
                    self.actions.push(Action::CommandPalette);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (m, own) = ui.scope(|ui| self.window_buttons(ui, TITLE_H)).inner;
                max = m;
                controls.extend(own);
                ui.add_space(8.0);
                let light = theme::is_light();
                let tip = if light { "Dark theme" } else { "Light theme" };
                let resp = theme::icon_button(ui, if light { Icon::Moon } else { Icon::Sun }, 24.0, false, tip);
                controls.push(resp.rect);
                if resp.clicked() {
                    self.actions.push(Action::Theme(Some(!light)));
                }
                if !self.home {
                    let name = self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into());
                    let dirty = if self.is_dirty() { "  \u{25CF}" } else { "" };
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(format!("{name}{dirty}")).size(theme::SMALL).color(t.text_dim));
                }
            });
        });
        let r = bar.response.rect;
        let bar = Rect::from_min_max(pos2(0.0, 0.0), pos2(ui.ctx().content_rect().max.x, r.max.y));
        self.ui.area_rects.push((AREA_MENU, bar));
        self.ui.caption = Some((bar, max, controls));
    }
}
