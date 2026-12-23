//! Selection changes as undo steps. Each step keeps only the rectangle where the mask
//! changed, plus the outlines from before, so a small selection costs little history.

use crate::canvas::{Canvas, IRect, Op, Selection};
use crate::gpu::Gpu;

/// The rectangle where two masks differ; `None` stands for no selection (all zero).
fn diff_rect(w: usize, h: usize, a: Option<&[u8]>, b: Option<&[u8]>) -> IRect {
    fn row(m: Option<&[u8]>, w: usize, y: usize) -> &[u8] {
        m.map_or(&[], |m| &m[y * w..(y + 1) * w])
    }
    let mut r = IRect::EMPTY;
    for y in 0..h {
        let (ra, rb) = (row(a, w, y), row(b, w, y));
        if ra == rb {
            continue;
        }
        let at = |s: &[u8], x: usize| s.get(x).copied().unwrap_or(0);
        let Some(x0) = (0..w).find(|&x| at(ra, x) != at(rb, x)) else { continue };
        let x1 = (0..w).rev().find(|&x| at(ra, x) != at(rb, x)).unwrap_or(x0);
        r = r.union(&IRect::new(x0 as i32, y as i32, x1 as i32 + 1, y as i32 + 1));
    }
    r
}

/// Copies the rectangle `r` out of a full mask (zeros without one).
fn cut(mask: Option<&[u8]>, w: usize, r: IRect) -> Vec<u8> {
    if r.is_empty() {
        return Vec::new();
    }
    let rw = r.w() as usize;
    let mut out = vec![0u8; rw * r.h() as usize];
    if let Some(m) = mask {
        for (i, line) in out.chunks_exact_mut(rw).enumerate() {
            let at = (r.y0 as usize + i) * w + r.x0 as usize;
            line.copy_from_slice(&m[at..at + rw]);
        }
    }
    out
}

impl Canvas {
    /// The selection there is; the clear film of quick mask is none.
    fn real_sel(&self) -> Option<&Selection> {
        self.sel.as_ref().filter(|_| !self.qm_blank)
    }

    /// The step that brings today's selection back once `new` has taken its place. None
    /// when they are the same.
    pub(crate) fn sel_op(&self, new: Option<&[u8]>) -> Option<Op> {
        let (w, h) = (self.w as usize, self.h as usize);
        let Some(s) = self.real_sel() else {
            // Nothing was selected: no pixels to keep.
            let some = new.is_some_and(|n| self.qm_on || n.iter().any(|&v| v != 0));
            return some.then(|| Op::SelMask { w: self.w, h: self.h, r: IRect::EMPTY, bytes: Vec::new(), outlines: Vec::new(), had: false });
        };
        let r = if new.is_some() { diff_rect(w, h, Some(&s.mask), new) } else { s.bounds.intersect(&self.full()) };
        if r.is_empty() && new.is_some() {
            return None;
        }
        Some(Op::SelMask { w: self.w, h: self.h, r, bytes: cut(Some(&s.mask), w, r), outlines: s.outlines.clone(), had: true })
    }

    /// Nothing is selected any more. In quick mask that is a clear film to paint on.
    pub(crate) fn sel_none(&mut self, gpu: &Gpu) {
        self.sel = None;
        if self.qm_on {
            self.set_selection(gpu, vec![255; (self.w * self.h) as usize], Vec::new());
            self.qm_blank = true;
        }
    }

    /// Sets the selection as one undo step named `label`. A mask equal to the current one
    /// only updates the outlines.
    pub fn select(&mut self, gpu: &Gpu, mask: Vec<u8>, outlines: Vec<Vec<[f32; 2]>>, label: &'static str) {
        let op = self.sel_op(Some(&mask));
        self.qm_blank = false;
        self.set_selection(gpu, mask, outlines);
        if let Some(op) = op {
            self.push_history(label, vec![op]);
        }
    }

    /// Drops the selection as an undo step.
    pub fn deselect(&mut self, gpu: &Gpu) {
        let Some(op) = self.sel_op(None) else { return };
        self.sel_none(gpu);
        self.push_history("Deselect", vec![op]);
    }

    /// Undo or redo of a selection step: swaps the stored rectangle and outlines with the
    /// current ones. A step from before the picture changed size does nothing.
    pub(crate) fn sel_swap(&mut self, gpu: &Gpu, op: Op) -> Option<Op> {
        let Op::SelMask { w, h, r, mut bytes, outlines, had } = op else { return Some(op) };
        if (w, h) != (self.w, self.h) {
            return Some(Op::SelMask { w, h, r, bytes, outlines, had });
        }
        let none = Op::SelMask { w, h, r: IRect::EMPTY, bytes: Vec::new(), outlines: Vec::new(), had: false };
        if !had {
            let back = self.sel_op(None);
            self.sel_none(gpu);
            return Some(back.unwrap_or(none));
        }
        let was = self.real_sel().is_some();
        let (tex, mut mask, cur_outlines) = match self.sel.take() {
            Some(Selection { tex, mask, outlines, .. }) if was => (Some(tex), mask, outlines),
            s => (s.map(|s| s.tex), vec![0u8; (w * h) as usize], Vec::new()),
        };
        if !r.is_empty() {
            let rw = r.w() as usize;
            for (i, line) in bytes.chunks_exact_mut(rw).enumerate() {
                let at = (r.y0 as usize + i) * w as usize + r.x0 as usize;
                mask[at..at + rw].swap_with_slice(line);
            }
        }
        if let Some(tex) = tex {
            self.sel = Some(Selection { tex, mask: Vec::new(), bounds: IRect::EMPTY, outlines: Vec::new() });
        }
        self.qm_blank = false;
        self.set_selection(gpu, mask, outlines);
        Some(if was { Op::SelMask { w, h, r, bytes, outlines: cur_outlines, had: true } } else { none })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changed_rectangle_is_all_that_is_kept() {
        let (w, h) = (8, 6);
        let a = vec![0u8; w * h];
        let mut b = a.clone();
        b[2 * w + 3] = 255;
        b[4 * w + 5] = 9;
        let r = diff_rect(w, h, Some(&a), Some(&b));
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (3, 2, 6, 5));
        assert_eq!(diff_rect(w, h, None, Some(&a)), IRect::EMPTY);
        assert_eq!(cut(Some(&b), w, r).len(), 9);
    }
}
