//! Drawing a frame: overlays, layer thumbnails and what goes to the graphics card.

use crate::gpu::{self, Tex, ViewUniform};
use crate::raster;
use crate::settings;
use super::{App, Drag, MASK_THUMB, NAV_SIZE, NAV_THUMB, Src, Thumb};

impl App {
    /// Overlay geometry for the UI: selection outlines and drag shapes in screen points.
    pub fn overlay_shapes(&self) -> (Vec<Vec<egui::Pos2>>, Vec<egui::Pos2>, bool) {
        let doc = self.doc_size();
        let ppp = self.ppp();
        let to = |d: &[f32; 2]| {
            let s = self.view.doc_to_screen(*d, doc);
            egui::pos2(s[0] / ppp, s[1] / ppp)
        };
        let mut outlines: Vec<Vec<egui::Pos2>> = self
            .canvas
            .sel
            .as_ref()
            .filter(|_| !self.canvas.qm_on)
            .map(|s| s.outlines.iter().map(|o| o.iter().map(|p| to(&self.sel_shown(*p))).collect()).collect())
            .unwrap_or_default();
        if let Some(v) = self.poly_overlay().or(self.mag.as_ref().map(|m| m.outline())) {
            return (outlines, v.iter().map(to).collect(), false);
        }
        if let Drag::SelBrush(p) = &self.drag {
            outlines.extend(p.live.iter().map(|o| o.iter().map(to).collect()));
        }
        let (active, closed) = match &self.drag {
            Drag::Shape { a, b, ellipse, .. } => {
                let poly = if *ellipse { raster::ellipse_poly(*a, *b) } else { raster::rect_poly(*a, *b) };
                (poly.iter().map(to).collect(), true)
            }
            Drag::Lasso { pts, .. } => (pts.iter().map(to).collect(), false),
            Drag::LassoFill { pts } => (pts.iter().map(to).collect(), true),
            Drag::Draw { a, b } if self.shape_fill || self.vector.shapes => (self.shape_path(*a, *b).iter().map(to).collect(), true),
            Drag::Comic { a, b, what } => {
                let (v, closed) = self.comic_outline(*a, *b, *what);
                (v.iter().map(to).collect(), closed)
            }
            Drag::Text(_) => match self.text_box() {
                Some((a, b)) => (raster::rect_poly(a, b).iter().map(to).collect(), true),
                None => (Vec::new(), false),
            },
            _ => (Vec::new(), false),
        };
        (outlines, active, closed)
    }

    pub fn stroking(&self) -> bool {
        matches!(self.drag, Drag::Stroke { .. })
    }

    pub fn sizing(&self) -> bool {
        matches!(self.drag, Drag::Size { .. })
    }

    pub fn dragging_view(&self) -> bool {
        matches!(self.drag, Drag::Pan { .. } | Drag::Rotate { .. } | Drag::Zoom { .. })
    }

    /// Where to draw the brush outline (screen px): the pen while drawing, else the hover.
    pub fn cursor_px(&self) -> Option<[f32; 2]> {
        if let Drag::Size { at, .. } = self.drag {
            return Some(at);
        }
        if self.drag_src == Some(Src::Pen) {
            return self.last_pen.map(|p| [p.x, p.y]);
        }
        self.hover
    }

