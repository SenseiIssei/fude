// Free transform preview and commit: the floating pixels, moved, scaled, rotated, put in
// perspective or warped, drawn over what stays behind on the layer. Writes a whole layer.
// Each target pixel is mapped back to the source, so there are never holes.

struct U {
    // Free mode: inverse of the 2x2 scale/rotate matrix, column major.
    inv: vec4<f32>,
    // Document position of the floating pixels' centre after the transform.
    center: vec2<f32>,
    // Size of the floating pixels.
    size: vec2<f32>,
    // 1: over base_tex. 2: a layer mask, which goes on beyond its edges.
    has_base: u32,
    // 0 free, 1 perspective, 2 warp.
    mode: u32,
    // Where the floating pixels start in src_tex, when that holds more than them.
    shift: vec2<i32>,
    // Inverse homography, rows: document point to the unit square (perspective, and the
    // first guess for warp).
    h0: vec4<f32>,
    h1: vec4<f32>,
    h2: vec4<f32>,
    // Warp: 4 x 4 bezier control points, two per vec4, row by row.
    mesh: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var base_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn texel(at: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(src_tex));
    var p = at + u.shift;
    if (u.has_base == 2u) { p = clamp(p, vec2(0), d - 1); }
    if (any(p < vec2(0)) || any(p >= d)) {
        return vec4(0.0);
    }
    return textureLoad(src_tex, p, 0);
}

// Bilinear with transparent outside, so the edges come out antialiased.
fn bilinear(q: vec2<f32>) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    let a = mix(texel(i), texel(i + vec2(1, 0)), f.x);
    let b = mix(texel(i + vec2(0, 1)), texel(i + vec2(1, 1)), f.x);
    return mix(a, b, f.y);
}

fn ctrl(i: u32, j: u32) -> vec2<f32> {
    let k = j * 4u + i;
    let v = u.mesh[k / 2u];
    if ((k & 1u) == 0u) { return v.xy; }
    return v.zw;
}

fn bern(t: f32) -> vec4<f32> {
    let s = 1.0 - t;
    return vec4(s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t);
}

fn dbern(t: f32) -> vec4<f32> {
    let s = 1.0 - t;
    return vec4(-3.0 * s * s, 3.0 * s * s - 6.0 * t * s, 6.0 * t * s - 3.0 * t * t, 3.0 * t * t);
}

fn unit_of(pos: vec2<f32>) -> vec2<f32> {
    let w = u.h2.x * pos.x + u.h2.y * pos.y + u.h2.z;
    let x = u.h0.x * pos.x + u.h0.y * pos.y + u.h0.z;
    let y = u.h1.x * pos.x + u.h1.y * pos.y + u.h1.z;
    // On the horizon itself w is zero: a point very far away, not one without a place.
    return vec2(x, y) / select(w, 1e-9, abs(w) < 1e-9);
}

// Source pixel position (0..size) for a document point.
fn source(pos: vec2<f32>) -> vec2<f32> {
    if (u.mode == 0u) {
        let v = pos - u.center;
        return vec2(u.inv.x * v.x + u.inv.z * v.y, u.inv.y * v.x + u.inv.w * v.y) + u.size * 0.5;
    }
    var uv = unit_of(pos);
    if (u.mode == 2u) {
        // Newton steps on the bezier patch, starting from the perspective guess.
        for (var it = 0; it < 12; it = it + 1) {
            // Steps that run away stay finite.
            uv = clamp(uv, vec2(-1e3), vec2(1e3));
            let bu = bern(uv.x);
            let bv = bern(uv.y);
            let du = dbern(uv.x);
            let dv = dbern(uv.y);
            var p = vec2(0.0);
            var pu = vec2(0.0);
            var pv = vec2(0.0);
            for (var j = 0u; j < 4u; j = j + 1u) {
                for (var i = 0u; i < 4u; i = i + 1u) {
                    let c = ctrl(i, j);
                    p = p + c * (bu[i] * bv[j]);
                    pu = pu + c * (du[i] * bv[j]);
                    pv = pv + c * (bu[i] * dv[j]);
                }
            }
            let r = p - pos;
            let det = pu.x * pv.y - pv.x * pu.y;
            if (abs(det) < 1e-6) { break; }
            let step = vec2(pv.y * r.x - pv.x * r.y, -pu.y * r.x + pu.x * r.y) / det;
            uv = uv - step;
            if (dot(step, step) < 1e-10) { break; }
        }
    }
    return clamp(uv * u.size, vec2(-1e6), vec2(1e6));
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    var base = vec4(0.0);
    if (u.has_base == 1u) {
        base = textureLoad(base_tex, vec2<i32>(pos.xy), 0);
    }
    let q = source(pos.xy);
    // How far one target pixel reaches in the source: shrinking a lot averages a grid of
    // bilinear taps, each standing for about 2 x 2 source pixels.
    let dx = dpdx(q);
    let dy = dpdy(q);
    let s = max(length(dx), length(dy));
    var c: vec4<f32>;
    if (s > 1.5) {
        // Nothing of the source in reach: most of a layer showing a big picture small.
        if (u.has_base != 2u && (any(q < vec2(-2.0 * s)) || any(q > u.size + 2.0 * s))) {
            return base;
        }
        let n = clamp(i32(ceil(s * 0.5)), 2, 16);
        for (var j = 0; j < n; j = j + 1) {
            for (var i = 0; i < n; i = i + 1) {
                let at = (vec2(f32(i), f32(j)) + 0.5) / f32(n) - 0.5;
                if (u.mode == 1u) {
                    // Near the horizon the steps between pixels say nothing about what
                    // lies inside of one.
                    c = c + bilinear(source(pos.xy + at));
                } else {
                    c = c + bilinear(q + dx * at.x + dy * at.y);
                }
            }
        }
        c = c / f32(n * n);
    } else {
        c = bilinear(q);
    }
    return c + base * (1.0 - c.a);
}
