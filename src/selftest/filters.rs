//! Adjustments beyond a table per channel (rich.rs) and the filters (fx.rs).

use std::path::Path;
use std::sync::Arc;

use super::depth;
use crate::adjust::Adjust;
use crate::app::{Action, App, Dialog};
use crate::rich::{Cube, HueRange, Rich, HUES, LUMA_MIX};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

/// Red, green, blue, yellow, a dull red, dark, middle and light grey.
const SWATCHES: [[f32; 3]; 8] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.6, 0.4, 0.4], [0.2, 0.2, 0.2], [0.5, 0.5, 0.5], [0.8, 0.8, 0.8]];

fn near(a: [u8; 4], b: [i32; 3], by: i32) -> bool {
    (0..3).all(|k| (a[k] as i32 - b[k]).abs() <= by)
}

impl App {
    pub(super) fn filter_checks(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.rich_adjustments(dir, r, check);
        self.fx_checks(dir, r, check);
    }

    fn swatches(&mut self) {
        self.new_document(320, 40, None);
        for (k, c) in SWATCHES.into_iter().enumerate() {
            let x = k as f32 * 40.0;
            self.fill_rect([x, 0.0], [x + 40.0, 40.0], c);
        }
    }

    /// The adjustment on the pixels, through its window; what the swatches became.
    fn tinted(&mut self, a: &Adjust) -> [[u8; 4]; 8] {
        self.actions.push(Action::Tint(a.kind() as u8));
        self.test_frame();
        if let Dialog::Tint(d) = &mut self.dialog {
            *d = a.clone();
        }
        self.update_filter_preview();
        self.filter_done(Some(a.name()));
        self.dialog = Dialog::None;
        self.test_frame();
        std::array::from_fn(|k| self.layer_px(k as i32 * 40 + 20, 20))
    }

