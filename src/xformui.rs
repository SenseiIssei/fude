//! The transform's options, handles and commands: numbers, the reference point, the bending
//! modes and doing the last transform again.

use egui::{vec2, Color32, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

use crate::app::{Action, App, Grab, TRANSFORM_HELP};
use crate::canvas::{Sampling, XMode, Xform};
use crate::theme::{th, Tip};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    /// Starts a transform in a mode, or switches the running one.
    Begin(XMode),
    Again,
    /// Again on a copy of the layer.
    AgainCopy,
}

/// How the options show things.
#[derive(Clone, Copy)]
pub struct Opts {
    /// Width and height in pixels instead of percent.
    pub px: bool,
    /// Width and height change together.
    pub link: bool,
    /// The reference point shows on the canvas and can be dragged.
    pub point: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { px: false, link: true, point: false }
    }
}

const MODES: [(XMode, &str, &str); 6] = [
    (XMode::Free, "Free", "Move, scale and rotate"),
    (XMode::Perspective, "Perspective", "Drag the four corners"),
    (XMode::Warp, "Warp", "Bend the pixels with 16 points"),
    (XMode::Mesh, "Mesh", "Bend the pixels with a net of as many points as you like"),
    (XMode::Cage, "Cage", "Draw the points of an outline around the pixels, they follow it"),
    (XMode::Puppet, "Puppet", "Set pins and pull them, the rest follows as if it was card"),
];

fn mode_help(m: XMode) -> &'static str {
    match m {
        XMode::Free => "Shift: free corners, 15° steps. Alt: around the reference point",
        XMode::Cage => "Drag the points. Ctrl+click on the outline adds one, Alt+click takes one away",
        XMode::Puppet => "Click to set a pin, drag it to pull. Alt+click takes one away",
        _ => "Drag the points, drag anywhere else to move",
    }
}

impl Xform {
    /// Where the reference point is in the document.
    pub fn pivot_now(&self) -> [f32; 2] {
        self.to_doc(self.pivot)
    }

    /// Changes the box while the reference point stays where it is.
    pub fn around_pivot(&mut self, f: impl FnOnce(&mut Self)) {
        let p = self.pivot_now();
        f(self);
        let q = self.pivot_now();
        self.center = [self.center[0] + p[0] - q[0], self.center[1] + p[1] - q[1]];
    }

    /// Puts the reference point at a place in the document.
    pub fn set_pivot(&mut self, d: [f32; 2]) {
        self.pivot = self.to_local(d);
    }
}

impl App {
    pub(crate) fn xform_act(&mut self, a: Act) {
        if let Act::Begin(m) = a {
            if self.canvas.xform.is_some() {
                return self.xform_mode(m);
            }
        } else if self.canvas.last_xform.is_none() {
            return self.say("Nothing was transformed yet");
        }
        if a == Act::AgainCopy {
            self.actions.clear();
            self.actions.push(Action::DuplicateLayer);
            self.run_actions();
        }
        self.xform_next = Some(a);
        self.actions.push(Action::Transform);
        self.run_actions();
        // A file's picture comes later, xform_began takes the rest up then.
        if self.canvas.xform.is_none() && self.canvas.active_source().is_none() {
            self.xform_next = None;
        }
    }

    /// Goes on with what a transform was started for.
    pub(crate) fn xform_began(&mut self) {
        match self.xform_next.take() {
            Some(Act::Begin(m)) => self.xform_mode(m),
            Some(Act::Again | Act::AgainCopy) => {
                if self.canvas.transform_like_last(&self.gpu) {
                    self.canvas.apply_transform(&mut self.gpu);
                    self.say("Transformed again");
                } else {
                    self.canvas.cancel_transform();
                    self.say("The last transform does not work on this layer");
                }
            }
            None => {}
        }
    }

