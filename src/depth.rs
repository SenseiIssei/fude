//! Bits per channel. A document's layers hold 8 bit, 16 bit or 32 bit float; masks and the
//! selection stay at 8 bit. On the CPU pixels are plain bytes, premultiplied RGBA with the
//! channels in the machine's own byte order; whoever only looks at a picture gets them in
//! 8 bit (`Gpu::read_rgba`), whoever changes one works at its own depth.

use crate::canvas::{Canvas, IRect, Op};
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Depth {
    #[default]
    U8,
    U16,
    /// Keeps the document's curve, and values above 1.
    F32,
}

impl Depth {
    pub const ALL: [Depth; 3] = [Depth::U8, Depth::U16, Depth::F32];

    pub fn bits(self) -> u32 {
        [8, 16, 32][self as usize]
    }

    pub fn from_bits(b: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.bits() == b)
    }

    pub fn name(self) -> &'static str {
        ["8 bit", "16 bit", "32 bit float"][self as usize]
    }

    /// Bytes of one pixel.
    pub fn bytes(self) -> usize {
        self.bits() as usize / 2
    }

    pub fn format(self) -> wgpu::TextureFormat {
        [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba16Unorm, wgpu::TextureFormat::Rgba32Float][self as usize]
    }

    /// The depth of a layer's texture. Everything else counts as 8 bit.
    pub fn of(f: wgpu::TextureFormat) -> Self {
        Self::ALL.into_iter().find(|d| d.format() == f).unwrap_or_default()
    }

    /// One pixel's channels, 1 is full.
    #[inline]
    pub fn get(self, p: &[u8]) -> [f32; 4] {
        std::array::from_fn(|k| match self {
            Depth::U8 => p[k] as f32 / 255.0,
            Depth::U16 => u16::from_ne_bytes([p[k * 2], p[k * 2 + 1]]) as f32 / 65535.0,
            Depth::F32 => f32::from_ne_bytes([p[k * 4], p[k * 4 + 1], p[k * 4 + 2], p[k * 4 + 3]]),
        })
    }

    #[inline]
    pub fn put(self, p: &mut [u8], v: [f32; 4]) {
        for (k, v) in v.into_iter().enumerate() {
            match self {
                Depth::U8 => p[k] = (v * 255.0 + 0.5) as u8,
                Depth::U16 => p[k * 2..k * 2 + 2].copy_from_slice(&((v * 65535.0 + 0.5) as u16).to_ne_bytes()),
                Depth::F32 => p[k * 4..k * 4 + 4].copy_from_slice(&v.to_ne_bytes()),
            }
        }
    }

    /// A table of colours (four values each) as pixels.
    pub fn pack(self, t: &[f32]) -> Vec<u8> {
        if self == Depth::U8 {
            return t.iter().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
        }
        let mut out = vec![0u8; t.len() / 4 * self.bytes()];
        for (p, c) in out.chunks_exact_mut(self.bytes()).zip(t.chunks_exact(4)) {
            self.put(p, [c[0], c[1], c[2], c[3]]);
        }
        out
    }

    /// Changes every pixel.
    pub fn map(self, px: &mut [u8], f: impl Fn([f32; 4]) -> [f32; 4] + Sync) {
        let n = self.bytes();
        crate::icc::in_parallel(px, n, |px| px.chunks_exact_mut(n).for_each(|p| self.put(p, f(self.get(p)))));
    }

    /// Appends pixels of this depth to `out` in another one. Colours a float picture has
    /// beyond full are cut off when the target has no room for them.
    pub fn cast(self, px: &[u8], to: Depth, out: &mut Vec<u8>) {
        if self == to {
            return out.extend_from_slice(px);
        }
        out.reserve(px.len() / self.bytes() * to.bytes());
        let mut p = [0u8; 16];
        for s in px.chunks_exact(self.bytes()) {
            let mut v = self.get(s);
            if self == Depth::F32 {
                // Not `clamp`: a value that is not a number has to come out as nothing.
                v[3] = v[3].max(0.0).min(1.0);
                (0..3).for_each(|k| v[k] = v[k].max(0.0).min(v[3]));
            }
            to.put(&mut p, v);
            out.extend_from_slice(&p[..to.bytes()]);
        }
    }

    pub fn converted(self, px: Vec<u8>, to: Depth) -> Vec<u8> {
        if self == to {
            return px;
        }
        let mut out = Vec::new();
        self.cast(&px, to, &mut out);
        out
    }

    /// Colours as they are without their transparency, and back.
    pub fn unpremultiply(self, px: &mut [u8]) {
        match self {
            Depth::U8 => crate::io::unpremultiply(px),
            _ => self.map(px, |[r, g, b, a]| {
                let top = if self == Depth::F32 { f32::MAX } else { 1.0 };
                if a > 0.0 { [(r / a).min(top), (g / a).min(top), (b / a).min(top), a] } else { [0.0; 4] }
            }),
        }
    }

    pub fn premultiply(self, px: &mut [u8]) {
        match self {
            Depth::U8 => crate::io::premultiply(px),
            _ => self.map(px, |[r, g, b, a]| [r * a, g * a, b * a, a]),
        }
    }

    /// Premultiplied pixels as 16 bit ones that are not, for a PNG.
    pub fn straight16(self, px: Vec<u8>) -> Vec<u8> {
        let plain = |[r, g, b, a]: [f32; 4]| if a > 0.0 { [(r / a).clamp(0.0, 1.0), (g / a).clamp(0.0, 1.0), (b / a).clamp(0.0, 1.0), a.min(1.0)] } else { [0.0; 4] };
        if self == Depth::U16 {
            let mut px = px;
            self.map(&mut px, plain);
            return px;
        }
        let mut out = vec![0u8; px.len() / self.bytes() * 8];
        for (o, p) in out.chunks_exact_mut(8).zip(px.chunks_exact(self.bytes())) {
            Depth::U16.put(o, plain(self.get(p)));
        }
        out
    }

    /// Makes pixels fully opaque.
    pub fn set_alpha(self, px: &mut [u8]) {
        let n = self.bytes();
        let one: &[u8] = match self {
            Depth::U8 | Depth::U16 => &[255; 2],
            Depth::F32 => &1f32.to_ne_bytes(),
        };
        px.chunks_exact_mut(n).for_each(|p| p[n / 4 * 3..].copy_from_slice(&one[..n / 4]));
    }

    /// Whether a pixel has any coverage.
    #[inline]
    fn covered(self, p: &[u8]) -> bool {
        match self {
            Depth::U8 => p[3] != 0,
            Depth::U16 => p[6] != 0 || p[7] != 0,
            Depth::F32 => self.get(p)[3] > 0.0,
        }
    }

    /// The box around every pixel with some coverage, in a picture `w` pixels wide.
    pub fn bounds(self, px: &[u8], w: u32) -> IRect {
        let n = self.bytes();
        let mut r = IRect::EMPTY;
        for (y, row) in px.chunks_exact(w as usize * n).enumerate() {
            if let Some(x0) = row.chunks_exact(n).position(|p| self.covered(p)) {
                let x1 = row.chunks_exact(n).rposition(|p| self.covered(p)).unwrap_or(x0);
                r = r.union(&IRect::new(x0 as i32, y as i32, x1 as i32 + 1, y as i32 + 1));
            }
        }
        r
    }

    /// Takes over a changed 8 bit copy of these pixels: what looks the same in 8 bit keeps
    /// its finer value.
    pub fn take_changes(self, px: &mut [u8], new: &[u8]) {
        let mut was = Vec::with_capacity(4);
        for (p, n) in px.chunks_exact_mut(self.bytes()).zip(new.chunks_exact(4)) {
            was.clear();
            self.cast(p, Depth::U8, &mut was);
            if was != n {
                self.put(p, Depth::U8.get(n));
            }
        }
    }
}

