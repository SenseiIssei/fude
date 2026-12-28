//! Colours that are settings and not pixels when a document moves to another colour profile:
//! layer styles, fill layers and shapes. File layers are read from their file again.

use std::sync::Arc;

use crate::canvas::{Canvas, Op};
use crate::fill::{Fill, Tile};
use crate::gpu::Gpu;
use crate::icc::{DocProfile, Transform};
use crate::source::Source;

fn rgb(t: &Transform, c: [f32; 3]) -> [f32; 3] {
    t.rgb(c.map(|v| v.clamp(0.0, 1.0))).map(|v| v.clamp(0.0, 1.0))
}

fn rgba(t: &Transform, c: [f32; 4]) -> [f32; 4] {
    let [r, g, b] = rgb(t, [c[0], c[1], c[2]]);
    [r, g, b, c[3]]
}

/// A pattern's picture in the new colours. One that cannot be read stays as it is.
fn picture(t: &Transform, png: &Arc<[u8]>) -> Arc<[u8]> {
    let Ok(img) = image::load_from_memory_with_format(png, image::ImageFormat::Png) else { return png.clone() };
    let (w, h, mut px) = (img.width(), img.height(), img.into_rgba8().into_raw());
    t.straight8(&mut px);
    crate::io::encode_png(&px, w, h).map_or_else(|_| png.clone(), Into::into)
}

/// Converts the colours of a fill. `done`: pictures converted already, so what shared one
/// goes on sharing it.
fn convert_fill(t: &Transform, f: &mut Fill, done: &mut Vec<(Arc<[u8]>, Arc<[u8]>)>) {
    match f {
        Fill::Color(c) => *c = rgb(t, *c),
        Fill::Gradient(g) => g.stops.iter_mut().for_each(|s| s.1 = rgba(t, s.1)),
        Fill::Pattern(p) => {
            (p.fg, p.bg) = (rgba(t, p.fg), rgba(t, p.bg));
            if let Tile::Image(png) = &mut p.tile {
                let new = match done.iter().find(|d| Arc::ptr_eq(&d.0, png)) {
                    Some(d) => d.1.clone(),
                    None => {
                        done.push((png.clone(), picture(t, png)));
                        done[done.len() - 1].1.clone()
                    }
                };
                *png = new;
            }
        }
    }
}

impl Canvas {
    /// The document's numbers mean other colours from now on. Returns what they meant.
    pub(crate) fn swap_profile(&mut self, p: DocProfile) -> DocProfile {
        let old = std::mem::replace(&mut self.profile, p);
        if old != self.profile {
            for l in &mut self.layers {
                if let Some(Source::File(f)) = l.source.as_deref_mut() {
                    f.stale = true;
                }
            }
        }
        old
    }

    /// Converts the colours of styles, fill layers and shapes. Returns what undoes it.
    pub(crate) fn convert_settings(&mut self, gpu: &Gpu, t: &Transform) -> Vec<Op> {
        let mut ops = Vec::new();
        // Layers with the same pattern go on sharing its picture.
        let mut done: Vec<(Arc<[u8]>, Arc<[u8]>)> = Vec::new();
        for i in 0..self.layers.len() {
            let id = self.layers[i].id;
            if let Some(mut s) = self.layers[i].style.as_ref().map(|s| s.set.clone()) {
                s.fx.iter_mut().for_each(|f| f.color = rgb(t, f.color));
                for m in &mut s.more {
                    m.fx.color = rgb(t, m.fx.color);
                    if let Some(b) = &mut m.bevel {
                        b.dark = rgb(t, b.dark);
                    }
                }
                s.paints_mut().for_each(|p| convert_fill(t, &mut p.fill, &mut done));
                let old = self.set_style(i, Some(s));
                ops.push(Op::Style { id, style: old.map(Box::new) });
            }
            if let Some(mut f) = self.layers[i].fill.as_deref().cloned() {
                convert_fill(t, &mut f, &mut done);
                if let Some(old) = self.set_fill(gpu, id, f) {
                    ops.push(Op::Fill { id, fill: Box::new(old) });
                }
            }
            if let Some(Source::Vector(v)) = self.layers[i].source.as_deref() {
                let mut v = v.clone();
                (v.fill, v.line) = (rgb(t, v.fill), rgb(t, v.line));
                let tex = self.draw_vector(gpu, &v, self.full());
                ops.extend(self.swap_source(gpu, id, Some(Box::new(Source::Vector(v))), Some(tex)));
            }
            if let Some(s @ (Source::Text(_) | Source::Rays(_))) = self.layers[i].source.as_deref() {
                let mut s = s.clone();
                match &mut s {
                    Source::Text(x) => {
                        x.edge_color = rgb(t, x.edge_color);
                        x.runs.iter_mut().for_each(|r| r.look.color = rgb(t, r.look.color));
                        if let Some(b) = &mut x.balloon {
                            (b.fill, b.line) = (rgb(t, b.fill), rgb(t, b.line));
                        }
                    }
                    Source::Rays(r) => r.color = rgb(t, r.color),
                    _ => {}
                }
                let tex = self.draw_source(gpu, &s, self.full());
                ops.extend(self.swap_source(gpu, id, Some(Box::new(s)), Some(tex)));
            }
        }
        ops
    }
}
