//! Reference image: a picture to paint from, in the dock's "Reference" tab. Nothing is
//! loaded until one is opened; it is scaled down to at most `MAX_SIDE` pixels and
//! everything is freed when it is closed. A click or drag on the picture picks its colour.

use std::path::Path;

use egui::{pos2, vec2, Color32, CursorIcon, Rect, Sense};

use crate::theme::Tip;

use crate::app::App;

/// Longest side kept in memory. Enough for a window beside the canvas.
pub const MAX_SIDE: u32 = 1536;

pub struct Reference {
    pub name: String,
    pub w: u32,
    pub h: u32,
    /// Straight RGB, for the eyedropper.
    rgb: Vec<u8>,
    tex: egui::TextureHandle,
    /// Where the picture was drawn last frame, in points.
    pub rect: Rect,
}

/// Fits (w, h) inside `max` on its longest side, keeping the aspect.
pub fn fit_size(w: u32, h: u32, max: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= max {
        return (w, h);
    }
    let k = max as f64 / long as f64;
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

/// Colour at (u, v) in 0..1 of a straight RGB picture.
pub fn color_at(rgb: &[u8], w: u32, h: u32, u: f32, v: f32) -> [f32; 3] {
    let x = ((u * w as f32) as i64).clamp(0, w as i64 - 1) as usize;
    let y = ((v * h as f32) as i64).clamp(0, h as i64 - 1) as usize;
    let i = (y * w as usize + x) * 3;
    [rgb[i] as f32 / 255.0, rgb[i + 1] as f32 / 255.0, rgb[i + 2] as f32 / 255.0]
}

impl Reference {
    /// Decodes a picture file and scales it down to `MAX_SIDE`.
    pub fn load(ctx: &egui::Context, path: &Path) -> Result<Self, String> {
        let img = if crate::io::is_tiff(path) {
            let (w, h, mut px) = crate::tiff::load(path)?;
            crate::io::unpremultiply(&mut px);
            image::RgbaImage::from_raw(w, h, px).ok_or("the picture is damaged")?.into()
        } else {
            image::open(path).map_err(|e| e.to_string())?
        };
        let (w, h) = fit_size(img.width(), img.height(), MAX_SIDE);
        let img = if (w, h) == (img.width(), img.height()) { img } else { img.resize_exact(w, h, image::imageops::FilterType::Triangle) };
        let name = crate::io::file_stem(path);
        Ok(Self::from_rgba(ctx, name, w, h, img.into_rgba8().into_raw()))
    }

    /// Straight RGBA, already at most `MAX_SIDE`. Transparent parts show on white.
    pub fn from_rgba(ctx: &egui::Context, name: String, w: u32, h: u32, mut rgba: Vec<u8>) -> Self {
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for p in rgba.chunks_exact_mut(4) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            p[3] = 255;
            rgb.extend_from_slice(&p[..3]);
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        drop(rgba);
        let tex = ctx.load_texture("reference", image, egui::TextureOptions::LINEAR);
        Self { name, w, h, rgb, tex, rect: Rect::NOTHING }
    }

    pub fn color_at(&self, u: f32, v: f32) -> [f32; 3] {
        color_at(&self.rgb, self.w, self.h, u, v)
    }
}

impl App {
    pub fn open_reference(&mut self, path: &Path) {
        // The old picture goes first, so two never sit in memory at once.
        self.reference = None;
        match Reference::load(&self.ctx, path) {
            Ok(r) => {
                self.say(format!("Reference: {} ({} x {})", r.name, r.w, r.h));
                self.reference = Some(r);
                self.ui.dock.show(crate::ui::Pane::Reference);
            }
            Err(e) => self.say(format!("Could not open the reference image: {e}")),
        }
    }

    /// The dock tab: the picture fitted to the tab's width, or a button to open one.
    pub(crate) fn reference_pane(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.reference.as_mut() else {
            ui.label(egui::RichText::new("A picture to paint from. Click it to pick a colour.").color(crate::theme::th().text_dim));
            ui.add_space(4.0);
            if crate::theme::button(ui, "Open image...").clicked() {
                self.actions.push(crate::app::Action::OpenReference);
            }
            return;
        };
        let mut close = false;
        let mut picked = None;
        ui.horizontal(|ui| {
            if crate::theme::button(ui, "Open...").tip("Another picture in place of this one").clicked() {
                self.actions.push(crate::app::Action::OpenReference);
            }
            close = crate::theme::button(ui, "Close").tip("Frees the picture").clicked();
        });
        let w = ui.available_width().max(60.0);
        let aspect = r.w as f32 / r.h as f32;
        let (rect, resp) = ui.allocate_exact_size(vec2(w, (w / aspect).min(320.0)), Sense::click_and_drag());
        let fit = (rect.width() / r.w as f32).min(rect.height() / r.h as f32);
        let rect = Rect::from_center_size(rect.center(), vec2(r.w as f32, r.h as f32) * fit);
        ui.painter().image(r.tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        r.rect = rect;
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos().filter(|p| rect.contains(*p)) {
                picked = Some(r.color_at((p.x - rect.min.x) / rect.width(), (p.y - rect.min.y) / rect.height()));
            }
        }
        resp.tip("Click or drag to pick a colour");
        ui.add(egui::Label::new(egui::RichText::new(format!("{}  {} x {} px", r.name, r.w, r.h)).color(crate::theme::th().text_dim)).truncate());
        if let Some(c) = picked {
            self.set_color(c);
        }
        if close {
            // Frees the picture and its texture.
            self.reference = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_pictures_shrink_to_the_limit_keeping_their_shape() {
        assert_eq!(fit_size(800, 600, 1536), (800, 600));
        assert_eq!(fit_size(6000, 4000, 1536), (1536, 1024));
        assert_eq!(fit_size(1000, 5000, 1536), (307, 1536));
        assert_eq!(fit_size(100_000, 10, 1536), (1536, 1));
    }

    #[test]
    fn colour_lookup_maps_the_unit_square_onto_pixels() {
        // 2 x 1: red, blue.
        let rgb = [255, 0, 0, 0, 0, 255];
        assert_eq!(color_at(&rgb, 2, 1, 0.1, 0.5), [1.0, 0.0, 0.0]);
        assert_eq!(color_at(&rgb, 2, 1, 0.9, 0.5), [0.0, 0.0, 1.0]);
        // Out of range clamps to the edge.
        assert_eq!(color_at(&rgb, 2, 1, 1.5, -1.0), [0.0, 0.0, 1.0]);
        assert_eq!(color_at(&rgb, 2, 1, -0.5, 2.0), [1.0, 0.0, 0.0]);
    }
}
