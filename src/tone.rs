//! Dodge, burn and sponge. They run on the smudge path in canvas.rs: the layer as it was
//! before the stroke is kept for the undo step anyway. The dabs build up in the stroke
//! mask like paint, so tips, grain, pressure and symmetry work as for any brush, and one
//! pass per batch works the layer out from that copy. The pipeline is made on first use.

use egui::Ui;

use crate::app::{App, Tool};
use crate::canvas::{Canvas, IRect, StrokeStyle};
use crate::depth::Depth;
use crate::gpu::{self, Gpu};
use crate::ui::pct_slider;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dodge,
    Burn,
    Sponge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Shadows,
    Midtones,
    Highlights,
}

/// The tool's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub kind: Kind,
    pub range: Range,
    /// How strong one stroke is at full coverage.
    pub exposure: f32,
    /// Sponge: more saturation instead of less.
    pub saturate: bool,
}

impl Default for Tone {
    fn default() -> Self {
        Self { kind: Kind::Dodge, range: Range::Midtones, exposure: 0.5, saturate: false }
    }
}

const KINDS: [(Kind, &str); 3] = [(Kind::Dodge, "Dodge"), (Kind::Burn, "Burn"), (Kind::Sponge, "Sponge")];
const RANGES: [(Range, &str); 3] = [(Range::Shadows, "Shadows"), (Range::Midtones, "Midtones"), (Range::Highlights, "Highlights")];

impl Tone {
    pub fn label(&self) -> &'static str {
        KINDS[self.kind as usize].1
    }

    pub fn to_bytes(self) -> [u8; 3] {
        [self.kind as u8, self.range as u8, self.saturate as u8]
    }

    /// Reads `to_bytes`; numbers of a damaged file fall back to the first of each.
    pub fn from_bytes(b: [u8; 3], exposure: f32) -> Self {
        Self { kind: KINDS.get(b[0] as usize).unwrap_or(&KINDS[0]).0, range: RANGES.get(b[1] as usize).unwrap_or(&RANGES[0]).0, exposure, saturate: b[2] != 0 }
    }

    /// The next of the three, for the tool's key pressed again.
    pub fn next(&mut self) {
        self.kind = KINDS[(self.kind as usize + 1) % 3].0;
    }

    /// Alt held at the start of a stroke swaps dodge and burn, as in Photoshop; the
    /// sponge swaps direction.
    pub fn swapped(mut self) -> Self {
        match self.kind {
            Kind::Dodge => self.kind = Kind::Burn,
            Kind::Burn => self.kind = Kind::Dodge,
            Kind::Sponge => self.saturate = !self.saturate,
        }
        self
    }

    pub fn load(s: &crate::settings::Settings) -> Self {
        let f = s.floats("tone");
        let d = Self::default();
        let [k, r, e, sat] = f[..] else { return d };
        Self {
            kind: KINDS.get(k as usize).map_or(d.kind, |k| k.0),
            range: RANGES.get(r as usize).map_or(d.range, |r| r.0),
            exposure: e.clamp(0.01, 1.0),
            saturate: sat > 0.5,
        }
    }

    pub fn store(&self, s: &mut crate::settings::Settings) {
        s.set_floats("tone", &[self.kind as u8 as f32, self.range as u8 as f32, self.exposure, self.saturate as u8 as f32]);
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ToneUniform {
    kind: u32,
    range: u32,
    exposure: f32,
    pad: f32,
}

pub struct ToneGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl ToneGpu {
    fn new(gpu: &Gpu, depth: Depth) -> Self {
        let device = &gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tone"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/tone.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tone"),
            entries: &[
                gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, false),
                gpu::tex_entry(1, false),
                gpu::tex_entry(2, false),
                gpu::tex_entry(3, false),
            ],
        });
        let pipeline = gpu::layer_pipeline(device, "tone", &module, &[Some(&layout)], depth, false);
        Self { layout, pipeline }
    }
}

/// One stroke's bindings, dropped with it.
pub(crate) struct ToneStroke {
    bind: wgpu::BindGroup,
    label: &'static str,
}

