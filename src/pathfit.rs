//! Curves through many points: a selection's outline or a line drawn by hand as a path
//! with few points. After Philip J. Schneider, "An Algorithm for Automatically Fitting
//! Digitized Curves" (Graphics Gems, 1990).

use crate::vector::{Anchor, Path, point};

type P = [f32; 2];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn at(a: P, d: P, k: f32) -> P {
    [a[0] + d[0] * k, a[1] + d[1] * k]
}
fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn unit(a: P) -> P {
    let l = a[0].hypot(a[1]);
    if l > 1e-6 { [a[0] / l, a[1] / l] } else { [0.0, 0.0] }
}

/// The curve with the given directions at its ends that comes nearest to the points.
fn best(p: &[P], u: &[f32], t0: P, t1: P) -> [P; 4] {
    let (a, z) = (p[0], p[p.len() - 1]);
    let (mut c, mut x) = ([[0f32; 2]; 2], [0f32; 2]);
    for (q, &t) in p.iter().zip(u) {
        let s = 1.0 - t;
        let (b0, b1, b2, b3) = (s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t);
        let (v, w) = ([t0[0] * b1, t0[1] * b1], [t1[0] * b2, t1[1] * b2]);
        c[0][0] += dot(v, v);
        c[0][1] += dot(v, w);
        c[1][1] += dot(w, w);
        let rest = sub(*q, [a[0] * (b0 + b1) + z[0] * (b2 + b3), a[1] * (b0 + b1) + z[1] * (b2 + b3)]);
        x[0] += dot(v, rest);
        x[1] += dot(w, rest);
    }
    let det = c[0][0] * c[1][1] - c[0][1] * c[0][1];
    let long = sub(z, a)[0].hypot(sub(z, a)[1]);
    let (mut l, mut r) = if det.abs() > 1e-9 { ((x[0] * c[1][1] - x[1] * c[0][1]) / det, (c[0][0] * x[1] - c[0][1] * x[0]) / det) } else { (0.0, 0.0) };
    if l < long * 1e-3 || r < long * 1e-3 || l > long * 10.0 || r > long * 10.0 {
        (l, r) = (long / 3.0, long / 3.0);
    }
    [a, at(a, t0, l), at(z, t1, r), z]
}

fn piece(p: &[P], t0: P, t1: P, tol: f32, out: &mut Vec<[P; 4]>) {
    let n = p.len();
    if n < 3 {
        let d = sub(p[n - 1], p[0]);
        let l = d[0].hypot(d[1]) / 3.0;
        out.push([p[0], at(p[0], t0, l), at(p[n - 1], t1, l), p[n - 1]]);
        return;
    }
    // Every point's place on the curve: at first by the way to it.
    let mut u = vec![0.0; n];
    for i in 1..n {
        let d = sub(p[i], p[i - 1]);
        u[i] = u[i - 1] + d[0].hypot(d[1]);
    }
    let all = u[n - 1].max(1e-6);
    u.iter_mut().for_each(|t| *t /= all);
    let mut worst = (0.0, n / 2);
    for round in 0..5 {
        let c = best(p, &u, t0, t1);
        worst = (0.0, n / 2);
        for i in 1..n - 1 {
            let d = sub(point(&c, u[i]), p[i]);
            let e = dot(d, d);
            if e > worst.0 {
                worst = (e, i);
            }
        }
        if worst.0 <= tol * tol {
            out.push(c);
            return;
        }
        if round == 4 || worst.0 > tol * tol * 16.0 {
            break;
        }
        // One step of Newton's method towards the nearest place on the curve.
        for (q, t) in p.iter().zip(&mut u) {
            let s = 1.0 - *t;
            let d1 = [0, 1].map(|k| 3.0 * (s * s * (c[1][k] - c[0][k]) + 2.0 * s * *t * (c[2][k] - c[1][k]) + *t * *t * (c[3][k] - c[2][k])));
            let d2 = [0, 1].map(|k| 6.0 * (s * (c[2][k] - 2.0 * c[1][k] + c[0][k]) + *t * (c[3][k] - 2.0 * c[2][k] + c[1][k])));
            let e = sub(point(&c, *t), *q);
            let low = dot(d1, d1) + dot(e, d2);
            if low.abs() > 1e-9 {
                *t = (*t - dot(e, d1) / low).clamp(0.0, 1.0);
            }
        }
    }
    let k = worst.1.clamp(1, n - 2);
    let (i, j) = (k.saturating_sub(3), (k + 3).min(n - 1));
    let m = unit(sub(p[i], p[j]));
    piece(&p[..=k], t0, m, tol, out);
    piece(&p[k..], [-m[0], -m[1]], t1, tol, out);
}

