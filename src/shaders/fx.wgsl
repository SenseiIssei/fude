// The filters (fx.rs). This part is common; each filter follows after a line with its name
// with its `effect`, and `pre` when it wants something else than the plain pixels in the
// small picture. A filter runs in horizontal bands:
//   fs_reduce  pixels of the layer around the band, averaged 2^k by 2^k, into `aux`
//   fs_blur    that picture blurred, one direction at a time
//   fs_main    the result, from the layer and `aux`
// All colours are premultiplied. The grid of the small picture starts at the document's
// corner, so bands and parts of a picture meet without seams.

struct U {
    v: array<vec4<f32>, 2>,
    fg: vec4<f32>,
    bg: vec4<f32>,
    dims: vec2<i32>,    // document
    dst_at: vec2<i32>,  // where the target's first pixel lies, in its own grid
    aux_at: vec2<i32>,  // where aux's first pixel lies in the small grid
    aux_size: vec2<i32>,
    map_at: vec2<i32>,  // where the map layer lies in the document
    k: i32,             // the small picture is 2^k times smaller
    flags: u32,
    sigma: f32,
    way: i32,           // fs_blur: 0 across, 1 down; fs_reduce: how many halvings
    pad: vec2<i32>,
};

const HAS_SEL: u32 = 1u;
const LOCK: u32 = 2u;     // transparency stays
const FLOAT: u32 = 4u;    // colours above white are kept
const FROM_AUX: u32 = 8u; // fs_reduce: a second step
const HAS_AUX: u32 = 16u;
const HAS_MAP: u32 = 32u;

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var aux: texture_2d<f32>;
@group(0) @binding(3) var sel_tex: texture_2d<f32>;
@group(0) @binding(4) var map_tex: texture_2d<f32>;

const PI: f32 = 3.14159265;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn lum(c: vec3<f32>) -> f32 { return dot(c, vec3(0.3, 0.59, 0.11)); }

fn straight(c: vec4<f32>) -> vec3<f32> { return c.rgb / max(c.a, 1e-6); }

// The layer; its edge pixels go on outside.
fn at(p: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, clamp(p, vec2(0), u.dims - vec2(1)), 0);
}

// Between pixels, straight. Pixel centres are at .5.
fn tap(q: vec2<f32>) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    return mix(mix(at(i), at(i + vec2(1, 0)), f.x), mix(at(i + vec2(0, 1)), at(i + vec2(1, 1)), f.x), f.y);
}

fn aux_load(i: vec2<i32>) -> vec4<f32> {
    return textureLoad(aux, clamp(i - u.aux_at, vec2(0), u.aux_size - vec2(1)), 0);
}

// The small picture at a document position, straight between its pixels.
fn small_tap(q: vec2<f32>) -> vec4<f32> {
    let g = q / f32(1 << u32(u.k)) - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    return mix(mix(aux_load(i), aux_load(i + vec2(1, 0)), f.x), mix(aux_load(i + vec2(0, 1)), aux_load(i + vec2(1, 1)), f.x), f.y);
}

fn spline(t: f32) -> vec4<f32> {
    let s = 1.0 - t;
    return vec4(s * s * s, 3.0 * t * t * t - 6.0 * t * t + 4.0, 3.0 * s * s * s - 6.0 * s * s + 4.0, t * t * t) / 6.0;
}

// The blurred picture at a pixel, without corners between the small pixels.
fn smooth_at(p: vec2<i32>) -> vec4<f32> {
    if (u.k == 0) { return aux_load(p); }
    let g = (vec2<f32>(p) + 0.5) / f32(1 << u32(u.k)) - 0.5;
    let i = vec2<i32>(floor(g));
    let wx = spline(g.x - floor(g.x));
    let wy = spline(g.y - floor(g.y));
    var s = vec4(0.0);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            s += aux_load(i + vec2(x - 1, y - 1)) * (wx[x] * wy[y]);
        }
    }
    return s;
}

fn hash(a: vec3<u32>) -> vec3<f32> {
    var v = a * 1664525u + 1013904223u;
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v = v ^ (v >> vec3(16u));
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    return vec3<f32>(v >> vec3(8u)) / 16777216.0;
}

fn rnd(p: vec2<i32>, seed: f32) -> vec3<f32> {
    return hash(vec3(vec2<u32>(p + vec2(65536)), u32(max(seed, 0.0))));
}

