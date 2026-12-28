//! Colour balance and photo filter: the sums behind their tables and their window. Both
//! work as adjustment layers (adjust.rs) and on a layer's pixels. Each is a table per
//! channel; "Keep brightness" puts the brightness back afterwards in the shader. The window
//! also serves the kinds in rich.rs (their rows are in richui.rs).

use egui::{Align2, Context, Ui};

use crate::adjust::Adjust;
use crate::theme::{self, Btn};

/// Filter colours by name, the warming and cooling ones as sold for cameras.
pub const FILTERS: [(&str, [u8; 3]); 14] = [
    ("Warming (85)", [236, 138, 0]),
    ("Warming (LBA)", [250, 150, 0]),
    ("Warming (81)", [235, 177, 19]),
    ("Cooling (80)", [0, 109, 255]),
    ("Cooling (LBB)", [0, 93, 255]),
    ("Cooling (82)", [0, 181, 255]),
    ("Red", [234, 26, 26]),
    ("Orange", [243, 132, 23]),
    ("Yellow", [249, 227, 28]),
    ("Green", [25, 201, 25]),
    ("Cyan", [29, 203, 234]),
    ("Blue", [29, 53, 234]),
    ("Magenta", [227, 24, 227]),
    ("Sepia", [172, 122, 51]),
];

pub fn filter_color(k: usize) -> [f32; 3] {
    FILTERS[k].1.map(|v| v as f32 / 255.0)
}

/// One value (0..1) with amounts for shadows, midtones and highlights (-1..1). The three
/// ranges overlap softly, as in GIMP and Krita.
fn balanced(v: f32, a: [f32; 3]) -> f32 {
    const SOFT: f32 = 0.25;
    const EDGE: f32 = 0.333;
    const MOST: f32 = 0.7;
    let ramp = |x: f32| (x / SOFT + 0.5).clamp(0.0, 1.0);
    let (dark, light) = (ramp(EDGE - v), ramp(v + EDGE - 1.0));
    let mid = ramp(v - EDGE) * ramp(1.0 - EDGE - v);
    v + (a[0] * dark + a[1] * mid + a[2] * light) * MOST
}

fn table(f: impl Fn(f32, usize) -> f32) -> Vec<f32> {
    let mut out = vec![1.0; 256 * 4];
    for (i, p) in out.chunks_exact_mut(4).enumerate() {
        (0..3).for_each(|c| p[c] = f(i as f32 / 255.0, c).clamp(0.0, 1.0));
    }
    out
}

/// `v`: cyan to red, magenta to green, yellow to blue in percent, for shadows, midtones
/// and highlights.
pub fn balance_table(v: &[f32; 9]) -> Vec<f32> {
    table(|x, c| balanced(x, [v[c], v[3 + c], v[6 + c]].map(|a| a / 100.0)))
}

/// Light through a coloured glass: `density` in percent.
pub fn filter_table(color: [f32; 3], density: f32) -> Vec<f32> {
    table(|x, c| x * (1.0 - density / 100.0 * (1.0 - color[c])))
}

/// The settings window of either. Returns the button and whether something changed.
pub fn window(ctx: &Context, a: &mut Adjust, fg: [f32; 3], hint: &str, before: &mut bool) -> (Btn, bool) {
    let mut changed = false;
    let title = a.name();
    let (closed, b) = crate::ui::tool_dialog(ctx, "tint", title, 340.0, Align2::CENTER_TOP, egui::vec2(0.0, 70.0), true, |ui| {
        ui.spacing_mut().slider_width = 170.0;
        match &mut *a {
            Adjust::ColourBalance { v, keep } => changed |= balance_rows(ui, v, keep),
            Adjust::PhotoFilter { color, density, keep } => changed |= filter_rows(ui, color, density, keep, fg),
            a => changed |= crate::richui::rows(ui, a, fg),
        }
        if !hint.is_empty() {
            theme::hint(ui, hint);
        }
        crate::fxui::before_box(ui, before);
        theme::footer(ui, "Apply", Some("Cancel"), &["Reset"])
    });
    let b = if closed { Btn::Cancel } else { b.unwrap_or(Btn::None) };
    if b == Btn::Extra(0) {
        *a = Adjust::new(a.kind(), fg, fg);
        changed = true;
    }
    (b, changed)
}

