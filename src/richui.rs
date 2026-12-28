//! The settings of the adjustments that need more than a table (rich.rs), of hue /
//! saturation, black and white and threshold, in the window tint.rs opens for them.

use std::path::Path;
use std::sync::Arc;

use egui::{vec2, Color32, Rect, Sense, Ui};

use crate::adjust::Adjust;
use crate::rich::{hsl, Cube, Rich, LUMA_MIX};
use crate::theme::{self, Tip};

/// The colour ranges in the order files hold them.
const RANGES: [&str; 9] = ["Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas", "Whites", "Neutrals", "Blacks"];

/// Reads a .cube file.
pub fn load_cube(p: &Path) -> Result<Cube, String> {
    let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let name = p.file_name().map_or_else(|| "Colour lookup".into(), |n| n.to_string_lossy().into_owned());
    Cube::read(&name, std::io::BufReader::with_capacity(1 << 16, f))
}

fn slide(ui: &mut Ui, v: &mut f32, r: std::ops::RangeInclusive<f32>, text: &str) -> bool {
    ui.add(egui::Slider::new(v, r).max_decimals(0).text(text)).changed()
}

/// A choice that belongs to the open window only.
fn picked(ui: &mut Ui, id: &'static str, n: usize) -> (egui::Id, usize) {
    let id = egui::Id::unique(id);
    (id, ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0).min(n - 1))
}

