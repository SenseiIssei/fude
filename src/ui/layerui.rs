//! The layers panel's own parts around the list: search and filter, the menu of a row, the
//! locks, layer comps, the size of the previews, and the move tool's options.

use egui::{Color32, CornerRadius, Pos2, pos2, Rect, Stroke, Ui, vec2};

use crate::app::{Action, App};
use crate::canvas::{ALIGN, Layer, lock};
use crate::layercmd::{LayerCmd, LOCKS, MARKS};
use crate::theme::{self, Icon, th, Tip};
use super::menus::TICK;

/// What the filter can show, by `LayerUi::kind`.
const KINDS: [&str; 10] = ["All kinds", "Pixels", "Groups", "Adjustment", "Fill", "Shape", "File or object", "With effects", "With mask", "Text"];

const SIZES: [(&str, [f32; 2], f32, f32); 3] = [("Small", [40.0, 28.0], 36.0, 32.0), ("Medium", [64.0, 44.0], 52.0, 40.0), ("Large", [128.0, 88.0], 96.0, 40.0)];

#[derive(Default)]
pub struct LayerUi {
    /// The filter row is open.
    pub filter: bool,
    pub find: String,
    pub kind: u8,
    /// Only layers with this colour mark, 0 for all.
    pub mark: u8,
    /// Position in `SIZES`, 0 is medium: 1 small, 2 large.
    size: u8,
    /// The move tool picks what it is put on: 1 the layer, 2 the group around it.
    pub auto_pick: u8,
    pub comp_name: String,
}

impl LayerUi {
    pub fn load(s: &crate::settings::Settings) -> Self {
        Self { size: s.usize("layer_previews", 0).min(2) as u8, auto_pick: s.usize("move_auto", 0).min(2) as u8, ..Self::default() }
    }

    pub fn store(&self, s: &mut crate::settings::Settings) {
        s.set("layer_previews", self.size);
        s.set("move_auto", self.auto_pick);
    }

    fn row(&self) -> &'static (&'static str, [f32; 2], f32, f32) {
        &SIZES[[1, 0, 2][self.size.min(2) as usize]]
    }

    /// Size of a layer's preview in the list.
    pub fn thumb(&self) -> [f32; 2] {
        self.row().1
    }

    /// Height of a row.
    pub fn row_height(&self, group: bool) -> f32 {
        if group { self.row().3 } else { self.row().2 }
    }

    pub fn set_size(&mut self, k: u8) {
        self.size = [1, 0, 2][k.min(2) as usize];
    }

    /// Something is left out of the list, which then shows without folders.
    pub fn filters(&self) -> bool {
        self.filter && (self.kind != 0 || self.mark != 0 || !self.find.trim().is_empty())
    }

    pub fn shows(&self, l: &Layer) -> bool {
        let kind = match self.kind {
            1 => l.pixels() && l.source.is_none(),
            2 => l.group,
            3 => l.adjust.is_some(),
            4 => l.fill.is_some(),
            5 => matches!(l.source.as_deref(), Some(crate::source::Source::Vector(_) | crate::source::Source::Rays(_))),
            6 => matches!(l.source.as_deref(), Some(crate::source::Source::File(_))),
            7 => l.style.is_some(),
            8 => l.mask.is_some(),
            9 => matches!(l.source.as_deref(), Some(crate::source::Source::Text(_))),
            _ => true,
        };
        let find = self.find.trim().to_lowercase();
        kind && (self.mark == 0 || l.tags.mark == self.mark) && (find.is_empty() || l.name.to_lowercase().contains(&find))
    }

    /// What the move tool picks on a press, 0 nothing. Ctrl turns it around.
    pub fn picks(&self, ctrl: bool) -> u8 {
        match (self.auto_pick, ctrl) {
            (0, true) => 1,
            (_, true) => 0,
            (k, false) => k,
        }
    }
}

fn mark_colour(k: u8) -> Color32 {
    let [r, g, b] = MARKS[k as usize % MARKS.len()].1;
    Color32::from_rgb(r, g, b)
}

/// The mark in the eye's column, and what is locked or linked at the row's right end.
pub(super) fn row_signs(p: &egui::Painter, rect: Rect, l: &Layer) {
    if l.tags.mark != 0 {
        let r = Rect::from_min_max(rect.min, pos2(rect.min.x + 4.0, rect.max.y)).shrink2(vec2(0.0, 2.0));
        p.rect_filled(r, CornerRadius::same(2), mark_colour(l.tags.mark));
    }
    let mut at = pos2(rect.max.x - 14.0, rect.max.y - 13.0);
    for (on, icon) in [(l.tags.lock != 0, Icon::Lock), (l.tags.link != 0, Icon::Link)] {
        if on {
            theme::icon(p, Rect::from_center_size(at, vec2(12.0, 12.0)), icon, th().text_dim);
            at.x -= 17.0;
        }
    }
}