/// What was copied from a document of more than 8 bits. The clipboard only takes 8, so the
/// fine pixels wait here and are used while the clipboard still holds the same picture.
pub struct Copied {
    hash: u64,
    depth: Depth,
    profile: crate::icc::DocProfile,
    /// Premultiplied.
    px: Vec<u8>,
}

impl Copied {
    pub fn new(clip: &[u8], depth: Depth, profile: crate::icc::DocProfile, px: Vec<u8>) -> Self {
        Self { hash: hash(clip), depth, profile, px }
    }

    /// The pixels for a document, when the clipboard's `clip` is still their 8 bit copy.
    pub fn take(&self, clip: &[u8], to: Depth, profile: &crate::icc::DocProfile) -> Option<Vec<u8>> {
        if to == Depth::U8 || clip.len() / 4 != self.px.len() / self.depth.bytes() || hash(clip) != self.hash {
            return None;
        }
        let mut px = self.depth.converted(self.px.clone(), to);
        crate::icc::convert_pixels(&mut px, to, &self.profile, profile).ok()?;
        Some(px)
    }
}

/// Clear pixels count as the same whatever colour the clipboard gave them.
fn hash(px: &[u8]) -> u64 {
    px.chunks_exact(4).fold(0xcbf2_9ce4_8422_2325, |h, p| {
        let v = if p[3] == 0 { 0 } else { u32::from_ne_bytes([p[0], p[1], p[2], p[3]]) };
        (h ^ v as u64).wrapping_mul(0x0100_0000_01b3).rotate_left(23)
    })
}

