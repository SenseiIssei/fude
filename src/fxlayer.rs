//! Filters as adjustment layers: a blur, sharpening or high pass of everything below, kept
//! as settings. Nothing is stored but the settings. When something below changes, the part
//! that can look different is filtered again, in bands, with helper textures that go away
//! once nothing happens any more. Coverage is filtered as well, so a blur softens outlines.

use crate::canvas::{Canvas, IRect, Node};
use crate::fx::{self, Fx, Input, Kind, Output, Tmp};
use crate::gpu::{self, cflag, Gpu, Tex};

/// The filters that can be layers, in the order of `adjust::KINDS` from `FIRST` on.
pub const LAYERS: [Kind; 3] = [Kind::Blur, Kind::Unsharp, Kind::HighPass];
pub const FIRST: usize = 16;

/// Pixels of a band's texture, 16 MB in an 8 bit document.
const MOST: i32 = 4 << 20;

/// Textures for drawing filter layers, only while something changes.
#[derive(Default)]
pub struct LayerTmp {
    small: Tmp,
    band: Option<Tex>,
    ring: Option<Tex>,
}

fn grown(r: IRect, by: i32, full: IRect) -> IRect {
    IRect::new(r.x0 - by, r.y0 - by, r.x1 + by, r.y1 + by).intersect(&full)
}

fn area(r: &IRect) -> i64 {
    (r.x1 - r.x0) as i64 * (r.y1 - r.y0) as i64
}

/// A texture of at least this size in the layers' format.
fn fit(gpu: &Gpu, slot: &mut Option<Tex>, depth: crate::depth::Depth, w: i32, h: i32) {
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    if slot.as_ref().is_none_or(|t| t.w < w || t.h < h || t.format != depth.format()) {
        *slot = None;
        // Rounded up, so that a stroke does not need a new one for each step.
        let most = gpu.device.limits().max_texture_dimension_2d;
        *slot = Some(Tex::layer(&gpu.device, "filter layer", w.next_multiple_of(256).min(most.max(w)), h.next_multiple_of(256).min(most.max(h)), depth));
    }
}

impl Canvas {
    fn fx_layer(&self, n: &Node) -> Option<&Fx> {
        match n {
            Node::Layer(i) => self.layers[*i].adjust.as_ref().and_then(|a| a.fx()),
            _ => None,
        }
    }

    /// How far the filters among these nodes reach, one after the other.
    pub(crate) fn fx_reach(&self, nodes: &[Node]) -> i32 {
        nodes.iter().filter_map(|n| self.fx_layer(n)).map(|f| f.reach()).sum()
    }

    /// The same with those in groups.
    fn fx_reach_all(&self, nodes: &[Node]) -> i32 {
        self.fx_reach(nodes) + nodes.iter().map(|n| if let Node::Group(_, kids) = n { self.fx_reach_all(kids) } else { 0 }).sum::<i32>()
    }

    /// The part to draw for a node, when `left` is still to be filtered above it.
    pub(crate) fn fx_region(&self, region: IRect, left: i32) -> IRect {
        if left == 0 { region } else { grown(region, left, self.full()) }
    }

