//! The look of the interface, in one place: two colour sets after Visual Studio (dark and
//! light), spacing on a 4 px grid, Segoe UI at 12 and 13 px, and the line icons.
//!
//! Surfaces from dark to light (dark theme): the area around the canvas, the chrome (menu,
//! tool strip, status bar), the tool windows one step lighter, and inputs and rows one step
//! above that. Parts are split by 1 px lines, not frames. One accent blue marks what is
//! active.

use std::sync::atomic::{AtomicBool, Ordering};

use egui::{pos2, vec2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};

use crate::app::Tool;

pub struct Pal {
    /// Around the canvas.
    pub editor: Color32,
    /// Menu bar, tool strip, status bar, tab strips.
    pub chrome: Color32,
    /// Tool windows (dock panels, dialogs).
    pub panel: Color32,
    /// Inputs, rows, tiles: one step above the panel.
    pub raised: Color32,
    pub line: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    /// Selected row or tool.
    pub select: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub light: bool,
}

pub const DARK: Pal = Pal {
    editor: Color32::from_rgb(24, 24, 25),
    chrome: Color32::from_rgb(31, 31, 32),
    panel: Color32::from_rgb(37, 37, 38),
    raised: Color32::from_rgb(45, 45, 48),
    line: Color32::from_rgb(56, 56, 60),
    text: Color32::from_rgb(214, 214, 214),
    text_dim: Color32::from_rgb(150, 150, 152),
    text_faint: Color32::from_rgb(104, 104, 108),
    hover: Color32::from_rgb(58, 58, 62),
    pressed: Color32::from_rgb(70, 70, 75),
    select: Color32::from_rgb(38, 79, 120),
    accent: Color32::from_rgb(0, 120, 212),
    on_accent: Color32::WHITE,
    danger: Color32::from_rgb(232, 96, 86),
    light: false,
};

pub const LIGHT: Pal = Pal {
    editor: Color32::from_rgb(212, 212, 217),
    chrome: Color32::from_rgb(238, 238, 242),
    panel: Color32::from_rgb(246, 246, 248),
    raised: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(204, 206, 219),
    text: Color32::from_rgb(30, 30, 30),
    text_dim: Color32::from_rgb(96, 96, 102),
    text_faint: Color32::from_rgb(150, 150, 156),
    hover: Color32::from_rgb(222, 228, 238),
    pressed: Color32::from_rgb(201, 222, 245),
    select: Color32::from_rgb(204, 228, 247),
    accent: Color32::from_rgb(0, 95, 184),
    on_accent: Color32::WHITE,
    danger: Color32::from_rgb(196, 43, 28),
    light: true,
};

static IS_LIGHT: AtomicBool = AtomicBool::new(false);

/// The colours in use.
pub fn th() -> &'static Pal {
    if IS_LIGHT.load(Ordering::Relaxed) { &LIGHT } else { &DARK }
}

pub fn is_light() -> bool {
    IS_LIGHT.load(Ordering::Relaxed)
}

/// Switches the colour set and restyles every widget.
pub fn set_light(ctx: &egui::Context, light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
    apply(ctx);
    crate::frame::set_theme(light, th().line);
}

// Grid and type sizes.
pub const GAP: f32 = 4.0;
pub const PAD: f32 = 8.0;
pub const BODY: f32 = 13.0;
pub const SMALL: f32 = 12.0;
pub const RADIUS: u8 = 3;