    fn rich_adjustments(&mut self, dir: &Path, r: &mut String, check: Check) {
        // Red and blue change places.
        let swap = "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";
        let swap = Rich::Lookup(Some(Arc::new(Cube::read("swap.cube", swap.as_bytes()).unwrap_or_else(|e| panic!("{e}")))));
        let mut greens = HUES.map(|at| HueRange { at, v: [0.0; 3] });
        greens[2].v = [120.0, 0.0, 0.0];
        let mut reds = [[0.0; 4]; 9];
        reds[0] = [100.0, 0.0, 0.0, 0.0];
        let mut mix = LUMA_MIX;
        mix[0] = 100.0;
        type Good = fn(&[[u8; 4]; 8]) -> bool;
        let hue = |colorize| Rich::Hue { all: [0.0; 3], colorize, tint: [240.0, 100.0, 0.0], ranges: if colorize { HUES.map(|at| HueRange { at, v: [0.0; 3] }) } else { greens } };
        let sets: [(Adjust, &str, Good); 11] = [
            (Adjust::Threshold(120.0), "threshold", |p| near(p[5], [0; 3], 0) && near(p[6], [255; 3], 0) && near(p[2], [0; 3], 0) && near(p[3], [255; 3], 0)),
            // Twice the light: 0.5 is 0.214 linear, 0.428 is 0.686.
            (Rich::Exposure([1.0, 0.0, 1.0]).simple(), "exposure", |p| near(p[6], [175; 3], 1) && near(p[5], [73; 3], 1) && near(p[0], [255, 0, 0], 1)),
            // Colour grows, most where there is little; greys and full colours stay.
            (Rich::Vibrance([100.0, 0.0]).simple(), "vibrance", |p| near(p[6], [128; 3], 1) && near(p[2], [0, 0, 255], 1) && p[4][0] > 158 && p[4][1] < 100),
            (Rich::Vibrance([0.0, -100.0]).simple(), "vibrance", |p| p.iter().all(|c| c[0] == c[1] && c[1] == c[2])),
            (Rich::Mixer { rows: [[0.0, 100.0, 0.0, 0.0], [100.0, 0.0, 0.0, 0.0], [0.0, 0.0, 100.0, 10.0]], mono: false }.simple(), "channel mixer", |p| near(p[0], [0, 255, 26], 1) && near(p[1], [255, 0, 26], 1)),
            (Rich::Mixer { rows: [[50.0, 50.0, 0.0, 0.0], [0.0; 4], [0.0; 4]], mono: true }.simple(), "channel mixer", |p| near(p[0], [128; 3], 1) && near(p[2], [0; 3], 1) && near(p[3], [255; 3], 1)),
            // All of the cyan in red: no red is left, nothing else moves.
            (Rich::Selective { v: reds, absolute: true }.simple(), "selective colour", |p| near(p[0], [0; 3], 1) && near(p[1], [0, 255, 0], 0) && near(p[6], [128; 3], 1)),
            (Rich::BlackWhite { mix, tint: None }.simple(), "black and white", |p| near(p[0], [255; 3], 1) && near(p[1], [150; 3], 1) && near(p[6], [128; 3], 1)),
            // Only greens turn, to blue.
            (hue(false).simple(), "hue range", |p| near(p[1], [0, 0, 255], 1) && near(p[0], [255, 0, 0], 0) && near(p[2], [0, 0, 255], 0) && near(p[6], [128; 3], 1)),
            (hue(true).simple(), "colorize", |p| near(p[6], [0, 0, 255], 2) && p[5][2] > 90 && p[5][0] == 0),
            (swap.simple(), "colour lookup", |p| near(p[0], [0, 0, 255], 1) && near(p[2], [255, 0, 0], 1) && near(p[4], [102, 102, 153], 1) && near(p[6], [128; 3], 1)),
        ];
        for (n, (a, name, good)) in sets.into_iter().enumerate() {
            self.swatches();
            let px0: [[u8; 4]; 8] = std::array::from_fn(|k| self.layer_px(k as i32 * 40 + 20, 20));
            let steps = self.canvas.undo.len();
            let px = self.tinted(&a);
            check(r, good(&px), &format!("{name} changes the pixels as it should ({n}: {px:?})"));
            let mut ok = self.canvas.undo.len() == steps + 1 && self.canvas.undo.last().map(|e| e.label) == Some(a.name());
            self.actions.push(Action::Undo);
            self.test_frame();
            ok &= std::array::from_fn::<_, 8, _>(|k| self.layer_px(k as i32 * 40 + 20, 20)) == px0;
            check(r, ok, &format!("{name} is one undo step"));
            // As a layer: the window opens, the picture is the same, half of it with half the opacity.
            self.actions.push(Action::NewAdjust(a.kind() as u8));
            self.test_frame();
            let open = matches!(self.dialog, Dialog::Tint(_));
            if let Dialog::Tint(d) = &mut self.dialog {
                *d = a.clone();
            }
            self.update_filter_preview();
            let _ = self.shot(&dir.join(format!("adjust_{n}.png")));
            self.filter_done(Some("Adjustment settings"));
            self.dialog = Dialog::None;
            self.test_frame();
            let see = |s: &mut Self| -> [[u8; 4]; 8] { std::array::from_fn(|k| s.comp_px(k as i32 * 40 + 20, 20)) };
            let same = |a: &[[u8; 4]; 8], b: &[[u8; 4]; 8], by: u8| a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= by);
            let shown = see(self);
            check(r, open && same(&shown, &px, 1), &format!("{name} as a layer shows the same ({n}: {shown:?})"));
            let path = dir.join(format!("adjust_{n}.fude"));
            let mut ok = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
            let psd = dir.join(format!("adjust_{n}.psd"));
            let merged = self.canvas.read_composite_raw(&mut self.gpu);
            ok &= crate::io::export_psd(&psd, &self.collect_doc(), merged).is_ok();
            self.open_path(path);
            self.test_frame();
            ok &= see(self) == shown && self.canvas.layers.iter().any(|l| l.adjust.as_deref() == Some(&a));
            check(r, ok, &format!("{name} comes back from .fude ({n})"));
            self.open_path(psd);
            self.test_frame();
            let back = see(self);
            let ok = same(&back, &shown, 1) && self.canvas.layers.iter().any(|l| l.adjust.as_ref().is_some_and(|b| b.kind() == a.kind()));
            check(r, ok, &format!("{name} comes back from PSD ({n}: {back:?})"));
            // Merged down it stays what it was.
            let i = self.canvas.layers.iter().position(|l| l.adjust.is_some()).unwrap_or(0);
            self.canvas.active = i;
            self.actions.push(Action::MergeDown);
            self.test_frame();
            let merged = see(self);
            check(r, same(&merged, &shown, 1) && !self.canvas.layers.iter().any(|l| l.adjust.is_some()), &format!("{name} merges down ({n})"));
        }
        // In 32 bit light above white survives exposure down and up again.
        if depth() == crate::depth::Depth::F32 {
            self.swatches();
            let up = self.tinted(&Rich::Exposure([3.0, 0.0, 1.0]).simple());
            let down = self.tinted(&Rich::Exposure([-3.0, 0.0, 1.0]).simple());
            check(r, near(up[7], [255; 3], 0) && near(down[7], [204; 3], 1), &format!("32 bit keeps light above white ({:?} {:?})", up[7], down[7]));
        }
    }
}