/// A path along `p`, off by about `tol` at most. Points in `sharp` stay corners.
pub fn fit(p: &[P], sharp: &[usize], closed: bool, tol: f32) -> Path {
    let n = p.len();
    if n < 3 {
        return Path { pts: p.iter().copied().map(Anchor::corner).collect(), closed: false };
    }
    let mut runs: Vec<(Vec<P>, P, P)> = Vec::new();
    let ends = |r: &[P]| {
        let m = r.len() - 1;
        let k = m.min(3);
        (unit(sub(r[k], r[0])), unit(sub(r[m - k], r[m])))
    };
    if closed && sharp.is_empty() {
        let mut r = p.to_vec();
        r.push(p[0]);
        let t = unit(sub(p[2 % n], p[n - 2]));
        runs.push((r, t, [-t[0], -t[1]]));
    } else {
        let mut cuts: Vec<usize> = sharp.to_vec();
        if !closed {
            cuts.extend([0, n - 1]);
        }
        cuts.sort_unstable();
        cuts.dedup();
        let last = if closed { cuts.len() } else { cuts.len() - 1 };
        for k in 0..last {
            let (a, mut b) = (cuts[k], cuts[(k + 1) % cuts.len()]);
            if b <= a {
                b += n;
            }
            let r: Vec<P> = (a..=b).map(|i| p[i % n]).collect();
            let (s, e) = ends(&r);
            runs.push((r, s, e));
        }
    }
    let mut c = Vec::new();
    for (r, s, e) in &runs {
        let (a, z) = (r[0], r[r.len() - 1]);
        let d = unit(sub(z, a));
        // A straight run needs no handles.
        if r.iter().all(|q| ((q[0] - a[0]) * d[1] - (q[1] - a[1]) * d[0]).abs() < tol * 0.5) && d != [0.0, 0.0] {
            c.push([a, a, z, z]);
        } else {
            piece(r, *s, *e, tol, &mut c);
        }
    }
    let m = c.len();
    let mut pts: Vec<Anchor> = (0..m)
        .map(|i| {
            let before = if i > 0 { c[i - 1][2] } else if closed { c[m - 1][2] } else { c[0][0] };
            Anchor::curve(c[i][0], before, c[i][1])
        })
        .collect();
    if !closed {
        let z = c[m - 1];
        pts.push(Anchor::curve(z[3], z[2], z[3]));
    }
    Path { pts, closed }
}

/// The outline of a selection (steps along the edges of pixels) as a path.
pub fn outline(steps: &[P]) -> Path {
    let n = steps.len();
    let long = |i: usize| {
        let d = sub(steps[(i + 1) % n], steps[i]);
        d[0].hypot(d[1])
    };
    let (mut p, mut sharp) = (Vec::with_capacity(n * 2), Vec::new());
    for i in 0..n {
        // Two long runs meet in a real corner, all other steps only stand for a slope
        // that goes through their middles.
        if long((i + n - 1) % n) >= 5.0 && long(i) >= 5.0 {
            sharp.push(p.len());
            p.push(steps[i]);
        }
        let (a, b) = (steps[i], steps[(i + 1) % n]);
        p.push([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]);
    }
    // Slopes that turn sharply have corners too: look some pixels both ways.
    let m = p.len();
    if m > 8 {
        let look = |i: usize, back: bool| {
            let mut j = i;
            for _ in 0..m {
                j = if back { (j + m - 1) % m } else { (j + 1) % m };
                let d = sub(p[j], p[i]);
                if d[0].hypot(d[1]) >= 5.0 {
                    break;
                }
            }
            unit(sub(p[j], p[i]))
        };
        let turn: Vec<f32> = (0..m).map(|i| dot(look(i, true), look(i, false))).collect();
        for i in 0..m {
            let near = (1..=3).flat_map(|d| [(i + d) % m, (i + m - d) % m]);
            // Less than 120 degrees between the two sides, and the sharpest around.
            if turn[i] > -0.5 && !sharp.contains(&i) && near.clone().all(|j| turn[j] < turn[i] || (turn[j] == turn[i] && j > i)) && near.clone().all(|j| !sharp.contains(&j)) {
                sharp.push(i);
            }
        }
        sharp.sort_unstable();
    }
    if m < 4 {
        return Path { pts: steps.iter().copied().map(Anchor::corner).collect(), closed: true };
    }
    fit(&p, &sharp, true, 0.7)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster;

    fn traced(mask: &[u8], w: u32, h: u32) -> Vec<Path> {
        raster::mask_outline(mask, w, h).unwrap().iter().map(|l| outline(l)).collect()
    }

    #[test]
    fn a_circle_needs_few_points() {
        let m = raster::polygon_mask(200, 200, &raster::ellipse_poly([20.0, 30.0], [180.0, 170.0]));
        let p = traced(&m, 200, 200);
        assert_eq!(p.len(), 1);
        assert!(p[0].pts.len() <= 12, "{}", p[0].pts.len());
        let far = p[0].flat(0.0).iter().map(|q| (((q[0] - 100.0) / 80.0).hypot((q[1] - 100.0) / 70.0) - 1.0).abs() * 75.0).fold(0.0, f32::max);
        assert!(far < 1.5, "{far} px off");
    }

    #[test]
    fn boxes_keep_their_corners() {
        let m = raster::polygon_mask(100, 100, &raster::rect_poly([10.0, 20.0], [90.0, 70.0]));
        let p = traced(&m, 100, 100);
        assert_eq!(p[0].pts.len(), 4, "{:?}", p[0]);
        assert!(p[0].pts.iter().all(|a| !a.has_handles() && [10.0, 90.0].contains(&a.p[0]) && [20.0, 70.0].contains(&a.p[1])));
    }

    #[test]
    fn lines_drawn_by_hand() {
        let p: Vec<P> = (0..200).map(|i| [i as f32, 50.0 + 30.0 * (i as f32 / 30.0).sin()]).collect();
        let f = fit(&p, &[], false, 1.0);
        assert!(!f.closed && f.pts.len() < 14, "{}", f.pts.len());
        assert!(f.flat(0.0).iter().all(|q| (q[1] - 50.0 - 30.0 * (q[0] / 30.0).sin()).abs() < 2.0));
    }
}