/// Widget colours, spacing and text sizes for the current colour set.
pub fn apply(ctx: &egui::Context) {
    let t = th();
    let mut v = if t.light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = t.panel;
    v.window_fill = t.panel;
    v.extreme_bg_color = t.raised;
    v.text_edit_bg_color = Some(t.raised);
    v.faint_bg_color = t.raised;
    v.window_stroke = Stroke::new(1.0, t.line);
    v.override_text_color = None;
    v.hyperlink_color = if t.light { t.accent } else { Color32::from_rgb(55, 148, 255) };
    v.selection.bg_fill = t.accent;
    v.selection.stroke = Stroke::new(1.0, t.on_accent);
    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(4);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    let flat = Stroke::new(1.0, t.line);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = t.panel;
    w.noninteractive.weak_bg_fill = t.panel;
    w.noninteractive.bg_stroke = flat;
    w.noninteractive.fg_stroke = Stroke::new(1.0, t.text);
    w.inactive.bg_fill = t.raised;
    w.inactive.weak_bg_fill = t.raised;
    w.inactive.bg_stroke = Stroke::new(1.0, if t.light { t.line } else { Color32::from_rgb(62, 62, 66) });
    w.inactive.fg_stroke = Stroke::new(1.0, t.text);
    w.hovered.bg_fill = t.hover;
    w.hovered.weak_bg_fill = t.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, if t.light { t.accent.gamma_multiply(0.6) } else { Color32::from_rgb(86, 86, 92) });
    w.hovered.fg_stroke = Stroke::new(1.0, t.text);
    w.hovered.expansion = 0.0;
    w.active.bg_fill = t.pressed;
    w.active.weak_bg_fill = t.pressed;
    w.active.bg_stroke = Stroke::new(1.0, t.accent);
    w.active.fg_stroke = Stroke::new(1.0, t.text);
    w.active.expansion = 0.0;
    w.open.bg_fill = t.pressed;
    w.open.weak_bg_fill = t.pressed;
    w.open.bg_stroke = Stroke::new(1.0, t.line);
    w.open.fg_stroke = Stroke::new(1.0, t.text);
    for s in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = CornerRadius::same(RADIUS);
    }
    // Calm, short shadows: popups lift a little, nothing glows.
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(if t.light { 40 } else { 90 }) };
    v.window_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if t.light { 50 } else { 110 }) };
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(PAD, GAP);
        s.spacing.button_padding = vec2(PAD, 3.0);
        s.spacing.slider_width = 112.0;
        s.spacing.slider_rail_height = 4.0;
        s.spacing.interact_size = vec2(40.0, 22.0);
        s.spacing.menu_margin = egui::Margin::same(4);
        s.spacing.window_margin = egui::Margin::same(12);
        s.spacing.indent = 16.0;
        s.spacing.combo_width = 120.0;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(BODY));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(BODY));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(11.0));
        s.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(16.0));
        s.visuals.menu_corner_radius = CornerRadius::same(4);
    });
}


/// Every icon in the interface: one colour, 1.5 px lines, drawn into a square.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Tool(Tool),
    Add,
    Duplicate,
    Merge,
    Up,
    Down,
    Delete,
    Folder,
    Search,
    ChevronDown,
    ChevronRight,
    Close,
    Minus,
    Panels,
    Sun,
    Moon,
    /// Half filled circle: adjustment layers.
    Adjust,
    Lock,
    Link,
    /// Squares like behind transparent pixels.
    Checker,
    /// Sheets behind each other: layer comps.
    Comps,
}

pub const STROKE: f32 = 1.5;

/// Icon line width on whole pixels: 1 px at 100 %, 2 px at 125 and 150 %, 3 px at 200 %.
/// A line between pixels gets smeared over two of them and looks blurred.
pub fn crisp_width(ppp: f32) -> f32 {
    (STROKE * ppp - 0.25).round().max(1.0) / ppp
}

/// Moves `c` so that a line of `width` points through it covers whole pixels:
/// odd pixel widths sit on a pixel centre, even ones on a pixel edge.
pub fn crisp_pos(ppp: f32, c: Pos2, width: f32) -> Pos2 {
    let odd = ((width * ppp).round() as i32) % 2 == 1;
    let f = |v: f32| {
        let px = v * ppp;
        (if odd { px.floor() + 0.5 } else { px.round() }) / ppp
    };
    pos2(f(c.x), f(c.y))
}