// A point of a disc filled evenly by n points.
fn sunflower(i: i32, n: i32) -> vec2<f32> {
    let a = f32(i) * 2.39996323;
    return sqrt((f32(i) + 0.5) / f32(n)) * vec2(cos(a), sin(a));
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy) + u.dst_at;
    let c = at(p);
    var o = effect(p, c);
    o.a = clamp(o.a, 0.0, 1.0);
    let top = select(o.a, 1e6, (u.flags & FLOAT) != 0u);
    o = vec4(clamp(o.rgb, vec3(0.0), vec3(top)), o.a);
    if ((u.flags & LOCK) != 0u) {
        if (o.a > 0.0) { o = vec4(o.rgb / o.a * c.a, c.a); } else { o = c; }
    }
    if ((u.flags & HAS_SEL) != 0u) { o = mix(c, o, textureLoad(sel_tex, p, 0).r); }
    return o;
}

@fragment
fn fs_reduce(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let n = 1 << u32(u.way);
    let p = (vec2<i32>(pos.xy) + u.dst_at) * n;
    var s = vec4(0.0);
    for (var y = 0; y < n; y++) {
        for (var x = 0; x < n; x++) {
            let q = p + vec2(x, y);
            if ((u.flags & FROM_AUX) != 0u) { s += aux_load(q); } else { s += pre(q); }
        }
    }
    return s / f32(n * n);
}

@fragment
fn fs_blur(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy) + u.dst_at;
    let way = select(vec2(1, 0), vec2(0, 1), u.way == 1);
    let n = i32(ceil(u.sigma * 3.0));
    let e = -0.5 / max(u.sigma * u.sigma, 1e-6);
    var s = aux_load(p);
    var w = 1.0;
    for (var i = 1; i <= n; i++) {
        let g = exp(f32(i * i) * e);
        s += (aux_load(p - way * i) + aux_load(p + way * i)) * g;
        w += 2.0 * g;
    }
    return s / w;
}

//# pre
fn pre(p: vec2<i32>) -> vec4<f32> { return at(p); }

//# warp
// How pixels from outside the picture look: 0 clear, 1 the edge goes on, 2 from the other side.
var<private> edge: i32 = 1;

fn px(p: vec2<i32>) -> vec4<f32> {
    if (edge == 2) {
        let m = p % u.dims;
        return textureLoad(src, m + select(vec2(0), u.dims, m < vec2(0)), 0);
    }
    if (edge == 0 && (any(p < vec2(0)) || any(p >= u.dims))) { return vec4(0.0); }
    return at(p);
}

fn catmull(t: f32) -> vec4<f32> {
    let t2 = t * t;
    let t3 = t2 * t;
    return vec4(-t3 + 2.0 * t2 - t, 3.0 * t3 - 5.0 * t2 + 2.0, -3.0 * t3 + 4.0 * t2 + t, t3 - t2) * 0.5;
}

fn sharp(q: vec2<f32>) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let wx = catmull(g.x - floor(g.x));
    let wy = catmull(g.y - floor(g.y));
    var s = vec4(0.0);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let w = wx[x] * wy[y];
            if (w != 0.0) { s += px(i + vec2(x - 1, y - 1)) * w; }
        }
    }
    return s;
}

fn soft(q: vec2<f32>) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    return mix(mix(px(i), px(i + vec2(1, 0)), f.x), mix(px(i + vec2(0, 1)), px(i + vec2(1, 1)), f.x), f.y);
}

// The picture moved by `source`: more samples where it gets smaller.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let o = vec2<f32>(p) + 0.5;
    edge = edges();
    let q = source(o);
    let s = max(length(source(o + vec2(1.0, 0.0)) - q), length(source(o + vec2(0.0, 1.0)) - q));
    if (s <= 1.5) { return sharp(q); }
    let n = i32(clamp(ceil(s), 2.0, 4.0));
    var sum = vec4(0.0);
    for (var y = 0; y < n; y++) {
        for (var x = 0; x < n; x++) {
            sum += soft(source(o + (vec2(f32(x), f32(y)) + 0.5) / f32(n) - 0.5));
        }
    }
    return sum / f32(n * n);
}

//# blur
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> { return smooth_at(p); }

//# highpass
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let b = smooth_at(p);
    return vec4((straight(c) - straight(b) + 0.5) * c.a, c.a);
}

//# unsharp
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 0.0) { return c; }
    let s = straight(c);
    let d = s - straight(smooth_at(p));
    if (max(abs(d.r), max(abs(d.g), abs(d.b))) * 255.0 < u.v[0].z) { return c; }
    return vec4((s + d * u.v[0].y / 100.0) * c.a, c.a);
}