    fn xform_mode(&mut self, m: XMode) {
        let sourced = self.canvas.xform.as_ref().is_some_and(|x| x.is_sourced());
        if m != XMode::Free && self.canvas.transform_stiff() {
            self.say("Text and focus lines only move, turn and scale. Turn them into shapes first (Layer > Paths and shapes)");
        } else if m.bends() && self.canvas.xform.as_ref().is_some_and(|x| x.several()) {
            self.say("Mesh, cage and puppet work on one layer without a mask. Merge the layers or apply the mask first");
        } else if m.bends() && sourced {
            self.say("Files and shapes have no pixels to bend. Rasterize the layer first");
        } else if m.bends() && !self.canvas.can_bend(&self.gpu) {
            self.say("This graphics card cannot bend 32 bit pixels");
        } else {
            self.canvas.set_xform_mode(&self.gpu, m);
            self.say(if m == XMode::Free { TRANSFORM_HELP } else { mode_help(m) });
        }
    }

    /// A press while a mesh, cage or puppet is open. None when it is dealt with already.
    pub(crate) fn bend_press(&mut self, d: [f32; 2], grab: Grab) -> Option<Grab> {
        let (alt, ctrl) = (self.mods.alt_key(), self.mods.control_key());
        let near = 14.0 * self.ppp() / self.view.zoom;
        let Some(x) = &mut self.canvas.xform else { return Some(grab) };
        let (mode, size) = (x.mode, x.size());
        let Some(b) = &mut x.bend else { return Some(grab) };
        b.start_move();
        let cage = mode == XMode::Cage;
        let grab = match grab {
            Grab::Point(k) if alt && mode != XMode::Mesh => {
                if !b.remove(k, cage) {
                    self.say("A cage needs three points");
                }
                self.canvas.update_transform();
                return None;
            }
            Grab::Move if cage && (ctrl || b.setup) => {
                let l = if b.setup { b.back_home(d, size) } else { b.back(d).unwrap_or(b.back_home(d, size)) };
                let k = b.cage_add(l, near);
                k.map_or(Grab::Move, Grab::Point)
            }
            Grab::Move if mode == XMode::Puppet => match b.back(d) {
                Some(l) => b.pin(l, size).map_or(Grab::Move, Grab::Point),
                None => Grab::Move,
            },
            g => g,
        };
        self.canvas.update_transform();
        Some(grab)
    }

    /// A drag of a mesh, cage or puppet: `dv` from where it began.
    pub(crate) fn bend_drag(x: &mut Xform, grab: Grab, pts0: &[[f32; 2]], d: [f32; 2], dv: [f32; 2]) {
        let (size, cage) = (x.size(), x.mode == XMode::Cage);
        let Some(b) = &mut x.bend else { return };
        match grab {
            Grab::Point(k) if k < b.pts.len() => {
                let was = pts0.get(k).copied().unwrap_or([d[0] - dv[0], d[1] - dv[1]]);
                let to = [was[0] + dv[0], was[1] + dv[1]];
                if cage && b.setup {
                    let l = b.back_home(to, size);
                    b.cage_place(k, l, to);
                } else {
                    b.pts[k] = to;
                    b.changed();
                }
            }
            _ => b.move_all(dv),
        }
    }

