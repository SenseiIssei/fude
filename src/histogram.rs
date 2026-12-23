//! Histogram panel: how often each brightness and each red, green and blue value occurs,
//! in the picture or the selection. Counted from at most 512 x 512 evenly spaced pixels
//! when the panel shows and the picture has rested for a moment, never during a stroke.
//! Keeps 4 KB; the small copy of the picture is gone right after counting.

use std::time::Duration;

use egui::{pos2, vec2, Color32, Rect, Sense, Ui};

use crate::app::App;
use crate::gpu::{self, Gpu, Tex, LAYER_FORMAT};
use crate::theme::{self, th};

/// Counts of 256 values for brightness, red, green and blue.
pub type Counts = [[u32; 256]; 4];

#[derive(Default)]
pub struct State {
    pub counts: Option<Box<Counts>>,
    /// Revision, visible layers and selection the counts belong to.
    of: (u64, u64, bool),
    /// 0 brightness, 1 to 3 one channel, 4 all colours.
    pub show: usize,
}

pub struct HistGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl HistGpu {
    fn new(gpu: &Gpu) -> Self {
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("histogram"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/histogram.wgsl").into()),
        });
        let layout = gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("histogram"), entries: &[gpu::tex_entry(0, false)] });
        let pipeline = gpu::fullscreen_pipeline(&gpu.device, "histogram", &module, &[Some(&layout)], LAYER_FORMAT, None);
        Self { layout, pipeline }
    }
}

/// Every how manyth pixel is looked at.
fn step_of(w: u32, h: u32) -> u32 {
    w.max(h).div_ceil(512).max(1)
}

/// Counts premultiplied pixels, each weighted by nothing but being there: empty ones and
/// those `skip` names are left out.
pub fn count(rgba: &[u8], skip: impl Fn(usize) -> bool) -> Box<Counts> {
    let mut n = Box::new([[0u32; 256]; 4]);
    for (i, p) in rgba.chunks_exact(4).enumerate() {
        let a = p[3] as u32;
        if a == 0 || skip(i) {
            continue;
        }
        let c = [0, 1, 2].map(|k| ((p[k] as u32 * 255 + a / 2) / a).min(255));
        n[0][((c[0] * 77 + c[1] * 150 + c[2] * 29) >> 8) as usize] += 1;
        (0..3).for_each(|k| n[k + 1][c[k] as usize] += 1);
    }
    n
}

/// Mean, middle value and how many are fully dark or light (percent).
pub fn numbers(n: &[u32; 256]) -> [f32; 4] {
    let all = n.iter().map(|v| *v as u64).sum::<u64>().max(1);
    let mean = n.iter().enumerate().map(|(i, v)| i as u64 * *v as u64).sum::<u64>() as f32 / all as f32;
    let mut sum = 0;
    let mid = n.iter().position(|v| { sum += *v as u64; sum * 2 >= all }).unwrap_or(0);
    [mean, mid as f32, n[0] as f32 * 100.0 / all as f32, n[255] as f32 * 100.0 / all as f32]
}