//# sharpen
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 0.0) { return c; }
    let n = at(p + vec2(1, 0)) + at(p - vec2(1, 0)) + at(p + vec2(0, 1)) + at(p - vec2(0, 1));
    return vec4((straight(c) * (1.0 + 4.0 * u.v[0].x) - straight(n) * 4.0 * u.v[0].x) * c.a, c.a);
}

//# path
// Motion (v0: angle, distance), spin (angle, centre) and zoom (amount, centre); v1.w says
// which. Paths up to 512 pixels take every pixel, longer ones the picture at a quarter.
fn along(p: vec2<f32>, t: f32) -> vec2<f32> {
    let v = u.v[0];
    let o = v.zw / 100.0 * vec2<f32>(u.dims);
    let d = p - o;
    if (u.v[1].w < 0.5) {
        let a = radians(v.x);
        return p + vec2(cos(a), sin(a)) * v.y * t;
    }
    if (u.v[1].w < 1.5) {
        let a = radians(v.x) * t;
        return o + vec2(d.x * cos(a) - d.y * sin(a), d.x * sin(a) + d.y * cos(a));
    }
    return o + d * exp2(v.x / 100.0 * t);
}

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let q = vec2<f32>(p) + 0.5;
    let half = along(q, 0.5) - along(q, -0.5);
    var l = length(half);
    if (u.v[1].w > 0.5 && u.v[1].w < 1.5) { l = radians(abs(u.v[0].x)) * length(q - u.v[0].zw / 100.0 * vec2<f32>(u.dims)); }
    var s = vec4(0.0);
    if (l <= 24.0) {
        let n = max(i32(ceil(l)) * 4, 1);
        for (var i = 0; i < n; i++) { s += tap(along(q, (f32(i) + 0.5) / f32(n) - 0.5)); }
        return s / f32(n);
    }
    if (l <= 512.0 || (u.flags & HAS_AUX) == 0u) {
        let n = min(i32(ceil(l)), 512);
        for (var i = 0; i < n; i++) { s += at(vec2<i32>(floor(along(q, (f32(i) + 0.5) / f32(n) - 0.5)))); }
        return s / f32(n);
    }
    let n = min(i32(ceil(l / 4.0)), 512);
    let j = rnd(p, 1.0).x;
    for (var i = 0; i < n; i++) { s += small_tap(along(q, (f32(i) + j) / f32(n) - 0.5)); }
    return s / f32(n);
}

//# lens
// v0: radius, blades, their angle, more light in % from v1.x on.
fn pre(p: vec2<i32>) -> vec4<f32> {
    let c = at(p);
    let t = smoothstep(u.v[1].x / 255.0, 1.0, lum(straight(c)));
    return vec4(c.rgb * (1.0 + t * u.v[0].w / 25.0), c.a);
}

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let z = f32(1 << u32(u.k));
    let o = (vec2<f32>(p) + 0.5) / z - 0.5;
    let r = u.v[0].x / z;
    let n = u.v[0].y;
    let i0 = vec2<i32>(floor(o - r - 0.5));
    let i1 = vec2<i32>(ceil(o + r + 0.5));
    var s = vec4(0.0);
    var w = 0.0;
    for (var y = i0.y; y <= i1.y; y++) {
        for (var x = i0.x; x <= i1.x; x++) {
            let d = vec2(f32(x), f32(y)) - o;
            var far = length(d);
            if (n > 2.5 && far > 1e-3) {
                // As far as the side of the polygon in this direction.
                let one = 2.0 * PI / n;
                let a = atan2(d.y, d.x) + radians(u.v[0].z);
                far = far * cos(a - floor(a / one + 0.5) * one) / cos(PI / n);
            }
            let g = clamp(r - far + 0.5, 0.0, 1.0);
            if (g > 0.0) { s += aux_load(vec2(x, y)) * g; w += g; }
        }
    }
    s = s / max(w, 1e-6);
    // The extra light must not outgrow white by more than the picture can show.
    return s;
}

//# surface
// v0: radius, threshold.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let r = u.v[0].x;
    let t = 1.0 / (2.5 * max(u.v[0].y, 0.5) / 255.0);
    var s = c;
    var w = vec4(1.0);
    if (r <= 6.5) {
        let n = i32(r + 0.5);
        for (var y = -n; y <= n; y++) {
            for (var x = -n; x <= n; x++) {
                let d = at(p + vec2(x, y));
                let g = max(1.0 - abs(d - c) * t, vec4(0.0));
                s += d * g; w += g;
            }
        }
        return s / w;
    }
    for (var i = 0; i < 200; i++) {
        let d = small_tap(vec2<f32>(p) + 0.5 + sunflower(i, 200) * r);
        let g = max(1.0 - abs(d - c) * t, vec4(0.0));
        s += d * g; w += g;
    }
    return s / w;
}