/// Draws `icon` into `r` (any square size; designed on 16 px).
pub fn icon(p: &egui::Painter, r: Rect, icon: Icon, col: Color32) {
    let ppp = p.ctx().pixels_per_point();
    let w = crisp_width(ppp);
    let s = Stroke::new(w, col);
    let c = crisp_pos(ppp, r.center(), w);
    let r = Rect::from_center_size(c, r.size());
    let u = r.width() / 16.0;
    let o = |x: f32, y: f32| c + vec2(x * u, y * u);
    match icon {
        Icon::Tool(t) => tool_icon(p, r, t, col),
        Icon::Add => {
            p.line_segment([o(-6.0, 0.0), o(6.0, 0.0)], s);
            p.line_segment([o(0.0, -6.0), o(0.0, 6.0)], s);
        }
        Icon::Minus => {
            p.line_segment([o(-6.0, 0.0), o(6.0, 0.0)], s);
        }
        Icon::Duplicate => {
            p.rect_stroke(Rect::from_min_size(o(-6.0, -3.0), vec2(9.0 * u, 9.0 * u)), CornerRadius::same(1), s, StrokeKind::Middle);
            p.add(Shape::line(vec![o(-3.0, -6.0), o(6.0, -6.0), o(6.0, 3.0)], s));
        }
        Icon::Merge => {
            p.line_segment([o(0.0, -7.0), o(0.0, 3.0)], s);
            p.add(Shape::line(vec![o(-4.0, -1.0), o(0.0, 3.0), o(4.0, -1.0)], s));
            p.line_segment([o(-7.0, 6.5), o(7.0, 6.5)], s);
        }
        Icon::Up | Icon::Down => {
            let k = if icon == Icon::Up { -1.0 } else { 1.0 };
            p.line_segment([o(0.0, -6.0 * k), o(0.0, 6.0 * k)], s);
            p.add(Shape::line(vec![o(-5.0, 1.0 * k), o(0.0, 6.0 * k), o(5.0, 1.0 * k)], s));
        }
        Icon::Delete => {
            p.line_segment([o(-6.0, -4.0), o(6.0, -4.0)], s);
            p.line_segment([o(-2.0, -6.5), o(2.0, -6.5)], s);
            p.add(Shape::line(vec![o(-4.5, -4.0), o(-3.5, 7.0), o(3.5, 7.0), o(4.5, -4.0)], s));
        }
        Icon::Folder => folder(p, c + vec2(0.0, u), 15.0 * u, s),
        Icon::Adjust => {
            p.circle_stroke(c, 6.0 * u, s);
            let half: Vec<Pos2> = (0..=12).map(|k| {
                let a = std::f32::consts::PI * (0.5 + k as f32 / 12.0);
                c + vec2(a.cos(), -a.sin()) * 6.0 * u
            }).collect();
            p.add(Shape::convex_polygon(half, col, Stroke::NONE));
        }
        Icon::Lock => {
            p.rect_filled(Rect::from_min_max(o(-5.0, -1.0), o(5.0, 6.5)), CornerRadius::same(1), col);
            p.add(Shape::line(vec![o(-3.0, -1.0), o(-3.0, -4.0), o(-1.5, -6.0), o(1.5, -6.0), o(3.0, -4.0), o(3.0, -1.0)], s));
        }
        Icon::Link => {
            for k in [-1.0, 1.0] {
                p.add(Shape::line(vec![o(1.5 * k, -3.0), o(5.0 * k, -3.0), o(7.0 * k, 0.0), o(5.0 * k, 3.0), o(1.5 * k, 3.0)], s));
            }
            p.line_segment([o(-3.0, 0.0), o(3.0, 0.0)], s);
        }
        Icon::Checker => {
            let b = Rect::from_min_max(o(-6.0, -6.0), o(6.0, 6.0));
            p.rect_stroke(b, CornerRadius::ZERO, s, StrokeKind::Middle);
            p.rect_filled(Rect::from_min_max(b.min, c), CornerRadius::ZERO, col);
            p.rect_filled(Rect::from_min_max(c, b.max), CornerRadius::ZERO, col);
        }
        Icon::Comps => {
            p.rect_stroke(Rect::from_min_max(o(-7.0, -2.0), o(4.0, 6.0)), CornerRadius::same(1), s, StrokeKind::Middle);
            p.add(Shape::line(vec![o(-4.0, -5.5), o(7.0, -5.5), o(7.0, 3.0)], s));
        }
        Icon::Search => {
            p.circle_stroke(o(-1.5, -1.5), 4.5 * u, s);
            p.line_segment([o(1.8, 1.8), o(6.0, 6.0)], s);
        }
        Icon::ChevronDown => {
            p.add(Shape::line(vec![o(-4.0, -2.0), o(0.0, 2.0), o(4.0, -2.0)], s));
        }
        Icon::ChevronRight => {
            p.add(Shape::line(vec![o(-2.0, -4.0), o(2.0, 0.0), o(-2.0, 4.0)], s));
        }
        Icon::Close => {
            p.line_segment([o(-4.5, -4.5), o(4.5, 4.5)], s);
            p.line_segment([o(4.5, -4.5), o(-4.5, 4.5)], s);
        }
        Icon::Panels => {
            let b = Rect::from_min_max(o(-7.0, -6.0), o(7.0, 6.0));
            p.rect_stroke(b, CornerRadius::same(1), s, StrokeKind::Middle);
            p.line_segment([o(2.5, -6.0), o(2.5, 6.0)], s);
        }
        Icon::Sun => {
            // Rays on whole pixels: the straight ones end on the grid, the slanted ones
            // are a bit shorter so they do not run into the circle.
            let px = |v: f32| (v * u * ppp).round() / ppp;
            p.circle_stroke(c, px(3.0), s);
            for k in 0..8 {
                let (sn, cs) = (k as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                let (a, b) = if k % 2 == 0 { (px(5.5), px(7.5)) } else { (px(5.0), px(6.5)) };
                let d = vec2(cs, sn);
                p.line_segment([c + d * a, c + d * b], s);
            }
        }
        Icon::Moon => {
            // A crescent: the outer arc of one circle back along a smaller one.
            let deg = |d: f32| d.to_radians();
            let mut ring: Vec<Pos2> = (0..=24).map(|i| {
                let a = deg(50.0 + i as f32 / 24.0 * 260.0);
                o(6.0 * a.cos(), 6.0 * a.sin())
            }).collect();
            ring.extend((0..=16).map(|i| {
                let a = deg(262.1 - i as f32 / 16.0 * 164.2);
                o(4.5 + 4.64 * a.cos(), 4.64 * a.sin())
            }));
            p.add(Shape::closed_line(ring, s));
        }
    }
}

/// A folder outline centred on `c`, `w` wide.
pub fn folder(p: &egui::Painter, c: Pos2, w: f32, st: Stroke) {
    let (hw, hh) = (w * 0.5, w * 0.36);
    let pts = vec![
        c + vec2(-hw, -hh - w * 0.12),
        c + vec2(-hw * 0.25, -hh - w * 0.12),
        c + vec2(-hw * 0.05, -hh),
        c + vec2(hw, -hh),
        c + vec2(hw, hh),
        c + vec2(-hw, hh),
        c + vec2(-hw, -hh - w * 0.12),
    ];
    p.add(Shape::line(pts, st));
}

/// Tool icons: outlines only, same weight as the rest.
fn tool_icon(p: &egui::Painter, r: Rect, tool: Tool, col: Color32) {
    let s = Stroke::new(crisp_width(p.ctx().pixels_per_point()), col);
    let at = |x: f32, y: f32| pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    match tool {
        Tool::Brush => {
            p.add(Shape::line(vec![at(0.92, 0.08), at(0.5, 0.5)], s));
            p.add(Shape::line(vec![at(0.44, 0.44), at(0.56, 0.56)], s));
            let tip = vec![at(0.42, 0.5), at(0.5, 0.58), at(0.34, 0.86), at(0.06, 0.94), at(0.14, 0.66), at(0.42, 0.5)];
            p.add(Shape::line(tip, s));
        }
        Tool::Eraser => {
            let body = vec![at(0.55, 0.1), at(0.92, 0.47), at(0.48, 0.91), at(0.11, 0.54)];
            p.add(Shape::closed_line(body, s));
            p.line_segment([at(0.3, 0.35), at(0.67, 0.72)], s);
            p.line_segment([at(0.48, 0.94), at(0.94, 0.94)], s);
        }
        Tool::Fill => {
            let b = vec![at(0.45, 0.08), at(0.85, 0.48), at(0.5, 0.83), at(0.1, 0.43)];
            p.add(Shape::closed_line(b, s));
            p.line_segment([at(0.1, 0.43), at(0.85, 0.48)], s);
            p.add(Shape::line(vec![at(0.88, 0.62), at(0.8, 0.78), at(0.88, 0.9), at(0.96, 0.78), at(0.88, 0.62)], s));
        }
        Tool::Path => {
            // A curve between two points, with a handle.
            let c = [at(0.12, 0.86), at(0.12, 0.3), at(0.5, 0.16), at(0.88, 0.2)];
            p.add(egui::epaint::CubicBezierShape::from_points_stroke(c, false, Color32::TRANSPARENT, s));
            p.line_segment([at(0.42, 0.62), at(0.88, 0.2)], s);
            p.circle_stroke(at(0.36, 0.68), r.width() * 0.08, s);
            for q in [c[0], c[3]] {
                p.rect_filled(Rect::from_center_size(q, r.size() * 0.2), CornerRadius::ZERO, col);
            }
        }
        Tool::Shape => {
            p.line_segment([at(0.06, 0.94), at(0.5, 0.5)], s);
            p.rect_stroke(Rect::from_min_max(at(0.44, 0.08), at(0.94, 0.58)), CornerRadius::same(1), s, StrokeKind::Middle);
            p.circle_stroke(at(0.3, 0.7), r.width() * 0.2, s);
        }
        Tool::Wand => {
            p.line_segment([at(0.08, 0.92), at(0.6, 0.4)], s);
            let c = at(0.74, 0.26);
            for k in 0..4 {
                let a = k as f32 * std::f32::consts::FRAC_PI_2 + 0.4;
                let (sn, cs) = a.sin_cos();
                let rr = r.width() * 0.22;
                p.line_segment([pos2(c.x + cs * rr * 0.4, c.y + sn * rr * 0.4), pos2(c.x + cs * rr, c.y + sn * rr)], s);
            }
        }
        Tool::Gradient => {
            let b = Rect::from_min_max(at(0.08, 0.14), at(0.92, 0.86));
            p.rect_stroke(b, CornerRadius::same(1), s, StrokeKind::Middle);
            for (i, x) in [0.3f32, 0.48, 0.62, 0.74].iter().enumerate() {
                let x = b.min.x + x * b.width();
                p.vline(x, b.y_range().shrink(r.height() * 0.08), Stroke::new(s.width, col.gamma_multiply(1.0 - i as f32 * 0.22)));
            }
        }
        Tool::Panel => {
            // A page of three panels.
            for (a, b, c, d) in [(0.1, 0.1, 0.9, 0.42), (0.1, 0.56, 0.44, 0.9), (0.58, 0.56, 0.9, 0.9)] {
                p.rect_stroke(Rect::from_min_max(at(a, b), at(c, d)), CornerRadius::ZERO, s, StrokeKind::Middle);
            }
        }
        Tool::Text => {
            p.add(Shape::line(vec![at(0.16, 0.26), at(0.16, 0.12), at(0.84, 0.12), at(0.84, 0.26)], s));
            p.line_segment([at(0.5, 0.12), at(0.5, 0.9)], s);
            p.line_segment([at(0.34, 0.9), at(0.66, 0.9)], s);
        }
        Tool::Picker => {
            p.add(Shape::line(vec![at(0.6, 0.4), at(0.18, 0.82), at(0.1, 0.9), at(0.14, 0.78), at(0.56, 0.36)], s));
            p.circle_stroke(at(0.76, 0.24), r.width() * 0.14, s);
            p.line_segment([at(0.5, 0.3), at(0.7, 0.5)], s);
        }
        Tool::Move => {
            p.line_segment([at(0.5, 0.05), at(0.5, 0.95)], s);
            p.line_segment([at(0.05, 0.5), at(0.95, 0.5)], s);
            for (a, b1, b2) in [
                ((0.5, 0.05), (0.38, 0.18), (0.62, 0.18)),
                ((0.5, 0.95), (0.38, 0.82), (0.62, 0.82)),
                ((0.05, 0.5), (0.18, 0.38), (0.18, 0.62)),
                ((0.95, 0.5), (0.82, 0.38), (0.82, 0.62)),
            ] {
                p.add(Shape::line(vec![at(b1.0, b1.1), at(a.0, a.1), at(b2.0, b2.1)], s));
            }
        }
        Tool::RectSel => {
            let pts = vec![at(0.08, 0.15), at(0.92, 0.15), at(0.92, 0.85), at(0.08, 0.85), at(0.08, 0.15)];
            p.extend(Shape::dashed_line(&pts, s, 3.0, 2.5));
        }
        Tool::EllipseSel => {
            let pts: Vec<Pos2> = (0..=32)
                .map(|i| {
                    let t = i as f32 / 32.0 * std::f32::consts::TAU;
                    at(0.5 + 0.45 * t.cos(), 0.5 + 0.36 * t.sin())
                })
                .collect();
            p.extend(Shape::dashed_line(&pts, s, 3.0, 2.5));
        }
        Tool::Clone => {
            // A rubber stamp: knob, neck, block, and the print below.
            p.circle_stroke(at(0.5, 0.16), r.width() * 0.12, s);
            p.add(Shape::line(vec![at(0.42, 0.27), at(0.42, 0.48), at(0.14, 0.52), at(0.14, 0.7), at(0.86, 0.7), at(0.86, 0.52), at(0.58, 0.48), at(0.58, 0.27)], s));
            p.line_segment([at(0.14, 0.9), at(0.86, 0.9)], s);
        }
        Tool::Heal => {
            // A plaster: a slanted band with a pad and a cross on it.
            let band = vec![at(0.06, 0.66), at(0.66, 0.06), at(0.94, 0.34), at(0.34, 0.94)];
            p.add(Shape::closed_line(band, s));
            p.add(Shape::closed_line(vec![at(0.36, 0.36), at(0.5, 0.22), at(0.78, 0.5), at(0.64, 0.64)], s));
            p.line_segment([at(0.5, 0.36), at(0.64, 0.5)], s);
        }
        Tool::Tone => {
            // Dodge and burn: a disc, one half filled.
            p.circle_stroke(at(0.5, 0.5), r.width() * 0.38, s);
            let half: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let t = (i as f32 / 16.0 - 0.5) * std::f32::consts::PI;
                    at(0.5 + 0.38 * t.cos(), 0.5 + 0.38 * t.sin())
                })
                .collect();
            p.add(Shape::convex_polygon(half, col, Stroke::NONE));
        }
        Tool::LassoFill => {
            // A lasso loop, filled.
            let pts: Vec<Pos2> = (0..28)
                .map(|i| {
                    let t = i as f32 / 28.0 * std::f32::consts::TAU;
                    at(0.52 + 0.4 * t.cos(), 0.4 + 0.28 * t.sin() + 0.04 * (3.0 * t).sin())
                })
                .collect();
            p.add(Shape::convex_polygon(pts.clone(), col.gamma_multiply(0.45), Stroke::NONE));
            p.add(Shape::closed_line(pts, s));
            p.add(Shape::line(vec![at(0.2, 0.6), at(0.18, 0.8), at(0.3, 0.95)], s));
        }
        Tool::Lasso => {
            let pts: Vec<Pos2> = (0..=28)
                .map(|i| {
                    let t = i as f32 / 28.0 * std::f32::consts::TAU;
                    at(0.52 + 0.4 * t.cos(), 0.4 + 0.28 * t.sin() + 0.04 * (3.0 * t).sin())
                })
                .collect();
            p.add(Shape::line(pts, s));
            p.add(Shape::line(vec![at(0.2, 0.6), at(0.18, 0.8), at(0.3, 0.95)], s));
        }
        Tool::PolyLasso => {
            let pts = vec![at(0.12, 0.4), at(0.42, 0.1), at(0.9, 0.24), at(0.8, 0.66), at(0.34, 0.7)];
            p.add(Shape::closed_line(pts, s));
            p.add(Shape::line(vec![at(0.34, 0.7), at(0.26, 0.95)], s));
        }
        Tool::MagLasso => {
            // A horseshoe magnet on a dotted outline.
            let arc: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let t = i as f32 / 16.0 * std::f32::consts::PI;
                    at(0.5 + 0.3 * t.cos(), 0.5 + 0.3 * t.sin())
                })
                .collect();
            p.add(Shape::line(arc, Stroke::new(s.width * 2.2, col)));
            for x in [0.2, 0.8] {
                p.line_segment([at(x, 0.5), at(x, 0.3)], Stroke::new(s.width * 2.2, col));
                p.line_segment([at(x, 0.2), at(x, 0.1)], Stroke::new(s.width * 2.2, col));
            }
            p.extend(Shape::dashed_line(&[at(0.06, 0.94), at(0.94, 0.94)], s, 2.5, 2.5));
        }
        Tool::Crop => {
            // Two corners that overlap.
            let s = Stroke::new(s.width * 1.4, col);
            p.add(Shape::line(vec![at(0.24, 0.04), at(0.24, 0.76), at(0.96, 0.76)], s));
            p.add(Shape::line(vec![at(0.04, 0.24), at(0.76, 0.24), at(0.76, 0.96)], s));
        }
        Tool::SelBrush => {
            // A brush with a dotted ring around its tip.
            p.line_segment([at(0.94, 0.06), at(0.56, 0.44)], Stroke::new(s.width * 2.0, col));
            let ring: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let t = i as f32 / 24.0 * std::f32::consts::TAU;
                    at(0.38 + 0.31 * t.cos(), 0.62 + 0.31 * t.sin())
                })
                .collect();
            p.extend(Shape::dashed_line(&ring, s, 3.0, 2.5));
        }
        Tool::Hand => {
            let palm = Rect::from_min_max(at(0.2, 0.45), at(0.8, 0.95));
            p.rect_stroke(palm, CornerRadius::same(4), s, StrokeKind::Middle);
            for (i, h) in [0.2, 0.08, 0.12, 0.25].iter().enumerate() {
                let x = 0.27 + i as f32 * 0.155;
                p.line_segment([at(x, 0.48), at(x, *h)], s);
            }
            p.line_segment([at(0.2, 0.62), at(0.04, 0.42)], s);
        }
        Tool::Zoom | Tool::Rotate => {
            p.circle_stroke(at(0.42, 0.42), r.width() * 0.32, s);
            p.line_segment([at(0.66, 0.66), at(0.94, 0.94)], s);
            p.line_segment([at(0.28, 0.42), at(0.56, 0.42)], s);
            p.line_segment([at(0.42, 0.28), at(0.42, 0.56)], s);
        }
    }
}