impl ToneStroke {
    fn new(gpu: &Gpu, depth: Depth, t: Tone, orig: &wgpu::TextureView, mask: &wgpu::TextureView, sel: &wgpu::TextureView) -> Self {
        let tg = gpu.tone_gpu[depth as usize].get_or_init(|| ToneGpu::new(gpu, depth));
        let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tone"),
            size: std::mem::size_of::<ToneUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let range = if t.kind == Kind::Sponge { t.saturate as u32 } else { t.range as u32 };
        gpu.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&ToneUniform { kind: t.kind as u32, range, exposure: t.exposure, pad: 0.0 }));
        let tex = |binding, view| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tone"),
            layout: &tg.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }, tex(1, orig), tex(2, mask), tex(3, sel)],
        });
        Self { bind, label: t.label() }
    }

    pub fn label(&self) -> &'static str {
        self.label
    }

    /// Works the layer out inside `r` (already inside the document) from the copy taken
    /// at the start and the coverage so far.
    pub fn draw(&self, gpu: &Gpu, depth: Depth, enc: &mut wgpu::CommandEncoder, layer: &wgpu::TextureView, r: IRect) {
        let Some(tg) = gpu.tone_gpu[depth as usize].get().filter(|_| !r.is_empty()) else { return };
        let mut pass = gpu::load_pass(enc, layer, "tone");
        pass.set_pipeline(&tg.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_scissor_rect(r.x0 as u32, r.y0 as u32, r.w(), r.h());
        pass.draw(0..3, 0..1);
    }
}

impl Canvas {
    /// Starts a dodge, burn or sponge stroke on the active layer with the tip, grain and
    /// opacity from pressure of `style`.
    pub fn begin_tone(&mut self, gpu: &Gpu, style: StrokeStyle, t: Tone) -> bool {
        if !self.begin_smudge(gpu, 1.0, [0.0; 4], None) {
            return false;
        }
        self.stroke_prep(gpu, &style);
        let wants = crate::dynamics::Wants { colors: None, ..style.extra };
        let extra = crate::dynamics::StrokeExtra::for_stroke(gpu, self.w, self.h, wants, self.depth);
        let sel = self.sel.as_ref().map_or(&gpu.white.view, |s| &s.tex.view);
        let Some(st) = self.stroke.as_mut() else { return false };
        if let Some(sm) = st.smudge.as_mut() {
            sm.tone = Some(ToneStroke::new(gpu, self.depth, t, &sm.orig.view, &self.mask.view, sel));
        }
        st.extra = extra;
        st.dual = crate::dual::DualStroke::for_stroke(gpu, self.w, self.h, style.dual);
        self.lapse_tone(&style, t);
        true
    }

    /// The dodge, burn or sponge stroke in progress.
    pub(crate) fn toning(&self) -> Option<&ToneStroke> {
        self.stroke.as_ref()?.smudge.as_ref()?.tone.as_ref()
    }
}

impl App {
    /// The options bar of the tool.
    pub(crate) fn tone_options(&mut self, ui: &mut Ui) {
        let t = &mut self.tone;
        for (k, n) in KINDS {
            ui.selectable_value(&mut t.kind, k, n);
        }
        ui.separator();
        if t.kind == Kind::Sponge {
            ui.selectable_value(&mut t.saturate, false, "Desaturate");
            ui.selectable_value(&mut t.saturate, true, "Saturate");
        } else {
            for (k, n) in RANGES {
                ui.selectable_value(&mut t.range, k, n);
            }
        }
        ui.separator();
        ui.label(if t.kind == Kind::Sponge { "Strength" } else { "Exposure" });
        pct_slider(ui, &mut t.exposure, "");
        let b = &mut self.brush;
        ui.label("Size");
        ui.add(egui::Slider::new(&mut b.size, 1.0..=1000.0).logarithmic(true).max_decimals(0).suffix(" px"));
        ui.label("Hardness");
        pct_slider(ui, &mut b.hardness, "");
        let hint = if self.tone.kind == Kind::Sponge { "Alt swaps the direction" } else { "Alt swaps dodge and burn" };
        ui.label(egui::RichText::new(hint).color(crate::theme::th().text_dim));
    }

    /// The number keys set the exposure while the tool is picked. True when they did.
    pub(crate) fn tone_exposure(&mut self, v: f32) -> bool {
        if self.tool != Tool::Tone {
            return false;
        }
        self.tone.exposure = v;
        self.say(format!("Exposure {}%", (v * 100.0).round() as i32));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_alt_swaps() {
        let mut s = crate::settings::Settings::default();
        assert_eq!(Tone::load(&s), Tone::default());
        let t = Tone { kind: Kind::Burn, range: Range::Highlights, exposure: 0.25, saturate: true };
        t.store(&mut s);
        assert_eq!(Tone::load(&s), t);
        assert_eq!(t.swapped().kind, Kind::Dodge);
        let sp = Tone { kind: Kind::Sponge, ..t };
        assert!(!sp.swapped().saturate && sp.swapped().kind == Kind::Sponge);
        let mut c = t;
        (0..3).for_each(|_| c.next());
        assert_eq!(c, t);
    }
}
