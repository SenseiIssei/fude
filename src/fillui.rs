//! The fill layer window, its commands and the small pictures in the layers panel.

use std::sync::Arc;

use egui::{Align2, Color32, Rect, Ui, pos2, vec2};

use crate::app::{Action, App, Dialog, GRADIENT_MAPS};
use crate::fill::{Fill, Gradient, KINDS, MAX_STOPS, PATTERNS, Pattern, SHAPES, Tile};
use crate::styleui::percent;
use crate::theme::{self, Btn, Tip};
use crate::ui::{c32, tool_dialog};

const TONES: [&str; 2] = ["Screentone: dots", "Screentone: lines"];

/// The settings of a fill layer before its window opened, for cancel and the history.
pub struct FillEdit {
    id: u64,
    old: Fill,
    /// The layer was just made: cancel takes it away again.
    fresh: bool,
}

/// Draws a gradient from left to right.
fn bar(p: &egui::Painter, r: Rect, g: &Gradient) {
    let t = g.table();
    let mut mesh = egui::Mesh::default();
    for k in 0..=32u32 {
        let i = (k * 255 / 32) as usize * 4;
        let c = Color32::from_rgba_premultiplied(t[i], t[i + 1], t[i + 2], t[i + 3]);
        let x = r.min.x + r.width() * k as f32 / 32.0;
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

/// The panel picture of a colour or gradient (a pattern's tile gets a real one).
pub fn swatch(p: &egui::Painter, r: Rect, f: &Fill) -> bool {
    match f {
        Fill::Color(c) => p.rect_filled(r, 3.0, c32(*c)),
        Fill::Gradient(g) => {
            bar(p, r, g);
            return true;
        }
        Fill::Pattern(_) => return false,
    };
    true
}

fn color_button(ui: &mut Ui, c: &mut [f32; 4], tip: &str) {
    let mut b = c.map(|v| (v * 255.0).round() as u8);
    if crate::theme::swatch_rim(ui.color_edit_button_srgba_unmultiplied(&mut b)).tip(tip).changed() {
        *c = b.map(|v| v as f32 / 255.0);
    }
}

fn angle(ui: &mut Ui, v: &mut f32) {
    ui.add(egui::Slider::new(v, -180.0..=180.0).text("Angle °").max_decimals(0));
}

fn scale(ui: &mut Ui, v: &mut f32) {
    ui.add(egui::Slider::new(v, 0.1..=10.0).logarithmic(true).text("Scale").custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
}

pub(crate) fn gradient_body(ui: &mut Ui, g: &mut Gradient, fg: [f32; 3], bg: [f32; 3]) {
    let solid = |c: [f32; 3], a: f32| [c[0], c[1], c[2], a];
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("fill preset").width(180.0).selected_text("Presets").show_ui(ui, |ui| {
            if ui.button("Foreground to transparent").clicked() {
                g.stops = vec![(0.0, solid(fg, 1.0)), (1.0, solid(fg, 0.0))];
            }
            for (name, stops) in GRADIENT_MAPS {
                if ui.button(name).clicked() {
                    g.stops = match stops {
                        [] => vec![(0.0, solid(fg, 1.0)), (1.0, solid(bg, 1.0))],
                        s => s.iter().map(|(t, c)| (*t, solid(*c, 1.0))).collect(),
                    };
                }
            }
        });
        egui::ComboBox::from_id_salt("fill shape").width(100.0).selected_text(SHAPES[g.shape as usize]).show_ui(ui, |ui| {
            for (i, n) in SHAPES.iter().enumerate() {
                ui.selectable_value(&mut g.shape, i as u8, *n);
            }
        });
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), egui::Sense::hover());
    bar(ui.painter(), r, g);
    let mut gone = None;
    let n = g.stops.len();
    egui::Grid::new("fill stops").num_columns(6).spacing(vec2(6.0, 4.0)).show(ui, |ui| {
        for (i, (t, c)) in g.stops.iter_mut().enumerate() {
            color_button(ui, c, "Colour and opacity of this stop");
            let mut pc = *t * 100.0;
            if ui.add(egui::DragValue::new(&mut pc).range(0.0..=100.0).max_decimals(0).suffix("%")).tip("Position").changed() {
                *t = pc / 100.0;
            }
            if ui.add_enabled(n > 2, egui::Button::new("Remove").small()).clicked() {
                gone = Some(i);
            }
            if i % 2 == 1 {
                ui.end_row();
            }
        }
    });
    if let Some(i) = gone {
        g.stops.remove(i);
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(n < MAX_STOPS, egui::Button::new("Add stop")).clicked() {
            g.add_stop();
        }
        ui.checkbox(&mut g.reverse, "Reverse");
    });
    angle(ui, &mut g.angle);
    scale(ui, &mut g.scale);
    for (v, n) in g.offset.iter_mut().zip(["Horizontal", "Vertical"]) {
        ui.add(egui::Slider::new(v, -1.0..=1.0).text(n).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
    }
}

/// Returns true when a picture should be picked from a file.
pub(crate) fn pattern_body(ui: &mut Ui, p: &mut Pattern, defined: Option<&Arc<[u8]>>) -> bool {
    let mut pick = false;
    ui.horizontal(|ui| {
        let name = match p.tile {
            Tile::Drawn(k) => PATTERNS[k as usize],
            Tile::Tone { lines, .. } => TONES[lines as usize],
            Tile::Image(_) => "Picture",
        };
        egui::ComboBox::from_id_salt("fill pattern").width(150.0).selected_text(name).show_ui(ui, |ui| {
            for (i, n) in PATTERNS.iter().enumerate() {
                ui.selectable_value(&mut p.tile, Tile::Drawn(i as u8), *n);
            }
            let density = if let Tile::Tone { density, .. } = p.tile { density } else { 30 };
            for (k, n) in TONES.iter().enumerate() {
                ui.selectable_value(&mut p.tile, Tile::Tone { lines: k == 1, density }, *n);
            }
            if let Some(d) = defined {
                ui.selectable_value(&mut p.tile, Tile::Image(d.clone()), "Defined pattern");
            }
        });
        pick = ui.button("Picture...").tip("Repeat a picture from a file").clicked();
    });
    if let Tile::Tone { density, .. } = &mut p.tile {
        ui.add(egui::Slider::new(density, 1..=99).suffix("%").text("Density"));
    }
    if matches!(p.tile, Tile::Drawn(_) | Tile::Tone { .. }) {
        ui.horizontal(|ui| {
            color_button(ui, &mut p.fg, "Colour of the marks");
            ui.label("Marks");
            color_button(ui, &mut p.bg, "Colour of the ground");
            ui.label("Ground");
        });
        percent(ui, &mut p.bg[3], "Ground opacity");
    }
    scale(ui, &mut p.scale);
    angle(ui, &mut p.angle);
    for (v, n) in p.offset.iter_mut().zip(["Horizontal px", "Vertical px"]) {
        ui.add(egui::Slider::new(v, -500.0..=500.0).text(n).max_decimals(0));
    }
    pick
}

impl App {
    pub(crate) fn open_fill(&mut self, fresh: bool) {
        let Some(f) = self.canvas.active_fill().cloned() else {
            self.say("Pick a fill layer first");
            return;
        };
        self.fill_old = Some(FillEdit { id: self.canvas.layers[self.canvas.active].id, old: f.clone(), fresh });
        self.dialog = Dialog::Fill(Box::new(f));
    }

    /// Draws the fill window. Returns whether it stays open.
    pub(crate) fn fill_dialog(&mut self, ctx: &egui::Context, set: &mut Fill) -> bool {
        let before = set.clone();
        let (fg, bg) = (self.color, self.bg);
        let defined = self.pattern.clone();
        let mut pick = false;
        let (closed, b) = tool_dialog(ctx, "filllayer", set.name(), 360.0, Align2::LEFT_TOP, vec2(56.0, 100.0), true, |ui| {
            ui.spacing_mut().slider_width = 170.0;
            match set {
                Fill::Color(c) => {
                    ui.horizontal(|ui| {
                        let k = c32(*c);
                        let mut rgb = [k.r(), k.g(), k.b()];
                        if crate::theme::swatch_rim(ui.color_edit_button_srgb(&mut rgb)).tip("Colour of the layer").changed() {
                            *c = rgb.map(|v| v as f32 / 255.0);
                        }
                        if ui.button("Foreground").tip("Use the foreground colour").clicked() {
                            *c = fg;
                        }
                    });
                }
                Fill::Gradient(g) => gradient_body(ui, g, fg, bg),
                Fill::Pattern(p) => pick = pattern_body(ui, p, defined.as_ref()),
            }
            theme::footer(ui, "Apply", Some("Cancel"), &[])
        });
        if pick {
            self.pick_tile(set);
        }
        match if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) } {
            Btn::Primary => {
                self.fill_done(true);
                return false;
            }
            Btn::Cancel => {
                self.fill_done(false);
                return false;
            }
            _ => {}
        }
        if *set != before {
            if let Some(e) = &self.fill_old {
                self.canvas.set_fill(&self.gpu, e.id, set.clone());
                self.window.request_redraw();
            }
        }
        true
    }

    /// Asks for a picture file and puts it into the pattern.
    pub(crate) fn pick_tile(&mut self, set: &mut Fill) {
        let Some(f) = rfd::FileDialog::new().add_filter("Images", &crate::io::IMAGE_EXTS).pick_file() else { return };
        match self.load_tile(&f) {
            Ok(png) => {
                if let Fill::Pattern(p) = set {
                    p.tile = Tile::Image(png);
                }
            }
            Err(e) => self.say(format!("Could not use the picture: {e}")),
        }
    }

    /// A picture file as pattern data: PNG, no larger than a texture can be.
    pub(crate) fn load_tile(&self, path: &std::path::Path) -> Result<Arc<[u8]>, String> {
        let pic = crate::io::import_image(path)?;
        let (w, h) = (pic.w, pic.h);
        let max = self.gpu.max_tex.min(4096);
        if w > max || h > max {
            return Err(format!("a pattern can be at most {max} px wide and high"));
        }
        let mut px = pic.fit(crate::depth::Depth::U8, &self.canvas.profile);
        crate::io::unpremultiply(&mut px);
        crate::io::encode_png(&px, w, h).map(Into::into)
    }

    /// Closes the fill window: keeps the settings as one step, or puts the old ones back.
    pub fn fill_done(&mut self, keep: bool) {
        let Some(e) = self.fill_old.take() else { return };
        if keep {
            self.canvas.commit_fill(e.id, e.old);
        } else {
            self.canvas.set_fill(&self.gpu, e.id, e.old);
            if e.fresh && self.canvas.undo.last().is_some_and(|u| u.label == "New fill layer") {
                self.canvas.undo(&self.gpu);
                self.canvas.redo.pop();
            }
        }
        self.dialog = Dialog::None;
        self.window.request_redraw();
    }

    /// Runs one of the fill layer commands.
    pub(crate) fn fill_action(&mut self, a: &Action) {
        match a {
            Action::NewFill(k) => {
                let mut f = Fill::new(*k as usize, self.color, self.bg);
                if let (Fill::Pattern(p), Some(d)) = (&mut f, &self.pattern) {
                    p.tile = Tile::Image(d.clone());
                }
                self.canvas.add_fill(&self.gpu, f);
                self.open_fill(true);
            }
            Action::EditFill => self.open_fill(false),
            Action::DefinePattern => {
                let Some((r, px)) = self.canvas.copy_straight(&mut self.gpu, true) else {
                    self.say("Nothing to make a pattern from here");
                    return;
                };
                if r.w().max(r.h()) > 4096 {
                    self.say("Select at most 4096 x 4096 px for a pattern");
                    return;
                }
                match crate::io::encode_png(&px, r.w(), r.h()) {
                    Ok(png) => {
                        self.pattern = Some(png.into());
                        self.say(format!("Pattern of {} x {} px defined. New pattern fill layers use it", r.w(), r.h()));
                    }
                    Err(e) => self.say(format!("Could not define the pattern: {e}")),
                }
            }
            Action::RasterizeLayer => {
                if !self.canvas.rasterize_layer(&mut self.gpu) {
                    self.say("This layer already holds plain pixels");
                }
            }
            _ => {}
        }
    }

    /// The fill layer entries of the Layer menu.
    pub(crate) fn fill_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("New fill layer", |ui| {
            for (k, name) in KINDS.iter().enumerate() {
                self.item(ui, name, "", Action::NewFill(k as u8));
            }
        });
        self.file_menu(ui);
        ui.menu_button("Paths and shapes", |ui| self.path_menu(ui));
        ui.menu_button("Comic", |ui| self.comic_menu(ui));
        if self.canvas.active_fill().is_some() {
            self.item(ui, "Fill settings...", "", Action::EditFill);
        }
        if self.canvas.active_fill().is_some() || self.canvas.active_source().is_some() {
            self.item(ui, "Rasterize layer", "", Action::RasterizeLayer);
        }
    }

    /// Gives fill layers and styles their pixels in a copy meant for another format.
    pub(crate) fn bake_for_export(&mut self, doc: &mut crate::io::DocData, psd: bool) {
        for i in 0..doc.layers.len().min(self.canvas.layers.len()) {
            let l = &self.canvas.layers[i];
            let styled = l.style.as_ref().is_some_and(|s| s.set.live());
            if l.group {
                continue;
            }
            let fill = l.fill.is_some();
            if !psd && (styled || fill) {
                doc.layers[i].rgba = self.canvas.read_styled(&mut self.gpu, i);
                doc.layers[i].mask = None;
            } else if fill {
                doc.layers[i].rgba = self.canvas.read_fill(&mut self.gpu, i);
            }
        }
        if !psd {
            self.bake_groups(doc);
        }
    }

    /// Groups with a mask or a style become one layer of pixels.
    fn bake_groups(&mut self, doc: &mut crate::io::DocData) {
        let n = doc.layers.len().min(self.canvas.layers.len());
        let mut gone = vec![false; doc.layers.len()];
        for i in (0..n).rev() {
            let l = &self.canvas.layers[i];
            if gone[i] || !l.group || !(self.canvas.styled_group(i) || l.live_mask().is_some()) {
                continue;
            }
            let tex = self.canvas.group_picture(&mut self.gpu, i);
            let out = &mut doc.layers[i];
            out.rgba = self.gpu.read_raw(&tex.texture, 0, 0, self.canvas.w, self.canvas.h);
            (out.group, out.mask, out.extra) = (false, None, Default::default());
            gone[self.canvas.block_start(i)..i].fill(true);
        }
        if !gone.contains(&true) {
            return;
        }
        let place: Vec<usize> = gone.iter().scan(0, |at, &g| Some(std::mem::replace(at, *at + !g as usize))).collect();
        let mut i = 0;
        doc.layers.retain_mut(|l| {
            l.parent = l.parent.map(|p| place[p]);
            i += 1;
            !gone[i - 1]
        });
        doc.active = place.get(doc.active).copied().unwrap_or(0).min(doc.layers.len().saturating_sub(1));
    }
}

/// Position of a pattern's tile in the 64 x 44 panel picture: size shown and zoom.
pub fn tile_view(l: &crate::canvas::Layer, tw: f32, th: f32) -> Option<(f32, f32, f32)> {
    matches!(l.fill.as_deref(), Some(Fill::Pattern(_))).then(|| {
        let (w, h) = (l.tex.w as f32, l.tex.h as f32);
        (w, h, (w / tw).min(h / th))
    })
}