    /// The options bar while something is being transformed.
    pub(crate) fn xform_options(&mut self, ui: &mut Ui) {
        ui.label(egui::RichText::new("Transform").strong());
        ui.add_space(6.0);
        let Some(x) = &self.canvas.xform else { return };
        let (mut mode, sourced) = (x.mode, x.is_sourced());
        let bends = !sourced && !x.several() && self.canvas.can_bend(&self.gpu);
        // Letters stay letters: only shapes and pixels bend.
        let stiff = self.canvas.transform_stiff();
        for (m, name, tip) in MODES {
            if m == XMode::Free || !stiff && (!m.bends() || bends) {
                ui.selectable_value(&mut mode, m, name).tip(tip);
            }
        }
        if mode != x.mode {
            self.xform_mode(mode);
        }
        ui.separator();
        let mut o = self.xform_opts;
        let Some(x) = self.canvas.xform.as_mut() else { return };
        let changed = match mode {
            XMode::Free => free_fields(ui, x, &mut o),
            _ => bend_fields(ui, x),
        };
        self.xform_opts = o;
        if changed {
            self.canvas.update_transform();
        }
        if !sourced && self.canvas.xform.as_ref().is_some_and(|x| x.layer != crate::canvas::SEL_XFORM) {
            ui.separator();
            if sampling_box(ui, "xform-sampling", &mut self.canvas.sampling) {
                self.settings.set("xform_sampling", self.canvas.sampling as u32);
                self.canvas.update_transform();
            }
        }
        ui.add_space(8.0);
        if ui.add(egui::Button::new(egui::RichText::new("Apply").color(Color32::WHITE)).fill(th().accent)).tip("Enter").clicked() {
            self.actions.push(Action::TransformApply);
        }
        if ui.button("Cancel").tip("Esc").clicked() {
            self.actions.push(Action::TransformCancel);
        }
        ui.label(egui::RichText::new(mode_help(mode)).color(th().text_dim));
    }

    /// The outline and points of a mesh, cage or puppet.
    pub(crate) fn bend_overlay(x: &Xform, painter: &egui::Painter, to: &impl Fn([f32; 2]) -> Pos2) {
        let Some(b) = &x.bend else { return };
        let (dark, light) = (Stroke::new(3.0, Color32::from_black_alpha(120)), Stroke::new(1.0, Color32::WHITE));
        let mut lines: Vec<Vec<Pos2>> = match x.mode {
            XMode::Mesh => b.lines(x.size()).into_iter().map(|l| l.into_iter().map(to).collect()).collect(),
            XMode::Cage => vec![b.pts.iter().chain(b.pts.first()).map(|p| to(*p)).collect()],
            _ => Vec::new(),
        };
        for l in lines.drain(..) {
            painter.add(Shape::line(l.clone(), dark));
            painter.add(Shape::line(l, light));
        }
        for p in &b.pts {
            let p = to(*p);
            let fill = if x.mode == XMode::Puppet { Color32::from_rgb(250, 200, 60) } else if b.setup { Color32::from_rgb(90, 190, 240) } else { Color32::WHITE };
            painter.circle_filled(p, 5.0, fill);
            painter.circle_stroke(p, 5.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
        }
    }
}

/// Picks how pixels are read. True when it changed.
pub fn sampling_box(ui: &mut Ui, id: &str, s: &mut Sampling) -> bool {
    let was = *s;
    let name = Sampling::ALL.iter().find(|a| a.0 == was).map_or("", |a| a.1);
    egui::ComboBox::from_id_salt(id).selected_text(name).width(84.0).show_ui(ui, |ui| {
        for (v, name, tip) in Sampling::ALL {
            ui.selectable_value(s, v, name).tip(tip);
        }
    }).response.tip("How colours between pixels are worked out");
    was != *s
}

/// Nine places on the box, the middle one first picked.
fn pivot_grid(ui: &mut Ui, x: &mut Xform) {
    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    let [w, h] = x.size();
    let at = |k: usize| [(k % 3) as f32 * 0.5 - 0.5, (k / 3) as f32 * 0.5 - 0.5];
    let place = |k: usize| r.center() + vec2(at(k)[0], at(k)[1]) * 15.0;
    let now = [x.pivot[0] / w, x.pivot[1] / h];
    let p = ui.painter();
    p.rect_stroke(Rect::from_center_size(r.center(), vec2(15.0, 15.0)), 0.0, Stroke::new(1.0, th().text_dim), StrokeKind::Middle);
    for k in 0..9 {
        let on = (now[0] - at(k)[0]).abs() < 0.01 && (now[1] - at(k)[1]).abs() < 0.01;
        p.rect_filled(Rect::from_center_size(place(k), vec2(5.0, 5.0)), 1.0, if on { th().accent } else { th().text_dim });
    }
    if let Some(c) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
        let best = (0..9).min_by(|a, b| place(*a).distance(c).total_cmp(&place(*b).distance(c))).unwrap_or(4);
        x.pivot = [at(best)[0] * w, at(best)[1] * h];
    }
    resp.tip("Reference point: the numbers, turning and Alt+scaling go by this place on the box");
}

