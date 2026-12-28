//! Dual brush and texture modes. A dual brush runs a second tip along the same line, with
//! its own size, spacing and scatter, and lets the first tip paint only where the second
//! one agrees (the mode says how). Each tip builds up in a target of its own while the
//! stroke is drawn; one small pass puts the result into the stroke mask, so everything
//! after that works as for any brush. The targets go with the stroke, the pipeline is
//! made the first time.

use std::cell::RefCell;

use egui::Ui;

use crate::brush::{Brush, TIPS, TIP_IMAGE};
use crate::canvas::IRect;
use crate::gpu::{self, Gpu, StampGlobals, StampInstance, Tex, MASK_FORMAT, TIP_SIZE};
use crate::ui::pct_slider;

/// The ways a texture or a second tip cuts into the coverage; the index is what presets
/// store, so new ones go at the end.
pub const MODES: [&str; 9] = ["Multiply", "Subtract", "Darken", "Overlay", "Color dodge", "Color burn", "Linear burn", "Hard mix", "Height"];

/// The same as `tex_mode` in texmode.wgsl, for the checks.
pub fn tex_mode(mode: u32, a: f32, t: f32, d: f32) -> f32 {
    if a <= 0.0 {
        return 0.0;
    }
    let r = match mode {
        1 => return (a - t * d).max(0.0),
        2 => a.min(t),
        3 if a <= 0.5 => 2.0 * a * t,
        3 => 1.0 - 2.0 * (1.0 - a) * (1.0 - t),
        4 => (a / (1.0 - t).max(1e-4)).min(1.0),
        5 => (1.0 - (1.0 - a) / t.max(1e-4)).max(0.0),
        6 => (a + t - 1.0).max(0.0),
        7 => (a + t >= 1.0) as u8 as f32,
        8 => return ((a - (1.0 - t) * d) / (1.0 - d).max(0.1)).clamp(0.0, 1.0),
        _ => a * t,
    };
    (a + (r - a) * d).clamp(0.0, 1.0)
}

/// The second tip of a brush.
#[derive(Clone, Debug, PartialEq)]
pub struct Dual {
    pub on: bool,
    /// Tip shape and picture, as for the brush itself.
    pub tip: u32,
    pub tip_file: String,
    /// Size as a fraction of the brush size, so both grow together.
    pub size: f32,
    pub hardness: f32,
    pub roundness: f32,
    /// Degrees.
    pub angle: f32,
    /// Fractions of the second tip's own diameter.
    pub spacing: f32,
    pub scatter: f32,
    pub mode: u32,
}

impl Default for Dual {
    fn default() -> Self {
        Self { on: false, tip: 3, tip_file: String::new(), size: 0.6, hardness: 0.8, roundness: 1.0, angle: 0.0, spacing: 0.4, scatter: 0.5, mode: 0 }
    }
}

impl Dual {
    /// The numbers the presets file keeps, in order.
    pub fn to_nums(&self) -> [f32; 8] {
        [self.on as u8 as f32, self.mode as f32, self.size, self.hardness, self.roundness, self.angle, self.spacing, self.scatter]
    }

    /// Reads `to_nums`; None when the line is from before dual brushes.
    pub fn from_nums(f: &[f32], tip: u32, tip_file: String) -> Option<Self> {
        let &[on, mode, size, hardness, roundness, angle, spacing, scatter] = f.get(..8)? else { return None };
        Some(Self {
            on: on > 0.5,
            mode: (mode.max(0.0) as u32).min(MODES.len() as u32 - 1),
            size: size.clamp(0.02, 4.0),
            hardness: hardness.clamp(0.0, 1.0),
            roundness: roundness.clamp(0.05, 1.0),
            angle,
            spacing: spacing.clamp(0.01, 5.0),
            scatter: scatter.clamp(0.0, 10.0),
            tip,
            tip_file,
        })
    }

    /// A brush that lays the second tip's dabs along the same line as `b`.
    pub fn brush(b: &Brush) -> Brush {
        let d = &b.dual;
        Brush {
            size: b.size * d.size,
            hardness: d.hardness,
            roundness: d.roundness,
            angle: d.angle,
            spacing: d.spacing,
            scatter: d.scatter,
            size_pressure: b.size_pressure,
            smoothing: b.smoothing,
            tip: d.tip,
            dy: crate::sensors::Dynamics { air: b.dy.air, ..Default::default() },
            ..Brush::base("")
        }
    }
}

/// What a stroke needs to know about its second tip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualStyle {
    pub mode: u32,
    /// Use the second tip texture instead of a round tip.
    pub tip: bool,
}

pub struct DualGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    stamp_bind: wgpu::BindGroup,
    tip: Tex,
    /// The tip in the texture and whether it is a picture.
    loaded: RefCell<Option<(u32, String, bool)>>,
}

