//! Free transform of the selection itself. The box is the one of the pixel transform; only
//! the outline moves while it is dragged, the mask follows once it is applied.

use super::{Canvas, IRect, XMode, Xform};
use crate::depth::Depth;
use crate::gpu::{Gpu, Tex};
use crate::raster;

/// Stands for the selection where a transform names its layer.
pub const SEL_XFORM: u64 = u64::MAX - 1;

impl Xform {
    /// A box over the part of a `w` pixels wide mask that `rect` holds.
    fn of_mask(gpu: &Gpu, mask: &[u8], w: u32, rect: IRect) -> Self {
        let part = (rect.y0..rect.y1).flat_map(|y| {
            let row = y as usize * w as usize;
            mask[row + rect.x0 as usize..row + rect.x1 as usize].iter().copied()
        });
        let src = Tex::layer(&gpu.device, "no pixels", 1, 1, Depth::U8);
        let mut x = Xform::of_shape(SEL_XFORM, src, rect);
        x.sel_mask = Some(part.collect());
        x.sourced = false;
        x
    }

    /// The lifted part of the selection where it is now, on a whole `w` x `h` mask.
    pub(super) fn mask_now(&self, w: u32, h: u32) -> Option<Vec<u8>> {
        let m = self.sel_mask.as_ref()?;
        if let Some(b) = &self.bend {
            return Some(b.mask(m, self.rect.w() as i32, self.rect.h() as i32, w, h));
        }
        let mut mask = vec![0u8; (w * h) as usize];
        let hinv = self.hinv();
        let (rw, rh) = (self.rect.w() as i32, self.rect.h() as i32);
        let b = self.bounds().intersect(&IRect::full(w, h));
        // Shrinking a lot would step over pixels: look at a few places in each.
        let n = ((1.0 / self.growth().max(0.05)).ceil() as i32).clamp(1, 8);
        for y in b.y0..b.y1 {
            for x in b.x0..b.x1 {
                let mut sum = 0.0;
                for k in 0..n * n {
                    let at = |k: i32| (k as f32 + 0.5) / n as f32;
                    let s = self.source_of([x as f32 + at(k % n), y as f32 + at(k / n)], &hinv);
                    sum += crate::selmath::at(m, rw, rh, s);
                }
                mask[(y as u32 * w + x as u32) as usize] = (sum / (n * n) as f32 + 0.5) as u8;
            }
        }
        Some(mask)
    }
}

impl Canvas {
    /// Puts the transform box around the selection. False when there is none.
    pub fn begin_sel_transform(&mut self, gpu: &Gpu) -> bool {
        if self.xform.is_some() || self.stroke.is_some() || self.preview.is_some() || self.qm_on {
            return false;
        }
        let Some(s) = &self.sel else { return false };
        let rect = s.bounds.intersect(&self.full());
        if rect.is_empty() {
            return false;
        }
        self.xform = Some(Xform::of_mask(gpu, &s.mask, self.w, rect));
        self.full_dirty = true;
        true
    }

    /// The transformed box becomes the selection, as one step.
    pub(super) fn apply_sel_transform(&mut self, gpu: &Gpu, x: Xform) {
        let same = x.identity() || (x.mode == XMode::Perspective && x.quad == x.corners());
        let Some(mask) = x.mask_now(self.w, self.h).filter(|_| !same) else { return };
        let outlines = raster::mask_outline(&mask, self.w, self.h).unwrap_or_default();
        self.select(gpu, mask, outlines, "Transform selection");
    }
}