// ---------- the document ----------

/// Why a document with an animation stays at 8 bit.
pub const ANIMATED: &str = "Animation works in 8 bit. Stop animating the layers first (timeline)";

impl Canvas {
    /// `copy_pixels` as straight 8 bit RGBA, for pictures that leave the document.
    pub fn copy_straight(&mut self, gpu: &mut Gpu, merged: bool) -> Option<(IRect, Vec<u8>)> {
        let (r, px) = self.copy_pixels(gpu, merged)?;
        let mut px = self.depth.converted(px, Depth::U8);
        crate::io::unpremultiply(&mut px);
        Some((r, px))
    }

    /// The bit depth of every layer as one undo step. The numbers keep their meaning, the
    /// profile stays. Works on the graphics card, layer by layer.
    pub fn convert_depth(&mut self, gpu: &mut Gpu, to: Depth) -> Result<(), &'static str> {
        if to == self.depth {
            return Ok(());
        }
        if self.animated() {
            return Err(ANIMATED);
        }
        let mut old = Vec::with_capacity(self.layers.len());
        for i in 0..self.layers.len() {
            if !self.layers[i].pixels() {
                continue;
            }
            let src = &self.layers[i].tex;
            let tex = Tex::layer(&gpu.device, "layer", src.w, src.h, to);
            let off = gpu.arena.push(&CompUniform {
                color: [0.0; 4],
                layer_opacity: 1.0,
                stroke_opacity: 0.0,
                mode: 0,
                flags: cflag::OUT_LAYER | if self.depth == Depth::F32 { cflag::CUT } else { 0 },
                offset: [0, 0],
                origin: [0, 0],
                clip_off: [0, 0],
                pad: [0, 0],
            });
            let bind = self.comp_bind(gpu, &gpu.white.view, &src.view, None, None);
            let mut enc = gpu.encoder("bit depth");
            {
                let mut pass = gpu::load_pass(&mut enc, &tex.view, "bit depth");
                pass.set_pipeline(&gpu.pipes(to).comp);
                pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
                pass.set_bind_group(1, &bind, &[]);
                pass.draw(0..3, 0..1);
            }
            gpu.submit(enc);
            let l = &mut self.layers[i];
            l.rev += 1;
            old.push((l.id, std::mem::replace(&mut l.tex, tex), l.origin));
        }
        let was = self.depth;
        self.set_depth(gpu, to);
        self.push_history("Convert bit depth", vec![Op::Depth { depth: was, texs: old }]);
        Ok(())
    }

    /// Undo or redo of `convert_depth`: puts the layers of the other depth back.
    pub(crate) fn swap_depth(&mut self, gpu: &Gpu, depth: Depth, texs: Vec<(u64, Tex, [i32; 2])>) -> Op {
        let mut old = Vec::with_capacity(texs.len());
        for (id, tex, origin) in texs {
            let Some(i) = self.index_of(id) else { continue };
            let l = &mut self.layers[i];
            old.push((id, std::mem::replace(&mut l.tex, tex), std::mem::replace(&mut l.origin, origin)));
            l.rev += 1;
            // The file may have changed since these pixels were made.
            if let Some(crate::source::Source::File(f)) = l.source.as_deref_mut() {
                f.stale = true;
            }
        }
        let was = self.depth;
        self.set_depth(gpu, depth);
        Op::Depth { depth: was, texs: old }
    }

    /// Lets go of every working texture of the old depth and makes the lasting ones anew.
    fn set_depth(&mut self, gpu: &Gpu, depth: Depth) {
        self.depth = depth;
        self.renew_working(gpu);
        self.style_tmp = None;
        for i in 0..self.layers.len() {
            self.write_adjust(gpu, i);
            self.write_fill(gpu, i);
            if let Some(s) = &mut self.layers[i].style {
                s.free();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_a_number_comes_out_as_nothing() {
        let mut px = Vec::new();
        for v in [f32::NAN, f32::NAN, f32::NAN, f32::NAN, 0.5, f32::NAN, 9.0, 0.5, 1.0, 0.0, 0.0, f32::INFINITY] {
            px.extend(v.to_ne_bytes());
        }
        assert_eq!(Depth::F32.converted(px, Depth::U8), [0, 0, 0, 0, 128, 0, 128, 128, 255, 0, 0, 255]);
    }

    #[test]
    fn every_8_bit_value_survives_the_trip() {
        let px: Vec<u8> = (0..=255u8).flat_map(|v| [v, v / 2, 0, 255]).collect();
        for d in Depth::ALL {
            let deep = Depth::U8.converted(px.clone(), d);
            assert_eq!(deep.len(), 256 * d.bytes());
            assert_eq!(d.converted(deep, Depth::U8), px, "{}", d.name());
        }
        // 16 bit full scale is 257 times 8 bit, and float holds every 16 bit step.
        let mid = Depth::U8.converted(vec![128, 1, 255, 255], Depth::U16);
        assert_eq!(bytemuck::pod_collect_to_vec::<u8, u16>(&mid), [128 * 257, 257, 65535, 65535]);
        let all: Vec<u8> = (0..=65535u16).flat_map(|v| [v, v, v, 65535]).flat_map(|v| v.to_ne_bytes()).collect();
        let f = Depth::U16.converted(all.clone(), Depth::F32);
        assert!(Depth::F32.converted(f, Depth::U16) == all);
    }

    #[test]
    fn premultiplied_and_back_is_fine_enough() {
        let mut px = Vec::new();
        for i in 0..2000u32 {
            let v = [i * 31 % 65536, i * 977 % 65536, i * 4001 % 65536, 20000 + i * 22].map(|v| v as u16);
            px.extend(v.iter().flat_map(|v| v.to_ne_bytes()));
        }
        let was = px.clone();
        Depth::U16.premultiply(&mut px);
        Depth::U16.unpremultiply(&mut px);
        let off = bytemuck::pod_collect_to_vec::<u8, u16>(&px).iter().zip(bytemuck::pod_collect_to_vec::<u8, u16>(&was)).map(|(a, b)| a.abs_diff(b)).max();
        assert!(off <= Some(2), "{off:?}");
        // Brighter than white stays in float and is cut off on the way down.
        let mut hdr = Vec::new();
        [1.5f32, 0.5, -0.25, 0.5].iter().for_each(|v| hdr.extend(v.to_ne_bytes()));
        assert_eq!(Depth::F32.converted(hdr.clone(), Depth::U8), [128, 128, 0, 128]);
        Depth::F32.unpremultiply(&mut hdr);
        assert_eq!(Depth::F32.get(&hdr), [3.0, 1.0, -0.5, 0.5]);
    }

    #[test]
    fn faint_paint_counts_and_small_edits_leave_the_rest_alone() {
        let one = |v: [u16; 4]| v.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>();
        let mut px = one([0; 4]).repeat(6);
        px[4 * 8..5 * 8].copy_from_slice(&one([0, 0, 0, 1]));
        assert_eq!(Depth::U16.bounds(&px, 3), IRect::new(1, 1, 2, 2));
        let mut px = [one([1000, 2001, 3000, 65535]), one([1000, 2001, 3000, 65535])].concat();
        let mut low = Depth::U16.converted(px.clone(), Depth::U8);
        low[4..8].copy_from_slice(&[255, 0, 0, 255]);
        Depth::U16.take_changes(&mut px, &low);
        assert_eq!(px, [one([1000, 2001, 3000, 65535]), one([65535, 0, 0, 65535])].concat());
    }
}
