//! Redraws only what is different while a shape is dragged. A moved point changes thin
//! strips along a few edges, however large the shape is. The strips can be off by one
//! step of a colour from drawing all of it, which happens once the drag ends.

use crate::canvas::{Canvas, IRect};
use crate::depth::Depth;
use crate::gpu::{self, Gpu, Tex};
use crate::source::Source;
use crate::vector::{Edge, Edges, Vector};

/// Height of the bands the picture is looked at in.
const BAND: i32 = 64;
/// Strips closer than this are drawn as one.
const NEAR: i32 = 16;

/// An edge only one of two shapes has: +1 for the new one, and 0 fill or 1 line.
struct Change {
    e: Edge,
    sign: i32,
    kind: usize,
}

fn changes(a: &mut Edges, b: &mut Edges, kind: usize, out: &mut Vec<Change>) {
    let key = |e: &Edge| [e.x.to_bits(), e.y0.to_bits(), e.y1.to_bits(), e.dx.to_bits(), e.dir as u32];
    a.v.sort_unstable_by_key(key);
    b.v.sort_unstable_by_key(key);
    let (mut i, mut j) = (0, 0);
    loop {
        let (x, y) = (a.v.get(i), b.v.get(j));
        let order = match (x, y) {
            (None, None) => return,
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => key(x).cmp(&key(y)),
        };
        if let (Some(x), true) = (x, order.is_le()) {
            i += 1;
            if order.is_lt() {
                out.push(Change { e: *x, sign: -1, kind });
            }
        }
        if let (Some(y), true) = (y, order.is_ge()) {
            j += 1;
            if order.is_gt() {
                out.push(Change { e: *y, sign: 1, kind });
            }
        }
    }
}

/// A number for a height, so that sums of them only cancel out when the heights do.
fn mark(y: f32, kind: usize) -> u64 {
    let mut h = (((y + 0.0).to_bits() as u64) << 1 | kind as u64).wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d049bb133111eb);
    h ^ (h >> 31)
}

/// The boxes inside `clip` where the picture can be different: around the changed edges,
/// and between them where the shape was gained or lost.
fn areas(all: &[Change], clip: &IRect) -> Vec<IRect> {
    let mut out = Vec::new();
    let top = all.iter().map(|c| c.e.y0).fold(f32::MAX, f32::min).floor() as i32;
    let end = (all.iter().map(|c| c.e.y1).fold(f32::MIN, f32::max).ceil() as i32).min(clip.y1);
    let mut y = top.max(clip.y0);
    let mut spans = Vec::new();
    while y < end {
        let next = (y + BAND).min(end);
        let (a, b) = (y as f32, next as f32);
        spans.clear();
        spans.extend(all.iter().filter(|c| c.e.y1 > a && c.e.y0 < b).map(|c| {
            let at = |y: f32| (c.e.x + (y - c.e.y0) * c.e.dx).clamp(-1e8, 1e8);
            let (top, low) = (a.max(c.e.y0), b.min(c.e.y1));
            let (p, q) = (at(top), at(low));
            let wind = mark(top, c.kind).wrapping_sub(mark(low, c.kind)).wrapping_mul((c.sign * c.e.dir) as i64 as u64);
            (p.min(q).floor() as i32 - 1, p.max(q).ceil() as i32 + 1, wind)
        }));
        spans.sort_unstable();
        // Between two strips the shape covers everything as before when the changed edges
        // to the left cancel out at every height: each one adds its turn where it begins
        // and takes it back where it ends.
        let mut left = 0u64;
        let mut now: Option<(i32, i32)> = None;
        let mut put = |(x0, x1): (i32, i32)| {
            let r = IRect::new(x0, y, x1, next).intersect(clip);
            if !r.is_empty() {
                out.push(r);
            }
        };
        for &(x0, x1, wind) in &spans {
            now = Some(match now {
                Some((s, e)) if x0 <= e + NEAR || left != 0 => (s, e.max(x1)),
                Some(done) => {
                    put(done);
                    (x0, x1)
                }
                None => (x0, x1),
            });
            left = left.wrapping_add(wind);
        }
        if let Some(last) = now {
            put(last);
        }
        y = next;
    }
    out
}