fn choose(ui: &mut Ui, id: &'static str, names: &[&str]) -> usize {
    let (key, mut k) = picked(ui, id, names.len());
    egui::ComboBox::from_id_salt(id).selected_text(names[k]).width(170.0).show_ui(ui, |ui| {
        for (i, n) in names.iter().enumerate() {
            if ui.selectable_label(i == k, *n).clicked() {
                k = i;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(key, k));
    k
}

/// A field of the colour itself that opens a picker.
fn colour(ui: &mut Ui, c: &mut [f32; 3], fg: [f32; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui.color_edit_button_rgb(c).changed();
        if ui.button("Foreground colour").clicked() {
            *c = fg;
            changed = true;
        }
    });
    changed
}

/// The rows for `a`. Says whether something changed.
pub fn rows(ui: &mut Ui, a: &mut Adjust, fg: [f32; 3]) -> bool {
    match a {
        Adjust::Threshold(t) => return slide(ui, t, 1.0..=255.0, "Level"),
        Adjust::HueSat(v) => {
            let mut r = Rich::hue(*v);
            let changed = hue_rows(ui, &mut r);
            if changed {
                *a = r.simple();
            }
            return changed;
        }
        Adjust::BlackWhite => {
            let mut r = Rich::BlackWhite { mix: LUMA_MIX, tint: None };
            let changed = mix_rows(ui, &mut r, fg);
            if changed {
                *a = r.simple();
            }
            return changed;
        }
        _ => {}
    }
    let Adjust::Rich(r) = a else { return false };
    match &mut **r {
        Rich::Exposure([e, o, g]) => {
            let mut c = ui.add(egui::Slider::new(e, -20.0..=20.0).max_decimals(2).smallest_positive(0.05).text("Exposure (stops)")).changed();
            c |= ui.add(egui::Slider::new(o, -0.5..=0.5).max_decimals(4).text("Offset")).changed();
            c | ui.add(egui::Slider::new(g, 0.01..=9.99).logarithmic(true).max_decimals(2).text("Gamma")).changed()
        }
        Rich::Vibrance([v, s]) => slide(ui, v, -100.0..=100.0, "Vibrance") | slide(ui, s, -100.0..=100.0, "Saturation"),
        Rich::Mixer { rows, mono } => mixer_rows(ui, rows, mono),
        Rich::Selective { v, absolute } => {
            let k = choose(ui, "selective-range", &RANGES);
            ui.add_space(4.0);
            let mut c = false;
            for (x, name) in v[k].iter_mut().zip(["Cyan", "Magenta", "Yellow", "Black"]) {
                c |= slide(ui, x, -100.0..=100.0, name);
            }
            ui.horizontal(|ui| {
                c |= ui.selectable_value(absolute, false, "Relative").tip("In proportion to the ink that is there").changed();
                c |= ui.selectable_value(absolute, true, "Absolute").changed();
            });
            c
        }
        Rich::Lookup(cube) => lookup_rows(ui, cube),
        Rich::Hue { .. } | Rich::BlackWhite { .. } => {
            let hue = matches!(**r, Rich::Hue { .. });
            let changed = if hue { hue_rows(ui, r) } else { mix_rows(ui, r, fg) };
            if changed {
                *a = (**r).clone().simple();
            }
            changed
        }
    }
}

fn mixer_rows(ui: &mut Ui, rows: &mut [[f32; 4]; 3], mono: &mut bool) -> bool {
    let mut k = 0;
    if !*mono {
        let (key, now) = picked(ui, "mixer-out", 3);
        k = now;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (i, n) in ["Red", "Green", "Blue"].into_iter().enumerate() {
                if theme::tab(ui, n, k == i).clicked() {
                    k = i;
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(key, k));
        ui.add_space(4.0);
    }
    let mut c = false;
    for (x, name) in rows[k].iter_mut().zip(["Red share", "Green share", "Blue share", "Constant"]) {
        c |= slide(ui, x, -200.0..=200.0, name);
    }
    let sum: f32 = rows[k][..3].iter().sum();
    theme::hint(ui, &format!("Shares add up to {sum:.0} %. At 100 % the brightness stays"));
    if ui.checkbox(mono, "Monochrome").changed() {
        // Starts from the brightness, and goes back to the channels as they are.
        rows[0] = if *mono { [40.0, 40.0, 20.0, 0.0] } else { [100.0, 0.0, 0.0, 0.0] };
        c = true;
    }
    c
}

fn mix_rows(ui: &mut Ui, r: &mut Rich, fg: [f32; 3]) -> bool {
    let Rich::BlackWhite { mix, tint } = r else { return false };
    let mut c = false;
    for (x, name) in mix.iter_mut().zip(RANGES) {
        c |= slide(ui, x, -200.0..=300.0, name);
    }
    let mut on = tint.is_some();
    if ui.checkbox(&mut on, "Tint").changed() {
        *tint = on.then_some([0.88, 0.83, 0.74]);
        c = true;
    }
    if let Some(t) = tint {
        c |= colour(ui, t, fg);
    }
    c
}

fn hue_rows(ui: &mut Ui, r: &mut Rich) -> bool {
    let Rich::Hue { all, colorize, tint, ranges } = r else { return false };
    let mut c = false;
    let three = |ui: &mut Ui, v: &mut [f32; 3], turn: std::ops::RangeInclusive<f32>, low: f32| slide(ui, &mut v[0], turn, "Hue") | slide(ui, &mut v[1], low..=100.0, "Saturation") | slide(ui, &mut v[2], -100.0..=100.0, "Lightness");
    if *colorize {
        c |= three(ui, tint, 0.0..=360.0, 0.0);
    } else {
        const NAMES: [&str; 7] = ["All colours", "Reds", "Yellows", "Greens", "Cyans", "Blues", "Magentas"];
        let k = choose(ui, "hue-range", &NAMES);
        ui.add_space(4.0);
        let (v, at) = match k {
            0 => (&mut *all, None),
            k => {
                let g = &mut ranges[k - 1];
                (&mut g.v, Some(&mut g.at))
            }
        };
        c |= three(ui, v, -180.0..=180.0, -100.0);
        if let Some(at) = at {
            c |= range_bar(ui, at);
        }
    }
    c | ui.checkbox(colorize, "Colorize").tip("One hue for the whole picture").changed()
}

/// The colour circle as a strip with the four handles of a range: full between the inner
/// two, fading out to the outer ones.
fn range_bar(ui: &mut Ui, at: &mut [f32; 4]) -> bool {
    ui.add_space(4.0);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(300.0), 26.0), Sense::click_and_drag());
    let bar = Rect::from_min_max(r.min, egui::pos2(r.max.x, r.min.y + 14.0));
    // The strip starts opposite the range, so that the range is never cut in two.
    let width = (at[3] - at[0]).rem_euclid(360.0);
    let id = resp.id.with("hue-range");
    let held = ui.data(|d| d.get_temp::<(usize, f32)>(id));
    let start = held.map_or((at[0] + width / 2.0 - 180.0).rem_euclid(360.0), |h| h.1);
    let x_of = |h: f32| r.min.x + (h - start).rem_euclid(360.0) / 360.0 * r.width();
    let p = ui.painter();
    let steps = 60;
    for i in 0..steps {
        let (a, b) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
        let c = hsl((start + (a + b) * 180.0) / 360.0, 1.0, 0.5).map(|v| (v * 255.0) as u8);
        p.rect_filled(Rect::from_min_max(egui::pos2(bar.min.x + a * bar.width(), bar.min.y), egui::pos2(bar.min.x + b * bar.width() + 0.5, bar.max.y)), 0.0, Color32::from_rgb(c[0], c[1], c[2]));
    }
    let text = theme::th().text;
    for (k, h) in at.iter().enumerate() {
        let inner = k == 1 || k == 2;
        let x = x_of(*h);
        let half = if inner { 3.0 } else { 1.5 };
        p.rect_filled(Rect::from_min_max(egui::pos2(x - half, bar.max.y + 1.0), egui::pos2(x + half, r.max.y)), 1.0, text);
    }
    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos() {
        let k = held.map_or_else(|| (0..4).min_by(|&a, &b| (x_of(at[a]) - pos.x).abs().total_cmp(&(x_of(at[b]) - pos.x).abs())).unwrap_or(0), |h| h.0);
        ui.data_mut(|d| d.insert_temp(id, (k, start)));
        // Between its neighbours, in degrees from the start of the strip.
        let rel = |h: f32| (h - start).rem_euclid(360.0);
        let lo = if k == 0 { 0.0 } else { rel(at[k - 1]) };
        let hi = if k == 3 { 359.0 } else { rel(at[k + 1]) };
        let new = ((pos.x - r.min.x) / r.width() * 360.0).clamp(lo.min(hi), hi.max(lo)).round();
        let new = (new + start).rem_euclid(360.0);
        changed = new != at[k];
        at[k] = new;
    } else if held.is_some() {
        ui.data_mut(|d| {
            d.remove::<(usize, f32)>(id);
        });
    }
    resp.tip("Drag the marks: the range is full between the inner two and fades to the outer ones");
    changed
}

fn lookup_rows(ui: &mut Ui, cube: &mut Option<Arc<Cube>>) -> bool {
    let error = egui::Id::unique("cube-error");
    let mut changed = false;
    match cube {
        Some(c) => {
            let (n, flat) = c.size();
            ui.label(&c.name);
            theme::hint(ui, &if flat { format!("One table of {n} entries per channel") } else { format!("{n} x {n} x {n} colours") });
        }
        None => theme::hint(ui, "A .cube file changes every colour as its table says"),
    }
    if ui.button("Load .cube file...").clicked() {
        if let Some(p) = rfd::FileDialog::new().add_filter("Colour lookup", &["cube"]).pick_file() {
            match load_cube(&p) {
                Ok(c) => {
                    *cube = Some(Arc::new(c));
                    changed = true;
                    ui.data_mut(|d| {
                        d.remove::<String>(error);
                    });
                }
                Err(e) => {
                    ui.data_mut(|d| d.insert_temp(error, format!("Could not read it: {e}")));
                }
            }
        }
    }
    if let Some(e) = ui.data(|d| d.get_temp::<String>(error)) {
        theme::hint(ui, &e);
    }
    changed
}
