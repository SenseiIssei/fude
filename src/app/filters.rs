//! Filter, adjustment and liquify dialogs with their live preview.

use std::time::Instant;

use crate::canvas::Filter;
use crate::depth::Depth;
use crate::liquify;
use crate::raster;
use super::{App, Dialog, FilterKind, GRADIENT_MAPS, LiquifySession};

/// Output equals input: the channel tables levels leaves alone.
static IDENTITY_TABLE: [f32; 256] = {
    let mut t = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
};

impl App {
    /// The adjustment the open Levels, Curves or filter dialog stands for.
    fn adjust_from_dialog(&self) -> Option<crate::adjust::Adjust> {
        use crate::adjust::Adjust;
        Some(match &self.dialog {
            Dialog::Levels { v, .. } => Adjust::Levels(*v),
            Dialog::Curves { pts, .. } => Adjust::Curves(Box::new(pts.clone())),
            Dialog::Tint(a) => a.clone(),
            Dialog::Filter { kind, a, b, .. } => match kind {
                FilterKind::BrightContrast => Adjust::BrightContrast([*a, *b]),
                FilterKind::Posterize => Adjust::Posterize(a.round()),
                FilterKind::GradientMap => {
                    let k = (a.round().max(0.0) as usize).min(GRADIENT_MAPS.len() - 1);
                    let stops = match GRADIENT_MAPS[k].1 {
                        [] => vec![(0.0, self.color), (1.0, self.bg)],
                        s => s.to_vec(),
                    };
                    Adjust::GradientMap { preset: k as u8, reverse: *b > 0.5, stops }
                }
                _ => return None,
            },
            _ => return None,
        })
    }

    /// Opens the dialog of the active adjustment layer's settings.
    pub(super) fn edit_adjust(&mut self) {
        use crate::adjust::Adjust;
        let Some(a) = self.canvas.active_adjust().cloned() else {
            self.say("Pick an adjustment layer first");
            return;
        };
        if !a.editable() {
            self.say(format!("{} has no settings to change", a.name()));
            return;
        }
        let id = self.canvas.layers[self.canvas.active].id;
        // The histogram of the picture under the adjustment.
        let mut hist = || {
            let i = self.canvas.active;
            let v = std::mem::replace(&mut self.canvas.layers[i].visible, false);
            self.canvas.mark_all_dirty();
            let h = raster::histogram(&self.canvas.read_composite(&mut self.gpu));
            self.canvas.layers[i].visible = v;
            self.canvas.mark_all_dirty();
            h
        };
        self.dialog = match &a {
            Adjust::Levels(v) => Dialog::Levels { v: *v, hist: hist() },
            Adjust::Curves(c) => Dialog::Curves { pts: (**c).clone(), ch: 0, drag: None, hist: hist() },
            Adjust::BrightContrast([b, c]) => Dialog::Filter { kind: FilterKind::BrightContrast, a: *b, b: *c, c: 0.0 },
            Adjust::Posterize(n) => Dialog::Filter { kind: FilterKind::Posterize, a: *n, b: 0.0, c: 0.0 },
            Adjust::GradientMap { preset, reverse, .. } => Dialog::Filter { kind: FilterKind::GradientMap, a: *preset as f32, b: *reverse as u8 as f32, c: 0.0 },
            Adjust::Invert => return,
            _ => Dialog::Tint(a.clone()),
        };
        self.adj_old = Some((id, a));
    }

    /// Sends the liquify grid (the changed points, or all of it) to the GPU and redraws
    /// the warped layer.
    pub(crate) fn liquify_upload(&mut self, cells: Option<liquify::Cells>) {
        let Some(l) = self.liquify.as_mut() else { return };
        let c = cells.unwrap_or(l.field.all());
        l.field.bytes_of(c, &mut l.buf);
        let (gw, gh, cell) = (l.field.gw as u32, l.field.gh as u32, l.field.cell);
        let (x, y, w, h) = (c.i0 as u32, c.j0 as u32, (c.i1 - c.i0) as u32, (c.j1 - c.j0) as u32);
        self.canvas.set_liquify(&self.gpu, gw, gh, x, y, w, h, &l.buf);
        self.canvas.preview_filter(&mut self.gpu, Filter::Liquify { cell });
    }