/// What is different between `was` and `now` inside `clip`: boxes, and their pixels one
/// after another.
pub(crate) fn patches(was: &Vector, now: &Vector, clip: &IRect) -> (Vec<IRect>, Vec<u8>) {
    let (mut old, mut e) = (was.edges(), now.edges());
    let mut all = Vec::new();
    for (kind, (a, b)) in old.iter_mut().zip(&mut e).enumerate() {
        changes(a, b, kind, &mut all);
    }
    let boxes = areas(&all, clip);
    e.iter_mut().for_each(|e| e.place(clip));
    let size = |r: &IRect| (r.w() * r.h() * 4) as usize;
    let total: usize = boxes.iter().map(size).sum();
    let mut px = vec![0u8; total];
    // As in `Vector::render`: a lot of pixels on up to four threads.
    let n = if total < 800_000 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 4)) };
    let mut jobs: Vec<Vec<(IRect, &mut [u8])>> = (0..n).map(|_| Vec::new()).collect();
    let mut rest = &mut px[..];
    for (k, r) in boxes.iter().enumerate() {
        let part;
        (part, rest) = rest.split_at_mut(size(r));
        jobs[k % n].push((*r, part));
    }
    let work = |job: Vec<(IRect, &mut [u8])>| {
        for (r, out) in job {
            now.rows(&e, [(r.x0 - clip.x0) as usize, (r.y0 - clip.y0) as usize], r.w() as usize, out);
        }
    };
    std::thread::scope(|s| {
        let first = jobs.pop();
        for job in jobs {
            s.spawn(|| work(job));
        }
        first.into_iter().for_each(work);
    });
    (boxes, px)
}

impl Vector {
    /// The same colours in the same way, so that only edges can make a difference.
    pub(crate) fn same_paint(&self, o: &Vector) -> bool {
        (self.fill, self.line, self.holes, self.wind) == (o.fill, o.line, o.holes, o.wind)
    }
}

