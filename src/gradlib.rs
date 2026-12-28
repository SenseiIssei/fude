//! Gradients with any number of colours: the editor on a bar, the user's own collection
//! and what the gradient tool draws with.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::app::{Action, App, Dialog, GRADIENT_MAPS};
use crate::fill::{Gradient, MAX_STOPS, SHAPES, Stops};
use crate::theme::{self, Btn, Tip, th};

pub type Named = (String, Stops);

/// How the gradient tool draws, besides shape, opacity and the two colours.
#[derive(Clone, Default)]
pub struct Tool {
    pub shape: u8,
    /// As `canvas::Gradient::repeat`.
    pub repeat: u8,
    pub reverse: bool,
    /// Its own colours and their name instead of the foreground and background colour.
    pub own: Option<(String, Arc<Stops>)>,
}

/// The window that edits the tool's own gradient.
pub struct Edit {
    pub name: String,
    pub grad: Gradient,
}

pub fn plain(stops: Stops) -> Gradient {
    Gradient { stops, shape: 0, angle: 0.0, scale: 1.0, offset: [0.0; 2], reverse: false }
}

// ---------- the collection ----------

fn path() -> PathBuf {
    crate::settings::dir("APPDATA").join("gradients.txt")
}

/// One gradient a line: name, then places and colours with opacity.
pub fn to_text(list: &[Named]) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    list.iter()
        .map(|(n, s)| {
            let s: Vec<String> = s.iter().map(|(t, c)| format!("{t:.5}:{}{:02X}", crate::app::hex([c[0], c[1], c[2]]), byte(c[3]))).collect();
            format!("{}\t{}\n", n.replace(['\t', '\n', '\r'], " "), s.join(","))
        })
        .collect()
}

pub fn from_text(t: &str) -> Vec<Named> {
    let stop = |s: &str| {
        let (t, c) = s.split_once(':')?;
        let (rgb, a) = (crate::app::parse_hex(c.get(..6)?)?, u8::from_str_radix(c.get(6..8)?, 16).ok()?);
        let t = t.parse::<f32>().ok().filter(|t| (0.0..=1.0).contains(t))?;
        Some((t, [rgb[0], rgb[1], rgb[2], a as f32 / 255.0]))
    };
    t.lines()
        .filter_map(|l| {
            let (n, s) = l.split_once('\t')?;
            let s: Stops = s.split(',').filter_map(stop).take(MAX_STOPS).collect();
            (s.len() >= 2).then(|| (n.to_string(), s))
        })
        .collect()
}

impl App {
    /// The user's gradients, read from disk when something asks for them first.
    pub(crate) fn gradients(&mut self) -> &mut Vec<Named> {
        let read = self.persist;
        self.gradlib.get_or_insert_with(|| if read { std::fs::read_to_string(path()).map(|t| from_text(&t)).unwrap_or_default() } else { Vec::new() })
    }

    pub(crate) fn store_gradients(&mut self) {
        if !self.persist {
            return;
        }
        let text = to_text(self.gradients());
        if let Some(d) = path().parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(path(), text) {
            self.say(format!("Could not save the gradients: {e}"));
        }
    }

    /// Adds gradients under names that are still free.
    pub(crate) fn add_gradients(&mut self, new: Vec<Named>) {
        let list = self.gradients();
        for (n, s) in new {
            let n = if n.trim().is_empty() { "Gradient".to_string() } else { n.trim().to_string() };
            let name = (1..).map(|k| if k == 1 { n.clone() } else { format!("{n} {k}") }).find(|n| !list.iter().any(|g| g.0 == *n)).unwrap_or(n.clone());
            list.push((name, s));
        }
        self.store_gradients();
    }

    /// Asks for a gradient file of Photoshop, GIMP or Krita.
    pub(crate) fn import_gradients(&mut self) {
        if let Some(f) = rfd::FileDialog::new().add_filter("Gradients", &["grd", "ggr"]).pick_file() {
            self.import_gradient_file(&f);
        }
    }

    pub(crate) fn import_gradient_file(&mut self, f: &std::path::Path) {
        let new = std::fs::read(f).ok().and_then(|d| {
            crate::colour_files::read_grd(&d).or_else(|| crate::colour_files::read_ggr(&String::from_utf8_lossy(&d)).map(|(n, s)| vec![(if n.is_empty() { crate::io::file_stem(f) } else { n }, s)]))
        });
        match new {
            Some(v) => {
                let n = v.len();
                self.add_gradients(v);
                self.say(if n == 1 { "Imported a gradient".into() } else { format!("Imported {n} gradients") });
            }
            None => self.say("No gradients fude can read in that file"),
        }
    }

