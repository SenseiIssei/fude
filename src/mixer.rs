//! The mixing pad: a small picture of its own to mix colours on with the real brushes.
//! It is in video memory only while its tab shows; otherwise its pixels are kept packed.

use egui::{CornerRadius, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::app::{App, Src};
use crate::brush::{Brush, Sample, StrokeEngine};
use crate::canvas::Canvas;
use crate::depth::Depth;
use crate::gpu::{self, Tex, ViewUniform};
use crate::theme::{Tip, th};

pub const W: u32 = 320;
pub const H: u32 = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hand {
    /// The current brush as it is.
    Paint,
    /// Smears what is there without adding paint.
    Blend,
    /// Takes the colour under the pen.
    Pick,
}

/// What exists only while the pad shows.
struct Live {
    canvas: Canvas,
    tex: Tex,
    id: egui::TextureId,
    /// The canvas revision the picture shows.
    rev: Option<u64>,
    /// The brush of the stroke being drawn.
    stroke: Option<Brush>,
}

pub struct Mixer {
    live: Option<Live>,
    /// The paint while the pad is out of sight: packed premultiplied RGBA.
    kept: Option<Vec<u8>>,
    engine: StrokeEngine,
    pub hand: Hand,
    pub size: f32,
    /// Asked for in this frame.
    pub shown: bool,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { live: None, kept: None, engine: StrokeEngine::default(), hand: Hand::Paint, size: 34.0, shown: false }
    }
}

impl Mixer {
    /// The pad's canvas while it shows, for the self test.
    pub(crate) fn canvas(&mut self) -> Option<&mut Canvas> {
        self.live.as_mut().map(|l| &mut l.canvas)
    }
}

impl App {
    /// Takes the pad out of video memory. The paint stays.
    fn mixer_sleep(&mut self) {
        let Some(mut l) = self.mixer.live.take() else { return };
        l.canvas.cancel_stroke_gpu(&self.gpu);
        let px = l.canvas.read_layer(&self.gpu, 0);
        self.mixer.kept = px.iter().any(|v| *v != 0).then(|| miniz_oxide::deflate::compress_to_vec(&px, 3));
        self.renderer.free_texture(&l.id);
    }

