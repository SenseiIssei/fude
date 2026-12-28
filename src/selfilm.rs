//! A mask shown over the canvas while a window works on it: what will not be selected
//! disappears behind red, black or white, or the mask itself shows as grey. Pipeline and
//! texture are there only while a window shows one.

use crate::app::App;
use crate::canvas::Canvas;
use crate::gpu::{self, Gpu, Tex, ViewUniform};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Off,
    Red,
    Black,
    White,
    Mask,
}

impl Look {
    pub const ALL: [(Look, &'static str); 5] = [(Look::Off, "Picture"), (Look::Red, "Red film"), (Look::Black, "On black"), (Look::White, "On white"), (Look::Mask, "Mask")];
}

pub struct Film {
    tex: Tex,
    look: Look,
    pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FilmUniform {
    view: ViewUniform,
    look: [f32; 4],
}

impl Film {
    fn new(gpu: &Gpu, w: u32, h: u32, look: Look) -> Self {
        let d = &gpu.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("film"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/film.wgsl").into()) });
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("film"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true), gpu::tex_entry(1, true)],
        });
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let pipe = gpu::fullscreen_pipeline(d, "film", &module, &[Some(&layout)], gpu.config.format, blend);
        Self { tex: Tex::mask(d, "film", w, h), look, pipe, layout }
    }

    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipe
    }
}

impl Canvas {
    /// Shows `mask` (all of the picture) from now on.
    pub fn film_show(&mut self, gpu: &Gpu, mask: &[u8], look: Look) {
        if look == Look::Off || mask.len() != (self.w * self.h) as usize {
            self.film = None;
            return;
        }
        let (w, h) = (self.w, self.h);
        let f = match self.film.take() {
            Some(f) if (f.tex.w, f.tex.h) == (w, h) => self.film.insert(Film { look, ..f }),
            _ => self.film.insert(Film::new(gpu, w, h, look)),
        };
        gpu.write_rgba(&f.tex.texture, 0, 0, w, h, mask, 1);
    }

    pub fn film_look(&mut self, look: Look) {
        if look == Look::Off {
            self.film = None;
        } else if let Some(f) = &mut self.film {
            f.look = look;
        }
    }

    pub fn film_prepare(&mut self, gpu: &mut Gpu, view: ViewUniform) -> Option<(u32, wgpu::BindGroup)> {
        let f = self.film.as_ref()?;
        let off = gpu.arena.push(&FilmUniform { view, look: [f.look as u32 as f32, 0.0, 0.0, 0.0] });
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("film"),
            layout: &f.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &gpu.arena.buffer, offset: 0, size: wgpu::BufferSize::new(size_of::<FilmUniform>() as u64) }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&f.tex.view) },
            ],
        });
        Some((off, bind))
    }
}

impl App {
    /// The buttons that choose how a mask shows on the canvas. True when it changed.
    pub(crate) fn film_buttons(ui: &mut egui::Ui, look: &mut Look) -> bool {
        let was = *look;
        ui.horizontal_wrapped(|ui| {
            for (l, name) in Look::ALL {
                ui.selectable_value(look, l, name);
            }
        });
        was != *look
    }
}
