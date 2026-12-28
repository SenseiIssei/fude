//! The layer style window and its commands: open, copy, paste, clear, show or hide, and
//! turn into pixels.

use egui::{Align2, Ui, vec2};

use crate::app::{Action, App, Dialog};
use crate::canvas::{BLEND_MENU, BLEND_NAMES};
use crate::fill::Fill;
use crate::style::{self, Style};
use crate::stylelib::{self, Lib};
use crate::stylemore::{self as more, BEVELS, More, ORDER, Paint, REPEATS};
use crate::theme::{self, Btn, Tip};
use crate::ui::{c32, tool_dialog};

pub(crate) fn percent(ui: &mut Ui, v: &mut f32, text: &str) {
    ui.add(egui::Slider::new(v, 0.0..=1.0).text(text).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
}

/// Blend mode and colour of an effect.
fn look(ui: &mut Ui, salt: &str, blend: &mut u32, color: Option<&mut [f32; 3]>, fg: [f32; 3]) {
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(salt).width(120.0).height(640.0).selected_text(BLEND_NAMES[*blend as usize]).show_ui(ui, |ui| {
            for (g, group) in BLEND_MENU.iter().enumerate() {
                if g > 0 {
                    ui.separator();
                }
                for &i in *group {
                    ui.selectable_value(blend, i, BLEND_NAMES[i as usize]);
                }
            }
        });
        let Some(color) = color else { return };
        let c = c32(*color);
        let mut rgb = [c.r(), c.g(), c.b()];
        if crate::theme::swatch_rim(ui.color_edit_button_srgb(&mut rgb)).tip("Colour of the effect").changed() {
            *color = rgb.map(|v| v as f32 / 255.0);
        }
        if ui.small_button("Foreground").tip("Use the foreground colour").clicked() {
            *color = fg;
        }
    });
}

fn pixels(ui: &mut Ui, v: &mut f32, max: f32, text: &str) {
    ui.add(egui::Slider::new(v, 0.0..=max).logarithmic(true).smallest_positive(1.0).text(text).max_decimals(0));
}

fn light(ui: &mut Ui, v: &mut f32) {
    ui.add(egui::Slider::new(v, -180.0..=180.0).text("Light angle °").max_decimals(0)).tip("Where the light comes from: 90 is above, 180 left");
}

/// The colours the window offers, and the pattern defined from the picture.
struct Offer<'a> {
    fg: [f32; 3],
    bg: [f32; 3],
    defined: Option<&'a std::sync::Arc<[u8]>>,
    own: &'a [crate::gradlib::Named],
}

/// A gradient or pattern of an effect. Returns true when a picture should be picked.
fn paint_settings(ui: &mut Ui, p: &mut Paint, o: &Offer) -> bool {
    ui.checkbox(&mut p.align, "Align with layer").tip("Placed by what is on the layer instead of the whole picture");
    match &mut p.fill {
        Fill::Gradient(g) => crate::fillui::gradient_body(ui, g, o.fg, o.bg, o.own),
        Fill::Pattern(t) => return crate::fillui::pattern_body(ui, t, o.defined),
        Fill::Color(_) => {}
    }
    false
}