//# median
// v0: radius, threshold (0: always). All neighbours up to 5 pixels, 120 of them beyond.
var<private> near: array<vec4<f32>, 121>;

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let r = i32(u.v[0].x + 0.5);
    var n = 0;
    var lo = c;
    var hi = c;
    if (r <= 5) {
        for (var y = -r; y <= r; y++) {
            for (var x = -r; x <= r; x++) { near[n] = at(p + vec2(x, y)); n++; }
        }
    } else {
        near[0] = c;
        n = 121;
        for (var i = 1; i < 121; i++) { near[i] = at(p + vec2<i32>(round(sunflower(i - 1, 120) * f32(r)))); }
    }
    for (var i = 0; i < n; i++) { lo = min(lo, near[i]); hi = max(hi, near[i]); }
    // Half of the neighbours lie at or below the value looked for: halve the span it is in.
    lo = lo - 1e-3;
    for (var k = 0; k < 10; k++) {
        let mid = (lo + hi) * 0.5;
        var below = vec4(0.0);
        for (var i = 0; i < n; i++) { below += select(vec4(0.0), vec4(1.0), near[i] <= mid); }
        let down = below * 2.0 > vec4(f32(n));
        hi = select(hi, mid, down);
        lo = select(mid, lo, down);
    }
    var m = vec4(1e9);
    for (var i = 0; i < n; i++) { m = min(m, select(vec4(1e9), near[i], near[i] > lo)); }
    let d = abs(m - c);
    if (max(max(d.r, d.g), max(d.b, d.a)) * 255.0 < u.v[0].y) { return c; }
    return m;
}

//# denoise
// v0: strength, colour noise, detail kept. Averages places whose surroundings look alike.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let h = 0.0004 * u.v[0].x * u.v[0].x / 25.0 + 1e-7;
    let hc = 0.0004 * u.v[0].y * u.v[0].y / 4.0 + 1e-7;
    var cross = array<vec2<i32>, 5>(vec2(0, 0), vec2(1, 0), vec2(-1, 0), vec2(0, 1), vec2(0, -1));
    var own = array<vec4<f32>, 5>();
    for (var i = 0; i < 5; i++) { own[i] = at(p + cross[i]); }
    var s = vec4(0.0);
    var w = 0.0;
    var sc = vec4(0.0);
    var wc = 0.0;
    for (var y = -4; y <= 4; y++) {
        for (var x = -4; x <= 4; x++) {
            let q = p + vec2(x, y);
            var d = 0.0;
            var here = vec4(0.0);
            for (var i = 0; i < 5; i++) {
                let o = at(q + cross[i]);
                if (i == 0) { here = o; }
                let e = lum(o.rgb) - lum(own[i].rgb);
                d += (e * e + (o.a - own[i].a) * (o.a - own[i].a)) / 5.0;
            }
            let g = exp(-d / h);
            s += here * g; w += g;
            let gc = exp(-d / hc);
            sc += here * gc; wc += gc;
        }
    }
    s = s / max(w, 1e-9);
    sc = sc / max(wc, 1e-9);
    // Brightness from the careful average, colour from the wide one.
    var o = vec4(sc.rgb + lum(s.rgb) - lum(sc.rgb), s.a);
    let keep = u.v[0].z / 100.0;
    let e = lum(c.rgb) - lum(o.rgb);
    o = vec4(o.rgb + e * keep, o.a);
    return o;
}

//# edges
// v0: strength, light lines on black, grey.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    var g = array<vec3<f32>, 9>();
    for (var i = 0; i < 9; i++) { g[i] = straight(at(p + vec2(i % 3 - 1, i / 3 - 1))); }
    let x = g[2] + 2.0 * g[5] + g[8] - g[0] - 2.0 * g[3] - g[6];
    let y = g[6] + 2.0 * g[7] + g[8] - g[0] - 2.0 * g[1] - g[2];
    var e = sqrt(x * x + y * y) * 0.25 * u.v[0].x / 25.0;
    if (u.v[0].z > 0.5) { e = vec3(max(e.r, max(e.g, e.b))); }
    e = min(e, vec3(1.0));
    if (u.v[0].y < 0.5) { e = 1.0 - e; }
    return vec4(e * c.a, c.a);
}