impl App {
    /// Counts the picture as it is shown now.
    pub(crate) fn histogram_now(&mut self) -> Box<Counts> {
        self.canvas.settle(&mut self.gpu);
        let gpu = &self.gpu;
        let (w, h) = (self.canvas.w, self.canvas.h);
        let step = step_of(w, h);
        let (tw, th) = (w.div_ceil(step), h.div_ceil(step));
        let hg = gpu.hist_gpu.get_or_init(|| HistGpu::new(gpu));
        let small = Tex::new(&gpu.device, "histogram", tw, th, LAYER_FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("histogram"),
            layout: &hg.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.canvas.final_tex().view) }],
        });
        let mut enc = gpu.encoder("histogram");
        {
            let mut pass = gpu::load_pass(&mut enc, &small.view, "histogram");
            pass.set_pipeline(&hg.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit(std::iter::once(enc.finish()));
        let px = gpu.read_rgba(&small.texture, 0, 0, tw, th);
        let sel = self.canvas.sel.as_ref().map(|s| s.mask.as_slice()).filter(|m| m.len() == (w * h) as usize);
        count(&px, |i| {
            let (x, y) = (i as u32 % tw * step, i as u32 / tw * step);
            sel.is_some_and(|m| m[(y.min(h - 1) * w + x.min(w - 1)) as usize] < 128)
        })
    }

    /// What the counts belong to: another value means counting again.
    pub(crate) fn histogram_of(&self) -> (u64, u64, bool) {
        // Showing and hiding a layer is no history step, nor is another animation frame.
        let shown = self.canvas.layers.iter().fold(0u64, |h, l| h.rotate_left(1) ^ l.visible as u64);
        let frame = self.canvas.anim.as_ref().map_or(0, |a| a.frame as u64);
        (self.canvas.revision.wrapping_add(frame << 32), shown, self.canvas.sel.is_some())
    }

    pub(crate) fn histogram_pane(&mut self, ui: &mut Ui) {
        let of = self.histogram_of();
        if self.hist.counts.is_none() || self.hist.of != of {
            let rested = self.idle_for();
            let wait = Duration::from_millis(200);
            if self.stroking() || self.playing() {
                // The end of the stroke or of playback draws a frame of its own.
            } else if rested >= wait {
                self.hist.counts = Some(self.histogram_now());
                self.hist.of = of;
            } else {
                ui.ctx().request_repaint_after(wait.saturating_sub(rested) + Duration::from_millis(5));
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (k, name) in [(0, "Brightness"), (4, "Colours"), (1, "R"), (2, "G"), (3, "B")] {
                if theme::tab(ui, name, self.hist.show == k).clicked() {
                    self.hist.show = k;
                }
            }
        });
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 100.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 4.0, th().chrome);
        let Some(n) = &self.hist.counts else { return };
        let show = self.hist.show;
        let colors = [Color32::from_gray(150), Color32::from_rgb(220, 70, 70), Color32::from_rgb(70, 180, 80), Color32::from_rgb(80, 120, 235)];
        let which = if show == 4 { 1..4 } else { show..show + 1 };
        // A full first or last bar must not flatten the rest.
        let peak = which.clone().flat_map(|k| n[k][1..255].iter()).copied().max().unwrap_or(0).max(1) as f32;
        let bw = r.width() / 256.0;
        for k in which {
            let c = if show == 4 { colors[k].gamma_multiply(0.55) } else { colors[k] };
            let mut mesh = egui::Mesh::default();
            for (i, v) in n[k].iter().enumerate().filter(|(_, v)| **v > 0) {
                let h = (*v as f32 / peak).sqrt().min(1.0) * (r.height() - 4.0);
                let x = r.min.x + i as f32 * bw;
                mesh.add_colored_rect(Rect::from_min_max(pos2(x, r.max.y - h), pos2(x + bw, r.max.y)), c);
            }
            p.add(mesh);
        }
        let line = &n[if show == 4 { 0 } else { show }];
        let text = match resp.hover_pos() {
            Some(h) => {
                let i = (((h.x - r.min.x) / bw) as usize).min(255);
                let all = line.iter().map(|v| *v as u64).sum::<u64>().max(1);
                format!("Value {i}: {:.2}% of the pixels", line[i] as f32 * 100.0 / all as f32)
            }
            None => {
                let [mean, mid, dark, light] = numbers(line);
                format!("Mean {mean:.0}, middle {mid:.0}, at 0: {dark:.1}%, at 255: {light:.1}%")
            }
        };
        theme::hint(ui, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_straight_colours_and_skips_empty_and_unselected() {
        // Red, empty, half see-through white, blue left out.
        let px = [255, 0, 0, 255, 0, 0, 0, 0, 128, 128, 128, 128, 0, 0, 255, 255];
        let n = count(&px, |i| i == 3);
        assert_eq!((n[1][255], n[2][0], n[2][255], n[3][255]), (2, 1, 1, 1));
        assert_eq!(n[0].iter().sum::<u32>(), 2);
        let [mean, mid, dark, light] = numbers(&n[2]);
        assert_eq!((mean, mid, dark, light), (127.5, 0.0, 50.0, 50.0));
        assert_eq!((step_of(512, 10), step_of(513, 10), step_of(3000, 2000)), (1, 2, 6));
    }
}