    /// The colours the gradient tool draws with, sorted.
    pub(crate) fn tool_stops(&self) -> Arc<Stops> {
        let [r, g, b] = self.color;
        let mut s = match &self.grad.own {
            Some((_, s)) if !self.grad.reverse => return s.clone(),
            Some((_, s)) => s.to_vec(),
            None => vec![(0.0, [r, g, b, 1.0]), (1.0, if self.grad_clear { [r, g, b, 0.0] } else { [self.bg[0], self.bg[1], self.bg[2], 1.0] })],
        };
        if self.grad.reverse {
            s.reverse();
            s.iter_mut().for_each(|s| s.0 = 1.0 - s.0);
        }
        Arc::new(s)
    }

    pub(crate) fn set_tool_gradient(&mut self, name: String, stops: Stops) {
        let stops = plain(stops).sorted();
        self.grad.own = Some((name, Arc::new(stops)));
    }

    /// The gradient tool's part of the options bar.
    pub(crate) fn gradient_options(&mut self, ui: &mut Ui) {
        egui::ComboBox::from_id_salt("grad shape").width(90.0).selected_text(SHAPES[self.grad.shape.min(4) as usize]).show_ui(ui, |ui| {
            for (i, n) in SHAPES.iter().enumerate() {
                ui.selectable_value(&mut self.grad.shape, i as u8, *n);
            }
        });
        ui.separator();
        let (r, _) = ui.allocate_exact_size(vec2(70.0, 16.0), Sense::hover());
        let shown = plain(self.tool_stops().to_vec());
        bar(ui.painter(), r, &shown);
        let name = match &self.grad.own {
            Some((n, _)) => n.clone(),
            None if self.grad_clear => "To transparent".into(),
            None => "To background colour".into(),
        };
        self.gradients();
        egui::ComboBox::from_id_salt("grad colours").width(150.0).selected_text(name).show_ui(ui, |ui| {
            for (clear, n) in [(false, "To background colour"), (true, "To transparent")] {
                if ui.selectable_label(self.grad.own.is_none() && self.grad_clear == clear, n).clicked() {
                    self.grad.own = None;
                    self.grad_clear = clear;
                }
            }
            ui.separator();
            if let Some((n, s)) = pick_list(ui, self.gradlib.as_deref().unwrap_or_default()) {
                self.set_tool_gradient(n, s);
            }
        });
        if ui.button("Edit...").tip("Change the colours of the gradient, save and import gradients").clicked() {
            self.actions.push(Action::EditGradient);
        }
        ui.checkbox(&mut self.grad.reverse, "Reverse");
        egui::ComboBox::from_id_salt("grad repeat").width(100.0).selected_text(REPEAT[self.grad.repeat.min(2) as usize]).show_ui(ui, |ui| {
            for (i, n) in REPEAT.iter().enumerate() {
                ui.selectable_value(&mut self.grad.repeat, i as u8, *n);
            }
        });
        ui.separator();
        ui.label("Opacity");
        crate::ui::pct_slider(ui, &mut self.grad_opacity, "");
        ui.label(egui::RichText::new("Drag across the canvas, Shift snaps to 15°").color(th().text_dim));
    }

    pub(crate) fn open_gradient_editor(&mut self) {
        self.tool = crate::app::Tool::Gradient;
        let name = self.grad.own.as_ref().map_or("Gradient".to_string(), |o| o.0.clone());
        let reverse = std::mem::take(&mut self.grad.reverse);
        let grad = plain(self.tool_stops().to_vec());
        self.grad.reverse = reverse;
        self.gradients();
        self.dialog = Dialog::Gradient(Box::new(Edit { name, grad }));
    }

    /// Draws the gradient window. Returns whether it stays open.
    pub(crate) fn gradient_window(&mut self, ctx: &egui::Context, e: &mut Edit) -> bool {
        let mut gone = None;
        let (closed, b) = crate::ui::tool_dialog(ctx, "gradient", "Gradient", 380.0, Align2::LEFT_TOP, vec2(56.0, 100.0), true, |ui| {
            stops_editor(ui, &mut e.grad.stops);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(170.0).char_limit(80));
                if ui.button("Add to my gradients").clicked() {
                    self.add_gradients(vec![(e.name.clone(), e.grad.sorted())]);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Gradients").strong());
                if ui.small_button("Import").tip("Load .grd (Photoshop) or .ggr (GIMP, Krita) gradients").clicked() {
                    self.import_gradients();
                }
                if ui.add_enabled(self.gradients().iter().any(|g| g.0 == e.name), egui::Button::new("Delete").small()).tip("Take the gradient of this name out of my gradients").clicked() {
                    gone = Some(e.name.clone());
                }
            });
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some((n, s)) = pick_list(ui, self.gradlib.as_deref().unwrap_or_default()) {
                    e.name = n;
                    e.grad.stops = s;
                }
            });
            theme::footer(ui, "Use", Some("Cancel"), &[])
        });
        if let Some(n) = gone {
            self.gradients().retain(|g| g.0 != n);
            self.store_gradients();
        }
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary => {
                self.set_tool_gradient(e.name.clone(), e.grad.stops.clone());
                false
            }
            Btn::Cancel => false,
            _ => true,
        }
    }
}