//# emboss
// v0: angle the light comes from, height, amount, colours kept.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let a = radians(u.v[0].x);
    let d = vec2(cos(a), -sin(a)) * u.v[0].y * 0.5;
    let q = vec2<f32>(p) + 0.5;
    let e = (straight(tap(q - d)) - straight(tap(q + d))) * u.v[0].z / 100.0;
    if (u.v[0].w > 0.5) { return vec4((straight(c) + lum(e)) * c.a, c.a); }
    return vec4(vec3(0.5 + lum(e)) * c.a, c.a);
}

//# oil
// v0: brush size, how hard the strokes end, how much they follow the shapes.
fn pre(p: vec2<i32>) -> vec4<f32> { // the directions around a pixel
    var g = array<vec3<f32>, 9>();
    for (var i = 0; i < 9; i++) { g[i] = at(p + vec2(i % 3 - 1, i / 3 - 1)).rgb; }
    let x = (g[2] + 2.0 * g[5] + g[8] - g[0] - 2.0 * g[3] - g[6]) * 0.25;
    let y = (g[6] + 2.0 * g[7] + g[8] - g[0] - 2.0 * g[1] - g[2]) * 0.25;
    return vec4(dot(x, x), dot(y, y), dot(x, y), 1.0);
}

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let g = smooth_at(p);
    let root = sqrt(max((g.x - g.y) * (g.x - g.y) + 4.0 * g.z * g.z, 0.0));
    let l1 = 0.5 * (g.x + g.y + root);
    let l2 = 0.5 * (g.x + g.y - root);
    var t = vec2(l1 - g.x, -g.z);
    if (length(t) > 1e-6) { t = normalize(t); } else { t = vec2(0.0, 1.0); }
    let long = select(0.0, (l1 - l2) / max(l1 + l2, 1e-9), l1 + l2 > 1e-7) * u.v[0].z / 100.0;
    let r = u.v[0].x;
    let a = r * (1.0 + long);
    let b = r / (1.0 + long);
    let zeta = 0.33;
    let eta = (zeta + cos(0.58)) / (sin(0.58) * sin(0.58));
    var m = array<vec4<f32>, 8>();
    var s = array<vec4<f32>, 8>();
    var w = array<f32, 8>();
    for (var j = -6; j <= 6; j++) {
        for (var i = -6; i <= 6; i++) {
            var v = vec2(f32(i), f32(j)) / 6.0;
            let far = dot(v, v);
            if (far > 1.0) { continue; }
            let d = at(p + vec2<i32>(round(v.x * a * t + v.y * b * vec2(-t.y, t.x))));
            var one = array<f32, 8>();
            var sum = 0.0;
            for (var turn = 0; turn < 2; turn++) {
                let x = zeta - eta * v.x * v.x;
                let y = zeta - eta * v.y * v.y;
                let z = max(vec4(v.y + x, -v.x + y, -v.y + x, v.x + y), vec4(0.0));
                for (var k = 0; k < 4; k++) { one[k * 2 + turn] = z[k] * z[k]; sum += z[k] * z[k]; }
                v = 0.70710678 * vec2(v.x - v.y, v.x + v.y);
            }
            let k0 = exp(-3.125 * 0.25 * far) / max(sum, 1e-9);
            for (var k = 0; k < 8; k++) {
                let f = one[k] * k0;
                m[k] += d * f; s[k] += d * d * f; w[k] += f;
            }
        }
    }
    var o = vec4(0.0);
    var all = 0.0;
    for (var k = 0; k < 8; k++) {
        let n = max(w[k], 1e-9);
        let mean = m[k] / n;
        let e = abs(s[k] / n - mean * mean);
        let f = 1.0 / (1.0 + pow(1000.0 * (e.r + e.g + e.b + e.a) * u.v[0].y / 25.0, 4.0));
        o += mean * f; all += f;
    }
    return o / max(all, 1e-9);
}

