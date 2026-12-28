//! Pen, mouse and window events.

use std::time::{Duration, Instant};

use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key, NamedKey};

use crate::brush::{Brush, Sample};
use crate::canvas::{StrokeStyle, XMode};
use crate::pen::{self, PenPhase};
use crate::raster::{self, SelMode};
use super::{Action, App, BarrelAction, Dialog, Drag, Grab, GROUP_NO_PIXELS, MAX_ZOOM, MIN_ZOOM, Pointer, rot_label, RULER, ShapeKind, Src, Tool, wrap_pi, zoom_label};

const MASK_NO_TOOL: &str = "Paint the mask with a brush or the eraser (black hides, white shows)";

const CLONE_NO_SOURCE: &str = "Alt+click where to copy from first";

impl App {
    fn effective_tool(&self, p: &Pointer) -> Tool {
        match p.src {
            Src::Mouse(MouseButton::Middle) => return Tool::Hand,
            Src::Mouse(MouseButton::Right) => return Tool::Picker,
            _ => {}
        }
        if p.barrel {
            return match self.barrel {
                BarrelAction::Pan => Tool::Hand,
                BarrelAction::Picker => Tool::Picker,
                BarrelAction::Eraser => Tool::Eraser,
                BarrelAction::Rotate | BarrelAction::Palette => Tool::Rotate,
            };
        }
        if self.space {
            return if self.mods.control_key() {
                Tool::Zoom
            } else if self.mods.shift_key() {
                Tool::Rotate
            } else {
                Tool::Hand
            };
        }
        if self.rkey {
            return Tool::Rotate;
        }
        if self.mods.alt_key() && matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::Gradient) {
            return Tool::Picker;
        }
        if p.eraser && self.tool == Tool::Brush {
            return Tool::Eraser;
        }
        self.tool
    }

    fn sample(&self, p: &Pointer) -> Sample {
        let d = self.view.screen_to_doc(p.pos, self.doc_size());
        let pressure = match p.src {
            Src::Pen => self.curve.eval(p.pressure),
            Src::Mouse(_) => 1.0,
        };
        // Tilt follows the view so a tilted pen shades the same way on a rotated canvas.
        let (s, c) = (-self.view.rot).sin_cos();
        let mut t = [p.tilt[0] * c - p.tilt[1] * s, p.tilt[0] * s + p.tilt[1] * c];
        if self.view.flip {
            t[0] = -t[0];
        }
        let (twist, time) = self.pace.now(matches!(p.src, Src::Pen));
        let twist = (twist - self.view.rot.to_degrees()) * if self.view.flip { -1.0 } else { 1.0 };
        Sample { x: d[0], y: d[1], pressure, tilt: t, twist, time }
    }

    /// No drag is going on (pointer up, nothing being dragged on the canvas).
    /// Space or R is held: a press moves the view.
    pub(crate) fn view_keys_down(&self) -> bool {
        self.space || self.rkey
    }

    pub(crate) fn pointer_idle(&self) -> bool {
        matches!(self.drag, Drag::None)
    }

    pub(crate) fn pointer_down(&mut self, p: Pointer) {
        self.alt_tap = false;
        self.play_yields_to_press(&p);
        let ppp = self.ppp();
        self.split_follow(egui::pos2(p.pos[0] / ppp, p.pos[1] / ppp));
        self.last_busy = Instant::now();
        // The colour range window samples where the picture is pressed.
        if matches!(self.dialog, Dialog::ColourRange(_)) {
            if matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space {
                self.colour_range_click(self.view.screen_to_doc(p.pos, self.doc_size()));
            }
            return;
        }
        // A filter window with a centre takes it from the picture.
        if matches!(self.dialog, Dialog::Filter { .. }) && matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space {
            let d = self.view.screen_to_doc(p.pos, self.doc_size());
            if self.fx_press(d) {
                return;
            }
        }
        // In the refine window the pen marks hair.
        if matches!(self.dialog, Dialog::Refine(_)) {
            if matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space {
                self.drag_src = Some(p.src);
                self.refine_pen(Some(self.view.screen_to_doc(p.pos, self.doc_size())), true);
            }
            return;
        }
        // The fill window moves the place to copy from.
        if matches!(self.dialog, Dialog::ContentFill(_)) {
            let plain = matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space;
            self.content_fill_press(plain.then(|| self.view.screen_to_doc(p.pos, self.doc_size())));
            return;
        }
        // The liquify window takes plain presses on the canvas.
        if self.liquify.is_some() {
            if matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left)) && !p.barrel && !self.space {
                let d = self.view.screen_to_doc(p.pos, self.doc_size());
                if let Some(l) = self.liquify.as_mut() {
                    l.last = Some(d);
                    l.at = Instant::now();
                }
                self.drag_src = Some(p.src);
                // A held mode starts working at once.
                if self.liquify.as_ref().is_some_and(|l| l.mode.while_held()) {
                    if let Some(l) = self.liquify.as_mut() {
                        l.at -= Duration::from_millis(16);
                    }
                    self.liquify_to(d);
                }
                self.window.request_redraw();
            }
            return;
        }
        let filter_preview = self.canvas.preview.is_some() && self.canvas.xform.is_none();
        if !matches!(self.drag, Drag::None) || filter_preview || !matches!(self.dialog, Dialog::None) || self.home {
            return;
        }
        // A press anywhere outside the pop-up palette closes it and does nothing else.
        if self.palette.is_some() {
            self.palette = None;
            self.window.request_redraw();
            return;
        }
        let ppp = self.ppp();
        // Alt + right button: size to the sides, hardness up and down.
        if p.src == Src::Mouse(MouseButton::Right) && self.mods.alt_key() && self.canvas.xform.is_none() && matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Heal | Tool::Tone) {
            let b = self.current_brush();
            self.drag = Drag::Size { size0: b.size, hard0: Some(b.hardness), at: p.pos };
            self.drag_src = Some(p.src);
            self.window.request_redraw();
            return;
        }
        let wants_palette = p.src == Src::Mouse(MouseButton::Right) || (p.barrel && self.barrel == BarrelAction::Palette);
        if wants_palette {
            self.palette = Some(egui::pos2(p.pos[0] / ppp, p.pos[1] / ppp));
            self.palette_fresh = true;
            self.window.request_redraw();
            return;
        }
        self.finish_view_anim();
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(p.pos, doc);
        self.drag_src = Some(p.src);
        let tool = self.effective_tool(&p);
        let left = !p.barrel && matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left));
        if self.sym_pick && left {
            self.sym_pick = false;
            self.canvas.aids.sym_center = Some(d);
            self.canvas.touch();
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.poly.is_some() && !matches!(tool, Tool::Lasso | Tool::PolyLasso) {
            self.poly = None;
        }
        // While something is transformed, every press works its box.
        let free = left && self.canvas.xform.is_none();
        if free && self.mag_press(tool, d) {
            self.window.request_redraw();
            return;
        }
        if free && (tool == Tool::PolyLasso || (tool == Tool::Lasso && self.poly.is_some())) {
            let mode = self.sel_mode_now();
            self.poly_click(d, mode);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.canvas.qm_on && !self.quick_mask_allows(tool) {
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        let plain = !p.barrel && !self.space && !self.rkey && matches!(p.src, Src::Pen | Src::Mouse(MouseButton::Left));
        if plain && matches!(self.tool, Tool::Brush | Tool::Eraser) && self.mods.control_key() && self.mods.alt_key() {
            self.drag = Drag::Size { size0: self.current_brush().size, hard0: None, at: p.pos };
            self.window.request_redraw();
            return;
        }
        if plain && self.canvas.xform.is_none() {
            // Rulers: a press there pulls out a new guide.
            if self.show_rulers {
                let r = self.canvas_rect.get();
                let (x, y) = (p.pos[0] / ppp, p.pos[1] / ppp);
                let (in_top, in_left) = (y < r.min.y + RULER, x < r.min.x + RULER);
                if in_top || in_left {
                    if in_top != in_left {
                        self.canvas.aids.guides.push((in_left, if in_left { d[0].round() } else { d[1].round() }));
                        self.show_guides = true;
                        self.drag = Drag::Guide { k: self.canvas.aids.guides.len() - 1, from: None };
                    } else {
                        self.drag_src = None;
                    }
                    self.window.request_redraw();
                    return;
                }
            }
            if let Some(k) = self.vp_hit(p.pos) {
                self.drag = Drag::Vp { k, from: self.canvas.aids.vps[k] };
                self.window.request_redraw();
                return;
            }
            if let Some((k, h)) = self.assist_hit(p.pos) {
                self.drag = Drag::Assist { k, h, before: self.canvas.assists.clone() };
                self.window.request_redraw();
                return;
            }
            if tool == Tool::Move {
                if let Some(k) = self.guide_hit(p.pos) {
                    self.drag = Drag::Guide { k, from: Some(self.canvas.aids.guides[k].1) };
                    self.window.request_redraw();
                    return;
                }
            }
        }
        // Snap the starting point of selections and shapes.
        let d = if matches!(tool, Tool::RectSel | Tool::EllipseSel | Tool::Shape | Tool::Path | Tool::Gradient) { self.snap_point(d) } else { d };
        // While transforming, every editing tool works the box; view tools stay view tools.
        if self.canvas.xform.is_some() && !matches!(tool, Tool::Hand | Tool::Zoom | Tool::Rotate) {
            let grab = self.xform_hit(p.pos);
            let Some(grab) = self.bend_press(d, grab) else {
                self.window.request_redraw();
                return;
            };
            if let Some(x) = &self.canvas.xform {
                let pts0 = x.points().to_vec();
                self.drag = Drag::Xform { grab, start: d, center0: x.center, sx0: x.sx, sy0: x.sy, rot0: x.rot, pts0 };
                self.window.request_redraw();
                return;
            }
        }
        // Painting tools need a layer with pixels, not a group.
        // Alt+click with the clone stamp or healing brush sets where it copies from.
        if matches!(tool, Tool::Clone | Tool::Heal) && left && self.mods.alt_key() {
            self.clone_src = Some(d);
            self.clone_off = None;
            self.drag_src = None;
            self.say("Source set. Paint to copy from there");
            self.window.request_redraw();
            return;
        }
        if tool == Tool::Text {
            let raw = self.view.screen_to_doc(p.pos, doc);
            let at = self.snap_point(raw);
            self.text_press(raw, at);
            self.window.request_redraw();
            return;
        }
        if tool == Tool::Panel {
            let raw = self.view.screen_to_doc(p.pos, doc);
            let at = self.snap_point(raw);
            self.comic_press(raw, at);
            self.window.request_redraw();
            return;
        }
        // Shapes on layers of their own do not care what the active layer is.
        if tool == Tool::Path || (tool == Tool::Shape && self.vector.shapes) {
            let why = if tool != Tool::Path {
                None
            } else if self.canvas.active_source().is_some() && self.canvas.active_moved() {
                Some(crate::posed::MOVED)
            } else {
                self.lock_refuses_tool(tool)
            };
            if let Some(why) = why {
                self.say(why);
                self.drag_src = None;
            } else if tool == Tool::Path {
                self.vec_press(self.view.screen_to_doc(p.pos, doc), d);
            } else {
                self.drag = Drag::Draw { a: d, b: d };
            }
            self.window.request_redraw();
            return;
        }
        if let Some(why) = self.lock_refuses_tool(tool) {
            self.say(why);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if !self.canvas.qm_on && self.canvas.active_is_group() && !self.canvas.painting_mask() && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone) {
            self.say(GROUP_NO_PIXELS);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        // An adjustment or fill layer is painted on through its mask, made white on first use.
        if !self.canvas.qm_on && self.canvas.active_computed() && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone) {
            let paints = match tool {
                Tool::Brush => !self.brush.smudge,
                Tool::Eraser => true,
                Tool::Shape => !self.shape_fill,
                _ => false,
            };
            if !paints {
                self.say(self.no_pixels_msg());
                self.drag_src = None;
                self.window.request_redraw();
                return;
            }
            if !self.canvas.painting_mask() {
                self.canvas.add_mask_from(&self.gpu, false);
            }
        }
        // The pen would land somewhere else on a layer its keyframes moved.
        if self.canvas.active_moved()
            && !self.canvas.qm_on
            && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone | Tool::Move)
        {
            self.say(crate::posed::MOVED);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        // Pixels drawn from a file or a shape are not painted on, only their mask.
        if self.canvas.active_source().is_some()
            && !self.canvas.qm_on
            && !self.canvas.painting_mask()
            && matches!(tool, Tool::Brush | Tool::Eraser | Tool::Fill | Tool::LassoFill | Tool::Shape | Tool::Gradient | Tool::Clone | Tool::Heal | Tool::Tone)
        {
            self.say(crate::source::LOCKED);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.canvas.painting_mask() && (matches!(tool, Tool::Fill | Tool::LassoFill | Tool::Gradient) || (tool == Tool::Shape && self.shape_fill)) {
            self.say(MASK_NO_TOOL);
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        // These draw one shape where it is dragged; only dabs go on across the edges.
        if self.canvas.wrap && self.canvas.fold(d) != d && matches!(tool, Tool::LassoFill | Tool::Shape | Tool::Gradient) {
            self.say("In tile mode this tool works in the middle picture");
        }
        if self.sel_move_press(tool, self.view.screen_to_doc(p.pos, doc)) {
            self.window.request_redraw();
            return;
        }
        match tool {
            t @ (Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Heal | Tool::Tone) => {
                let erase = t == Tool::Eraser;
                let clone = matches!(t, Tool::Clone | Tool::Heal);
                let tone = t == Tool::Tone;
                let b = if erase { self.eraser.clone() } else if clone || tone { Brush { smudge: false, ..self.brush.clone() } } else { self.brush.clone() };
                let smudge = !erase && (b.smudge || clone);
                if (smudge || tone) && (self.canvas.painting_mask() || self.canvas.qm_on) {
                    self.say(MASK_NO_TOOL);
                    self.drag_src = None;
                    return;
                }
                let source = if clone {
                    let Some(src) = self.clone_src else {
                        self.say(CLONE_NO_SOURCE);
                        self.drag_src = None;
                        return;
                    };
                    let off = *self.clone_off.get_or_insert([d[0] - src[0], d[1] - src[1]]);
                    Some(crate::clone::Source { offset: off, heal: t == Tool::Heal })
                } else {
                    None
                };
                let ok = if tone {
                    let style = self.brush_style(&b, false);
                    let t = if self.mods.alt_key() { self.tone.swapped() } else { self.tone };
                    self.canvas.begin_tone(&self.gpu, style, t)
                } else if smudge {
                    self.canvas.begin_smudge(&self.gpu, b.opacity, [self.color[0], self.color[1], self.color[2], if clone { 0.0 } else { b.paint_load }], source)
                } else {
                    let style = self.brush_style(&b, erase);
                    self.canvas.begin_stroke(&self.gpu, style)
                };
                if !ok {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                // Mirrored dabs would smear against each other, so smudge ignores symmetry.
                let c = self.sym_c();
                self.engine.mirror_x = self.sym_x.then_some(c[0]).filter(|_| !smudge);
                self.engine.mirror_y = self.sym_y.then_some(c[1]).filter(|_| !smudge);
                self.engine.pixel = self.pixel_line().filter(|_| !smudge && !tone);
                self.canvas.radial = self.radial_now().filter(|_| !smudge);
                let mut s = self.sample(&p);
                if let Some(q) = self.assist_begin([s.x, s.y]).filter(|_| !smudge) {
                    (s.x, s.y) = (q[0], q[1]);
                } else {
                    self.assist_lock = None;
                }
                self.stamps.clear();
                // A Shift line goes straight to the pen; the string applies from there on.
                self.engine.string = 0.0;
                self.engine_setup(self.average);
                match self.last_end.filter(|_| self.mods.shift_key()) {
                    Some(last) => {
                        let straight = Brush { smoothing: 0.0, ..b.clone() };
                        self.engine.begin(last, &straight, &mut self.stamps);
                        self.engine.add(s, &straight, &mut self.stamps);
                    }
                    None => self.engine.begin(s, &b, &mut self.stamps),
                }
                self.engine.string = self.string_doc_len();
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.add_second(self.engine.second_dabs());
                self.last_end = Some(s);
                self.persp_dir = None;
                self.persp_start = (self.canvas.aids.persp > 0 && self.persp_snap && !smudge && self.assist_lock.is_none()).then_some([s.x, s.y]);
                self.quick_begin(&p, s, erase);
                self.drag = Drag::Stroke { erase };
            }
            // Went to their own tools above.
            Tool::Path | Tool::Text | Tool::Panel => {}
            Tool::Fill => {
                self.drag_src = None;
                self.flood_fill(d);
            }
            Tool::Wand => {
                self.drag_src = None;
                self.magic_wand(d);
            }
            Tool::SelBrush => self.sel_brush_press(d),
            // Took its press above.
            Tool::MagLasso => {}
            Tool::Crop => self.crop_press(self.view.screen_to_doc(p.pos, doc)),
            Tool::Shape => {
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                if !self.shape_fill && self.brush.smudge {
                    self.say("Pick a painting brush to draw shapes with");
                    self.drag_src = None;
                    return;
                }
                self.drag = Drag::Draw { a: d, b: d };
            }
            Tool::Gradient => {
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                self.drag = Drag::Gradient { a: d };
            }
            Tool::Picker => {
                self.pick(d);
                self.drag = Drag::Pick;
            }
            Tool::Move => {
                let pick = self.ui.layers.picks(self.mods.control_key());
                if pick != 0 && !self.canvas.pick_at(&mut self.gpu, d[0].floor() as i32, d[1].floor() as i32, pick == 2) {
                    self.say("No layer has paint there");
                    self.drag_src = None;
                    return;
                }
                if !self.canvas.moves() {
                    let locked = self.canvas.locked(self.canvas.active, crate::canvas::lock::POSITION);
                    self.say(if locked { crate::canvas::LOCKED_PLACE } else { self.no_pixels_msg() });
                    self.drag_src = None;
                } else if let Some(l) = self.canvas.active_layer() {
                    self.drag = Drag::Move { start: d, id: l.id };
                    self.canvas.move_offset = Some((l.id, [0, 0]));
                }
            }
            Tool::RectSel | Tool::EllipseSel => {
                let mode = self.sel_mode_now();
                self.drag = Drag::Shape { a: d, b: d, ellipse: self.tool == Tool::EllipseSel, mode };
            }
            Tool::Lasso | Tool::PolyLasso => {
                let mode = self.sel_mode_now();
                self.poly_alt0 = self.mods.alt_key();
                self.drag = Drag::Lasso { pts: vec![d], mode };
            }
            Tool::LassoFill => {
                if self.canvas.active_hidden() {
                    self.say("The active layer is hidden");
                    self.drag_src = None;
                    return;
                }
                self.drag = Drag::LassoFill { pts: vec![d] };
            }
            Tool::Hand => self.drag = Drag::Pan { start: p.pos, pan0: self.view.pan },
            Tool::Zoom => self.drag = Drag::Zoom { start: p.pos, zoom0: self.view.zoom, anchor_doc: d, anchor: p.pos },
            Tool::Rotate => {
                let c = self.area_center();
                let angle0 = (p.pos[1] - c[1]).atan2(p.pos[0] - c[0]);
                let anchor = self.view.screen_to_doc(c, doc);
                self.drag = Drag::Rotate { angle0, rot0: self.view.rot, center: c, anchor };
            }
        }
        self.window.request_redraw();
    }

    pub(crate) fn pointer_move(&mut self, p: Pointer) {
        let doc = self.doc_size();
        if self.liquify.as_ref().is_some_and(|l| l.last.is_some()) {
            let d = self.view.screen_to_doc(p.pos, doc);
            self.liquify_to(d);
            self.window.request_redraw();
            return;
        }
        if self.content_fill_drag(self.view.screen_to_doc(p.pos, doc)) || self.refine_pen(Some(self.view.screen_to_doc(p.pos, doc)), false) {
            return;
        }
        // Snapped position for the drags that use it (selections, shapes, guides).
        let snapped = if matches!(self.drag, Drag::Shape { .. } | Drag::Draw { .. }) { self.snap_point(self.view.screen_to_doc(p.pos, doc)) } else { [0.0; 2] };
        match &mut self.drag {
            Drag::None => {}
            Drag::Stroke { erase } => {
                let erase = *erase;
                let mut s = self.sample(&p);
                if self.quick_move(&p, s) {
                    self.window.request_redraw();
                    return;
                }
                if let Some(q) = self.assist_snap([s.x, s.y]) {
                    (s.x, s.y) = (q[0], q[1]);
                }
                if let Some(o) = self.persp_start {
                    // Perspective: once the pen has moved a little, the stroke keeps to the
                    // guide line closest to its direction.
                    if self.persp_dir.is_none() {
                        let v = [s.x - o[0], s.y - o[1]];
                        let len = v[0].hypot(v[1]);
                        // Wait for 24 screen pixels so a shaky start does not pick the wrong line.
                        if len * self.view.zoom < 24.0 * self.ppp() {
                            self.window.request_redraw();
                            return;
                        }
                        self.persp_dir = Some(self.persp_direction(o, [v[0] / len, v[1] / len]));
                    }
                    if let Some(dir) = self.persp_dir {
                        let t = (s.x - o[0]) * dir[0] + (s.y - o[1]) * dir[1];
                        s.x = o[0] + dir[0] * t;
                        s.y = o[1] + dir[1] * t;
                    }
                }
                self.stamps.clear();
                let b = if erase { &self.eraser } else { &self.brush };
                self.engine.add(s, b, &mut self.stamps);
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.add_second(self.engine.second_dabs());
                self.last_end = Some(s);
            }
            Drag::Xform { grab, start, center0, sx0, sy0, rot0, pts0 } => {
                let (grab, start, center0, sx0, sy0, rot0, pts0) = (*grab, *start, *center0, *sx0, *sy0, *rot0, pts0.clone());
                let d = self.view.screen_to_doc(p.pos, doc);
                let (shift, alt) = (self.mods.shift_key(), self.mods.alt_key());
                if let Some(x) = self.canvas.xform.as_mut() {
                    let [w, h] = x.size();
                    let dv = [d[0] - start[0], d[1] - start[1]];
                    match grab {
                        _ if x.bend.is_some() => App::bend_drag(x, grab, &pts0, d, dv),
                        Grab::Pivot => x.set_pivot(d),
                        Grab::Move if x.mode != XMode::Free => {
                            for (k, q) in x.points_mut().iter_mut().enumerate() {
                                *q = [pts0[k][0] + dv[0], pts0[k][1] + dv[1]];
                            }
                        }
                        Grab::Point(k) => {
                            if let Some(q) = x.points_mut().get_mut(k) {
                                *q = [pts0[k][0] + dv[0], pts0[k][1] + dv[1]];
                            }
                        }
                        Grab::Move => x.center = [center0[0] + d[0] - start[0], center0[1] + d[1] - start[1]],
                        Grab::Rotate => {
                            let c = x.pivot_now();
                            let a0 = (start[1] - c[1]).atan2(start[0] - c[0]);
                            let a = (d[1] - c[1]).atan2(d[0] - c[0]);
                            let mut r = rot0 + wrap_pi(a - a0);
                            if shift {
                                let q = 15f32.to_radians();
                                r = (r / q).round() * q;
                            }
                            x.around_pivot(|x| x.rot = wrap_pi(r));
                        }
                        // Around the reference point: how far the handle is from it now.
                        Grab::Corner(_) | Grab::Edge(_) if alt => {
                            let [gx, gy] = grab.signs();
                            let c = x.pivot_now();
                            let turn = |v: [f32; 2]| [v[0] * rot0.cos() + v[1] * rot0.sin(), -v[0] * rot0.sin() + v[1] * rot0.cos()];
                            let (from, to) = (turn([start[0] - c[0], start[1] - c[1]]), turn([d[0] - c[0], d[1] - c[1]]));
                            let min = 1.0 / w.max(h);
                            let ratio = |k: usize| if from[k].abs() < 1.0 { 1.0 } else { to[k] / from[k] };
                            let mut k = [if gx != 0.0 { ratio(0) } else { 1.0 }, if gy != 0.0 { ratio(1) } else { 1.0 }];
                            if matches!(grab, Grab::Corner(_)) && !shift {
                                k = [(from[0] * to[0] + from[1] * to[1]) / (from[0] * from[0] + from[1] * from[1]).max(1e-6); 2];
                            }
                            let keep = |n: f32, old: f32| if n.abs() < min { min.copysign(old) } else { n };
                            x.around_pivot(|x| (x.sx, x.sy) = (keep(sx0 * k[0], sx0), keep(sy0 * k[1], sy0)));
                        }
                        Grab::Corner(_) | Grab::Edge(_) => {
                            let [gx, gy] = grab.signs();
                            let (s, c) = rot0.sin_cos();
                            let rotate = |v: [f32; 2]| [v[0] * c - v[1] * s, v[0] * s + v[1] * c];
                            // The opposite corner or edge stays put.
                            let o = rotate([-gx * w * sx0 * 0.5, -gy * h * sy0 * 0.5]);
                            let opp = [center0[0] + o[0], center0[1] + o[1]];
                            let dv = [d[0] - opp[0], d[1] - opp[1]];
                            let v = [dv[0] * c + dv[1] * s, -dv[0] * s + dv[1] * c];
                            let min = 1.0 / w.max(h);
                            let keep = |n: f32, old: f32| if n.abs() < min { min.copysign(old) } else { n };
                            let (mut sx, mut sy) = (sx0, sy0);
                            if matches!(grab, Grab::Corner(_)) && !shift {
                                let diag = [gx * w * sx0, gy * h * sy0];
                                let k = (v[0] * diag[0] + v[1] * diag[1]) / (diag[0] * diag[0] + diag[1] * diag[1]).max(1e-6);
                                sx = keep(sx0 * k, sx0);
                                sy = keep(sy0 * k, sy0);
                            } else {
                                if gx != 0.0 {
                                    sx = keep(v[0] / (gx * w), sx0);
                                }
                                if gy != 0.0 {
                                    sy = keep(v[1] / (gy * h), sy0);
                                }
                            }
                            let m = rotate([gx * w * sx * 0.5, gy * h * sy * 0.5]);
                            x.center = [opp[0] + m[0], opp[1] + m[1]];
                            x.sx = sx;
                            x.sy = sy;
                        }
                    }
                    let label = match grab {
                        Grab::Move | Grab::Point(_) | Grab::Pivot => None,
                        Grab::Rotate => Some(format!("{:.1}°", x.rot.to_degrees())),
                        _ => Some(format!("{:.0}% × {:.0}%", x.sx * 100.0, x.sy * 100.0)),
                    };
                    self.canvas.update_transform();
                    if let Some(l) = label {
                        self.show_osd(l);
                    }
                }
            }
            Drag::Pan { start, pan0 } => {
                self.view.pan = [pan0[0] + p.pos[0] - start[0], pan0[1] + p.pos[1] - start[1]];
            }
            Drag::Size { size0, hard0, at } => {
                let s = (*size0 * ((p.pos[0] - at[0]) * 0.006).exp()).clamp(1.0, 2000.0);
                let h = hard0.map(|h| (h + (p.pos[1] - at[1]) * 0.004).clamp(0.0, 1.0));
                let b = self.current_brush_mut();
                b.size = s;
                if let Some(h) = h {
                    b.hardness = h;
                }
                self.show_osd(match h {
                    Some(h) => format!("Size {s:.0} px, hardness {:.0}%", h * 100.0),
                    None => format!("Size {s:.0} px"),
                });
            }
            Drag::Rotate { angle0, rot0, center, anchor } => {
                let a = (p.pos[1] - center[1]).atan2(p.pos[0] - center[0]);
                let mut r = *rot0 + a - *angle0;
                // Gentle snap to right angles.
                let q = std::f32::consts::FRAC_PI_2;
                let near = (r / q).round() * q;
                if (r - near).abs() < 0.035 {
                    r = near;
                }
                let (anchor, center) = (*anchor, *center);
                self.view.rot = r;
                self.view.pin(anchor, center, doc);
                self.show_osd(rot_label(r));
            }
            Drag::Zoom { start, zoom0, anchor_doc, anchor } => {
                // Right or up zooms in.
                let amount = (p.pos[0] - start[0]) - (p.pos[1] - start[1]);
                let z = (*zoom0 * (amount * 0.005).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
                self.view.zoom = z;
                let (ad, a) = (*anchor_doc, *anchor);
                self.view.pin(ad, a, doc);
                self.show_osd(zoom_label(z));
            }
            Drag::Pick => {
                let d = self.view.screen_to_doc(p.pos, doc);
                self.pick(d);
            }
            Drag::Move { start, id } => {
                let d = self.view.screen_to_doc(p.pos, doc);
                let off = [(d[0] - start[0]).round() as i32, (d[1] - start[1]).round() as i32];
                self.canvas.move_offset = Some((*id, off));
                self.canvas.mark_all_dirty();
            }
            // The outline follows the pen once a frame.
            Drag::Mag => {}
            Drag::Crop(b) => {
                let (b, d) = (b.clone(), self.view.screen_to_doc(p.pos, doc));
                self.crop_drag(&b, d);
            }
            Drag::SelBrush(s) => {
                let d = self.view.screen_to_doc(p.pos, doc);
                s.to(d, &self.sel_opts);
            }
            Drag::MoveSel(m) => {
                let d = self.view.screen_to_doc(p.pos, doc);
                m.by = [(d[0] - m.from[0]).round() as i32, (d[1] - m.from[1]).round() as i32];
            }
            Drag::Shape { a, b, .. } => {
                let mut d = snapped;
                if self.mods.shift_key() {
                    // Square / circle
                    let s = (d[0] - a[0]).abs().max((d[1] - a[1]).abs());
                    d = [a[0] + s * (d[0] - a[0]).signum(), a[1] + s * (d[1] - a[1]).signum()];
                }
                *b = d;
            }
            Drag::Draw { a, .. } => {
                let a = *a;
                let nb = self.shape_end(a, snapped);
                self.drag = Drag::Draw { a, b: nb };
                if !self.shape_fill && !self.vector.shapes {
                    self.preview_shape(a, nb);
                }
            }
            Drag::Vector(_) => {
                let d = self.view.screen_to_doc(p.pos, doc);
                self.vec_move(d);
            }
            Drag::Comic { .. } => {
                let d = self.view.screen_to_doc(p.pos, doc);
                self.comic_move(d);
            }
            Drag::Text(_) => {
                let d = self.view.screen_to_doc(p.pos, doc);
                self.text_move(d);
            }
            Drag::Gradient { a } => {
                let a = *a;
                let mut b = self.view.screen_to_doc(p.pos, doc);
                if self.mods.shift_key() {
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let q = 15f32.to_radians();
                    let ang = (dy.atan2(dx) / q).round() * q;
                    let len = dx.hypot(dy);
                    b = [a[0] + len * ang.cos(), a[1] + len * ang.sin()];
                }
                if (b[0] - a[0]).hypot(b[1] - a[1]) >= 1.0 {
                    let g = self.gradient(a, b);
                    self.canvas.set_gradient(&self.gpu, g);
                }
            }
            Drag::Guide { k, .. } => {
                let k = *k;
                let d = self.view.screen_to_doc(p.pos, doc);
                if let Some(g) = self.canvas.aids.guides.get_mut(k) {
                    g.1 = if g.0 { d[0].round() } else { d[1].round() };
                }
            }
            Drag::Vp { k, .. } => {
                let k = *k;
                self.canvas.aids.vps[k] = self.view.screen_to_doc(p.pos, doc);
            }
            Drag::Assist { k, h, .. } => {
                let (k, h) = (*k, *h);
                self.assist_drag(k, h, p.pos);
            }
            Drag::Lasso { pts, .. } | Drag::LassoFill { pts } => {
                let d = self.view.screen_to_doc(p.pos, doc);
                let last = *pts.last().unwrap();
                let min = 1.5 / self.view.zoom;
                if (d[0] - last[0]).abs() + (d[1] - last[1]).abs() > min {
                    pts.push(d);
                }
            }
        }
        self.window.request_redraw();
    }

    pub(crate) fn pointer_up(&mut self, p: Pointer) {
        self.last_busy = Instant::now();
        if let Some(l) = self.liquify.as_mut().filter(|l| l.last.is_some()) {
            l.last = None;
            self.drag_src = None;
            self.window.request_redraw();
            return;
        }
        if self.content_fill_press(None) {
            return;
        }
        if self.refine_pen(None, false) {
            self.drag_src = None;
            return;
        }
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.drag_src = None;
        self.persp_start = None;
        self.assist_lock = None;
        match drag {
            Drag::Assist { k, before, .. } => self.assist_drop(k, p.pos, before),
            Drag::Vp { k, from } if self.canvas.aids.vps[k] != from => self.canvas.touch(),
            Drag::Guide { k, from } => {
                // Dropped back on a ruler or outside the canvas: the guide goes away.
                let r = self.canvas_rect.get();
                let ppp = self.ppp();
                let (x, y) = (p.pos[0] / ppp, p.pos[1] / ppp);
                let off = !r.contains(egui::pos2(x, y)) || (self.show_rulers && (x < r.min.x + RULER || y < r.min.y + RULER));
                let mut at = self.canvas.aids.guides.get(k).map(|g| g.1);
                if off && at.take().is_some() {
                    self.canvas.aids.guides.remove(k);
                }
                if at != from {
                    self.canvas.touch();
                }
            }
            Drag::Stroke { erase } => {
                let shaped = self.quick_end();
                self.stamps.clear();
                let b = if erase { &self.eraser } else { &self.brush };
                if !shaped {
                    self.engine.end(b, &mut self.stamps);
                }
                let smudge = self.canvas.smudging();
                self.canvas.add_stamps(&mut self.gpu, &self.stamps);
                self.canvas.add_second(self.engine.second_dabs());
                let label = if smudge { self.canvas.smudge_label() } else if shaped { "Quick shape" } else if erase { "Erase" } else { "Brush stroke" };
                self.canvas.end_stroke(&mut self.gpu, label);
                if !erase && !smudge {
                    self.remember_color();
                }
            }
            Drag::Move { .. } => self.canvas.commit_move(&mut self.gpu),
            Drag::Draw { a, b } => {
                let tiny = (b[0] - a[0]).abs() < 1.0 && (b[1] - a[1]).abs() < 1.0;
                if self.vector.shapes {
                    if !tiny {
                        self.vec_shape(a, b);
                    }
                } else if self.shape_fill {
                    if !tiny && self.shape != ShapeKind::Line {
                        let poly = self.shape_path(a, b);
                        let mut mask = raster::polygon_mask(self.canvas.w, self.canvas.h, &poly);
                        self.pixel_mask(&mut mask);
                        let mut r = crate::canvas::IRect::EMPTY;
                        for q in &poly {
                            r.add_circle(q[0], q[1], 1.0);
                        }
                        let r = r.intersect(&self.canvas.full());
                        if !r.is_empty() {
                            let (w, rw) = (self.canvas.w as usize, r.w() as usize);
                            let mut cov = Vec::with_capacity(rw * r.h() as usize);
                            for y in r.y0 as usize..r.y1 as usize {
                                cov.extend(mask[y * w + r.x0 as usize..y * w + r.x1 as usize].iter().map(|&m| m as f32 / 255.0));
                            }
                            let style = StrokeStyle::plain(self.color, self.brush.opacity, false);
                            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Shape");
                            self.remember_color();
                        }
                    }
                } else if self.canvas.stroke_active() {
                    let label = if self.shape == ShapeKind::Line { "Line" } else { "Shape" };
                    self.canvas.end_stroke(&mut self.gpu, label);
                    self.remember_color();
                }
            }
            Drag::Gradient { .. } => {
                if self.canvas.grad.is_some() {
                    self.canvas.apply_gradient(&mut self.gpu);
                    self.remember_color();
                }
            }
            Drag::Shape { a, b, ellipse, mode } => {
                let tiny = (a[0] - b[0]).abs() < 2.0 && (a[1] - b[1]).abs() < 2.0;
                if tiny {
                    if mode == SelMode::Replace {
                        self.canvas.deselect(&self.gpu);
                    }
                } else {
                    let poly = if ellipse { raster::ellipse_poly(a, b) } else { raster::rect_poly(a, b) };
                    self.apply_selection(poly, mode);
                }
            }
            Drag::Lasso { pts, mode } if self.mods.alt_key() && !self.poly_alt0 => self.poly_from_lasso(pts, mode),
            Drag::Lasso { pts, mode } => {
                if pts.len() >= 3 {
                    self.apply_selection(pts, mode);
                } else if mode == SelMode::Replace {
                    self.canvas.deselect(&self.gpu);
                }
            }
            Drag::LassoFill { pts } => self.lasso_fill(&pts),
            Drag::MoveSel(m) => self.sel_move_drop(m),
            Drag::Crop(_) => self.crop_release(),
            Drag::Mag => self.mag_release(self.view.screen_to_doc(p.pos, self.doc_size())),
            Drag::SelBrush(s) => self.sel_brush_done(*s),
            Drag::Vector(d) => self.vec_release(*d),
            Drag::Text(d) => self.text_release(*d),
            Drag::Comic { a, b, what } => self.comic_release(a, b, what),
            _ => {}
        }
        self.window.request_redraw();
    }

    /// Handles queued pen samples. Returns pointer events for egui: in left-handed mode the
    /// pen never reaches the UI as a mouse, so hover and clicks are passed on from here.
    pub fn process_pen(&mut self) -> Vec<egui::Event> {
        let mut ui_events = Vec::new();
        let mut buf = std::mem::take(&mut self.pen_buf);
        pen::drain(&mut buf);
        if !buf.is_empty() {
            crate::lat::input();
        }
        let ppp = self.ppp();
        let mods = egui::Modifiers {
            alt: self.mods.alt_key(),
            ctrl: self.mods.control_key(),
            shift: self.mods.shift_key(),
            mac_cmd: false,
            command: self.mods.control_key(),
        };
        self.pace.batch(buf.len());
        for e in buf.drain(..) {
            self.pace.next(e.twist);
            let pos = egui::pos2(e.x / ppp, e.y / ppp);
            match e.phase {
                PenPhase::Hover => {
                    self.pen_in_range = true;
                    self.last_pen = Some(e);
                    ui_events.push(egui::Event::PointerMoved(pos));
                    continue;
                }
                PenPhase::Leave => {
                    self.pen_in_range = false;
                    ui_events.push(egui::Event::PointerGone);
                    continue;
                }
                _ => {}
            }
            self.last_pen = Some(e);
            if self.lefty {
                self.pen_in_range = true;
                // A contact that starts on the UI stays a UI click until the pen lifts.
                let to_ui = match e.phase {
                    PenPhase::Down => {
                        self.pen_ui = !self.canvas_hit(e.x, e.y) || !matches!(self.drag, Drag::None);
                        self.pen_ui
                    }
                    _ => self.pen_ui,
                };
                if to_ui {
                    ui_events.push(egui::Event::PointerMoved(pos));
                    match e.phase {
                        PenPhase::Down | PenPhase::Up => ui_events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: e.phase == PenPhase::Down,
                            modifiers: mods,
                        }),
                        _ => {}
                    }
                    if e.phase == PenPhase::Up {
                        self.pen_ui = false;
                    }
                    continue;
                }
                if e.phase == PenPhase::Down {
                    ui_events.push(egui::Event::PointerMoved(pos));
                }
            }
            let p = Pointer { pos: [e.x, e.y], pressure: e.pressure, tilt: e.tilt, barrel: e.barrel, eraser: e.eraser, src: Src::Pen };
            match e.phase {
                PenPhase::Hover | PenPhase::Leave => {}
                PenPhase::Down => self.pointer_down(p),
                PenPhase::Move => {
                    if self.drag_src == Some(Src::Pen) {
                        self.pointer_move(p)
                    }
                }
                PenPhase::Up => {
                    if self.drag_src == Some(Src::Pen) {
                        self.pointer_move(p);
                        self.pointer_up(p)
                    }
                    if self.lefty {
                        ui_events.push(egui::Event::PointerMoved(pos));
                    }
                }
            }
        }
        self.pen_buf = buf;
        self.pace.done();
        // Keys the interface queued for itself (menus entered by keyboard, F6).
        ui_events.append(&mut self.ui.inject);
        ui_events
    }

    pub fn set_lefty(&mut self, on: bool) {
        self.lefty = on;
        self.pen_in_range = false;
        self.pen_ui = false;
        pen::set_rotate180(on);
    }

    pub(crate) fn set_test_mods(&mut self, ctrl: bool, alt: bool) {
        let mut m = winit::keyboard::ModifiersState::empty();
        m.set(winit::keyboard::ModifiersState::CONTROL, ctrl);
        m.set(winit::keyboard::ModifiersState::ALT, alt);
        self.mods = m;
    }

    /// A character key with modifiers for the self test, through the keyboard path.
    /// `altgr` marks it as typed with AltGr (which Windows reports as Ctrl+Alt).
    pub(crate) fn key_test(&mut self, ch: &str, ctrl: bool, shift: bool, alt: bool, altgr: bool) {
        let old = self.mods;
        let mut m = winit::keyboard::ModifiersState::empty();
        m.set(winit::keyboard::ModifiersState::CONTROL, ctrl || altgr);
        m.set(winit::keyboard::ModifiersState::SHIFT, shift);
        m.set(winit::keyboard::ModifiersState::ALT, alt || altgr);
        self.mods = m;
        self.shortcut_with(&Key::Character(ch.into()), false, altgr);
        self.mods = old;
        self.run_actions();
    }

    /// A key press for the self test, through the same path as the keyboard.
    pub(crate) fn shortcut_test(&mut self, k: NamedKey) {
        self.shortcut(&Key::Named(k), false);
    }

    fn mouse_pointer(&self, b: MouseButton) -> Pointer {
        Pointer { pos: self.mouse, pressure: 1.0, tilt: [0.0, 0.0], barrel: false, eraser: false, src: Src::Mouse(b) }
    }

    /// Window events the canvas cares about. egui has already seen them.
    pub fn on_window_event(&mut self, event: &WindowEvent) {
        if self.display.on_event(&self.window, event) {
            self.window.request_redraw();
        }
        match event {
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                if matches!(self.drag, Drag::None) {
                    self.poly_mods(self.mods.alt_key());
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                crate::lat::input();
                self.mouse = [position.x as f32, position.y as f32];
                if let Some(Src::Mouse(b)) = self.drag_src {
                    let p = self.mouse_pointer(b);
                    self.pointer_move(p);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match state {
                ElementState::Pressed => {
                    // Alt + click picks a colour; that is not a tap on Alt.
                    self.alt_tap = false;
                    if self.drag_src.is_none() && self.canvas_hit(self.mouse[0], self.mouse[1]) {
                        let p = self.mouse_pointer(*button);
                        self.pointer_down(p);
                    }
                }
                ElementState::Released => {
                    if self.drag_src == Some(Src::Mouse(*button)) {
                        let p = self.mouse_pointer(*button);
                        self.pointer_up(p);
                    }
                }
            },
            WindowEvent::Touch(t) => self.on_touch(t.phase, t.id, [t.location.x as f32, t.location.y as f32]),
            WindowEvent::MouseWheel { delta, .. } => {
                if !self.canvas_hit(self.mouse[0], self.mouse[1]) {
                    return;
                }
                let ppp = self.ppp();
                self.split_follow(egui::pos2(self.mouse[0] / ppp, self.mouse[1] / ppp));
                if self.home || !matches!(self.drag, Drag::None) {
                    return;
                }
                match delta {
                    // Mouse wheel notches: eased zoom toward the pointer. Notches that come
                    // quickly stack onto the goal, so a fast spin zooms far but stays smooth.
                    MouseScrollDelta::LineDelta(_, y) => {
                        let at = self.mouse;
                        let z = self.goal_zoom() * 1.2f32.powf(*y);
                        self.animate_zoom(z, at);
                    }
                    // Touchpads already send smooth deltas: follow them directly.
                    MouseScrollDelta::PixelDelta(d) => {
                        self.finish_view_anim();
                        if self.mods.control_key() {
                            let at = self.mouse;
                            self.zoom_at((d.y as f32 * 0.004).exp(), at);
                            self.show_osd(zoom_label(self.view.zoom));
                        } else {
                            self.view.pan[0] += d.x as f32;
                            self.view.pan[1] += d.y as f32;
                        }
                    }
                }
                self.window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let down = event.state == ElementState::Pressed;
                // Keyboard access to menus and areas, as in Visual Studio: a tap on Alt or
                // F10 goes to the menu bar, Alt+letter opens a menu, F6 moves between areas.
                let plain_alt = self.mods.alt_key() && !self.mods.control_key() && !self.mods.shift_key();
                // While a key is being bound in the preferences, every key goes to that.
                let menu_keys = self.key_capture.is_none();
                match &event.logical_key {
                    _ if !menu_keys => {}
                    Key::Named(NamedKey::Alt) => {
                        if down && !event.repeat {
                            self.alt_tap = !self.mods.control_key() && !self.mods.shift_key();
                        } else if !down && std::mem::take(&mut self.alt_tap) {
                            self.keyboard_menu(None);
                        }
                        return;
                    }
                    Key::Named(NamedKey::F10) if down && !event.repeat && !self.mods.shift_key() && !self.mods.control_key() => {
                        self.alt_tap = false;
                        self.keyboard_menu(None);
                        return;
                    }
                    Key::Named(NamedKey::F6) if down && !self.mods.control_key() => {
                        self.alt_tap = false;
                        self.cycle_area(self.mods.shift_key());
                        return;
                    }
                    Key::Character(c) if down && plain_alt && !event.repeat => {
                        self.alt_tap = false;
                        if let Some(ch) = c.chars().next().filter(|ch| ch.is_ascii_alphabetic()) {
                            if self.keyboard_menu(Some(ch)) {
                                return;
                            }
                        }
                    }
                    _ if down => self.alt_tap = false,
                    _ => {}
                }
                // Writing takes the keys before every shortcut.
                if self.text.on() && !self.ctx.egui_wants_keyboard_input() {
                    let (key, altgr) = Self::shortcut_key(event, self.mods);
                    if down && self.text_key(&key, event.text.as_deref(), altgr) {
                        return;
                    }
                }
                match &event.logical_key {
                    Key::Named(NamedKey::Space) => self.space = down,
                    Key::Character(c) if c.eq_ignore_ascii_case("r") && !self.mods.control_key() && !self.mods.shift_key() => {
                        if !self.ctx.egui_wants_keyboard_input() {
                            self.rkey = down;
                        }
                    }
                    _ => {}
                }
                if down && !self.ctx.egui_wants_keyboard_input() {
                    let key = Self::shortcut_key(event, self.mods);
                    self.shortcut_with(&key.0, event.repeat, key.1);
                }
            }
            WindowEvent::Ime(winit::event::Ime::Preedit(s, caret)) => self.text_ime(Some((s, *caret)), None),
            WindowEvent::Ime(winit::event::Ime::Commit(s)) => self.text_ime(None, Some(s)),
            // Windows switched between light and dark (WM_SETTINGCHANGE, no polling).
            WindowEvent::ThemeChanged(t) => {
                if !self.settings.has("theme") {
                    crate::theme::set_light(&self.ctx, *t == winit::window::Theme::Light);
                    self.window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => {
                self.space = false;
                self.alt_tap = false;
                self.rkey = false;
            }
            WindowEvent::DroppedFile(path) => {
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if matches!(ext.as_str(), "fude" | "psd" | "psb" | "ora" | "kra") {
                    self.actions.push(Action::OpenPath(path.clone()));
                } else if ext == "svg" && !self.home {
                    self.place_svg(path);
                } else if crate::animin::moving(&ext) {
                    self.import_animation(vec![path.clone()]);
                } else {
                    self.place_image(path.clone());
                }
            }
            _ => {}
        }
    }

    /// The key as the keymap names it, None for keys that cannot be bound.
    pub(super) fn key_name(key: &Key) -> Option<String> {
        Some(match key {
            Key::Character(c) => c.to_string(),
            Key::Named(n) => match n {
                NamedKey::Delete => "Delete".into(),
                NamedKey::Backspace => "Backspace".into(),
                NamedKey::Tab => "Tab".into(),
                NamedKey::Insert => "Insert".into(),
                NamedKey::Home => "Home".into(),
                NamedKey::End => "End".into(),
                NamedKey::PageUp => "PageUp".into(),
                NamedKey::PageDown => "PageDown".into(),
                NamedKey::F1 => "F1".into(),
                NamedKey::F2 => "F2".into(),
                NamedKey::F3 => "F3".into(),
                NamedKey::F4 => "F4".into(),
                NamedKey::F5 => "F5".into(),
                NamedKey::F6 => "F6".into(),
                NamedKey::F7 => "F7".into(),
                NamedKey::F8 => "F8".into(),
                NamedKey::F9 => "F9".into(),
                NamedKey::F10 => "F10".into(),
                NamedKey::F11 => "F11".into(),
                NamedKey::F12 => "F12".into(),
                NamedKey::ArrowLeft => "Left".into(),
                NamedKey::ArrowRight => "Right".into(),
                NamedKey::ArrowUp => "Up".into(),
                NamedKey::ArrowDown => "Down".into(),
                NamedKey::Enter => "Enter".into(),
                _ => return None,
            },
            _ => return None,
        })
    }
}