/// A flat square button with an icon: no frame until hovered, accent tint when `on`.
pub fn icon_button(ui: &mut Ui, ic: Icon, size: f32, on: bool, tip: &str) -> Response {
    draw_button(ui, size, on, |p, r, col| {
        // Sun and moon carry fine detail: drawn at 16 instead of 12 they stay readable.
        let r = if matches!(ic, Icon::Sun | Icon::Moon) { Rect::from_center_size(r.center(), vec2(1.0, 1.0) * (size * 0.67).round()) } else { r };
        icon(p, r, ic, col)
    })
    .tip(tip)
}

/// The same button with a picture of its own, drawn into the square it is given.
pub fn draw_button(ui: &mut Ui, size: f32, on: bool, draw: impl FnOnce(&egui::Painter, Rect, Color32)) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let t = th();
    let p = ui.painter();
    let bg = if on {
        t.select
    } else if resp.is_pointer_button_down_on() {
        t.pressed
    } else if resp.hovered() {
        t.hover
    } else {
        Color32::TRANSPARENT
    };
    p.rect_filled(r, CornerRadius::same(RADIUS), bg);
    let col = if on || resp.hovered() { t.text } else { t.text_dim };
    focus_ring(ui, &resp);
    let k = (size * 0.5).clamp(12.0, 18.0);
    draw(p, Rect::from_center_size(r.center(), vec2(k, k)), col);
    resp
}