impl Canvas {
    /// Changes the pixels of shape layer `i`, which show `was`, to its shape as it is now.
    /// `own`: they are a working copy already. Otherwise a copy is made as soon as
    /// something changes, and the untouched pixels are returned.
    pub(crate) fn patch_vector(&mut self, gpu: &Gpu, i: usize, was: &Vector, own: bool) -> Option<(Tex, [i32; 2])> {
        let full = self.full();
        let l = self.layers.get(i)?;
        let Some(Source::Vector(v)) = l.source.as_deref() else { return None };
        let (boxes, px) = patches(was, v, &full);
        let area = boxes.iter().fold(IRect::EMPTY, |a, b| a.union(b));
        if area.is_empty() {
            return None;
        }
        // One lone pixel stands for a shape that shows nowhere.
        let have = if (l.tex.w, l.tex.h) == (1, 1) { IRect::EMPTY } else { IRect::new(l.origin[0], l.origin[1], l.origin[0] + l.tex.w as i32, l.origin[1] + l.tex.h as i32) };
        let need = have.union(&area);
        let mut old = None;
        if !own || need != have {
            // Room to go on in the same direction, so that not every frame needs more.
            let pad = |grows: bool, size: u32| if grows { (size as i32 / 4).max(64) } else { 0 };
            let r = IRect::new(
                need.x0 - pad(need.x0 < have.x0, need.w()),
                need.y0 - pad(need.y0 < have.y0, need.h()),
                need.x1 + pad(need.x1 > have.x1, need.w()),
                need.y1 + pad(need.y1 > have.y1, need.h()),
            )
            .intersect(&full);
            let tex = Tex::layer(&gpu.device, "layer", r.w(), r.h(), self.depth);
            let mut enc = gpu.encoder("shape being changed");
            gpu::clear_pass(&mut enc, &tex.view, wgpu::Color::TRANSPARENT);
            if !have.is_empty() {
                gpu::copy_region(&mut enc, &l.tex.texture, (0, 0), &tex.texture, ((have.x0 - r.x0) as u32, (have.y0 - r.y0) as u32), have.w(), have.h());
            }
            gpu.queue.submit(std::iter::once(enc.finish()));
            old = Some(self.swap_pixels(gpu, i, (tex, [r.x0, r.y0]))).filter(|_| !own);
        }
        let d = self.depth;
        let l = &mut self.layers[i];
        let mut at = 0;
        for r in &boxes {
            let n = (r.w() * r.h() * 4) as usize;
            let (x, y, part) = ((r.x0 - l.origin[0]) as u32, (r.y0 - l.origin[1]) as u32, &px[at..at + n]);
            if d == Depth::U8 {
                gpu.write_rgba(&l.tex.texture, x, y, r.w(), r.h(), part, 4);
            } else {
                gpu.write_raw(&l.tex.texture, x, y, r.w(), r.h(), &Depth::U8.converted(part.to_vec(), d));
            }
            at += n;
        }
        l.rev += 1;
        self.mark_dirty(area);
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::Path;

    const ALL: IRect = IRect { x0: 0, y0: 0, x1: 300, y1: 260 };

    fn whole(v: &Vector) -> Vec<u8> {
        let mut out = vec![0u8; 300 * 260 * 4];
        if let Some((r, px)) = v.render(ALL) {
            put(&mut out, &r, &px);
        }
        out
    }

    fn put(out: &mut [u8], r: &IRect, px: &[u8]) {
        for (k, row) in px.chunks_exact(r.w() as usize * 4).enumerate() {
            let at = ((r.y0 as usize + k) * 300 + r.x0 as usize) * 4;
            out[at..at + row.len()].copy_from_slice(row);
        }
    }

    /// Hundreds of changes one after the other never drift from drawing everything.
    #[test]
    fn patches_add_up_to_the_whole() {
        let mut seed = 7u32;
        let mut rnd = |n: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32 * n
        };
        for kind in 0..8 {
            let mut v = Vector { fill_on: kind != 1, line_on: kind != 2, holes: kind & 4 != 0, sharp: kind & 1 != 0, width: 9.0, fill: [0.2, 0.9, 0.4], line: [0.8, 0.1, 0.3], ..Default::default() };
            v.paths = vec![Path::ellipse([20.0, 20.0], [280.0, 240.0]), Path::rect([60.0, 50.0], [200.0, 180.0]), Path::line([10.0, 200.0], [290.0, 90.0])];
            let mut px = whole(&v);
            for step in 0..60 {
                let was = v.clone();
                let p = rnd(3.0) as usize;
                let n = v.paths[p].pts.len();
                let a = &mut v.paths[p].pts[rnd(n as f32) as usize];
                let by = if step % 5 == 0 { 300.0 } else { 14.0 };
                let m = [rnd(by) - by / 2.0, rnd(by) - by / 2.0];
                match step % 4 {
                    0 => a.a = [a.a[0] + m[0], a.a[1] + m[1]],
                    3 => v.paths[p].shift(m),
                    _ => (a.p, a.a, a.b) = ([a.p[0] + m[0], a.p[1] + m[1]], [a.a[0] + m[0], a.a[1] + m[1]], [a.b[0] + m[0], a.b[1] + m[1]]),
                }
                if step % 7 == 0 {
                    v.width = 1.0 + rnd(20.0);
                }
                let (boxes, new) = patches(&was, &v, &ALL);
                let mut at = 0;
                for r in &boxes {
                    let n = (r.w() * r.h() * 4) as usize;
                    put(&mut px, r, &new[at..at + n]);
                    at += n;
                }
                let want = whole(&v);
                let far = px.iter().zip(&want).position(|(a, b)| a.abs_diff(*b) > 1);
                assert!(far.is_none(), "kind {kind} step {step}: {:?}", far.map(|k| (k / 4 % 300, k / 1200, px[k], want[k])));
            }
        }
    }

    #[test]
    fn a_moved_point_needs_little() {
        let v = Vector { fill_on: true, width: 40.0, paths: vec![Path::ellipse([100.0, 100.0], [2900.0, 1900.0])], ..Default::default() };
        let mut w = v.clone();
        let k = (0..4).min_by(|&a, &b| v.paths[0].pts[a].p[1].total_cmp(&v.paths[0].pts[b].p[1])).unwrap();
        w.paths[0].pts[k].p[1] += 5.0;
        let doc = IRect::new(0, 0, 3000, 2000);
        let (_, px) = patches(&v, &w, &doc);
        assert!(!px.is_empty() && px.len() / 4 < 3000 * 2000 / 10, "{} pixels", px.len() / 4);
        assert!(patches(&v, &v, &doc).0.is_empty());
    }
}
