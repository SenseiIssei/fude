//! The dock: which panels sit where, workspaces, and drawing the panel groups.

use egui::{CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::app::App;
use crate::theme::{self, Icon, th};
use super::AREA_DOCK;

/// A tool window that lives in the dock on the right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Colour,
    Navigator,
    Brushes,
    Brush,
    Pen,
    Layers,
    History,
    Reference,
    Histogram,
}

impl Pane {
    pub(super) const ALL: [Pane; 9] = [Pane::Colour, Pane::Navigator, Pane::Brushes, Pane::Brush, Pane::Pen, Pane::Layers, Pane::History, Pane::Reference, Pane::Histogram];

    pub fn name(self) -> &'static str {
        match self {
            Pane::Colour => "Colour",
            Pane::Navigator => "Navigator",
            Pane::Brushes => "Brushes",
            Pane::Brush => "Brush",
            Pane::Pen => "Pen",
            Pane::Layers => "Layers",
            Pane::History => "History",
            Pane::Reference => "Reference",
            Pane::Histogram => "Histogram",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Pane::Colour => "colour",
            Pane::Navigator => "navigator",
            Pane::Brushes => "brushes",
            Pane::Brush => "brush",
            Pane::Pen => "pen",
            Pane::Layers => "layers",
            Pane::History => "history",
            Pane::Reference => "reference",
            Pane::Histogram => "histogram",
        }
    }

    /// Lists with their own scroll bar, happy to take whatever height is left.
    fn fills(self) -> bool {
        matches!(self, Pane::Layers | Pane::History)
    }

    /// Most height the pane takes when another group fills the rest.
    fn cap(self) -> f32 {
        match self {
            Pane::Colour => 380.0,
            Pane::Navigator => 230.0,
            Pane::Brushes => 152.0,
            Pane::Brush | Pane::Pen => 340.0,
            Pane::Layers => 280.0,
            Pane::History => 220.0,
            Pane::Reference => 360.0,
            Pane::Histogram => 200.0,
        }
    }
}

/// Three stacked tab groups. Tabs move between groups by dragging them onto another
/// group's header (or with their right-click menu); groups fold to their header.
pub struct Dock {
    pub groups: [Vec<Pane>; 3],
    pub open: [usize; 3],
    pub folded: [bool; 3],
    pub hidden: bool,
    pub width: f32,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            groups: [vec![Pane::Colour, Pane::Navigator, Pane::Reference], vec![Pane::Brushes, Pane::Brush, Pane::Pen], vec![Pane::Layers, Pane::History, Pane::Histogram]],
            open: [0; 3],
            folded: [false; 3],
            hidden: false,
            width: 300.0,
        }
    }
}

impl Dock {
    /// `dock=colour,navigator;brushes,brush,pen;layers,history`, open tabs and folds.
    pub fn load(s: &crate::settings::Settings) -> Self {
        let mut d = Self::default();
        let text = s.text("dock");
        let parts: Vec<&str> = text.split(';').collect();
        if parts.len() == 3 {
            let mut groups: [Vec<Pane>; 3] = Default::default();
            for (g, part) in parts.iter().enumerate() {
                for k in part.split(',') {
                    if let Some(p) = Pane::ALL.iter().find(|p| p.key() == k.trim()) {
                        if !groups.iter().any(|v| v.contains(p)) {
                            groups[g].push(*p);
                        }
                    }
                }
            }
            // A pane the file forgot goes back into the last group.
            for p in Pane::ALL {
                if !groups.iter().any(|v| v.contains(&p)) {
                    groups[2].push(p);
                }
            }
            d.groups = groups;
        }
        let open = s.floats("dock_open");
        for g in 0..3 {
            d.open[g] = open.get(g).map(|v| *v as usize).unwrap_or(0).min(d.groups[g].len().saturating_sub(1));
            d.folded[g] = s.text("dock_folded").as_bytes().get(g) == Some(&b'1');
        }
        d.hidden = s.usize("dock_hidden", 0) == 1;
        d.width = s.f32("dock_width", 300.0).clamp(240.0, 520.0);
        d
    }