/// A tool window tab: plain text, the open one in full colour with an accent line under it.
pub fn tab(ui: &mut Ui, label: &str, on: bool) -> Response {
    let t = th();
    let font = FontId::proportional(SMALL);
    let g = ui.painter().layout_no_wrap(label.to_string(), font, t.text);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 2.0 * PAD, 28.0), Sense::click_and_drag());
    let p = ui.painter();
    if resp.hovered() && !on {
        p.rect_filled(r, CornerRadius::ZERO, t.hover.gamma_multiply(0.6));
    }
    let col = if on || resp.hovered() { t.text } else { t.text_dim };
    p.text(r.center(), egui::Align2::CENTER_CENTER, label, FontId::proportional(SMALL), col);
    if on {
        p.hline(r.x_range().shrink(4.0), r.bottom() - 1.0, Stroke::new(2.0, t.accent));
    }
    focus_ring(ui, &resp);
    resp
}

/// Keyboard focus on a self-drawn control: a 1 px accent outline, as in Visual Studio.
/// A thin rim round a colour button, so black on the dark theme and white on the light
/// one still show where the button is. Returns the response for chaining.
pub fn swatch_rim(resp: Response) -> Response {
    resp.ctx.layer_painter(resp.layer_id).rect_stroke(resp.rect, CornerRadius::same(2), Stroke::new(1.0, th().line), StrokeKind::Inside);
    resp
}