impl DualGpu {
    fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dual brush"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("shaders/texmode.wgsl"), include_str!("shaders/dual.wgsl")).into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dual brush"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, false), gpu::tex_entry(1, false), gpu::tex_entry(2, false)],
        });
        let pipeline = gpu::fullscreen_pipeline(device, "dual brush", &module, &[Some(&layout)], MASK_FORMAT, None);
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("second tip"),
            size: std::mem::size_of::<StampGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tip = Tex::mask(device, "second tip", TIP_SIZE, TIP_SIZE);
        let samp = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let stamp_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("second tip"),
            layout: &gpu.stamp_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&tip.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&gpu.paper_tex.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&samp) },
            ],
        });
        Self { layout, pipeline, globals, stamp_bind, tip, loaded: RefCell::new(None) }
    }
}

/// The second tip for a stroke with `b`, None without one. Loads the tip into video
/// memory when it is not the one there.
pub fn style(gpu: &Gpu, b: &Brush) -> Option<DualStyle> {
    if !b.dual.on || b.smudge {
        return None;
    }
    Some(DualStyle { mode: b.dual.mode, tip: load_tip(gpu, b.dual.tip, &b.dual.tip_file) })
}

/// Puts a second tip into video memory unless it is there. False for a round one.
pub(crate) fn load_tip(gpu: &Gpu, kind: u32, file: &str) -> bool {
    let dg = gpu.dual_gpu.get_or_init(|| DualGpu::new(gpu));
    let mut loaded = dg.loaded.borrow_mut();
    match loaded.as_ref().filter(|l| l.0 == kind && l.1 == *file) {
        Some(l) => l.2,
        None => {
            let px = crate::tips::tip_pixels(kind, file);
            if let Some(px) = &px {
                gpu.write_rgba(&dg.tip.texture, 0, 0, TIP_SIZE, TIP_SIZE, px, 1);
            }
            *loaded = Some((kind, file.to_string(), px.is_some()));
            px.is_some()
        }
    }
}

/// The two tips' coverage while a stroke is drawn, dropped with it.
pub(crate) struct DualStroke {
    pub first: Tex,
    second: Tex,
    bind: wgpu::BindGroup,
    pub pending: Vec<StampInstance>,
    buf: Option<wgpu::Buffer>,
}