    /// Liquify dabs from the last pen position to `d`; `held` also counts the time
    /// since the last dab (twirl, pinch, bloat and restore work while the pen rests).
    pub(crate) fn liquify_to(&mut self, d: [f32; 2]) {
        let Some(l) = self.liquify.as_mut() else { return };
        let Some(last) = l.last else { return };
        let now = Instant::now();
        let dt = now.duration_since(l.at).as_secs_f32();
        let delta = [d[0] - last[0], d[1] - last[1]];
        let dist = delta[0].hypot(delta[1]);
        let r = l.size * 0.5;
        let mut changed: Option<liquify::Cells> = None;
        if l.mode == liquify::Mode::Push {
            if dist < 0.5 {
                return;
            }
            // Short steps so a fast drag pushes smoothly instead of jumping.
            let n = (dist / (r * 0.2).max(1.0)).ceil().clamp(1.0, 64.0) as usize;
            for k in 1..=n {
                let t = k as f32 / n as f32;
                let c = [last[0] + delta[0] * t, last[1] + delta[1] * t];
                let step = [delta[0] / n as f32, delta[1] / n as f32];
                if let Some(cl) = l.field.dab(l.mode, c, r, l.strength, step, 0.0) {
                    changed = Some(changed.map_or(cl, |a| a.union(cl)));
                }
            }
        } else {
            if dt < 0.008 && dist < r * 0.1 {
                return;
            }
            changed = l.field.dab(l.mode, d, r, l.strength, delta, dt);
        }
        l.last = Some(d);
        l.at = now;
        if changed.is_some() {
            self.liquify_upload(changed);
        }
    }

    /// Ends the liquify window: `apply` bakes the warp into the layer as one step.
    pub fn liquify_done(&mut self, apply: bool) {
        let Some(l) = self.liquify.take() else { return };
        if apply && !l.field.is_identity() {
            self.canvas.apply_preview(&mut self.gpu, "Liquify");
        } else {
            self.canvas.cancel_preview();
        }
        self.dialog = Dialog::None;
    }

    /// Closes a Levels, Curves or filter dialog: `apply` keeps the change (with this
    /// history label), None puts back what was there.
    pub fn filter_done(&mut self, apply: Option<&'static str>) {
        match (self.adj_old.take(), apply) {
            (Some((id, old)), Some(_)) => self.canvas.commit_adjust(id, old),
            (Some((id, old)), None) => self.canvas.set_adjust(&self.gpu, id, old),
            (None, Some(label)) => self.canvas.apply_preview(&mut self.gpu, label),
            (None, None) => self.canvas.cancel_preview(),
        }
    }

    pub fn update_filter_preview(&mut self) {
        if let Some((id, _)) = self.adj_old {
            if let Some(a) = self.adjust_from_dialog() {
                self.canvas.set_adjust(&self.gpu, id, a);
            }
            return;
        }
        if let Dialog::Tint(a) = &self.dialog {
            use crate::adjust::{SHADE_CHANNELS, SHADE_HSL, SHADE_KEEP, SHADE_LUMA};
            self.canvas.set_adjust_lut(&self.gpu, a);
            let f = match a.shade() {
                s @ (SHADE_CHANNELS | SHADE_KEEP) => Filter::Lut { keep: s == SHADE_KEEP },
                SHADE_LUMA => Filter::GradientMap { steps: a.steps() },
                SHADE_HSL => {
                    let [hue, sat, light] = a.hsl();
                    Filter::HueSat { hue, sat, light }
                }
                shade => Filter::Rich { shade },
            };
            self.canvas.preview_filter(&mut self.gpu, f);
            return;
        }
        let fine = self.canvas.depth != Depth::U8;
        let lut = match &self.dialog {
            Dialog::Levels { v, .. } => {
                let t = raster::levels_table(*v);
                Some(raster::pack_lut(&t, [&IDENTITY_TABLE; 3], fine))
            }
            Dialog::Curves { pts, .. } => {
                let [m, r, g, b] = [0, 1, 2, 3].map(|k| raster::curve_table(&pts[k]));
                Some(raster::pack_lut(&m, [&r, &g, &b], fine))
            }
            _ => None,
        };
        if let Some(lut) = lut {
            self.canvas.set_lut(&self.gpu, &lut);
            self.canvas.preview_filter(&mut self.gpu, Filter::Lut { keep: false });
            return;
        }
        if let Dialog::Filter { kind: FilterKind::GradientMap, a, b, .. } = self.dialog {
            let k = (a.round().max(0.0) as usize).min(GRADIENT_MAPS.len() - 1);
            let stops: Vec<(f32, [f32; 3])> = match GRADIENT_MAPS[k].1 {
                [] => vec![(0.0, self.color), (1.0, self.bg)],
                s => s.to_vec(),
            };
            let lut = raster::gradient_table(&stops, b > 0.5);
            self.canvas.set_lut(&self.gpu, &lut);
            self.canvas.preview_filter(&mut self.gpu, Filter::GradientMap { steps: false });
            return;
        }
        if let Dialog::Filter { kind, a, b, c } = self.dialog {
            let f = match kind {
                FilterKind::MotionBlur => Filter::MotionBlur { angle: a.to_radians(), distance: b.max(1.0) },
                FilterKind::Noise => Filter::Noise { amount: a / 100.0, mono: b > 0.5, seed: c },
                FilterKind::Unsharp => Filter::Unsharp { radius: a.round().max(1.0) as i32, amount: b / 100.0, threshold: c / 255.0 },
                FilterKind::Pixelate => Filter::Pixelate { size: a.round().max(2.0) },
                FilterKind::GradientMap => return,
                FilterKind::BrightContrast => Filter::BrightContrast { bright: a / 100.0, contrast: b / 100.0 },
                FilterKind::Blur => Filter::Blur { radius: a.round().max(1.0) as i32 },
                FilterKind::Posterize => Filter::Posterize { levels: a.round() },
                FilterKind::Sharpen => Filter::Sharpen { amount: a },
            };
            self.canvas.preview_filter(&mut self.gpu, f);
        }
    }