/// Settings of effect `id`. Returns true when a picture for its pattern should be picked.
fn fx_settings(ui: &mut Ui, set: &mut Style, id: usize, o: &Offer) -> bool {
    let (k, f, paint, bevel) = match id.checked_sub(style::COUNT) {
        None => (id, &mut set.fx[id], &mut set.paint, None),
        Some(i) => match set.more.get_mut(i) {
            Some(m) => (m.kind, &mut m.fx, &mut m.paint, m.bevel.as_mut()),
            None => return false,
        },
    };
    let painted = matches!(k, more::GRADIENT | more::PATTERN) || (k == style::STROKE && paint.is_some());
    ui.spacing_mut().slider_width = 140.0;
    if let Some(b) = bevel {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("bevel kind").width(120.0).selected_text(BEVELS[b.kind as usize]).show_ui(ui, |ui| {
                for (i, n) in BEVELS.iter().enumerate() {
                    ui.selectable_value(&mut b.kind, i as u8, *n);
                }
            });
            ui.selectable_value(&mut b.hard, false, "Smooth");
            ui.selectable_value(&mut b.hard, true, "Chisel");
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut b.down, false, "Up");
            ui.selectable_value(&mut b.down, true, "Down");
        });
        ui.add(egui::Slider::new(&mut b.depth, 0.01..=10.0).logarithmic(true).text("Depth").custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
        pixels(ui, &mut f.size, style::MAX_SIZE, "Size px");
        ui.add(egui::Slider::new(&mut b.soften, 0.0..=16.0).text("Soften px").max_decimals(0));
        light(ui, &mut f.angle);
        ui.add(egui::Slider::new(&mut b.altitude, 0.0..=90.0).text("Light height °").max_decimals(0)).tip("90 is straight above the picture");
        ui.label("Lit side");
        look(ui, "style blend", &mut f.blend, Some(&mut f.color), o.fg);
        percent(ui, &mut f.opacity, "Opacity");
        ui.label("Dark side");
        ui.push_id("dark", |ui| {
            look(ui, "style blend", &mut b.dark_blend, Some(&mut b.dark), o.fg);
            percent(ui, &mut b.dark_opacity, "Opacity");
        });
        return false;
    }
    look(ui, "style blend", &mut f.blend, (!painted).then_some(&mut f.color), o.fg);
    percent(ui, &mut f.opacity, "Opacity");
    match k {
        style::OVERLAY => return false,
        more::GRADIENT | more::PATTERN => return paint.as_deref_mut().is_some_and(|p| paint_settings(ui, p, o)),
        _ => {}
    }
    pixels(ui, &mut f.size, style::MAX_SIZE, "Size px");
    if k == style::STROKE {
        ui.horizontal(|ui| {
            for (i, n) in style::POSITIONS.iter().enumerate() {
                ui.selectable_value(&mut f.pos, i as u8, *n);
            }
        });
        ui.horizontal(|ui| {
            let now = paint.as_ref().map_or(0, |p| p.fill.kind());
            for (i, n) in crate::fill::KINDS.iter().enumerate() {
                if ui.selectable_label(now == i, *n).clicked() && now != i {
                    *paint = match i {
                        1 => Some(Box::new(Paint::gradient(o.fg, o.bg))),
                        2 => Some(Box::new(Paint::pattern(o.fg, o.bg))),
                        _ => None,
                    };
                }
            }
        });
        return paint.as_deref_mut().is_some_and(|p| paint_settings(ui, p, o));
    }
    if k == more::SATIN {
        ui.add(egui::Slider::new(&mut f.angle, -180.0..=180.0).text("Angle °").max_decimals(0));
        pixels(ui, &mut f.dist, style::MAX_SIZE, "Distance px");
        let mut turned = f.pos == 1;
        if ui.checkbox(&mut turned, "Invert").changed() {
            f.pos = turned as u8;
        }
        return false;
    }
    percent(ui, &mut f.spread, if k == style::SHADOW || k == style::GLOW { "Spread" } else { "Choke" });
    if k == style::SHADOW || k == style::INNER_SHADOW {
        light(ui, &mut f.angle);
        pixels(ui, &mut f.dist, style::MAX_DIST, "Distance px");
    }
    false
}

/// What a click in the list of effects asks for.
enum Row {
    Add(usize),
    Remove(usize),
}

/// The list of all effects, top to bottom as they lie on the layer.
fn effect_list(ui: &mut Ui, set: &mut Style, sel: &mut usize) -> Option<Row> {
    let mut ask = None;
    for &k in ORDER.iter().rev() {
        let mut ids: Vec<usize> = set.items().filter(|i| i.kind == k).map(|i| i.id).collect();
        ids.reverse();
        if ids.is_empty() {
            // Not used yet: it joins the list when it is picked.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let mut on = false;
                if ui.checkbox(&mut on, "").changed() | ui.selectable_label(false, more::name(k)).clicked() {
                    ask = Some(Row::Add(k));
                }
            });
        }
        for (n, &id) in ids.iter().enumerate() {
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let on = match id.checked_sub(style::COUNT) {
                        None => &mut set.fx[id].on,
                        Some(i) => &mut set.more[i].fx.on,
                    };
                    if ui.checkbox(on, "").changed() {
                        *sel = id;
                    }
                    if ui.selectable_label(*sel == id, more::name(k)).clicked() {
                        // Picking an effect that is off switches it on, as in Photoshop.
                        *sel = id;
                        *on = true;
                    }
                    let lit = *on;
                    if n == 0 && REPEATS.contains(&k) && lit && ui.small_button("+").tip("Another one below it").clicked() {
                        ask = Some(Row::Add(k));
                    } else if n > 0 && ui.small_button("-").tip("Take this one away").clicked() {
                        ask = Some(Row::Remove(id));
                    }
                });
            });
        }
    }
    ask
}