const REPEAT: [&str; 3] = ["No repeat", "Repeat", "There and back"];

/// The built-in and the user's gradients to choose from, each with its colours.
pub fn pick_list(ui: &mut Ui, own: &[Named]) -> Option<Named> {
    let mut hit = None;
    let mut row = |ui: &mut Ui, name: &str, stops: &dyn Fn() -> Stops| {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(200.0), 20.0), Sense::click());
        if !ui.is_rect_visible(r) {
            return;
        }
        if resp.hovered() {
            ui.painter().rect_filled(r, CornerRadius::same(4), th().hover);
        }
        let s = stops();
        bar(ui.painter(), Rect::from_min_size(r.min + vec2(4.0, 3.0), vec2(80.0, 14.0)), &plain(s.clone()));
        ui.painter().text(pos2(r.min.x + 92.0, r.center().y), Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), th().text);
        if resp.clicked() {
            hit = Some((name.to_string(), s));
        }
    };
    for (name, stops) in GRADIENT_MAPS.iter().filter(|g| !g.1.is_empty()) {
        row(ui, name, &|| stops.iter().map(|(t, c)| (*t, [c[0], c[1], c[2], 1.0])).collect());
    }
    for (name, stops) in own {
        row(ui, name, &|| stops.clone());
    }
    if hit.is_some() {
        ui.close();
    }
    hit
}