    pub fn store(&self, s: &mut crate::settings::Settings) {
        let groups: Vec<String> = self.groups.iter().map(|g| g.iter().map(|p| p.key()).collect::<Vec<_>>().join(",")).collect();
        s.set("dock", groups.join(";"));
        s.set_floats("dock_open", &self.open.map(|v| v as f32));
        s.set("dock_folded", self.folded.iter().map(|f| if *f { '1' } else { '0' }).collect::<String>());
        s.set("dock_hidden", self.hidden as u8);
        s.set("dock_width", self.width.round());
    }

    /// One line: `colour,navigator;brushes,brush,pen;layers,history|0,0,0|000|0`.
    pub fn encode(&self) -> String {
        let groups: Vec<String> = self.groups.iter().map(|g| g.iter().map(|p| p.key()).collect::<Vec<_>>().join(",")).collect();
        let open: Vec<String> = self.open.iter().map(|v| v.to_string()).collect();
        let folded: String = self.folded.iter().map(|f| if *f { '1' } else { '0' }).collect();
        format!("{}|{}|{}|{}", groups.join(";"), open.join(","), folded, self.hidden as u8)
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut parts = text.split('|');
        let g: Vec<&str> = parts.next()?.split(';').collect();
        if g.len() != 3 {
            return None;
        }
        let mut d = Self { groups: Default::default(), ..Self::default() };
        for (k, part) in g.iter().enumerate() {
            for key in part.split(',') {
                if let Some(p) = Pane::ALL.iter().find(|p| p.key() == key.trim()) {
                    if !d.groups.iter().any(|v| v.contains(p)) {
                        d.groups[k].push(*p);
                    }
                }
            }
        }
        for p in Pane::ALL {
            if !d.groups.iter().any(|v| v.contains(&p)) {
                d.groups[2].push(p);
            }
        }
        let open: Vec<usize> = parts.next().unwrap_or("").split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let folded = parts.next().unwrap_or("").as_bytes().to_vec();
        for k in 0..3 {
            d.open[k] = open.get(k).copied().unwrap_or(0).min(d.groups[k].len().saturating_sub(1));
            d.folded[k] = folded.get(k) == Some(&b'1');
        }
        d.hidden = parts.next() == Some("1");
        Some(d)
    }

