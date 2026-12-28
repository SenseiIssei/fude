// Layer styles: works out how strongly an effect covers each pixel, from the alpha of
// the layer in a window around one tile of the document. The colour and blend mode come
// later, in composite.wgsl.

struct U {
    // Document position of the window (src and seeds), or of the reduced blur grid.
    win: vec2<i32>,
    // Document position of the render target.
    org: vec2<i32>,
    // Used size of the texture being read (the textures are often larger).
    dim: vec2<i32>,
    // How far a shadow is moved.
    shift: vec2<i32>,
    mode: u32,
    // 1: measured inwards from the edge instead of outwards.
    inner: u32,
    step: i32,
    // The blur runs on a grid this many times coarser.
    f: i32,
    // Solid growth, or half the stroke, in pixels.
    grow: f32,
    // Blur radius on the reduced grid.
    radius: f32,
    // Kind of bevel, or 1 for an inverted satin.
    kind: u32,
    // 1: the lit side of a bevel, 0 the dark one.
    lit: u32,
    // Where a bevel's light comes from, and how high its edge is in pixels.
    light: vec4<f32>,
};

const SEED: u32 = 0u;
const JUMP: u32 = 1u;

const SHAPE: u32 = 0u;
const BLUR_X: u32 = 1u;
const BLUR_Y: u32 = 2u;
const PLACE: u32 = 3u;
const EDGE: u32 = 4u;
const DEEP: u32 = 5u;
const HEIGHT: u32 = 6u;
const SHADE: u32 = 7u;
const SATIN: u32 = 8u;

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src: texture_2d<f32>;
// Position (plus one) of the nearest pixel on the other side of the edge, 0 for none.
@group(0) @binding(2) var seeds: texture_2d<u32>;
@group(0) @binding(3) var blur: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn alpha(p: vec2<i32>) -> f32 {
    return textureLoad(src, clamp(p, vec2(0), u.dim - 1), 0).a;
}

// Distance from p to the edge that runs through or beside the seed pixel: its coverage
// says how far the edge is from its middle.
fn seed_dist(p: vec2<i32>, s: vec2<u32>) -> f32 {
    if (s.x == 0u) { return 1e9; }
    let q = vec2<i32>(s) - 1;
    let a = textureLoad(src, q, 0).a;
    let d = length(vec2<f32>(p - q));
    return d + select(0.5 - a, a - 0.5, u.inner == 1u);
}

fn edge_dist(p: vec2<i32>) -> f32 {
    return seed_dist(p, textureLoad(seeds, clamp(p, vec2(0), u.dim - 1), 0).xy);
}

@fragment
fn fs_seed(@builtin(position) pos: vec4<f32>) -> @location(0) vec2<u32> {
    let p = vec2<i32>(pos.xy);
    if (u.mode == SEED) {
        let a = textureLoad(src, p, 0).a;
        // Faint specks throw no outline of their own.
        let hit = select(a >= 0.1, a < 0.5, u.inner == 1u);
        return select(vec2(0u), vec2<u32>(p) + 1u, hit);
    }
    var best = vec2(0u);
    var bd = 1e9;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let q = p + vec2(i, j) * u.step;
            if (any(q < vec2(0)) || any(q >= u.dim)) { continue; }
            let s = textureLoad(seeds, q, 0).xy;
            let d = seed_dist(p, s);
            if (d < bd) {
                bd = d;
                best = s;
            }
        }
    }
    return best;
}

// The shape a shadow or glow is made of: the layer's alpha (or what is missing from it),
// grown by the solid part.
fn shape(p: vec2<i32>) -> f32 {
    var a = alpha(p);
    if (u.inner == 1u) { a = 1.0 - a; }
    if (u.grow > 0.0) {
        a = max(a, clamp(u.grow + 0.5 - edge_dist(p), 0.0, 1.0));
    }
    return a;
}

fn coarse(p: vec2<i32>) -> f32 {
    return textureLoad(blur, clamp(p, vec2(0), u.dim - 1), 0).r;
}

// The reduced grid at window position d, smoothed between its cells.
fn level(d: vec2<i32>) -> f32 {
    if (u.f == 1) { return coarse(d); }
    let q = (vec2<f32>(d) + 0.5) / f32(u.f) - 0.5;
    let b = vec2<i32>(floor(q));
    let t = q - floor(q);
    return mix(mix(coarse(b), coarse(b + vec2(1, 0)), t.x), mix(coarse(b + vec2(0, 1)), coarse(b + vec2(1, 1)), t.x), t.y);
}

// Mean distance to the edge in one cell of the reduced grid, at most the bevel's size.
fn cell_dist(p: vec2<i32>) -> f32 {
    var v = 0.0;
    for (var j = 0; j < u.f; j++) {
        for (var i = 0; i < u.f; i++) {
            v += clamp(edge_dist(p * u.f + vec2(i, j)), 0.0, u.grow);
        }
    }
    return v / f32(u.f * u.f);
}

@fragment
fn fs_cover(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    var v = 0.0;
    switch u.mode {
        case SHAPE: {
            for (var j = 0; j < u.f; j++) {
                for (var i = 0; i < u.f; i++) {
                    v += shape(p * u.f + vec2(i, j));
                }
            }
            v = v / f32(u.f * u.f);
        }
        case BLUR_X, BLUR_Y: {
            let dir = select(vec2(0, 1), vec2(1, 0), u.mode == BLUR_X);
            let n = i32(ceil(u.radius));
            let k = -0.5 / max(u.radius * u.radius * 0.16, 1e-4);
            var sum = 0.0;
            for (var i = -n; i <= n; i++) {
                let w = exp(k * f32(i * i));
                v += w * coarse(p + dir * i);
                sum += w;
            }
            v = v / sum;
        }
        case PLACE: {
            v = level(p + u.org - u.shift - u.win);
        }
        case SATIN: {
            let d = p + u.org - u.win;
            v = abs(level(d - u.shift) - level(d + u.shift));
            if (u.kind == 1u) { v = 1.0 - v; }
        }
        // How deep inside the layer, in pixels.
        case DEEP: { v = cell_dist(p); }
        // The bevel's height, 0 to 1. Kinds: 0 outer, 1 inner, 2 emboss, 3 pillow emboss.
        case HEIGHT: {
            var d = 0.0;
            if (u.kind != 0u) { d = coarse(p); }
            if (u.kind != 1u) { d -= cell_dist(p); }
            switch u.kind {
                case 0u: { v = d / u.grow + 1.0; }
                case 1u: { v = d / u.grow; }
                case 2u: { v = d / u.grow + 0.5; }
                default: { v = abs(d) * 2.0 / u.grow; }
            }
            v = clamp(v, 0.0, 1.0);
        }
        case SHADE: {
            let d = p + u.org - u.win;
            let s = u.f;
            let g = vec2(level(d + vec2(s, 0)) - level(d - vec2(s, 0)), level(d + vec2(0, s)) - level(d - vec2(0, s))) * u.light.w / f32(2 * s);
            let n = normalize(vec3(-g, 1.0));
            // Flat ground is neither lit nor dark.
            let k = dot(n, u.light.xyz) - u.light.z;
            if (u.lit == 1u) {
                v = clamp(k / max(1.0 - u.light.z, 0.05), 0.0, 1.0);
            } else {
                v = clamp(-k / max(u.light.z, 0.05), 0.0, 1.0);
            }
        }
        default: {
            v = clamp(u.grow + 0.5 - edge_dist(p + u.org - u.win), 0.0, 1.0);
        }
    }
    return vec4(v, 0.0, 0.0, 1.0);
}