    /// Opens the liquify dialog on the active layer.
    pub(super) fn liquify_open(&mut self) {
        if self.liquify.is_some() {
            return;
        }
        if self.canvas.active_hidden() {
            self.say("The active layer is hidden");
            return;
        }
        let field = liquify::Field::new(self.canvas.w, self.canvas.h);
        let size = (self.brush.size * 3.0).clamp(40.0, 400.0).round();
        self.liquify = Some(Box::new(LiquifySession { field, mode: liquify::Mode::Push, size, strength: 0.5, last: None, at: Instant::now(), buf: Vec::new() }));
        self.liquify_upload(None);
        self.dialog = Dialog::Liquify;
    }

    /// Opens the levels dialog.
    pub(super) fn levels_open(&mut self) {
        let hist = raster::histogram(&self.canvas.read_layer(&self.gpu, self.canvas.active));
        self.dialog = Dialog::Levels { v: [0.0, 255.0, 1.0, 0.0, 255.0], hist };
        self.update_filter_preview();
    }

    /// Opens the curves dialog.
    pub(super) fn curves_open(&mut self) {
        let hist = raster::histogram(&self.canvas.read_layer(&self.gpu, self.canvas.active));
        let line = vec![[0.0, 0.0], [1.0, 1.0]];
        self.dialog = Dialog::Curves { pts: [line.clone(), line.clone(), line.clone(), line], ch: 0, drag: None, hist };
        self.update_filter_preview();
    }

    /// Opens a filter dialog with its starting values.
    pub(super) fn filter_open(&mut self, kind: FilterKind) {
        let (a, b, c) = match kind {
            FilterKind::Blur => (4.0, 0.0, 0.0),
            FilterKind::Posterize => (6.0, 0.0, 0.0),
            FilterKind::Sharpen => (0.5, 0.0, 0.0),
            // Angle in degrees, distance in px.
            FilterKind::MotionBlur => (0.0, 20.0, 0.0),
            // Amount in %, 1 = grey noise, seed.
            FilterKind::Noise => (15.0, 1.0, (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1) % 997) as f32 + 1.0),
            // Radius px, amount %, threshold (0..255).
            FilterKind::Unsharp => (2.0, 100.0, 0.0),
            FilterKind::Pixelate => (8.0, 0.0, 0.0),
            // Preset index, reversed (1).
            FilterKind::GradientMap => (0.0, 0.0, 0.0),
            _ => (0.0, 0.0, 0.0),
        };
        self.dialog = Dialog::Filter { kind, a, b, c };
        self.update_filter_preview();
    }
}