//# halftone
// v0: cell size, angle, 0 dots 1 lines, 0 black on white 1 four inks 2 black on clear.
fn raster(q: vec2<f32>, turn: f32, ink: f32) -> f32 {
    let a = radians(turn);
    let g = vec2(q.x * cos(a) + q.y * sin(a), q.y * cos(a) - q.x * sin(a)) / u.v[0].x;
    var t: f32;
    var d: f32; // how fast t changes from one pixel to the next
    if (u.v[0].z > 0.5) {
        t = abs(2.0 * fract(g.y) - 1.0);
        d = 2.0 / u.v[0].x;
    } else {
        t = 0.5 + 0.25 * (cos(2.0 * PI * g.x) + cos(2.0 * PI * g.y));
        d = 0.5 * PI / u.v[0].x * length(vec2(sin(2.0 * PI * g.x), sin(2.0 * PI * g.y)));
    }
    return clamp((ink - t) / max(d, 1e-3) + 0.5, 0.0, 1.0) * step(0.002, ink);
}

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let b = smooth_at(p);
    let rgb = clamp(straight(b), vec3(0.0), vec3(1.0));
    let q = vec2<f32>(p) + 0.5;
    let turn = u.v[0].y;
    if (u.v[0].w > 0.5 && u.v[0].w < 1.5) {
        let k = 1.0 - max(rgb.r, max(rgb.g, rgb.b));
        let cmy = (1.0 - rgb - k) / max(1.0 - k, 1e-4);
        let paper = 1.0 - vec3(raster(q, turn - 30.0, cmy.x), raster(q, turn + 30.0, cmy.y), raster(q, turn - 45.0, cmy.z));
        return vec4(paper * (1.0 - raster(q, turn, k)) * c.a, c.a);
    }
    let ink = raster(q, turn, 1.0 - lum(rgb));
    if (u.v[0].w > 1.5) { return vec4(0.0, 0.0, 0.0, ink * c.a); }
    return vec4(vec3(1.0 - ink) * c.a, c.a);
}

//# clouds
// v0: size, detail, contrast, difference clouds; v1.x seed.
fn corner(i: vec2<i32>, f: vec2<f32>, seed: f32) -> f32 {
    let a = rnd(i, seed).x * 2.0 * PI;
    return dot(vec2(cos(a), sin(a)), f);
}

fn waves(q: vec2<f32>, seed: f32) -> f32 {
    let i = vec2<i32>(floor(q));
    let f = q - floor(q);
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    return mix(mix(corner(i, f, seed), corner(i + vec2(1, 0), f - vec2(1.0, 0.0), seed), w.x), mix(corner(i + vec2(0, 1), f - vec2(0.0, 1.0), seed), corner(i + vec2(1, 1), f - vec2(1.0, 1.0), seed), w.x), w.y);
}

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    var q = (vec2<f32>(p) + 0.5) / max(u.v[0].x, 1.0);
    var a = 1.0;
    var s = 0.0;
    var all = 0.0;
    for (var i = 0; i < i32(u.v[0].y); i++) {
        s += waves(q, u.v[1].x + f32(i) * 17.0) * a;
        all += a;
        a *= 0.5;
        q = vec2(q.x * 1.6 + q.y * 1.2, q.y * 1.6 - q.x * 1.2);
    }
    let t = clamp(0.5 + s / max(all, 1e-6) * 1.6 * u.v[0].z / 50.0, 0.0, 1.0);
    let rgb = mix(u.bg.rgb, u.fg.rgb, t);
    if (u.v[0].w > 0.5) { return vec4(abs(straight(c) - rgb) * c.a, c.a); }
    return vec4(rgb, 1.0);
}

//# glow
// v0: radius, strength, brightness from which it glows.
fn pre(p: vec2<i32>) -> vec4<f32> {
    let c = at(p);
    let t = u.v[0].z / 255.0;
    return c * smoothstep(t - 0.1, t + 0.1, lum(straight(c)));
}

fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let g = smooth_at(p) * (u.v[0].y / 100.0);
    let a = max(c.a, clamp(g.a, 0.0, 1.0));
    return vec4(c.rgb + g.rgb * max(vec3(a) - c.rgb, vec3(0.0)) / max(a, 1e-6), a);
}

//# vignette
// v0: amount, middle, roundness, softness; v1.xy centre.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let size = vec2<f32>(u.dims) * 0.5;
    let even = mix(size, vec2(min(size.x, size.y)), u.v[0].z / 100.0);
    let d = length((vec2<f32>(p) + 0.5 - u.v[1].xy / 100.0 * vec2<f32>(u.dims)) / even) / 1.41421356;
    let mid = u.v[0].y / 100.0;
    let wide = max(u.v[0].w / 100.0, 0.005) * 0.75;
    let t = smoothstep(mid - wide, mid + wide, d) * u.v[0].x / 100.0;
    if (t > 0.0) { return vec4(mix(c.rgb, vec3(c.a), t), c.a); }
    return vec4(c.rgb * (1.0 + t), c.a);
}