/// The presets: one replaces the style, the current one can be saved under a name.
fn presets(ui: &mut Ui, set: &mut Style, sel: &mut usize, lib: &mut Lib) -> Option<Result<String, String>> {
    let mut said = None;
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("style presets").width(130.0).height(480.0).selected_text("Presets").show_ui(ui, |ui| {
            let mut take = None;
            for (i, n) in stylelib::BUILT_IN.iter().enumerate() {
                if ui.selectable_label(false, *n).clicked() {
                    take = Some(stylelib::built_in(i));
                }
            }
            let mut gone = None;
            if !lib.list().is_empty() {
                ui.separator();
            }
            for (i, (n, s)) in lib.list().iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(false, n).tip(&s.names()).clicked() {
                            take = Some(s.clone());
                        }
                        if ui.small_button("-").tip("Delete this preset").clicked() {
                            gone = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = gone {
                said = lib.remove(i).err().map(Err);
            }
            if let Some(s) = take {
                *set = s;
                *sel = top(set);
                ui.close();
            }
        });
        ui.add(egui::TextEdit::singleline(&mut lib.name).hint_text("Name").desired_width(120.0).char_limit(60));
        if ui.button("Save").tip("Keep this style as a preset").clicked() {
            said = Some(lib.save(set).map(|n| format!("Saved the layer style \"{n}\"")));
        }
    });
    said
}

/// The effect the window starts with: the topmost that is on.
fn top(set: &Style) -> usize {
    set.items().filter(|i| i.fx.on).last().map_or(style::SHADOW, |i| i.id)
}

/// What came of one frame of the window.
struct Asked {
    btn: Btn,
    pick: bool,
    said: Option<Result<String, String>>,
}

/// The window's body: the effects on the left, the chosen one's settings on the right.
fn style_body(ui: &mut Ui, set: &mut Style, sel: &mut usize, lib: &mut Lib, o: &Offer) -> Asked {
    let said = presets(ui, set, sel, lib);
    ui.separator();
    let pick = ui
        .horizontal_top(|ui| {
            let ask = ui
                .vertical(|ui| {
                    ui.set_width(165.0);
                    // The boxes of the effects that are off: a rim that shows on the dialog's ground.
                    let rim = if theme::th().light { theme::th().text_dim.gamma_multiply(0.6) } else { egui::Color32::from_rgb(100, 100, 108) };
                    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, rim);
                    effect_list(ui, set, sel)
                })
                .inner;
            match ask {
                Some(Row::Add(k)) if set.more.len() < more::MAX_MORE => {
                    set.more.push(More::new(k));
                    *sel = style::COUNT + set.more.len() - 1;
                }
                Some(Row::Remove(id)) => {
                    set.more.remove(id - style::COUNT);
                    *sel = top(set);
                }
                _ => {}
            }
            ui.add_space(10.0);
            ui.vertical(|ui| {
                // One height for most effects, so the window does not jump.
                ui.set_min_size(vec2(290.0, 300.0));
                let Some(it) = set.item(*sel) else { return false };
                // Which effect these settings belong to.
                ui.label(egui::RichText::new(more::name(it.kind)).strong());
                let on = it.fx.on;
                ui.add_enabled_ui(on, |ui| fx_settings(ui, set, *sel, o)).inner
            })
            .inner
        })
        .inner;
    Asked { btn: theme::footer(ui, "Apply", Some("Cancel"), &["Reset"]), pick, said }
}

impl App {
    /// Opens the style window for the active layer.
    fn open_style(&mut self) {
        let Some(i) = self.canvas.style_index() else {
            self.say("An adjustment layer has nothing to put a style on");
            return;
        };
        let l = &self.canvas.layers[i];
        let old = l.style.as_ref().map(|s| s.set.clone());
        let set = old.clone().unwrap_or_default();
        let sel = top(&set);
        self.style_old = Some((l.id, old));
        self.dialog = Dialog::Style { set: Box::new(set), sel };
    }

