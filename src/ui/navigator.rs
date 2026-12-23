//! The navigator, as a panel and on the canvas.

use egui::{Color32, CornerRadius, pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};

use crate::app::{Action, App, MAX_ZOOM, MIN_ZOOM};
use crate::theme::{self, Icon, th};

impl App {
    /// The whole picture with the visible part framed; a drag moves the view.
    pub(super) fn nav_pane(&mut self, ui: &mut Ui) {
        self.ui.nav_shown = true;
        let [nw, nh] = crate::app::NAV_SIZE;
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, w * nh as f32 / nw as f32), Sense::click_and_drag());
        match self.thumbs.get(&crate::app::NAV_THUMB).map(|t| t.id) {
            Some(tid) => self.navigator_body(ui, r, resp, tid),
            None => {
                ui.painter().rect_filled(r, CornerRadius::ZERO, th().editor);
                // The picture is made with the next frame.
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if theme::icon_button(ui, Icon::Minus, 22.0, false, &self.ka("Zoom out", Action::ZoomOut)).clicked() {
                self.actions.push(Action::ZoomOut);
            }
            ui.spacing_mut().slider_width = (ui.available_width() - 30.0).max(40.0);
            let mut z = self.view.zoom;
            if ui.add(egui::Slider::new(&mut z, MIN_ZOOM..=MAX_ZOOM).logarithmic(true).show_value(false)).changed() {
                self.goal = None;
                self.set_zoom(z);
            }
            if theme::icon_button(ui, Icon::Add, 22.0, false, &self.ka("Zoom in", Action::ZoomIn)).clicked() {
                self.actions.push(Action::ZoomIn);
            }
        });
    }

    /// Small picture of the whole document with the visible part marked. Click or drag
    /// on it to look somewhere else.
    pub(super) fn navigator(&mut self, ui: &mut Ui, area: Rect) {
        let Some(t) = self.thumbs.get(&crate::app::NAV_THUMB) else {
            // The picture is made with the next frame.
            ui.ctx().request_repaint();
            return;
        };
        let tid = t.id;
        let [nw, nh] = crate::app::NAV_SIZE;
        let size = vec2(nw as f32, nh as f32);
        let at = pos2(area.max.x - size.x - 12.0, area.max.y - size.y - 12.0);
        // Its own layer above the canvas, so the pen there never paints.
        egui::Area::new(egui::Id::unique("navigator"))
            .fixed_pos(at)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
                self.navigator_body(ui, r, resp, tid);
            });
    }

    fn navigator_body(&mut self, ui: &mut Ui, r: Rect, resp: egui::Response, tid: egui::TextureId) {
        let size = r.size();
        let p = ui.painter();
        p.rect_filled(r.expand(3.0), CornerRadius::same(6), Color32::from_rgba_unmultiplied(20, 21, 25, 230));
        p.image(tid, r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let doc = self.doc_size();
        let kn = (doc[0] / size.x).max(doc[1] / size.y);
        let to_nav = |d: [f32; 2]| pos2(r.center().x + (d[0] - doc[0] * 0.5) / kn, r.center().y + (d[1] - doc[1] * 0.5) / kn);
        let ppp = self.ppp();
        let c = self.canvas_rect.get();
        let corners = [c.left_top(), c.right_top(), c.right_bottom(), c.left_bottom()]
            .map(|q| to_nav(self.view.screen_to_doc([q.x * ppp, q.y * ppp], doc)));
        let mut ring = corners.to_vec();
        ring.push(corners[0]);
        p.add(Shape::line(ring, Stroke::new(1.5, th().accent)));
        p.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, th().line), StrokeKind::Outside);
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) {
            let d = [(pos.x - r.center().x) * kn + doc[0] * 0.5, (pos.y - r.center().y) * kn + doc[1] * 0.5];
            let target = self.area_center();
            self.goal = None;
            self.view.pin(d, target, doc);
        }
    }
}