    fn mixer_wake(&mut self) {
        if self.mixer.live.is_some() {
            return;
        }
        let mut canvas = Canvas::new(&self.gpu, W, H, None, Depth::U8);
        // Its steps are small ones; a few are enough.
        canvas.undo_budget = 4 << 20;
        if let Some(px) = self.mixer.kept.take().and_then(|k| miniz_oxide::inflate::decompress_to_vec_with_limit(&k, (W * H * 4) as usize).ok()).filter(|p| p.len() == (W * H * 4) as usize) {
            canvas.upload_layer(&self.gpu, 0, &px);
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let tex = Tex::new(&self.gpu.device, "mixing pad", W, H, gpu::THUMB_FORMAT, usage);
        let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
        self.mixer.live = Some(Live { canvas, tex, id, rev: None, stroke: None });
    }

    /// Draws what changed on the pad, with the frame. Out of sight it is put away.
    pub(crate) fn mixer_frame(&mut self, enc: &mut wgpu::CommandEncoder) {
        if !std::mem::take(&mut self.mixer.shown) {
            self.mixer_sleep();
            return;
        }
        let Some(l) = &mut self.mixer.live else { return };
        let ran = l.canvas.render(&mut self.gpu, enc);
        if !ran && l.rev == Some(l.canvas.revision) {
            return;
        }
        l.rev = Some(l.canvas.revision);
        let u = ViewUniform {
            m: [1.0, 0.0, 0.0, 1.0],
            t: [0.0, 0.0],
            doc_size: [W as f32, H as f32],
            paste: [0.0, 0.0, 0.0, 0.0],
            target_size: [W as f32, H as f32],
            scale: 1.0,
            checker: 8.0,
        };
        let off = self.gpu.arena.push(&u);
        let bind = self.gpu.view_bind(&l.canvas.final_tex().view);
        let mut pass = gpu::load_pass(enc, &l.tex.view, "mixing pad");
        self.display.set_thumb(&mut pass, &self.gpu);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    /// The pen touches the pad at `s`, moves on, or lifts.
    pub(crate) fn mixer_down(&mut self, s: Sample) {
        self.mixer_wake();
        let blend = self.mixer.hand == Hand::Blend;
        let mut b = Brush { size: self.mixer.size, ..self.brush.clone() };
        if blend {
            // A strong pull only shifts paint, half of it mixes what the brush crosses.
            (b.smudge, b.paint_load, b.opacity) = (true, 0.0, b.opacity.clamp(0.4, 0.55));
        }
        let style = self.brush_style(&b, false);
        let c = self.color;
        let (ink, screen) = ([c, self.bg], 1.0 / self.ppp());
        let Some(l) = &mut self.mixer.live else { return };
        let ok = if b.smudge { l.canvas.begin_smudge(&self.gpu, b.opacity, [c[0], c[1], c[2], b.paint_load], None) } else { l.canvas.begin_stroke(&self.gpu, style) };
        if !ok {
            return;
        }
        let mut dabs = Vec::new();
        self.mixer.engine.string = 0.0;
        // The pad shows its pixels one to one.
        (self.mixer.engine.ink, self.mixer.engine.screen) = (ink, screen);
        self.mixer.engine.begin(s, &b, &mut dabs);
        l.canvas.add_stamps(&mut self.gpu, &dabs);
        l.canvas.add_second(self.mixer.engine.second_dabs());
        l.stroke = Some(b);
    }

    pub(crate) fn mixer_to(&mut self, s: Sample) {
        let Some(l) = &mut self.mixer.live else { return };
        let Some(b) = &l.stroke else { return };
        let mut dabs = Vec::new();
        self.mixer.engine.add(s, b, &mut dabs);
        l.canvas.add_stamps(&mut self.gpu, &dabs);
        l.canvas.add_second(self.mixer.engine.second_dabs());
    }

    pub(crate) fn mixer_up(&mut self) {
        let Some(l) = &mut self.mixer.live else { return };
        let Some(b) = l.stroke.take() else { return };
        let mut dabs = Vec::new();
        self.mixer.engine.end(&b, &mut dabs);
        l.canvas.add_stamps(&mut self.gpu, &dabs);
        l.canvas.add_second(self.mixer.engine.second_dabs());
        l.canvas.end_stroke(&mut self.gpu, "Mix");
    }

    fn mixer_pick(&mut self, p: [f32; 2]) {
        let Some(l) = &mut self.mixer.live else { return };
        if let Some(c) = l.canvas.pick(&mut self.gpu, p[0] as i32, p[1] as i32, false).filter(|c| c[3] > 0.0) {
            self.set_color([c[0], c[1], c[2]]);
        }
    }

    pub(crate) fn mixer_pane(&mut self, ui: &mut Ui) {
        self.mixer.shown = true;
        self.mixer_wake();
        ui.horizontal(|ui| {
            for (h, name, tip) in [(Hand::Paint, "Paint", "Paint with the current brush"), (Hand::Blend, "Blend", "Smear the paint without adding any"), (Hand::Pick, "Pick", "Take a colour. Alt or the right button do the same at any time")] {
                if ui.selectable_label(self.mixer.hand == h, name).tip(tip).clicked() {
                    self.mixer.hand = h;
                }
            }
            ui.add(egui::DragValue::new(&mut self.mixer.size).range(2.0..=120.0).speed(0.4).max_decimals(0).suffix(" px")).tip("Size of the brush on the pad");
        });
        let w = ui.available_width();
        let (r, resp) = ui.allocate_exact_size(vec2(w, w * H as f32 / W as f32), Sense::click_and_drag());
        let Some(id) = self.mixer.live.as_ref().map(|l| l.id) else { return };
        ui.painter().image(id, r, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0, th().hover), StrokeKind::Outside);
        let k = W as f32 / r.width();
        let to = |p: egui::Pos2| [(p.x - r.min.x) * k, (p.y - r.min.y) * k];
        let held = resp.is_pointer_button_down_on();
        let (alt, second, moves) = ui.input(|i| {
            let moves: Vec<egui::Pos2> = i.events.iter().filter_map(|e| if let egui::Event::PointerMoved(p) = e { Some(*p) } else { None }).collect();
            (i.modifiers.alt, i.pointer.secondary_down(), moves)
        });
        let busy = self.mixer.live.as_ref().is_some_and(|l| l.stroke.is_some());
        if let Some(p) = resp.interact_pointer_pos().filter(|_| held) {
            if !busy && (alt || second || self.mixer.hand == Hand::Pick) {
                self.mixer_pick(to(p));
            } else {
                let pen = (self.drag_src == Some(Src::Pen) || self.pen_ui).then_some(self.last_pen).flatten();
                let (pressure, tilt) = pen.map_or((1.0, [0.0; 2]), |e| (self.curve.eval(e.pressure), e.tilt));
                let (twist, time) = self.pace.now(pen.is_some());
                let at = |p| {
                    let [x, y] = to(p);
                    Sample { x, y, pressure, tilt, twist, time }
                };
                if !busy {
                    self.mixer_down(at(p));
                } else {
                    moves.into_iter().for_each(|p| self.mixer_to(at(p)));
                }
                ui.ctx().request_repaint();
            }
        } else if busy {
            self.mixer_up();
            ui.ctx().request_repaint();
        }
        if let Some(p) = resp.hover_pos().filter(|_| self.mixer.hand != Hand::Pick && !alt) {
            ui.painter_at(r).circle_stroke(p, self.mixer.size * 0.5 / k, Stroke::new(1.0, egui::Color32::from_white_alpha(170)));
        }
        ui.horizontal(|ui| {
            let can = self.mixer.canvas().is_some_and(|c| !c.undo.is_empty());
            if ui.add_enabled(can, egui::Button::new("Undo").small()).tip("Takes back the last stroke on the pad").clicked() {
                if let Some(l) = &mut self.mixer.live {
                    l.canvas.undo(&self.gpu);
                }
            }
            if ui.small_button("Clear").tip("Wipes the pad").clicked() {
                if let Some(l) = &mut self.mixer.live {
                    l.canvas.clear_layer(&mut self.gpu);
                }
            }
        });
    }
}