/// Two bars at a line (`how` as in `ALIGN`), or three spread bars (6 across, 7 down).
fn draw_align(p: &egui::Painter, r: Rect, how: u8, col: Color32) {
    let c = r.center();
    let turned = matches!(how, 3..=5 | 7);
    let at = |x: f32, y: f32| -> Pos2 { if turned { c + vec2(y, x) } else { c + vec2(x, y) } };
    let bar = |x0: f32, x1: f32, y: f32| p.rect_filled(Rect::from_two_pos(at(x0, y - 1.75), at(x1, y + 1.75)), CornerRadius::ZERO, col);
    if how > 5 {
        for x in [-5.0, 0.0, 5.0] {
            p.rect_filled(Rect::from_two_pos(at(x - 1.25, -5.0), at(x + 1.25, 5.0)), CornerRadius::ZERO, col);
        }
        return;
    }
    let s = Stroke::new(theme::crisp_width(p.ctx().pixels_per_point()), col);
    let (line, a, b) = match how % 3 {
        0 => (-6.0, [-4.5, 5.5], [-4.5, 1.5]),
        1 => (0.0, [-5.5, 5.5], [-3.0, 3.0]),
        _ => (6.0, [-5.5, 4.5], [-1.5, 4.5]),
    };
    p.line_segment([at(line, -6.5), at(line, 6.5)], s);
    bar(a[0], a[1], -3.0);
    bar(b[0], b[1], 3.0);
}

impl App {
    fn layer_act(&mut self, c: LayerCmd) {
        self.actions.push(Action::Layers(c));
    }

