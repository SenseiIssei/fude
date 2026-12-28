//! Selections, fills and the colour picker on the canvas.

use crate::canvas::StrokeStyle;
use crate::raster::{self, SelMode};
use super::App;

impl App {
    /// Selects by colour around a document point, combined with the current selection.
    pub(crate) fn magic_wand(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let (x, y) = (d[0].floor() as i32, d[1].floor() as i32);
        let px = if self.wand_merged || self.canvas.active_no_pixels() {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        };
        let new = raster::wand_mask(&px, self.canvas.w, self.canvas.h, x, y, self.wand_tolerance, self.wand_contiguous);
        drop(px);
        if let Some(new) = new {
            let mode = self.sel_mode_now();
            self.set_selection_mask(new, mode);
        }
    }

    /// Replaces or combines the selection with a mask; the ants follow the mask's edge.
    pub(crate) fn set_selection_mask(&mut self, new: Vec<u8>, mode: SelMode) {
        let base = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let mask = raster::combine(base, new, mode);
        let outlines = raster::mask_outline(&mask, self.canvas.w, self.canvas.h).unwrap_or_default();
        self.canvas.select(&self.gpu, mask, outlines, "Selection");
    }

    /// Grow (> 0), shrink (< 0) or feather (`soft`) the selection by `r` pixels.
    pub(crate) fn modify_selection(&mut self, r: f32, soft: bool) {
        let Some(s) = &self.canvas.sel else {
            self.say("Nothing is selected");
            return;
        };
        let (w, h) = (self.canvas.w, self.canvas.h);
        let mask = if soft { raster::feather_mask(&s.mask, w, h, r) } else { raster::grow_mask(&s.mask, w, h, r) };
        self.set_selection_mask(mask, SelMode::Replace);
        if self.canvas.sel.is_none() {
            self.say("The selection shrank to nothing");
        }
    }

    pub(crate) fn sel_mode_now(&self) -> SelMode {
        if self.mods.shift_key() && self.mods.alt_key() {
            SelMode::Intersect
        } else if self.mods.shift_key() {
            SelMode::Add
        } else if self.mods.alt_key() {
            SelMode::Subtract
        } else {
            self.sel_mode
        }
    }

    pub(crate) fn apply_selection(&mut self, poly: Vec<[f32; 2]>, mode: SelMode) {
        let mut new = raster::polygon_mask(self.canvas.w, self.canvas.h, &poly);
        self.pixel_mask(&mut new);
        let base = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let mut outlines = if mode == SelMode::Replace {
            Vec::new()
        } else {
            self.canvas.sel.as_ref().map(|s| s.outlines.clone()).unwrap_or_default()
        };
        let mask = raster::combine(base, new, mode);
        outlines.push(poly);
        self.canvas.select(&self.gpu, mask, outlines, "Selection");
    }

    pub(super) fn pick(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let merged = self.pick_merged || self.canvas.active_no_pixels();
        if let Some(c) = self.canvas.pick(&mut self.gpu, d[0].floor() as i32, d[1].floor() as i32, merged) {
            if c[3] > 0.0 {
                self.set_color([c[0], c[1], c[2]]);
            }
        }
    }

    pub(crate) fn flood_fill(&mut self, d: [f32; 2]) {
        let d = self.canvas.fold(d);
        let (x, y) = (d[0].floor() as i32, d[1].floor() as i32);
        if x < 0 || y < 0 || x >= self.canvas.w as i32 || y >= self.canvas.h as i32 {
            return;
        }
        if let Some(s) = &self.canvas.sel {
            if s.mask[(y as u32 * self.canvas.w + x as u32) as usize] == 0 {
                self.say("Click inside the selection to fill it");
                return;
            }
        }
        let pixels = if self.fill_merged {
            self.canvas.read_composite(&mut self.gpu)
        } else {
            self.canvas.read_layer(&self.gpu, self.canvas.active)
        };
        let sel = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let res = raster::flood_fill(&pixels, self.canvas.w, self.canvas.h, x, y, self.fill_tolerance, self.fill_gap, self.fill_expand, sel);
        drop(pixels);
        if let Some((r, cov)) = res {
            let style = StrokeStyle::plain(self.color, 1.0, false);
            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Fill");
            self.remember_color();
        }
    }

    /// Fills the inside of a drawn outline with the foreground colour, inside the
    /// selection when there is one. One history step.
    pub(crate) fn lasso_fill(&mut self, poly: &[[f32; 2]]) {
        if poly.len() < 3 {
            return;
        }
        let (w, h) = (self.canvas.w, self.canvas.h);
        let mut r = crate::canvas::IRect::EMPTY;
        for p in poly {
            r.add_circle(p[0], p[1], 1.0);
        }
        let r = r.intersect(&crate::canvas::IRect::full(w, h));
        if r.is_empty() {
            return;
        }
        let mut mask = raster::polygon_mask(w, h, poly);
        self.pixel_mask(&mut mask);
        let sel = self.canvas.sel.as_ref().map(|s| s.mask.as_slice());
        let (rw, rh) = (r.w() as usize, r.h() as usize);
        let mut cov = vec![0f32; rw * rh];
        let mut any = false;
        for y in 0..rh {
            for x in 0..rw {
                let i = (r.y0 as usize + y) * w as usize + r.x0 as usize + x;
                let mut c = mask[i] as f32 / 255.0;
                if let Some(s) = sel {
                    c *= s[i] as f32 / 255.0;
                }
                any |= c > 0.0;
                cov[y * rw + x] = c;
            }
        }
        drop(mask);
        if any {
            let style = StrokeStyle::plain(self.color, 1.0, false);
            self.canvas.apply_mask(&mut self.gpu, r, &cov, style, "Lasso fill");
            self.remember_color();
        }
    }

    /// Selects what is painted on the active layer.
    pub(super) fn select_layer_pixels(&mut self) {
        let i = self.canvas.active;
        if self.canvas.active_no_pixels() {
            self.say(self.no_pixels_msg());
        } else {
            let mask = self.canvas.alpha_mask(&self.gpu, i);
            let mode = self.sel_mode_now();
            self.set_selection_mask(mask, mode);
            if self.canvas.sel.is_none() {
                self.say("The layer is empty");
            }
        }
    }

    /// Selects the whole picture.
    pub(super) fn select_all(&mut self) {
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let mask = vec![255u8; (self.canvas.w * self.canvas.h) as usize];
        self.canvas.select(&self.gpu, mask, vec![vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]], "Select all");
    }

    /// Selects what was not selected.
    pub(super) fn invert_selection(&mut self) {
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let (mask, mut outlines) = match &self.canvas.sel {
            Some(s) => (s.mask.iter().map(|v| 255 - v).collect(), s.outlines.clone()),
            None => (vec![255u8; (self.canvas.w * self.canvas.h) as usize], Vec::new()),
        };
        outlines.push(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]);
        self.canvas.select(&self.gpu, mask, outlines, "Invert selection");
    }

    /// Switches the quick mask on or off.
    pub(super) fn toggle_quick_mask(&mut self) {
        if self.canvas.qm_on {
            self.canvas.quick_mask_off(&self.gpu);
        } else {
            self.poly = None;
            self.canvas.quick_mask_on(&self.gpu);
            self.say("Quick mask: paint black to take away, white to add, Q to go back");
        }
    }
}