    /// Draws the style window. Returns whether it stays open.
    pub(crate) fn style_dialog(&mut self, ctx: &egui::Context, set: &mut Style, sel: &mut usize) -> bool {
        let before = set.clone();
        let defined = self.pattern.clone();
        if set.items().any(|i| matches!(i.paint.map(|p| &p.fill), Some(Fill::Gradient(_)))) {
            self.gradients();
        }
        let offer = Offer { fg: self.color, bg: self.bg, defined: defined.as_ref(), own: self.gradlib.as_deref().unwrap_or_default() };
        let lib = &mut self.style_lib;
        let (closed, b) = tool_dialog(ctx, "layerstyle", "Layer style", 520.0, Align2::LEFT_TOP, vec2(56.0, 100.0), true, |ui| style_body(ui, set, sel, lib, &offer));
        let b = b.unwrap_or(Asked { btn: Btn::None, pick: false, said: None });
        if let Some(s) = b.said {
            self.say(s.unwrap_or_else(|e| e));
        }
        if b.pick {
            let paint = if *sel == style::STROKE { set.paint.as_mut() } else { sel.checked_sub(style::COUNT).and_then(|i| set.more.get_mut(i)).and_then(|m| m.paint.as_mut()) };
            if let Some(p) = paint {
                self.pick_tile(&mut p.fill);
            }
        }
        match if closed { Btn::Cancel } else { b.btn } {
            Btn::Primary => {
                self.style_done(true);
                return false;
            }
            Btn::Cancel => {
                self.style_done(false);
                return false;
            }
            Btn::Extra(_) => (*set, *sel) = (Style::default(), style::SHADOW),
            Btn::None => {}
        }
        if *set != before {
            if let Some((id, _)) = &self.style_old {
                self.canvas.preview_style(*id, set.any().then(|| set.clone()));
                self.window.request_redraw();
            }
        }
        true
    }

    /// Closes the style window: keeps the change as one step, or puts the old style back.
    pub fn style_done(&mut self, keep: bool) {
        self.style_lib.close();
        let Some((id, old)) = self.style_old.take() else { return };
        if keep {
            self.canvas.commit_style(id, old, "Layer style");
        } else {
            self.canvas.preview_style(id, old);
        }
        self.dialog = Dialog::None;
        self.window.request_redraw();
    }

    /// Runs one of the layer style commands.
    pub(crate) fn style_action(&mut self, a: &Action) {
        const NO_STYLE: &str = "This layer has no style";
        match a {
            Action::StyleDialog => self.open_style(),
            Action::CopyStyle => match self.canvas.active_style().cloned() {
                Some(s) => {
                    self.say(format!("Copied the layer style: {}", s.names()));
                    self.style_clip = Some(Box::new(s));
                }
                None => self.say(NO_STYLE),
            },
            Action::PasteStyle => match self.style_clip.as_deref().cloned() {
                Some(s) => {
                    if !self.canvas.apply_style(Some(s), "Paste layer style") {
                        self.say("An adjustment layer has nothing to put a style on");
                    }
                }
                None => self.say("Copy a layer style first"),
            },
            Action::ClearStyle => {
                if self.canvas.active_style().is_none() || !self.canvas.apply_style(None, "Clear layer style") {
                    self.say(NO_STYLE);
                }
            }
            Action::ToggleStyle => match self.canvas.active_style().cloned() {
                Some(mut s) => {
                    s.on = !s.on;
                    self.canvas.apply_style(Some(s), "Show or hide layer style");
                }
                None => self.say(NO_STYLE),
            },
            Action::RasterizeStyle => {
                if self.canvas.active_layer().is_some_and(|l| l.track.is_some()) {
                    self.say("Only the frame shown would keep its effects. Stop animating the layer first (timeline)");
                } else if !self.canvas.rasterize_style(&mut self.gpu) {
                    self.say(NO_STYLE);
                }
            }
            _ => {}
        }
    }

    /// The Layer style submenu.
    pub(crate) fn style_menu(&mut self, ui: &mut Ui) {
        let has = self.canvas.active_style().map(|s| s.on);
        ui.menu_button("Layer style", |ui| {
            self.item(ui, "Edit...", "", Action::StyleDialog);
            ui.separator();
            if has.is_some() {
                self.item(ui, "Copy", "", Action::CopyStyle);
            }
            self.item(ui, "Paste", "", Action::PasteStyle);
            if let Some(on) = has {
                self.item(ui, "Clear", "", Action::ClearStyle);
                self.item(ui, if on { "Hide effects" } else { "Show effects" }, "", Action::ToggleStyle);
                ui.separator();
                self.item(ui, "Rasterize", "", Action::RasterizeStyle);
            }
        });
    }
}
