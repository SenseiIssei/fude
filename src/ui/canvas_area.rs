//! What lies over the picture: rulers, messages, pen cursor and the pop-up palette.

use std::time::Duration;

use egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};

use crate::app::{App, hsv_to_rgb, Tool};
use crate::theme::{self, th};
use super::{brush_dab, c32, color_wheel_in};

impl App {
    /// Left-handed mode: Windows draws its cursor at the unrotated spot, so hide it and
    /// draw our own where the pen really is.
    pub(super) fn pen_cursor(&mut self, ctx: &egui::Context) {
        if !(self.lefty && self.pen_in_range) {
            return;
        }
        let Some(p) = self.last_pen else { return };
        ctx.set_cursor_icon(CursorIcon::None);
        let ppp = self.ppp();
        let c = pos2(p.x / ppp, p.y / ppp);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("pen-cursor")));
        let on_canvas = self.canvas_all.get().contains(c);
        if on_canvas {
            for (w, col) in [(3.0, Color32::from_black_alpha(140)), (1.2, Color32::WHITE)] {
                let s = Stroke::new(w, col);
                painter.line_segment([c - vec2(7.0, 0.0), c - vec2(2.5, 0.0)], s);
                painter.line_segment([c + vec2(2.5, 0.0), c + vec2(7.0, 0.0)], s);
                painter.line_segment([c - vec2(0.0, 7.0), c - vec2(0.0, 2.5)], s);
                painter.line_segment([c + vec2(0.0, 2.5), c + vec2(0.0, 7.0)], s);
            }
        } else {
            let arrow = vec![c, c + vec2(0.0, 15.0), c + vec2(4.0, 11.5), c + vec2(7.0, 17.0), c + vec2(9.0, 16.0), c + vec2(6.2, 10.6), c + vec2(11.0, 10.6)];
            painter.add(Shape::closed_line(arrow.clone(), Stroke::new(2.5, Color32::BLACK)));
            painter.add(Shape::convex_polygon(vec![c, c + vec2(0.0, 15.0), c + vec2(11.0, 10.6)], Color32::WHITE, Stroke::NONE));
            painter.add(Shape::convex_polygon(vec![c + vec2(4.0, 11.5), c + vec2(7.0, 17.0), c + vec2(9.0, 16.0), c + vec2(6.2, 10.6)], Color32::WHITE, Stroke::NONE));
        }
        ctx.request_repaint();
    }

    pub(super) fn canvas_area(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        if self.split.is_some() && !ui.input(|i| i.pointer.any_down()) {
            if let Some(p) = ui.ctx().pointer_hover_pos() {
                self.split_follow(p);
            }
        }
        let rect = self.split_layout(full);
        self.canvas_rect.set(rect);
        let resp = ui.allocate_rect(full, Sense::hover());
        if let Some((_, other)) = self.split_other() {
            // The divider, and a thin line along the top of the active pane.
            let p = ui.painter();
            let mid = (rect.center().x + other.center().x) * 0.5;
            p.vline(mid, full.y_range(), Stroke::new(2.0, th().chrome));
            p.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, th().accent));
        }
        let ppp = self.ppp();
        let hover = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p));
        self.hover = hover.map(|p| [p.x * ppp, p.y * ppp]);
        self.sel_tools_follow();
        self.crop_follow();
        let painter = ui.painter_at(rect);

        // Symmetry guides
        let doc = self.doc_size();
        let to = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            pos2(s[0] / ppp, s[1] / ppp)
        };
        if !self.home {
            self.symmetry_guides(&painter, &to);
            self.content_fill_guides(&painter, &to);
            self.camera_guide(&painter, &to);
        }
        let z = self.view.zoom / ppp;

        // Grid: main lines every grid_size px, finer ones between when there is room.
        if self.show_grid && !self.home {
            let main = self.grid_size.max(1.0);
            let sub = main / self.grid_sub.max(1) as f32;
            for (step, col) in [(sub, Color32::from_white_alpha(18)), (main, Color32::from_white_alpha(48))] {
                if step * z < 6.0 || (step == sub && self.grid_sub <= 1) {
                    continue;
                }
                let st = Stroke::new(1.0, col);
                let mut x = step;
                while x < doc[0] {
                    painter.line_segment([to([x, 0.0]), to([x, doc[1]])], st);
                    x += step;
                }
                let mut y = step;
                while y < doc[1] {
                    painter.line_segment([to([0.0, y]), to([doc[0], y])], st);
                    y += step;
                }
            }
        }

        if !self.home {
            self.pixel_grid(&painter, &to, painter.clip_rect());
        }

        // Guides
        if self.show_guides && !self.home {
            let st = Stroke::new(1.0, Color32::from_rgb(80, 200, 230));
            for &(vertical, at) in &self.canvas.aids.guides {
                let (a, b) = if vertical { ([at, -doc[1]], [at, doc[1] * 2.0]) } else { ([-doc[0], at], [doc[0] * 2.0, at]) };
                painter.line_segment([to(a), to(b)], st);
            }
        }

        // Perspective guide: lines fanning out of each vanishing point, and the horizon.
        if self.canvas.aids.persp > 0 && !self.home {
            let st = Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 150, 90, 70));
            let reach = (doc[0] + doc[1]) * 3.0;
            let vps = &self.canvas.aids.vps[..self.canvas.aids.persp as usize];
            if self.canvas.aids.persp >= 2 {
                painter.line_segment([to(vps[0]), to(vps[1])], Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 150, 90, 150)));
            } else {
                let [x, y] = vps[0];
                let (a, b) = if self.canvas.aids.upright() { ([x, -doc[1]], [x, doc[1] * 2.0]) } else { ([-doc[0], y], [doc[0] * 2.0, y]) };
                painter.line_segment([to(a), to(b)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 150, 90, 150)));
            }
            for vp in vps {
                for k in 0..24 {
                    let a = k as f32 / 24.0 * std::f32::consts::TAU;
                    painter.line_segment([to(*vp), to([vp[0] + a.cos() * reach, vp[1] + a.sin() * reach])], st);
                }
            }
            for vp in vps {
                let c = to(*vp);
                painter.circle_filled(c, 6.0, Color32::from_rgb(240, 150, 90));
                painter.circle_stroke(c, 6.0, Stroke::new(1.5, Color32::WHITE));
            }
        }

        self.assist_overlay(&painter, &to);

        // Selection outlines and the shape being dragged
        let (outlines, active, closed) = self.overlay_shapes();
        let ants = |pts: &[Pos2], close: bool| {
            let mut v = pts.to_vec();
            if close && !v.is_empty() {
                v.push(v[0]);
            }
            painter.add(Shape::line(v.clone(), Stroke::new(1.0, Color32::WHITE)));
            painter.extend(Shape::dashed_line(&v, Stroke::new(1.0, Color32::BLACK), 4.0, 4.0));
        };
        for o in &outlines {
            ants(o, true);
        }
        if !active.is_empty() {
            ants(&active, closed);
        }

        self.vec_overlay(&painter, &to);
        self.text_overlay(&painter, &to);

        // Gradient being dragged
        if let Some(g) = &self.canvas.grad {
            let (a, b) = (to(g.a), to(g.b));
            painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(120)));
            painter.line_segment([a, b], Stroke::new(1.2, Color32::WHITE));
            let ends = [g.stops.first(), g.stops.last()].map(|s| s.map_or([0.0; 4], |s| s.1));
            for (p, c) in [(a, ends[0]), (b, ends[1])] {
                painter.circle_filled(p, 5.0, Color32::from_rgba_unmultiplied((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8));
                painter.circle_stroke(p, 5.0, Stroke::new(1.5, Color32::WHITE));
            }
            if g.shape == 1 {
                painter.circle_stroke(a, a.distance(b), Stroke::new(1.0, Color32::from_white_alpha(140)));
            }
        }

        self.crop_overlay(&painter, &to);

        // Free transform box with its handles
        let mut grab = None;
        if let Some(x) = self.canvas.xform.as_ref().filter(|x| x.mode != crate::canvas::XMode::Free) {
            let dark = Stroke::new(3.0, Color32::from_black_alpha(120));
            let light = Stroke::new(1.0, Color32::WHITE);
            let pts: Vec<Pos2> = x.points().iter().map(|q| to(*q)).collect();
            let mut lines: Vec<Vec<Pos2>> = Vec::new();
            if x.bend.is_some() {
                App::bend_overlay(x, &painter, &to);
            } else if pts.len() == 4 {
                lines.push(vec![pts[0], pts[1], pts[2], pts[3], pts[0]]);
            } else {
                for j in 0..4 {
                    lines.push((0..4).map(|i| pts[j * 4 + i]).collect());
                    lines.push((0..4).map(|i| pts[i * 4 + j]).collect());
                }
            }
            for l in lines {
                painter.add(Shape::line(l.clone(), dark));
                painter.add(Shape::line(l, light));
            }
            for p in pts.iter().filter(|_| x.bend.is_none()) {
                painter.circle_filled(*p, 5.0, Color32::WHITE);
                painter.circle_stroke(*p, 5.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
            }
            if let Some(hv) = hover {
                let g = self.xform_drag_grab().unwrap_or_else(|| self.xform_hit([hv.x * ppp, hv.y * ppp]));
                grab = Some(match g {
                    crate::app::Grab::Point(_) => CursorIcon::Crosshair,
                    _ => CursorIcon::Move,
                });
            }
        } else if let Some(x) = &self.canvas.xform {
            let c = x.corners().map(to);
            let dark = Stroke::new(3.0, Color32::from_black_alpha(120));
            let light = Stroke::new(1.0, Color32::WHITE);
            let ring: Vec<Pos2> = vec![c[0], c[1], c[2], c[3], c[0]];
            painter.add(Shape::line(ring.clone(), dark));
            painter.add(Shape::line(ring, light));
            let [w, h] = x.size();
            for k in 0..8 {
                let g = if k < 4 { crate::app::Grab::Corner(k) } else { crate::app::Grab::Edge(k - 4) };
                let [gx, gy] = g.signs();
                let p = to(x.to_doc([gx * w * 0.5, gy * h * 0.5]));
                let r = Rect::from_center_size(p, vec2(9.0, 9.0));
                painter.rect_filled(r, CornerRadius::same(2), Color32::WHITE);
                painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, Color32::from_black_alpha(160)), StrokeKind::Outside);
            }
            let m = to(x.center);
            if self.xform_opts.point || x.pivot != [0.0; 2] {
                let c = to(x.pivot_now());
                for s in [dark, light] {
                    painter.circle_stroke(c, 5.0, s);
                    painter.line_segment([c - vec2(9.0, 0.0), c + vec2(9.0, 0.0)], s);
                    painter.line_segment([c - vec2(0.0, 9.0), c + vec2(0.0, 9.0)], s);
                }
            } else {
                painter.circle_stroke(m, 4.0, dark);
                painter.circle_stroke(m, 4.0, light);
            }
            if let Some(hv) = hover {
                let g = self.xform_drag_grab().unwrap_or_else(|| self.xform_hit([hv.x * ppp, hv.y * ppp]));
                // Resize cursors follow the handle's direction on screen, whatever the rotation.
                let [gx, gy] = g.signs();
                let hp = to(x.to_doc([gx * w * 0.5, gy * h * 0.5]));
                let a = (hp.y - m.y).atan2(hp.x - m.x).to_degrees().rem_euclid(180.0);
                grab = Some(match g {
                    crate::app::Grab::Move => CursorIcon::Move,
                    crate::app::Grab::Pivot => CursorIcon::Crosshair,
                    crate::app::Grab::Rotate => CursorIcon::Alias,
                    _ if !(22.5..157.5).contains(&a) => CursorIcon::ResizeHorizontal,
                    _ if a < 67.5 => CursorIcon::ResizeNwSe,
                    _ if a < 112.5 => CursorIcon::ResizeVertical,
                    _ => CursorIcon::ResizeNeSw,
                });
            }
        }

        // Clone source: a cross where the copy comes from.
        if matches!(self.tool, Tool::Clone | Tool::Heal) && !self.home {
            let doc = self.doc_size();
            let at = match (self.clone_src, self.clone_off, self.cursor_px().or(self.hover)) {
                (Some(_), Some(o), Some(c)) => {
                    let d = self.view.screen_to_doc(c, doc);
                    Some([d[0] - o[0], d[1] - o[1]])
                }
                (Some(s), _, _) => Some(s),
                _ => None,
            };
            if let Some(s) = at {
                let c = self.view.doc_to_screen(s, doc);
                let c = pos2(c[0] / ppp, c[1] / ppp);
                for (w, col) in [(3.0, Color32::from_black_alpha(110)), (1.0, Color32::from_white_alpha(230))] {
                    let st = Stroke::new(w, col);
                    painter.line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], st);
                    painter.line_segment([c - vec2(0.0, 7.0), c + vec2(0.0, 7.0)], st);
                }
            }
        }

        // Brush outline
        let over_canvas = hover.is_some() || self.stroking() || self.sizing();
        let liquify = self.liquify.as_ref().map(|l| l.size).or(self.sel_pen_size());
        if over_canvas && (matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Heal | Tool::Tone) || liquify.is_some()) && !self.dragging_view() && self.palette.is_none() && self.canvas.xform.is_none() {
            if let Some(c) = self.cursor_px().or(self.hover) {
                let r = liquify.unwrap_or(self.current_brush().size) * 0.5 * self.view.zoom / ppp;
                let at = c;
                let c = pos2(c[0] / ppp, c[1] / ppp);
                if self.sizing() {
                    // How far the brush is solid and where it fades.
                    let hard = self.current_brush().hardness.clamp(0.0, 0.98);
                    let film = Color32::from_rgba_unmultiplied(220, 40, 40, 120);
                    let mut mesh = egui::Mesh::default();
                    mesh.colored_vertex(c, film);
                    let n = 64u32;
                    for i in 0..=n {
                        let v = egui::Vec2::angled(i as f32 / n as f32 * std::f32::consts::TAU);
                        mesh.colored_vertex(c + v * r * hard, film);
                        mesh.colored_vertex(c + v * r, Color32::TRANSPARENT);
                        if i > 0 {
                            let k = i * 2 + 1;
                            mesh.add_triangle(0, k - 2, k);
                            mesh.add_triangle(k - 2, k - 1, k);
                            mesh.add_triangle(k - 1, k, k + 1);
                        }
                    }
                    painter.add(mesh);
                }
                let cell = self.pixel_cursor(self.view.screen_to_doc(at, doc)).filter(|_| liquify.is_none() && matches!(self.tool, Tool::Brush | Tool::Eraser) && self.view.zoom >= 2.0);
                if let Some([a, b]) = cell {
                    let pts: Vec<Pos2> = [a, [b[0], a[1]], b, [a[0], b[1]]].iter().map(|q| to(*q)).collect();
                    painter.add(Shape::closed_line(pts.clone(), Stroke::new(2.5, Color32::from_black_alpha(110))));
                    painter.add(Shape::closed_line(pts, Stroke::new(1.0, Color32::from_white_alpha(220))));
                } else if r > 3.0 {
                    painter.circle_stroke(c, r, Stroke::new(2.5, Color32::from_black_alpha(110)));
                    painter.circle_stroke(c, r, Stroke::new(1.0, Color32::from_white_alpha(220)));
                }
            }
        }
        if hover.is_some() {
            let icon = match self.tool {
                _ if self.dragging_view() => CursorIcon::Grabbing,
                Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Picker | Tool::Move | Tool::RectSel | Tool::EllipseSel | Tool::Lasso | Tool::PolyLasso | Tool::MagLasso | Tool::Wand | Tool::SelBrush
                    if grab.is_some() =>
                {
                    grab.unwrap_or_default()
                }
                Tool::Hand => CursorIcon::Grab,
                Tool::Zoom => CursorIcon::ZoomIn,
                Tool::Move => CursorIcon::Move,
                Tool::Rotate => CursorIcon::Alias,
                Tool::Text => CursorIcon::Text,
                _ => CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        if !self.home && self.show_rulers {
            self.rulers(&painter, rect);
        }
        if !self.home && self.show_navigator && !self.ui_hidden {
            self.navigator(ui, rect);
        }
        let _ = resp;
        self.osd_pill(ui, rect);
    }

    /// Rulers along the top and left edge of the canvas, in document pixels.
    fn rulers(&self, painter: &egui::Painter, rect: Rect) {
        let ppp = self.ppp();
        let doc = self.doc_size();
        let z = self.view.zoom / ppp;
        let rw = crate::app::RULER;
        let bg = th().chrome;
        let top = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + rw));
        let left = Rect::from_min_max(rect.min, pos2(rect.min.x + rw, rect.max.y));
        painter.rect_filled(top, 0.0, bg);
        painter.rect_filled(left, 0.0, bg);
        // Step between numbered ticks: 1, 2 or 5 times a power of ten, at least 60 points apart.
        let want = 60.0 / z.max(1e-6);
        let mag = 10f32.powf(want.log10().floor());
        let step = [1.0, 2.0, 5.0, 10.0].iter().map(|k| k * mag).find(|v| *v >= want).unwrap_or(mag * 10.0);
        let minor = step / 5.0;
        let to_screen = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            pos2(s[0] / ppp, s[1] / ppp)
        };
        let at = |p: Pos2| self.view.screen_to_doc([p.x * ppp, p.y * ppp], doc);
        let tick = Stroke::new(1.0, Color32::from_gray(110));
        let font = FontId::monospace(9.0);
        // Top: document x under each screen column of the ruler.
        let (a, b) = (at(top.left_center())[0], at(top.right_center())[0]);
        let (x0, x1) = (a.min(b), a.max(b));
        let mut v = (x0 / minor).floor() * minor;
        let y_mid = at(top.center())[1];
        while v <= x1 {
            let sx = to_screen([v, y_mid]).x;
            if sx > top.min.x + rw && sx < top.max.x {
                let major = (v / step).round() * step == v || ((v / step) - (v / step).round()).abs() < 1e-3;
                painter.line_segment([pos2(sx, top.max.y - if major { 10.0 } else { 4.0 }), pos2(sx, top.max.y)], tick);
                if major {
                    painter.text(pos2(sx + 2.0, top.min.y + 1.0), Align2::LEFT_TOP, format!("{}", v.round() as i64), font.clone(), th().text_dim);
                }
            }
            v += minor;
        }
        // Left: document y.
        let (a, b) = (at(left.center_top())[1], at(left.center_bottom())[1]);
        let (y0, y1) = (a.min(b), a.max(b));
        let mut v = (y0 / minor).floor() * minor;
        let x_mid = at(left.center())[0];
        while v <= y1 {
            let sy = to_screen([x_mid, v]).y;
            if sy > left.min.y + rw && sy < left.max.y {
                let major = ((v / step) - (v / step).round()).abs() < 1e-3;
                painter.line_segment([pos2(left.max.x - if major { 10.0 } else { 4.0 }, sy), pos2(left.max.x, sy)], tick);
                if major {
                    painter.text(pos2(left.min.x + 1.0, sy + 2.0), Align2::LEFT_TOP, format!("{}", v.round() as i64), font.clone(), th().text_dim);
                }
            }
            v += minor;
        }
        // Where the pointer is.
        if let Some(h) = self.hover {
            let hp = pos2(h[0] / ppp, h[1] / ppp);
            let mark = Stroke::new(1.0, th().accent);
            painter.line_segment([pos2(hp.x, top.min.y), pos2(hp.x, top.max.y)], mark);
            painter.line_segment([pos2(left.min.x, hp.y), pos2(left.max.x, hp.y)], mark);
        }
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(rw, rw)), 0.0, bg);
        painter.line_segment([pos2(top.min.x, top.max.y), pos2(top.max.x, top.max.y)], Stroke::new(1.0, th().line));
        painter.line_segment([pos2(left.max.x, left.min.y), pos2(left.max.x, left.max.y)], Stroke::new(1.0, th().line));
    }

    /// Zoom, rotation or size notice at the top of the canvas, fading out.
    fn osd_pill(&mut self, ui: &mut Ui, area: Rect) {
        let Some((text, at)) = &self.osd else { return };
        let age = at.elapsed().as_secs_f32();
        const HOLD: f32 = 0.8;
        const FADE: f32 = 0.3;
        if age > HOLD + FADE {
            self.osd = None;
            return;
        }
        let alpha = if age < HOLD { 1.0 } else { 1.0 - (age - HOLD) / FADE };
        let painter = ui.painter_at(area);
        let galley = painter.layout_no_wrap(text.clone(), FontId::proportional(14.0), th().text.gamma_multiply(alpha));
        let size = galley.size() + vec2(28.0, 14.0);
        let r = Rect::from_center_size(pos2(area.center().x, area.top() + 18.0 + size.y * 0.5), size);
        painter.rect_filled(r, CornerRadius::same(theme::RADIUS + 1), th().raised.gamma_multiply(alpha * 0.95));
        painter.rect_stroke(r, CornerRadius::same(255), Stroke::new(1.0, th().line.gamma_multiply(alpha)), StrokeKind::Inside);
        painter.galley(r.center() - galley.size() * 0.5, galley, th().text);
        let next = if age < HOLD { HOLD - age } else { 1.0 / 60.0 };
        ui.ctx().request_repaint_after(Duration::from_secs_f32(next));
    }

    /// Krita-style ring around the pointer: brushes outside, colour wheel inside,
    /// recent colours in between. Right click or a click outside closes it.
    pub(super) fn popup_palette(&mut self, ctx: &egui::Context) {
        let Some(c0) = self.palette else { return };
        let fresh = std::mem::replace(&mut self.palette_fresh, false);
        const R: f32 = 150.0;
        let screen = ctx.content_rect();
        let c = pos2(c0.x.clamp(screen.left() + R, (screen.right() - R).max(screen.left() + R)), c0.y.clamp(screen.top() + R, (screen.bottom() - R).max(screen.top() + R)));
        let mut close = false;
        let mut pick_brush = None;
        let mut pick_color = None;
        egui::Area::new(egui::Id::unique("popup-palette"))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .fixed_pos(c - vec2(R, R))
            .show(ctx, |ui| {
                let (rect, bg) = ui.allocate_exact_size(vec2(2.0 * R, 2.0 * R), Sense::click());
                let p = ui.painter().clone();
                p.circle_filled(rect.center() + vec2(0.0, 3.0), R - 2.0, Color32::from_black_alpha(70));
                p.circle_filled(rect.center(), R - 4.0, th().panel.gamma_multiply(0.97));
                p.circle_stroke(rect.center(), R - 4.0, Stroke::new(1.0, th().line));
                p.circle_stroke(rect.center(), 101.0, Stroke::new(1.0, th().line));
                // Brushes on the outer ring
                let ring = crate::brushlib::ring(&self.brushes);
                let n = ring.len().max(1);
                let mut hovered_name = None;
                for (k, i) in ring.into_iter().enumerate() {
                    let b = &self.brushes[i];
                    let a = -std::f32::consts::FRAC_PI_2 + k as f32 / n as f32 * std::f32::consts::TAU;
                    let bc = rect.center() + vec2(a.cos(), a.sin()) * 124.0;
                    let br = Rect::from_center_size(bc, vec2(38.0, 38.0));
                    let resp = ui.interact(br, ui.scope_id().with(("pal-brush", i)), Sense::click());
                    let sel = self.tool == Tool::Brush && i == self.brush_idx;
                    let fill = if sel {
                        th().select
                    } else if resp.hovered() {
                        th().hover
                    } else {
                        th().raised
                    };
                    p.circle_filled(bc, 18.0, fill);
                    p.circle_stroke(bc, 18.0, Stroke::new(if sel { 1.5 } else { 1.0 }, if sel { th().accent } else { th().line }));
                    brush_dab(&p, bc, 12.0, b);
                    if resp.hovered() {
                        hovered_name = Some(b.name.clone());
                    }
                    if resp.clicked() {
                        pick_brush = Some(i);
                    }
                }
                // Recent colours between the rings
                let m = self.recent.len().min(16);
                for (i, col) in self.recent.iter().take(m).enumerate() {
                    let a = -std::f32::consts::FRAC_PI_2 + (i as f32 + 0.5) / m as f32 * std::f32::consts::TAU;
                    let cc = rect.center() + vec2(a.cos(), a.sin()) * 90.0;
                    let resp = ui.interact(Rect::from_center_size(cc, vec2(16.0, 16.0)), ui.scope_id().with(("pal-recent", i)), Sense::click());
                    p.circle_filled(cc, if resp.hovered() { 7.5 } else { 6.0 }, c32(*col));
                    p.circle_stroke(cc, if resp.hovered() { 7.5 } else { 6.0 }, Stroke::new(1.0, Color32::from_black_alpha(140)));
                    if resp.clicked() {
                        pick_color = Some(*col);
                    }
                }
                // Colour wheel in the middle, current colour as a dot in its square's corner
                let wr = Rect::from_center_size(rect.center(), vec2(150.0, 150.0));
                if color_wheel_in(ui, wr, ui.scope_id().with("pal-wheel"), &mut self.hsv, &mut self.ui.palette_zone) {
                    self.color = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
                }
                if let Some(name) = hovered_name {
                    let t = pos2(rect.center().x, rect.bottom() + 10.0);
                    let g = p.layout_no_wrap(name, FontId::proportional(theme::SMALL), th().text);
                    let r = Rect::from_center_size(t + vec2(0.0, g.size().y * 0.5), g.size() + vec2(16.0, 8.0));
                    p.rect_filled(r, CornerRadius::same(theme::RADIUS), th().raised);
                    p.rect_stroke(r, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, th().line), StrokeKind::Inside);
                    p.galley(r.center() - g.size() * 0.5, g, th().text);
                }
                // A click on the plate itself, outside every control, closes the palette.
                let d = bg.interact_pointer_pos().map(|q| (q - rect.center()).length()).unwrap_or(0.0);
                if bg.clicked() && d > R - 4.0 {
                    close = true;
                }
            });
        if let Some(i) = pick_brush {
            self.tool = Tool::Brush;
            self.pick_brush(i);
            close = true;
        }
        if let Some(col) = pick_color {
            self.set_color(col);
        }
        if !fresh {
            let outside = ctx.input(|i| {
                let press = i.pointer.any_pressed();
                let pos = i.pointer.interact_pos();
                press && pos.is_some_and(|q| (q - c).length() > R - 4.0)
            });
            let secondary = ctx.input(|i| i.pointer.secondary_pressed());
            if outside || secondary {
                close = true;
            }
        }
        if close {
            self.palette = None;
        }
    }
}