//# fringe
// v0: red and blue shifts in pixels at the picture's corner, 0 from the centre 1 one way,
// angle; v1.xy centre. Negative shifts take fringes away.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let q = vec2<f32>(p) + 0.5;
    var d = (q - u.v[1].xy / 100.0 * vec2<f32>(u.dims)) / (0.5 * length(vec2<f32>(u.dims)));
    if (u.v[0].z > 0.5) { let a = radians(u.v[0].w); d = vec2(cos(a), sin(a)); }
    let r = tap(q - d * u.v[0].x);
    let b = tap(q - d * u.v[0].y);
    return vec4(r.r, c.g, b.b, max(c.a, max(r.a, b.a)));
}

//# undistort
// v0: distortion, fine distortion, size, edges.
fn edges() -> i32 { return i32(u.v[0].w); }
fn source(p: vec2<f32>) -> vec2<f32> {
    let o = vec2<f32>(u.dims) * 0.5;
    let d = p - o;
    let r = dot(d, d) / dot(o, o);
    return o + d * (1.0 + r * (u.v[0].x + u.v[0].y * r) / 200.0) * 100.0 / max(u.v[0].z, 1.0);
}

//# ripple
// v0: height, length, angle, shape; v1: 0 across 1 along 2 rings, phase, edges.
fn edges() -> i32 { return i32(u.v[1].z); }
fn source(p: vec2<f32>) -> vec2<f32> {
    let a = radians(u.v[0].z);
    var way = vec2(cos(a), sin(a));
    var x = dot(p, way);
    if (u.v[1].x > 1.5) {
        let d = p - vec2<f32>(u.dims) * 0.5;
        x = length(d);
        way = d / max(x, 1e-4);
    }
    x = x / max(u.v[0].y, 1.0) + u.v[1].y / 360.0;
    var h = sin(x * 2.0 * PI);
    if (u.v[0].w > 1.5) { h = select(-1.0, 1.0, fract(x) < 0.5); }
    else if (u.v[0].w > 0.5) { h = 1.0 - 4.0 * abs(fract(x + 0.25) - 0.5); }
    return p + select(vec2(-way.y, way.x), way, u.v[1].x > 0.5) * h * u.v[0].x;
}

//# twirl
// v0: angle, radius in % of the smaller half side, centre.
fn edges() -> i32 { return 1; }
fn source(p: vec2<f32>) -> vec2<f32> {
    let o = u.v[0].zw / 100.0 * vec2<f32>(u.dims);
    let d = p - o;
    let r = length(d) / max(f32(min(u.dims.x, u.dims.y)) * 0.005 * u.v[0].y, 1.0);
    if (r >= 1.0) { return p; }
    let a = -radians(u.v[0].x) * (1.0 - r) * (1.0 - r);
    return o + vec2(d.x * cos(a) - d.y * sin(a), d.x * sin(a) + d.y * cos(a));
}

//# sphere
// v0: amount, radius, centre; v1.x: 0 both ways 1 sideways 2 up and down.
fn edges() -> i32 { return 1; }
fn source(p: vec2<f32>) -> vec2<f32> {
    let o = u.v[0].zw / 100.0 * vec2<f32>(u.dims);
    let big = vec2<f32>(u.dims) * 0.005 * u.v[0].y;
    var d = (p - o) / max(big, vec2(1.0));
    var f = d;
    if (u.v[1].x > 1.5) { f.x = 0.0; } else if (u.v[1].x > 0.5) { f.y = 0.0; }
    let r = length(f);
    if (r >= 1.0 || r < 1e-5) { return p; }
    let t = u.v[0].x / 100.0;
    var to = mix(r, asin(r) * 2.0 / PI, max(t, 0.0));
    if (t < 0.0) { to = mix(r, sin(r * PI * 0.5), -t); }
    return p + f * (to / r - 1.0) * max(big, vec2(1.0));
}

//# polar
// v0.x: 0 into a circle, 1 out of one.
fn edges() -> i32 { return 2; }
fn source(p: vec2<f32>) -> vec2<f32> {
    let size = vec2<f32>(u.dims);
    if (u.v[0].x < 0.5) {
        let d = (p - size * 0.5) / (size * 0.5);
        var a = 0.0;
        if (dot(d, d) > 1e-9) { a = atan2(d.x, -d.y); }
        // Beyond the circle the last row goes on.
        return vec2((a / (2.0 * PI) + 0.5) * size.x, min(length(d) * size.y, size.y - 0.5));
    }
    let a = (p.x / size.x - 0.5) * 2.0 * PI;
    let r = p.y / size.y;
    return clamp(size * 0.5 + vec2(sin(a), -cos(a)) * r * size * 0.5, vec2(0.5), size - 0.5);
}