pub fn focus_ring(ui: &Ui, resp: &Response) {
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect.shrink(1.0), CornerRadius::same(RADIUS), Stroke::new(1.0, th().accent), egui::StrokeKind::Inside);
    }
}

/// The area around the canvas as the view shader wants it (0..1, same space as egui).
pub fn editor_rgba() -> [f32; 4] {
    let c = th().editor;
    [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
}

/// Tooltips in the style of Visual Studio: the name, and the keys after it in a dimmer
/// colour. Text uses three spaces between name and keys ("Save   Ctrl+S"); several
/// lines each get their own keys.
pub trait Tip {
    fn tip(self, text: impl AsRef<str>) -> Self;
}

impl Tip for Response {
    fn tip(self, text: impl AsRef<str>) -> Self {
        let text = text.as_ref().to_owned();
        if text.is_empty() {
            return self;
        }
        self.on_hover_ui(move |ui| tip_body(ui, &text))
    }
}

pub fn tip_body(ui: &mut Ui, text: &str) {
    let t = th();
    ui.spacing_mut().item_spacing.y = 2.0;
    for line in text.lines() {
        match line.split_once("   ") {
            Some((name, keys)) => {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(name.trim()).color(t.text));
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(keys.trim()).color(t.text_dim).size(SMALL));
                });
            }
            None => {
                ui.label(egui::RichText::new(line).color(t.text));
            }
        }
    }
}