    /// The locks of the active layer, and the buttons for filter and comps.
    pub(super) fn lock_row(&mut self, ui: &mut Ui, lock_alpha: &mut bool, clip: &mut bool, pixels: bool, can_clip: bool) {
        let tags = self.canvas.layers[self.canvas.active].tags;
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.label(egui::RichText::new("Lock").color(th().text_dim));
        ui.add_enabled_ui(pixels, |ui| {
            if theme::icon_button(ui, Icon::Checker, 24.0, *lock_alpha, "Lock alpha: paint only where the layer already has pixels").clicked() {
                *lock_alpha = !*lock_alpha;
            }
        });
        let icons = [
            (lock::PIXELS, Icon::Tool(crate::app::Tool::Brush), "Lock pixels: nothing can be painted on the layer or changed in it"),
            (lock::POSITION, Icon::Tool(crate::app::Tool::Move), "Lock position: the layer cannot be moved or transformed"),
            (lock::ALL, Icon::Lock, "Lock all: not painted on, moved or deleted"),
        ];
        for (bit, icon, tip) in icons {
            let tip = self.ka(tip, Action::Layers(LayerCmd::Lock(bit)));
            if theme::icon_button(ui, icon, 24.0, tags.lock & bit != 0, &tip).clicked() {
                self.layer_act(LayerCmd::Lock(bit));
            }
        }
        ui.add_space(6.0);
        ui.add_enabled(can_clip, egui::Checkbox::new(clip, "Clip"))
            .tip(self.ka("Clipping mask: show this layer only where the layer below has paint", Action::ToggleClip));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::icon_button(ui, Icon::Search, 24.0, self.ui.layers.filter, "Search the layers by name, kind or colour mark").clicked() {
                self.ui.layers.filter = !self.ui.layers.filter;
            }
            let r = theme::icon_button(ui, Icon::Comps, 24.0, false, "Layer comps: keep which layers show and how, and go back to it");
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| self.comp_list(ui));
        });
    }

    pub(super) fn filter_row(&mut self, ui: &mut Ui) {
        if !self.ui.layers.filter {
            return;
        }
        let f = &mut self.ui.layers;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() - 200.0).max(60.0);
            ui.add(egui::TextEdit::singleline(&mut f.find).hint_text("Name").desired_width(w));
            egui::ComboBox::from_id_salt("layer kind").width(96.0).selected_text(KINDS[f.kind as usize % KINDS.len()]).show_ui(ui, |ui| {
                for (k, n) in KINDS.iter().enumerate() {
                    ui.selectable_value(&mut f.kind, k as u8, *n);
                }
            });
            egui::ComboBox::from_id_salt("layer mark").width(66.0).selected_text(if f.mark == 0 { "Mark" } else { MARKS[f.mark as usize % 8].0 }).show_ui(ui, |ui| {
                for (k, m) in MARKS.iter().enumerate() {
                    ui.selectable_value(&mut f.mark, k as u8, if k == 0 { "All" } else { m.0 });
                }
            });
        });
        ui.add_space(2.0);
    }

    /// The comps of the document: click one to show it.
    fn comp_list(&mut self, ui: &mut Ui) {
        ui.set_width(230.0);
        if self.canvas.comps.is_empty() {
            ui.label(egui::RichText::new("A comp keeps which layers show, their opacity, blend mode and style").color(th().text_dim));
        }
        let (mut show, mut update, mut delete) = (None, None, None);
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for k in 0..self.canvas.comps.len() {
                let on = self.canvas.shows_comp(k);
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 60.0;
                    if ui.add_sized([w, 24.0], egui::Button::selectable(on, &self.canvas.comps[k].name).truncate()).clicked() {
                        show = Some(k);
                    }
                    if theme::icon_button(ui, Icon::Down, 24.0, false, "Keep the layers as they are now under this name").clicked() {
                        update = Some(k);
                    }
                    if theme::icon_button(ui, Icon::Delete, 24.0, false, "Delete this comp").clicked() {
                        delete = Some(k);
                    }
                });
            }
        });
        if let Some(k) = show {
            self.canvas.show_comp(k);
        }
        if let Some(k) = update {
            self.canvas.update_comp(k);
        }
        if let Some(k) = delete {
            self.canvas.delete_comp(k);
        }
        ui.separator();
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.ui.layers.comp_name).hint_text("Name").desired_width(140.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("New comp").clicked() || enter {
                self.layer_act(LayerCmd::NewComp);
            }
        });
    }

    fn tick_item(&mut self, ui: &mut Ui, on: bool, name: &str, c: LayerCmd) {
        let text = if on { format!("{TICK}{name}") } else { name.to_string() };
        self.item(ui, &text, "", Action::Layers(c));
    }

    /// What the Layer menu and the menu of a row share.
    pub(super) fn arrange_menu(&mut self, ui: &mut Ui) {
        let tags = self.canvas.layers.get(self.canvas.active).map(|l| l.tags).unwrap_or_default();
        ui.menu_button("Align and distribute", |ui| {
            for (k, name) in ALIGN.iter().enumerate() {
                self.item(ui, name, "", Action::Layers(LayerCmd::Align(k as u8)));
            }
            ui.separator();
            self.item(ui, "Spread horizontally", "", Action::Layers(LayerCmd::Distribute(false)));
            self.item(ui, "Spread vertically", "", Action::Layers(LayerCmd::Distribute(true)));
        });
        ui.menu_button("Lock", |ui| {
            for (bit, name) in LOCKS {
                self.tick_item(ui, tags.lock & bit != 0, name, LayerCmd::Lock(bit));
            }
        });
        ui.menu_button("Colour mark", |ui| {
            for (k, (name, _)) in MARKS.iter().enumerate() {
                self.tick_item(ui, tags.mark == k as u8, name, LayerCmd::Mark(k as u8));
            }
        });
        if tags.link == 0 || self.canvas.several() {
            self.item(ui, "Link layers", "", Action::Layers(LayerCmd::Link(true)));
        }
        if tags.link != 0 {
            self.item(ui, "Unlink layers", "", Action::Layers(LayerCmd::Link(false)));
        }
        self.item(ui, "Stamp visible", "", Action::Layers(LayerCmd::Stamp(false)));
        self.item(ui, "Stamp this and below", "", Action::Layers(LayerCmd::Stamp(true)));
    }

    /// The right click menu of row `i`.
    pub(super) fn row_menu(&mut self, ui: &mut Ui) {
        self.item(ui, "Duplicate", "", Action::DuplicateLayer);
        self.item(ui, "Delete", "", Action::DeleteLayer);
        self.item(ui, if self.canvas.several() { "Merge layers" } else if self.canvas.active_is_group() { "Flatten group" } else { "Merge down" }, "", Action::MergeDown);
        self.item(ui, "Group", "", Action::GroupLayer);
        ui.separator();
        self.style_menu(ui);
        self.arrange_menu(ui);
        ui.separator();
        ui.menu_button("Preview size", |ui| {
            for (k, s) in SIZES.iter().enumerate() {
                let on = self.ui.layers.thumb() == s.1;
                if ui.selectable_label(on, s.0).clicked() {
                    self.ui.layers.set_size(k as u8);
                    ui.close();
                }
            }
        });
    }

    /// Options of the move tool.
    pub(super) fn move_options(&mut self, ui: &mut Ui) {
        ui.label("Auto-select").tip("What a press on the canvas picks. Hold Ctrl to turn it around");
        let pick = &mut self.ui.layers.auto_pick;
        ui.selectable_value(pick, 0, "Off");
        ui.selectable_value(pick, 1, "Layer");
        ui.selectable_value(pick, 2, "Group");
        ui.separator();
        for how in 0..8u8 {
            let c = if how < 6 { LayerCmd::Align(how) } else { LayerCmd::Distribute(how == 7) };
            let name = if how < 6 { format!("Align: {}", ALIGN[how as usize].to_lowercase()) } else { format!("Spread the selected layers {}", if how == 7 { "vertically" } else { "horizontally" }) };
            if how == 6 {
                ui.separator();
            }
            if theme::draw_button(ui, 24.0, false, |p, r, col| draw_align(p, r, how, col)).tip(self.ka(&name, Action::Layers(c))).clicked() {
                self.layer_act(c);
            }
        }
    }
}