impl DualStroke {
    pub fn for_stroke(gpu: &Gpu, w: u32, h: u32, style: Option<DualStyle>) -> Option<Box<Self>> {
        let style = style?;
        let dg = gpu.dual_gpu.get_or_init(|| DualGpu::new(gpu));
        let g = StampGlobals { doc_size: [w as f32, h as f32], grain_scale: 1.0, grain: 0.0, tip: style.tip as u32, paper: 0, grain_mode: 0, grain_invert: 0 };
        gpu.queue.write_buffer(&dg.globals, 0, bytemuck::bytes_of(&g));
        // New textures start out cleared to zero.
        let first = Tex::editable(&gpu.device, "first tip", w, h, MASK_FORMAT);
        let second = Tex::editable(&gpu.device, "second tip", w, h, MASK_FORMAT);
        let u = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dual brush"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&u, 0, bytemuck::bytes_of(&[style.mode, 0, 0, 0]));
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dual brush"),
            layout: &dg.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: u.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&first.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&second.view) },
            ],
        });
        Some(Box::new(Self { first, second, bind, pending: Vec::new(), buf: None }))
    }

    /// Takes the second tip's new dabs, turned around the centre with radial symmetry and
    /// carried over the edges in tile mode (`wrap`: the document's size).
    /// Returns where they start in `pending`.
    pub fn add(&mut self, stamps: &mut Vec<StampInstance>, radial: Option<(u32, [f32; 2])>, wrap: Option<[f32; 2]>) -> usize {
        let start = self.pending.len();
        self.pending.append(stamps);
        if let Some((n, c)) = radial {
            crate::seltools::radial(&mut self.pending, start, n, c);
        }
        if let Some([w, h]) = wrap {
            crate::tile::wrap(&mut self.pending, start, w, h);
        }
        start
    }

    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Draws the second tip's dabs, then works the stroke mask out where either tip
    /// changed (`r` for the first one, already drawn). Returns that rectangle.
    pub fn draw(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, mask: &wgpu::TextureView, r: IRect, full: IRect) -> IRect {
        let Some(dg) = gpu.dual_gpu.get() else { return r };
        let mut r = r;
        if !self.pending.is_empty() {
            let bytes: &[u8] = bytemuck::cast_slice(&self.pending);
            if self.buf.as_ref().is_none_or(|b| b.size() < bytes.len() as u64) {
                self.buf = Some(gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("second tip stamps"),
                    size: (bytes.len() as u64).next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            for s in &self.pending {
                r.add_circle(s.pos[0], s.pos[1], s.radius);
            }
            if let Some(buf) = &self.buf {
                gpu.queue.write_buffer(buf, 0, bytes);
                let mut pass = gpu::load_pass(enc, &self.second.view, "second tip");
                pass.set_pipeline(&gpu.stamp_pipeline);
                pass.set_bind_group(0, &dg.stamp_bind, &[]);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..6, 0..self.pending.len() as u32);
            }
            self.pending.clear();
        }
        let r = r.intersect(&full);
        if !r.is_empty() {
            let mut pass = gpu::load_pass(enc, mask, "dual brush");
            pass.set_pipeline(&dg.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_scissor_rect(r.x0 as u32, r.y0 as u32, r.w(), r.h());
            pass.draw(0..3, 0..1);
        }
        r
    }
}

fn mode_box(ui: &mut Ui, id: &str, mode: &mut u32) {
    egui::ComboBox::from_id_salt(id).selected_text(*MODES.get(*mode as usize).unwrap_or(&MODES[0])).show_ui(ui, |ui| {
        for (k, n) in MODES.iter().enumerate() {
            ui.selectable_value(mode, k as u32, *n);
        }
    });
}

/// The texture's mode and direction, in the brush settings grid.
pub fn texture_rows(ui: &mut Ui, b: &mut Brush) {
    use crate::theme::Tip;
    ui.label("Texture mode").tip("How the texture cuts into the paint. Height lets only the peaks take paint until you press harder");
    mode_box(ui, "texture-mode", &mut b.grain_mode);
    ui.end_row();
    ui.label("Invert texture");
    ui.checkbox(&mut b.grain_invert, "");
    ui.end_row();
}

/// The dual brush settings, in the brush settings grid.
pub fn dual_rows(ui: &mut Ui, b: &mut Brush) {
    use crate::theme::Tip;
    if b.smudge {
        return;
    }
    ui.label("Dual brush").tip("A second tip runs along the same line; the brush paints only where both agree");
    ui.checkbox(&mut b.dual.on, "");
    ui.end_row();
    if !b.dual.on {
        return;
    }
    let (main_tip, main_file) = (b.tip, b.tip_file.clone());
    let d = &mut b.dual;
    ui.label("Second tip");
    let name = if d.tip == TIP_IMAGE { "Picture" } else { TIPS.get(d.tip as usize).unwrap_or(&"Round") };
    egui::ComboBox::from_id_salt("dual-tip").selected_text(name).show_ui(ui, |ui| {
        for (k, n) in TIPS.iter().enumerate() {
            ui.selectable_value(&mut d.tip, k as u32, *n);
        }
        if !d.tip_file.is_empty() {
            ui.selectable_value(&mut d.tip, TIP_IMAGE, "Picture");
        }
        if main_tip == TIP_IMAGE && main_file != d.tip_file && ui.selectable_label(false, "Picture of the first tip").clicked() {
            (d.tip, d.tip_file) = (TIP_IMAGE, main_file.clone());
        }
    });
    ui.end_row();
    ui.label("Second mode").tip("How the second tip cuts into the first");
    mode_box(ui, "dual-mode", &mut d.mode);
    ui.end_row();
    ui.label("Second size").tip("Compared with the brush size, so both grow together");
    ui.add(egui::Slider::new(&mut d.size, 0.02..=2.0).logarithmic(true).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
    ui.end_row();
    ui.label("Second hardness");
    pct_slider(ui, &mut d.hardness, "");
    ui.end_row();
    ui.label("Second spacing");
    ui.add(egui::Slider::new(&mut d.spacing, 0.02..=3.0).logarithmic(true).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
    ui.end_row();
    ui.label("Second scatter");
    ui.add(egui::Slider::new(&mut d.scatter, 0.0..=10.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_mode_paints_where_there_is_no_coverage_and_depth_zero_changes_nothing() {
        for m in 0..MODES.len() as u32 {
            for k in 0..=10 {
                let t = k as f32 / 10.0;
                assert_eq!(tex_mode(m, 0.0, t, 1.0), 0.0, "{}", MODES[m as usize]);
                assert!((tex_mode(m, 0.4, t, 0.0) - 0.4).abs() < 1e-6, "{}", MODES[m as usize]);
                assert!((0.0..=1.0).contains(&tex_mode(m, 0.7, t, 1.0)));
            }
        }
    }

    #[test]
    fn numbers_round_trip() {
        let d = Dual { on: true, mode: 5, size: 0.3, tip: TIP_IMAGE, tip_file: "a.png".into(), ..Default::default() };
        assert_eq!(Dual::from_nums(&d.to_nums(), TIP_IMAGE, "a.png".into()), Some(d));
        assert_eq!(Dual::from_nums(&[1.0, 2.0], 0, String::new()), None);
    }
}