/// The frame every dialog uses: tool window colour, a 1 px line, small corners.
pub fn dialog_frame() -> egui::Frame {
    let t = th();
    egui::Frame::new()
        .fill(t.panel)
        .stroke(Stroke::new(1.0, t.line))
        .corner_radius(CornerRadius::same(6))
        .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if t.light { 50 } else { 120 }) })
}

/// Title row of a dialog: the title at the left, a close button at the right when
/// `closable`. Returns true when the close button was clicked.
pub fn dialog_header(ui: &mut Ui, title: &str, closable: bool) -> bool {
    let t = th();
    let mut close = false;
    egui::Frame::new().inner_margin(egui::Margin { left: 16, right: 6, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(26.0);
            ui.label(egui::RichText::new(title).size(14.0).color(t.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if closable && icon_button(ui, Icon::Close, 26.0, false, "Close   Esc").clicked() {
                    close = true;
                }
            });
        });
    });
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, t.line));
    ui.add_space(1.0);
    close
}

/// The filled accent button of a dialog (the one Enter presses).
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let t = th();
    ui.add(egui::Button::new(egui::RichText::new(text).color(t.on_accent)).fill(t.accent).stroke(Stroke::NONE).min_size(vec2(80.0, 24.0)))
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(vec2(80.0, 24.0)))
}