    /// Composes the document after a change inside `region`. Filters carry the change
    /// further, and need correct pixels around what they write.
    pub(crate) fn compose_changed(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, nodes: &[Node], region: IRect) {
        let full = self.full();
        let all = self.fx_reach_all(nodes);
        if all == 0 || region == full {
            self.final_idx = self.compose(gpu, enc, nodes, 0, region);
            return;
        }
        let mut out = grown(region, all, full);
        let mut drawn = grown(out, self.fx_reach(nodes), full);
        if area(&drawn) * 10 > area(&full) * 6 {
            (out, drawn) = (full, full);
        }
        // Around `out` only half of the layers get drawn: the picture there is put back.
        let mut t = self.fx_tmp.take().unwrap_or_default();
        let ring = drawn != out;
        if ring {
            fit(gpu, &mut t.ring, self.depth, drawn.x1 - drawn.x0, drawn.y1 - drawn.y0);
            if let Some(r) = &t.ring {
                gpu::copy_region(enc, &self.comp[self.final_idx].texture, (drawn.x0 as u32, drawn.y0 as u32), &r.texture, (0, 0), drawn.w(), drawn.h());
            }
        }
        self.fx_tmp.replace(Some(t));
        self.final_idx = self.compose(gpu, enc, nodes, 0, out);
        if let Some(r) = self.fx_tmp.borrow().as_ref().and_then(|t| t.ring.as_ref()).filter(|_| ring) {
            for s in [
                IRect::new(drawn.x0, drawn.y0, drawn.x1, out.y0),
                IRect::new(drawn.x0, out.y1, drawn.x1, drawn.y1),
                IRect::new(drawn.x0, out.y0, out.x0, out.y1),
                IRect::new(out.x1, out.y0, drawn.x1, out.y1),
            ] {
                if s.x1 > s.x0 && s.y1 > s.y0 {
                    let from = ((s.x0 - drawn.x0) as u32, (s.y0 - drawn.y0) as u32);
                    gpu::copy_region(enc, &r.texture, from, &self.comp[self.final_idx].texture, (s.x0 as u32, s.y0 as u32), s.w(), s.h());
                }
            }
        }
    }

    /// Draws what is below through the filter of layer `li` into `target`, inside `region`.
    /// False when the layer has none.
    pub(crate) fn compose_fx(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, li: usize, below: &wgpu::TextureView, target: &wgpu::TextureView, region: IRect) -> bool {
        let layer = &self.layers[li];
        let Some(f) = layer.adjust.as_ref().and_then(|a| a.fx()) else { return false };
        let (mut u, lmask) = self.layer_uniform(layer);
        u.flags |= cflag::HAS_BELOW | cflag::FILTERED | if lmask.is_some() { cflag::LMASK } else { 0 };
        if let Some((id, off)) = self.move_offset {
            if id == layer.id || self.is_inside(li, id) {
                u.offset = off;
            }
        }
        let base = self.clip_base(li).map(|b| {
            let (view, org) = self.shown(&self.layers[b]);
            u.flags |= cflag::CLIP;
            u.clip_off = org;
            view
        });
        let dims = [self.w as i32, self.h as i32];
        let w = (region.x1 - region.x0).max(1);
        let rows = fx::band_rows(f, w, dims).min((MOST / w).max(16));
        let mut t = self.fx_tmp.take().unwrap_or_default();
        let mut y = region.y0;
        while y < region.y1 {
            let r = IRect::new(region.x0, y, region.x1, (y + rows).min(region.y1));
            y = r.y1;
            fit(gpu, &mut t.band, self.depth, w, r.y1 - r.y0);
            let Some(band) = &t.band else { break };
            let input = Input { src: below, sel: None, map: None, dims, depth: self.depth, lock: false };
            fx::draw(gpu, enc, &mut t.small, f, &input, r, &Output { view: &band.view, format: band.format, at: [r.x0, r.y0] });
            u.pad = [r.x0, r.y0];
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, below, &band.view, base, lmask.map(|m| &m.view));
            let mut pass = gpu::load_pass(enc, target, "filter layer");
            pass.set_pipeline(gpu.comp_for(self.depth, layer.adjust.as_deref()));
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.set_scissor_rect(r.x0 as u32, r.y0 as u32, r.w(), r.h());
            pass.draw(0..3, 0..1);
            drop(pass);
            // Big pictures go to the card band by band, so none keeps it busy for long.
            if y < region.y1 || gpu.arena.room() < 64 {
                let done = std::mem::replace(enc, gpu.encoder("filter layer"));
                gpu.submit(done);
            }
        }
        self.fx_tmp.replace(Some(t));
        true
    }
}