    /// Workspaces that come with fude.
    pub const BUILTIN: [&'static str; 2] = ["Painting", "Editing"];

    pub fn is_builtin(name: &str) -> bool {
        Self::BUILTIN.contains(&name)
    }

    /// Painting: colour and brushes up front. Editing: navigator, histogram, history and a tall layer list.
    fn builtin(name: &str) -> Option<Self> {
        match name {
            "Painting" => Some(Self::default()),
            "Editing" => Self::decode("navigator,colour,reference,histogram;history,brushes,brush,pen;layers|0,0,0|000|0"),
            _ => None,
        }
    }

    /// Names of the saved workspaces, in the order they were made.
    pub fn saved_names(s: &crate::settings::Settings) -> Vec<String> {
        s.text("workspaces").split('|').map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect()
    }

    pub fn workspace(s: &crate::settings::Settings, name: &str) -> Option<Self> {
        Self::builtin(name).or_else(|| Self::decode(s.text(&format!("workspace.{name}"))))
    }

    /// Keeps this layout under `name` (a built-in name gets its own saved copy).
    pub fn save_workspace(&self, s: &mut crate::settings::Settings, name: &str) {
        let name = name.replace(['|', '='], " ").trim().to_string();
        if name.is_empty() {
            return;
        }
        s.set(&format!("workspace.{name}"), self.encode());
        let mut names = Self::saved_names(s);
        if !names.contains(&name) && !Self::is_builtin(&name) {
            names.push(name.clone());
        }
        s.set("workspaces", names.join("|"));
        s.set("workspace", name);
    }

    pub fn delete_workspace(s: &mut crate::settings::Settings, name: &str) {
        let names: Vec<String> = Self::saved_names(s).into_iter().filter(|n| n != name).collect();
        s.set("workspaces", names.join("|"));
        s.remove(&format!("workspace.{name}"));
    }

    fn group_of(&self, p: Pane) -> Option<usize> {
        self.groups.iter().position(|g| g.contains(&p))
    }

    /// Brings `p` to the front of its group and unfolds the group.
    pub fn show(&mut self, p: Pane) {
        if let Some(g) = self.group_of(p) {
            self.open[g] = self.groups[g].iter().position(|x| *x == p).unwrap_or(0);
            self.folded[g] = false;
            self.hidden = false;
        }
    }

    fn move_to(&mut self, p: Pane, to: usize) {
        let Some(from) = self.group_of(p) else { return };
        if from == to {
            return;
        }
        self.groups[from].retain(|x| *x != p);
        self.open[from] = self.open[from].min(self.groups[from].len().saturating_sub(1));
        self.groups[to].push(p);
        self.open[to] = self.groups[to].len() - 1;
        self.folded[to] = false;
    }
}

impl App {
    /// The dock: up to three stacked tab groups. The last open group that holds a list
    /// (layers, history) takes the height that is left.
    pub(super) fn dock(&mut self, ui: &mut Ui) {
        const HEADER: f32 = 28.0;
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let groups: Vec<usize> = (0..3).filter(|&g| !self.ui.dock.groups[g].is_empty()).collect();
        let pane_of = |d: &Dock, g: usize| d.groups[g][d.open[g].min(d.groups[g].len() - 1)];
        let unfolded: Vec<usize> = groups.iter().copied().filter(|&g| !self.ui.dock.folded[g]).collect();
        let filler = unfolded.iter().rev().copied().find(|&g| pane_of(&self.ui.dock, g).fills()).or(unfolded.last().copied());
        let mut headers: Vec<(usize, Rect)> = Vec::with_capacity(3);
        let mut changed = false;
        for (k, &g) in groups.iter().enumerate() {
            let (hr, ch) = self.dock_header(ui, g, k == 0);
            headers.push((g, hr));
            self.ui.area_rects.push((AREA_DOCK + g, hr));
            changed |= ch;
            if self.ui.dock.folded[g] {
                continue;
            }
            let pane = pane_of(&self.ui.dock, g);
            let later = &groups[k + 1..];
            let mut reserve = later.len() as f32 * HEADER;
            if filler.is_some_and(|f| later.contains(&f)) {
                reserve += 140.0;
            }
            let avail = (ui.available_height() - reserve).max(60.0);
            let fill = Some(g) == filler;
            let h = if fill { avail } else { pane.cap().min(avail) };
            self.pane_body(ui, pane, h, fill);
            if let Some(a) = self.ui.area_rects.iter_mut().find(|a| a.0 == AREA_DOCK + g) {
                a.1.max.y = ui.cursor().min.y;
            }
        }
        // A tab dragged onto another group's header moves there.
        if let Some(pane) = self.ui.tab_drag {
            let pos = ui.ctx().pointer_latest_pos();
            if let Some(pos) = pos {
                if let Some((_, r)) = headers.iter().find(|(_, r)| r.contains(pos)) {
                    ui.painter().rect_stroke(*r, CornerRadius::ZERO, Stroke::new(1.0, th().accent), StrokeKind::Inside);
                }
                let g = ui.painter().layout_no_wrap(pane.name().into(), FontId::proportional(theme::SMALL), th().text);
                let lr = Rect::from_min_size(pos + vec2(12.0, 8.0), g.size() + vec2(16.0, 8.0));
                let fp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("tab-drag")));
                fp.rect_filled(lr, CornerRadius::same(theme::RADIUS), th().raised);
                fp.rect_stroke(lr, CornerRadius::same(theme::RADIUS), Stroke::new(1.0, th().accent), StrokeKind::Inside);
                fp.galley(lr.min + vec2(8.0, 4.0), g, th().text);
            }
            if !ui.input(|i| i.pointer.any_down()) {
                if let Some((to, _)) = pos.and_then(|p| headers.iter().find(|(_, r)| r.contains(p))) {
                    self.ui.dock.move_to(pane, *to);
                    changed = true;
                }
                self.ui.tab_drag = None;
            }
        }
        if changed && self.persist {
            self.save_settings();
        }
    }

    /// Tabs of group `g` with a fold button on the right. Returns the header rectangle and
    /// whether the layout changed.
    fn dock_header(&mut self, ui: &mut Ui, g: usize, first: bool) -> (Rect, bool) {
        let t = th();
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::ZERO, t.chrome);
        if !first {
            p.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, t.line));
        }
        p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t.line));
        let mut changed = false;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.spacing_mut().item_spacing.x = 0.0;
        child.add_space(2.0);
        let folded = self.ui.dock.folded[g];
        let panes = self.ui.dock.groups[g].clone();
        let names = ["top", "middle", "bottom"];
        for (k, pane) in panes.iter().enumerate() {
            let on = k == self.ui.dock.open[g];
            let resp = theme::tab(&mut child, pane.name(), on && !folded);
            if on && self.ui.area_req == Some(AREA_DOCK + g) {
                self.ui.area_req = None;
                resp.request_focus();
            }
            if resp.clicked() {
                if on && !folded {
                    // A click on the open tab folds the group, like a header.
                    self.ui.dock.folded[g] = true;
                } else {
                    self.ui.dock.open[g] = k;
                    self.ui.dock.folded[g] = false;
                }
                changed = true;
            }
            if resp.drag_started() {
                self.ui.tab_drag = Some(*pane);
            }
            resp.context_menu(|ui| {
                for (to, n) in names.iter().enumerate() {
                    if to != g && ui.button(format!("Move to the {n} group")).clicked() {
                        self.ui.dock.move_to(*pane, to);
                        changed = true;
                        ui.close();
                    }
                }
            });
        }
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(4.0);
            let (ic, tip) = if folded { (Icon::ChevronRight, "Unfold") } else { (Icon::ChevronDown, "Fold") };
            if theme::icon_button(ui, ic, 20.0, false, tip).clicked() {
                self.ui.dock.folded[g] = !folded;
                changed = true;
            }
        });
        (rect, changed)
    }

    fn pane_body(&mut self, ui: &mut Ui, pane: Pane, h: f32, fill: bool) {
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6));
        if fill || pane.fills() {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            frame.show(&mut child, |ui| {
                if pane.fills() {
                    self.pane_ui(ui, pane);
                } else {
                    egui::ScrollArea::vertical().id_salt(pane.key()).auto_shrink([false, false]).show(ui, |ui| self.pane_ui(ui, pane));
                }
            });
        } else {
            egui::ScrollArea::vertical().id_salt(pane.key()).max_height(h).auto_shrink([false, true]).show(ui, |ui| {
                frame.show(ui, |ui| self.pane_ui(ui, pane));
            });
        }
    }

    fn pane_ui(&mut self, ui: &mut Ui, pane: Pane) {
        ui.spacing_mut().item_spacing = vec2(theme::PAD, theme::GAP);
        match pane {
            Pane::Colour => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (k, name) in super::colour_tools::TABS.iter().enumerate() {
                        if theme::tab(ui, name, self.ui.color_mode == k as u8).clicked() {
                            self.ui.color_mode = k as u8;
                        }
                    }
                });
                ui.add_space(4.0);
                self.color_panel(ui);
            }
            Pane::Navigator => self.nav_pane(ui),
            Pane::Brushes => self.brush_panel(ui),
            Pane::Brush => self.brush_settings(ui),
            Pane::Pen => self.pen_panel(ui),
            Pane::Layers => self.layers_panel(ui),
            Pane::History => self.history_panel(ui),
            Pane::Reference => self.reference_pane(ui),
            Pane::Histogram => self.histogram_pane(ui),
        }
    }
}