/// What the footer of a dialog was asked to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn {
    None,
    Primary,
    /// One of the extra buttons, by index.
    Extra(usize),
    Cancel,
}

/// Buttons at the bottom right, Windows order: extras, the accent button, Cancel. Enter
/// presses the accent button and Esc cancels, as long as no text field has the keys.
pub fn footer(ui: &mut Ui, primary: &str, cancel: Option<&str>, extras: &[&str]) -> Btn {
    ui.add_space(12.0);
    let mut out = Btn::None;
    // One row of buttons: right to left with centred items would take all the height left.
    let row = vec2(ui.available_width(), ui.spacing().interact_size.y.max(28.0));
    ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = PAD;
        if let Some(c) = cancel {
            if button(ui, c).clicked() {
                out = Btn::Cancel;
            }
        }
        if !primary.is_empty() && primary_button(ui, primary).clicked() {
            out = Btn::Primary;
        }
        for (i, e) in extras.iter().enumerate().rev() {
            if button(ui, e).clicked() {
                out = Btn::Extra(i);
            }
        }
    });
    if out == Btn::None && ui.memory(|m| m.focused().is_none()) {
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if enter && !primary.is_empty() {
            out = Btn::Primary;
        } else if esc && cancel.is_some() {
            out = Btn::Cancel;
        }
    }
    out
}

/// A dimmer line of help under a field.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(th().text_dim).size(SMALL));
}