fn free_fields(ui: &mut Ui, x: &mut Xform, o: &mut Opts) -> bool {
    pivot_grid(ui, x);
    ui.toggle_value(&mut o.point, "Point").tip("Show the reference point on the canvas and drag it where you want it");
    let p = x.pivot_now();
    let mut at = p;
    let mut changed = false;
    for (k, name) in ["X", "Y"].into_iter().enumerate() {
        ui.label(name);
        changed |= ui.add(egui::DragValue::new(&mut at[k]).speed(1.0).suffix(" px").max_decimals(1)).changed();
    }
    x.center = [x.center[0] + at[0] - p[0], x.center[1] + at[1] - p[1]];
    let size = x.size();
    let unit = |k: usize| if o.px { size[k] } else { 100.0 };
    let (was, mut s) = ([x.sx, x.sy], [x.sx, x.sy]);
    for (k, name) in ["W", "H"].into_iter().enumerate() {
        ui.label(name);
        let mut v = s[k] * unit(k);
        if ui.add(egui::DragValue::new(&mut v).speed(0.5).suffix(if o.px { " px" } else { "%" }).max_decimals(1)).changed() {
            let min = 1.0 / size[0].max(size[1]);
            let to = v / unit(k);
            s[k] = if to.abs() < min { min.copysign(was[k]) } else { to };
            if o.link {
                s[1 - k] = was[1 - k] * s[k] / was[k];
            }
        }
    }
    ui.toggle_value(&mut o.link, "Link").tip("Width and height change together");
    if ui.button(if o.px { "px" } else { "%" }).tip("Switch between percent and pixels").clicked() {
        o.px = !o.px;
    }
    ui.label("Angle");
    let mut deg = x.rot.to_degrees();
    let turned = ui.add(egui::DragValue::new(&mut deg).speed(0.5).range(-180.0..=180.0).suffix("°").max_decimals(1)).changed();
    if ui.button("Flip H").clicked() {
        s[0] = -s[0];
    }
    if ui.button("Flip V").clicked() {
        s[1] = -s[1];
    }
    if s != was || turned {
        x.around_pivot(|x| {
            [x.sx, x.sy] = s;
            if turned {
                x.rot = deg.to_radians();
            }
        });
        changed = true;
    }
    changed
}

fn bend_fields(ui: &mut Ui, x: &mut Xform) -> bool {
    let (size, mode) = (x.size(), x.mode);
    let Some(b) = &mut x.bend else { return false };
    match mode {
        XMode::Mesh => {
            let (mut c, mut r) = (b.cols, b.rows);
            ui.label("Points");
            ui.add(egui::DragValue::new(&mut c).speed(0.05).range(2..=12)).tip("Points across");
            ui.label("x");
            ui.add(egui::DragValue::new(&mut r).speed(0.05).range(2..=12)).tip("Points down");
            if (c, r) != (b.cols, b.rows) {
                b.regrid(c, r, size);
                return true;
            }
            false
        }
        XMode::Cage => {
            let mut on = b.setup;
            if ui.toggle_value(&mut on, "Shape cage").tip("Fit the outline to the picture first: points move without bending, a click on the outline adds one").changed() {
                b.set_setup(on, size);
                return true;
            }
            false
        }
        XMode::Puppet => {
            let mut soft = b.soft;
            if ui.checkbox(&mut soft, "Stretchy").tip("Parts may grow and shrink instead of only turning").changed() {
                b.soft = soft;
                b.changed();
                return true;
            }
            false
        }
        _ => false,
    }
}