    fn update_thumbs(&mut self, enc: &mut wgpu::CommandEncoder) {
        let mut ids: Vec<u64> = self.canvas.layers.iter().map(|l| l.id).collect();
        ids.extend(self.canvas.layers.iter().filter(|l| l.mask.is_some()).map(|l| l.id ^ MASK_THUMB));
        if (self.show_navigator || self.ui.nav_shown) && !self.ui_hidden {
            ids.push(NAV_THUMB);
        }
        let stale: Vec<u64> = self.thumbs.keys().filter(|k| !ids.contains(k)).copied().collect();
        for k in stale {
            if let Some(t) = self.thumbs.remove(&k) {
                self.renderer.free_texture(&t.id);
            }
        }
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let [tw, th] = self.ui.layers.thumb().map(|v| v as u32);
        // Another preview size was chosen: all of them are made anew.
        if self.thumbs.iter().any(|(k, t)| *k != NAV_THUMB && t.tex.h != th) {
            for (_, t) in self.thumbs.extract_if(|k, _| *k != NAV_THUMB) {
                self.renderer.free_texture(&t.id);
            }
        }
        let k = (w / tw as f32).max(h / th as f32);
        let stroke_layer = if self.stroking() { self.canvas.active_layer().map(|l| l.id) } else { None };
        let mut budget = 6;
        for i in 0..self.canvas.layers.len() {
            let l = &self.canvas.layers[i];
            // A pattern shows its tile.
            let tile = crate::fillui::tile_view(l, tw as f32, th as f32);
            let (pw, ph, k) = tile.unwrap_or((w, h, k));
            let pixels = l.pixels() || tile.is_some();
            if Some(l.id) == stroke_layer || budget == 0 || (!pixels && l.mask.is_none()) {
                continue;
            }
            let key = if pixels { l.id } else { l.id ^ MASK_THUMB };
            if self.thumbs.get(&key).map(|t| t.rev == l.rev).unwrap_or(false) {
                continue;
            }
            budget -= 1;
            // An adjustment layer shows an icon; only its mask gets a picture.
            if pixels {
                if !self.thumbs.contains_key(&l.id) {
                    let tex = Tex::new(
                        &self.gpu.device,
                        "thumb",
                        tw,
                        th,
                        gpu::THUMB_FORMAT,
                        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
                    self.thumbs.insert(l.id, Thumb { tex, id, rev: 0 });
                }
                // A layer kept small is drawn from its own corner, transparent around it.
                let full = self.canvas.is_full(i);
                let (o, size) = if full { ([0.0, 0.0], [pw, ph]) } else { ([l.origin[0] as f32, l.origin[1] as f32], [l.tex.w as f32, l.tex.h as f32]) };
                let u = ViewUniform {
                    m: [k, 0.0, 0.0, k],
                    t: [pw * 0.5 - k * tw as f32 * 0.5 - o[0], ph * 0.5 - k * th as f32 * 0.5 - o[1]],
                    doc_size: size,
                    paste: [0.16, 0.165, 0.18, if full { 1.0 } else { 0.0 }],
                    target_size: [tw as f32, th as f32],
                    scale: k,
                    checker: 4.0,
                };
                let off = self.gpu.arena.push(&u);
                let bind = self.gpu.view_bind(&l.tex.view);
                let t = self.thumbs.get_mut(&l.id).unwrap();
                t.rev = l.rev;
                let mut pass = gpu::load_pass(enc, &t.tex.view, "thumb");
                self.display.set_thumb(&mut pass, &self.gpu);
                pass.set_bind_group(0, &bind, &[off]);
                pass.draw(0..3, 0..1);
                drop(pass);
            }
            // The mask next to it, grey, square.
            if let Some(m) = &l.mask {
                let key = l.id ^ MASK_THUMB;
                if !self.thumbs.contains_key(&key) {
                    let tex = Tex::new(
                        &self.gpu.device,
                        "mask thumb",
                        th,
                        th,
                        gpu::THUMB_FORMAT,
                        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
                    self.thumbs.insert(key, Thumb { tex, id, rev: 0 });
                }
                let km = (w / th as f32).max(h / th as f32);
                let u = ViewUniform {
                    m: [km, 0.0, 0.0, km],
                    t: [w * 0.5 - km * th as f32 * 0.5, h * 0.5 - km * th as f32 * 0.5],
                    doc_size: [w, h],
                    paste: [0.0, 0.0, 0.0, 1.0],
                    target_size: [th as f32, th as f32],
                    scale: km,
                    checker: -1.0,
                };
                let off = self.gpu.arena.push(&u);
                let bind = self.gpu.view_bind(&m.view);
                let t = self.thumbs.get_mut(&key).unwrap();
                t.rev = l.rev;
                let mut pass = gpu::load_pass(enc, &t.tex.view, "mask thumb");
                pass.set_pipeline(&self.gpu.thumb_pipeline);
                pass.set_bind_group(0, &bind, &[off]);
                pass.draw(0..3, 0..1);
            }
        }
        // Navigator: the whole picture, redrawn after each change (not during a stroke).
        let rev = self.canvas.revision.wrapping_add(self.canvas.anim.as_ref().map_or(0, |a| (a.frame as u64) << 32));
        if ids.last() == Some(&NAV_THUMB) && self.thumbs.get(&NAV_THUMB).is_none_or(|t| t.rev != rev.wrapping_add(1)) && stroke_layer.is_none() {
            let [nw, nh] = NAV_SIZE;
            if !self.thumbs.contains_key(&NAV_THUMB) {
                let tex = Tex::new(
                    &self.gpu.device,
                    "navigator",
                    nw,
                    nh,
                    gpu::THUMB_FORMAT,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                );
                let id = self.renderer.register_native_texture(&self.gpu.device, &tex.view, wgpu::FilterMode::Linear);
                self.thumbs.insert(NAV_THUMB, Thumb { tex, id, rev: 0 });
            }
            let kn = (w / nw as f32).max(h / nh as f32);
            let u = ViewUniform {
                m: [kn, 0.0, 0.0, kn],
                t: [w * 0.5 - kn * nw as f32 * 0.5, h * 0.5 - kn * nh as f32 * 0.5],
                doc_size: [w, h],
                paste: crate::theme::editor_rgba(),
                target_size: [nw as f32, nh as f32],
                scale: kn,
                checker: 5.0,
            };
            let off = self.gpu.arena.push(&u);
            let bind = self.gpu.view_bind(&self.canvas.final_tex().view);
            let t = self.thumbs.get_mut(&NAV_THUMB).unwrap();
            t.rev = rev.wrapping_add(1);
            let mut pass = gpu::load_pass(enc, &t.tex.view, "navigator");
            self.display.set_thumb(&mut pass, &self.gpu);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
        if budget == 0 {
            self.window.request_redraw();
        }
    }

    /// Renders the canvas and the UI to the window.
    pub fn paint(&mut self, full: egui::FullOutput) {
        self.poll_saves();
        if self.needs_fit && self.canvas_rect.get().is_positive() {
            self.needs_fit = false;
            self.fit_view();
        }
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let (w, h) = (self.gpu.config.width, self.gpu.config.height);
                self.gpu.resize(w, h);
                self.window.request_redraw();
                self.skip_frame(full);
                return;
            }
            _ => {
                self.skip_frame(full);
                return;
            }
        };
        let target = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let size = [self.gpu.config.width, self.gpu.config.height];
        self.draw_frame(&target, size, full);
        crate::lat::mark(3);
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        crate::lat::mark(4);
        self.update_title();
    }

    /// Canvas view plus UI into any target of the surface format.
    pub fn draw_frame(&mut self, target: &wgpu::TextureView, size: [u32; 2], full: egui::FullOutput) {
        // Twirl, pinch, bloat and restore keep working while the pen rests, so frames
        // keep coming only while it is pressed.
        if let Some(d) = self.liquify.as_ref().filter(|l| l.mode.while_held()).and_then(|l| l.last) {
            self.liquify_to(d);
            self.window.request_redraw();
        }
        // A filter on a big picture goes on with its next part.
        if self.canvas.step_fx(&mut self.gpu) {
            self.window.request_redraw();
        }
        self.brush_rest();
        let mut enc = self.gpu.encoder("frame");
        if !self.home {
            if self.display.prepare(&self.gpu, &self.window, &self.canvas.profile) {
                // The small pictures and the swatches follow.
                self.thumbs.values_mut().for_each(|t| t.rev = u64::MAX);
                self.window.request_redraw();
            }
            self.canvas.render(&mut self.gpu, &mut enc);
            self.mixer_frame(&mut enc);
            if !self.playing() {
                self.update_thumbs(&mut enc);
            }
        }
        let bind = (!self.home).then(|| {
            let vu = self.view_uniform();
            (self.gpu.arena.push(&vu), self.gpu.view_bind(&self.canvas.final_tex().view))
        });
        let vu = self.view_uniform();
        let qm = if self.home { None } else { self.canvas.qm_prepare(&mut self.gpu, vu) };
        let film = if self.home { None } else { self.canvas.film_prepare(&mut self.gpu, vu) };
        // A second view: same composite, its own uniform, each pane cut to its rectangle.
        let ppp = self.ppp();
        let panes = if self.home { None } else { self.split_other() }.map(|(v, r)| {
            let u = self.view_uniform_of(&v);
            let a = crate::splitview::scissor(self.canvas_rect.get(), ppp, size);
            (self.gpu.arena.push(&u), crate::splitview::scissor(r, ppp, size), a)
        });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("view"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some((off, bind)) = &bind {
                self.display.set_view(&mut pass, &self.gpu);
                if let Some((off2, (x, y, w, h), _)) = panes.filter(|p| p.1 .2 > 0 && p.1 .3 > 0) {
                    pass.set_scissor_rect(x, y, w, h);
                    pass.set_bind_group(0, bind, &[off2]);
                    pass.draw(0..3, 0..1);
                }
                if let Some((_, _, (x, y, w, h))) = panes {
                    pass.set_scissor_rect(x, y, w.max(1), h.max(1));
                }
                pass.set_bind_group(0, bind, &[*off]);
                pass.draw(0..3, 0..1);
            }
            if let (Some((off, bind)), Some(f)) = (&film, self.canvas.film.as_ref()) {
                pass.set_pipeline(f.pipeline());
                pass.set_bind_group(0, bind, &[*off]);
                pass.draw(0..3, 0..1);
            }
            if let (Some((off, bind)), Some(pipe)) = (&qm, self.canvas.qm_pipe.as_ref()) {
                pass.set_pipeline(pipe.pipeline());
                pass.set_bind_group(0, bind, &[*off]);
                pass.draw(0..3, 0..1);
            }
        }

        let mut full = full;
        for (id, deltas) in full.textures_delta.set.drain() {
            for delta in &deltas {
                self.renderer.update_texture(&self.gpu.device, &self.gpu.queue, id, delta);
            }
        }
        let shapes = std::mem::take(&mut full.shapes);
        let jobs = self.ctx.tessellate(shapes, full.pixels_per_point);
        let sd = egui_wgpu::ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point: full.pixels_per_point,
        };
        let extra = self.renderer.update_buffers(&self.gpu.device, &self.gpu.queue, &mut enc, &jobs, &sd);
        {
            let mut pass = gpu::load_pass(&mut enc, target, "egui").forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &sd);
        }
        self.gpu.arena.flush(&self.gpu.queue);
        self.gpu.queue.submit(extra.into_iter().chain(std::iter::once(enc.finish())));
        for id in full.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
        if let Some(p) = self.thumb_due.take() {
            if self.persist && !self.home {
                self.write_thumb(settings::thumb_path(&p));
            }
        }
    }

    /// Keeps egui's textures in sync when a frame cannot be drawn.
    fn skip_frame(&mut self, mut full: egui::FullOutput) {
        for (id, deltas) in full.textures_delta.set.drain() {
            for delta in &deltas {
                self.renderer.update_texture(&self.gpu.device, &self.gpu.queue, id, delta);
            }
        }
        for id in full.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
    }
}