/// Draws a gradient from left to right, over a chequered ground where it is clear.
pub fn bar(p: &egui::Painter, r: Rect, g: &Gradient) {
    if g.stops.iter().any(|s| s.1[3] < 1.0) {
        p.rect_filled(r, CornerRadius::ZERO, Color32::from_gray(200));
        let n = 5.0;
        for y in 0..(r.height() / n).ceil() as i32 {
            for x in (y % 2..(r.width() / n).ceil() as i32).step_by(2) {
                let a = r.min + vec2(x as f32 * n, y as f32 * n);
                p.rect_filled(Rect::from_min_max(a, (a + vec2(n, n)).min(r.max)), CornerRadius::ZERO, Color32::from_gray(140));
            }
        }
    }
    let t = g.table();
    let mut mesh = egui::Mesh::default();
    for k in 0..=64u32 {
        let i = (k * 255 / 64) as usize * 4;
        let c = Color32::from_rgba_premultiplied(t[i], t[i + 1], t[i + 2], t[i + 3]);
        let x = r.min.x + r.width() * k as f32 / 64.0;
        mesh.colored_vertex(pos2(x, r.min.y), c);
        mesh.colored_vertex(pos2(x, r.max.y), c);
        if k > 0 {
            let n = k * 2;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    p.add(mesh);
}

/// The bar with a handle for each colour. A click beside them adds a colour, dragging
/// moves one, dragging it off the bar takes it away. True when something changed.
pub fn stops_editor(ui: &mut Ui, stops: &mut Stops) -> bool {
    const HANDLES: f32 = 16.0;
    let id = ui.scope_id().with("stops");
    let (mut sel, mut off): (usize, bool) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    sel = sel.min(stops.len().saturating_sub(1));
    let before = stops.clone();
    let (area, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0 + HANDLES), Sense::click_and_drag());
    let line = Rect::from_min_max(area.min + vec2(7.0, 0.0), pos2(area.max.x - 7.0, area.min.y + 22.0));
    let at = |t: f32| line.min.x + t * line.width();
    let mut spare = None;
    if let Some(p) = resp.interact_pointer_pos() {
        let t = ((p.x - line.min.x) / line.width()).clamp(0.0, 1.0);
        if ui.input(|i| i.pointer.primary_pressed()) {
            // The nearest handle; among several in one place the one chosen last.
            let near = |i: &usize| ((at(stops[*i].0) - p.x).abs(), *i != sel);
            let hit = (0..stops.len()).filter(|i| near(i).0 <= 8.0).min_by(|a, b| near(a).partial_cmp(&near(b)).unwrap_or(std::cmp::Ordering::Equal));
            match hit {
                Some(i) => sel = i,
                None if stops.len() < MAX_STOPS => {
                    let c = plain(stops.clone()).at(t);
                    stops.push((t, c));
                    sel = stops.len() - 1;
                }
                None => {}
            }
            off = false;
        } else if resp.dragged() && let Some(s) = stops.get_mut(sel) {
            s.0 = t;
            off = p.y > area.max.y + 24.0 || p.y < area.min.y - 24.0;
        }
    }
    if off && before.len() > 2 {
        if resp.drag_stopped() {
            stops.remove(sel.min(stops.len() - 1));
            sel = sel.saturating_sub(1);
        } else {
            spare = Some(sel);
        }
    }
    if resp.drag_stopped() {
        off = false;
    }
    let mut shown = stops.clone();
    if let Some(i) = spare.filter(|i| *i < shown.len()) {
        shown.remove(i);
    }
    let p = ui.painter();
    bar(p, line, &plain(shown));
    p.rect_stroke(line, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Outside);
    for i in (0..stops.len()).filter(|i| Some(*i) != spare).filter(|i| *i != sel).chain((spare.is_none() && sel < stops.len()).then_some(sel)) {
        let (t, c) = stops[i];
        let x = at(t);
        let r = Rect::from_center_size(pos2(x, line.max.y + 10.0), vec2(11.0, 11.0));
        let rim = if i == sel { th().accent } else { th().text_dim };
        p.add(egui::Shape::convex_polygon(vec![pos2(x, line.max.y), pos2(x + 4.0, r.min.y), pos2(x - 4.0, r.min.y)], rim, Stroke::NONE));
        p.rect_filled(r, CornerRadius::same(2), crate::ui::c32([c[0], c[1], c[2]]));
        p.rect_stroke(r, CornerRadius::same(2), Stroke::new(if i == sel { 2.0 } else { 1.0 }, rim), StrokeKind::Outside);
    }
    let count = stops.len();
    ui.horizontal(|ui| {
        if let Some((t, c)) = stops.get_mut(sel) {
            let mut b = c.map(|v| (v * 255.0).round() as u8);
            if theme::swatch_rim(ui.color_edit_button_srgba_unmultiplied(&mut b)).tip("Colour and opacity of this stop").changed() {
                *c = b.map(|v| v as f32 / 255.0);
            }
            let mut pc = *t * 100.0;
            if ui.add(egui::DragValue::new(&mut pc).range(0.0..=100.0).max_decimals(1).speed(0.2).suffix("%")).tip("Position").changed() {
                *t = pc / 100.0;
            }
            let mut o = c[3] * 100.0;
            if ui.add(egui::DragValue::new(&mut o).range(0.0..=100.0).max_decimals(0).prefix("Opacity ").suffix("%")).changed() {
                c[3] = o / 100.0;
            }
        }
        if ui.add_enabled(count > 2, egui::Button::new("Remove").small()).tip("Take this colour out, or drag its handle off the bar").clicked() {
            stops.remove(sel);
            sel = sel.saturating_sub(1);
        }
    });
    ui.horizontal(|ui| {
        if ui.add_enabled(count < MAX_STOPS, egui::Button::new("Add stop")).tip("Or click on the bar").clicked() {
            let mut g = plain(std::mem::take(stops));
            g.add_stop();
            *stops = g.stops;
            sel = stops.len() - 1;
        }
        if ui.button("Space evenly").clicked() {
            let mut order: Vec<usize> = (0..stops.len()).collect();
            order.sort_by(|a, b| stops[*a].0.total_cmp(&stops[*b].0));
            let last = (stops.len().max(2) - 1) as f32;
            for (k, i) in order.into_iter().enumerate() {
                stops[i].0 = k as f32 / last;
            }
        }
        ui.label(egui::RichText::new(format!("{} colours", stops.len())).color(th().text_dim).size(11.0));
    });
    ui.data_mut(|d| d.insert_temp(id, (sel, off)));
    *stops != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_collection_survives_its_file() {
        let list: Vec<Named> = vec![
            ("Sky\tat night".into(), vec![(0.0, [0.0, 0.2, 0.4, 1.0]), (0.33333, [1.0, 1.0, 1.0, 0.0]), (1.0, [0.6, 0.0, 0.0, 0.2])]),
            ("Long".into(), (0..200).map(|i| (i as f32 / 199.0, [0.2, 0.4, 0.6, 1.0])).collect()),
        ];
        let back = from_text(&to_text(&list));
        assert_eq!((back.len(), back[0].0.as_str(), back[1].1.len()), (2, "Sky at night", 200));
        for (a, b) in list.iter().flat_map(|g| &g.1).zip(back.iter().flat_map(|g| &g.1)) {
            assert!((a.0 - b.0).abs() < 1e-4 && (0..4).all(|i| (a.1[i] - b.1[i]).abs() < 0.003));
        }
        assert!(from_text("x\t0:FFFFFFFF\ny\nz\t2:000000FF,q:1,0:\u{e4}\u{e4}\u{e4}\u{e4},1:12\n").is_empty());
    }
}