//# displace
// v0: sideways, up and down, edges. Middle grey in the map moves nothing.
fn edges() -> i32 { return i32(u.v[0].z); }
fn source(p: vec2<f32>) -> vec2<f32> {
    if ((u.flags & HAS_MAP) == 0u) { return p; }
    let i = vec2<i32>(floor(p)) - u.map_at;
    if (any(i < vec2(0)) || any(i >= vec2<i32>(textureDimensions(map_tex)))) { return p; }
    let m = textureLoad(map_tex, i, 0);
    return p + (m.rg - 0.5 * m.a) * 2.0 * u.v[0].xy;
}

//# offset
// v0: right, down, edges.
fn edges() -> i32 { return i32(u.v[0].z); }
fn source(p: vec2<f32>) -> vec2<f32> { return p - round(u.v[0].xy); }

//# lineart
// v0: black point, white point, colours kept.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 0.0) { return c; }
    let s = clamp(straight(c), vec3(0.0), vec3(1.0));
    let lo = u.v[0].x / 255.0;
    let wide = max(u.v[0].y / 255.0 - lo, 1.0 / 255.0);
    if (u.v[0].z > 0.5) {
        // As much white as every channel can give away.
        let a = clamp((lo + wide - min(s.r, min(s.g, s.b))) / wide, 0.0, 1.0);
        if (a <= 0.0) { return vec4(0.0); }
        return vec4(clamp(s - (1.0 - a) * (lo + wide), vec3(0.0), vec3(a)) * c.a, a * c.a);
    }
    let a = clamp((lo + wide - lum(s)) / wide, 0.0, 1.0) * c.a;
    return vec4(0.0, 0.0, 0.0, a);
}

//# tones
// v0: shadows, their width, highlights, their width; v1: radius, colour.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 0.0) { return c; }
    let s = straight(c);
    let around = lum(straight(smooth_at(p)));
    let dark = clamp(1.0 - around / max(u.v[0].y / 100.0, 0.01), 0.0, 1.0);
    let light = clamp(1.0 - (1.0 - around) / max(u.v[0].w / 100.0, 0.01), 0.0, 1.0);
    let y = clamp(lum(s), 0.0, 1.0);
    var to = pow(max(y, 1e-6), 1.0 / (1.0 + 2.0 * u.v[0].x / 100.0 * dark));
    to = 1.0 - pow(max(1.0 - to, 1e-6), 1.0 / (1.0 + 2.0 * u.v[0].z / 100.0 * light));
    if (y <= 0.0) { to = 0.0; }
    if (y >= 1.0 && light <= 0.0) { to = 1.0; }
    let moved = abs(to - y) / max(max(to, y), 1e-6);
    var o = s * to / max(y, 1e-6);
    o = lum(o) + (o - lum(o)) * (1.0 + u.v[1].y / 100.0 * moved);
    return vec4(max(o, vec3(0.0)) * c.a, c.a);
}

//# pixelate
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let cell = max(i32(u.v[0].x), 2);
    let a = p / cell * cell;
    let b = min(a + vec2(cell), u.dims);
    let n = min(b - a, vec2(16));
    var s = vec4(0.0);
    for (var y = 0; y < n.y; y++) {
        for (var x = 0; x < n.x; x++) {
            s += at(a + (vec2(x, y) * 2 + 1) * (b - a) / (2 * n));
        }
    }
    return s / f32(n.x * n.y);
}

//# noise
// v0: amount, grey, seed, bell shaped.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 0.0) { return c; }
    var n = rnd(p, u.v[0].z) * 2.0 - 1.0;
    if (u.v[0].w > 0.5) { n = (n + rnd(p, u.v[0].z + 1000.0) * 2.0 + rnd(p, u.v[0].z + 2000.0) * 2.0 - 2.0) * 0.6; }
    if (u.v[0].y > 0.5) { n = vec3(n.x); }
    return vec4((straight(c) + n * u.v[0].x / 100.0) * c.a, c.a);
}

//# fade
// The layer after a filter (src) and before it (aux). v0: opacity, blend mode.
fn effect(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let old = aux_load(p);
    var o = c;
    let mode = u32(u.v[0].y);
    if (mode > 0u && c.a > 0.0 && old.a > 0.0) {
        let one = vec3(1.0);
        o = vec4(clamp(blend_rgb(mode, clamp(straight(old), vec3(0.0), one), clamp(straight(c), vec3(0.0), one)), vec3(0.0), one) * c.a, c.a);
    }
    return mix(old, o, u.v[0].x / 100.0);
}