fn balance_rows(ui: &mut Ui, v: &mut [f32; 9], keep: &mut bool) -> bool {
    let id = egui::Id::unique("balance-range");
    let mut range = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(1).min(2);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (k, name) in ["Shadows", "Midtones", "Highlights"].into_iter().enumerate() {
            if theme::tab(ui, name, range == k).clicked() {
                range = k;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(id, range));
    ui.add_space(4.0);
    let mut changed = false;
    for (c, name) in ["Cyan to red", "Magenta to green", "Yellow to blue"].into_iter().enumerate() {
        changed |= ui.add(egui::Slider::new(&mut v[range * 3 + c], -100.0..=100.0).max_decimals(0).text(name)).changed();
    }
    changed | ui.checkbox(keep, "Keep brightness").changed()
}

fn filter_rows(ui: &mut Ui, color: &mut [f32; 3], density: &mut f32, keep: &mut bool, fg: [f32; 3]) -> bool {
    let mut changed = false;
    let same = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 0.002);
    let name = (0..FILTERS.len()).find(|&k| same(filter_color(k), *color)).map_or("Own colour", |k| FILTERS[k].0);
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("photo filter").selected_text(name).width(150.0).show_ui(ui, |ui| {
            for (k, (n, _)) in FILTERS.iter().enumerate() {
                if ui.selectable_label(*n == name, *n).clicked() {
                    *color = filter_color(k);
                    changed = true;
                }
            }
            if ui.selectable_label(false, "Foreground colour").clicked() {
                *color = fg;
                changed = true;
            }
        });
        let (r, _) = ui.allocate_exact_size(egui::vec2(28.0, 18.0), egui::Sense::hover());
        let c = color.map(|v| (v * 255.0).round() as u8);
        ui.painter().rect_filled(r, 3.0, egui::Color32::from_rgb(c[0], c[1], c[2]));
    });
    changed |= ui.add(egui::Slider::new(density, 1.0..=100.0).max_decimals(0).suffix("%").text("Density")).changed();
    changed | ui.checkbox(keep, "Keep brightness").changed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(t: Vec<f32>) -> Vec<u8> {
        crate::depth::Depth::U8.pack(&t)
    }

    #[test]
    fn balance_moves_its_own_range_and_nothing_at_zero() {
        let t = bytes(balance_table(&[0.0; 9]));
        assert!((0..256).all(|i| t[i * 4..i * 4 + 3] == [i as u8; 3]));
        // Red up in the shadows, blue down in the highlights.
        let t = bytes(balance_table(&[50.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -50.0]));
        let at = |i: usize| [t[i * 4] as i32 - i as i32, t[i * 4 + 1] as i32 - i as i32, t[i * 4 + 2] as i32 - i as i32];
        assert!(at(30)[0] > 60 && at(30)[1] == 0 && at(30)[2] == 0, "{:?}", at(30));
        assert!(at(225)[2] < -60 && at(225)[0] == 0, "{:?}", at(225));
        // No step goes back down: tones keep their order.
        assert!((1..256).all(|i| balance_table(&[60.0; 9])[i * 4] >= balance_table(&[60.0; 9])[i * 4 - 4]));
    }

    #[test]
    fn a_filter_takes_away_the_light_it_does_not_let_through() {
        let t = bytes(filter_table([1.0, 0.5, 0.0], 50.0));
        assert_eq!(t[200 * 4..200 * 4 + 3], [200, 150, 100]);
        assert_eq!(t[0..3], [0, 0, 0]);
    }
}
