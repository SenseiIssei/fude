// A gradient painted over a whole layer (inside the selection), written to the preview
// texture. A little dither keeps long, soft gradients free of banding.

struct U {
    a: vec2<f32>,
    b: vec2<f32>,
    // 0 linear, 1 radial, 2 angle, 3 reflected, 4 diamond.
    shape: u32,
    flags: u32,
    opacity: f32,
    stops: u32,
};

// Bits per channel of the target: 0 for 8, 1 for 16, 2 for 32 bit float.
override DEPTH: u32 = 0u;

const HAS_SEL: u32 = 1u;
const LOCK_ALPHA: u32 = 2u;
const REPEAT: u32 = 4u;
const THERE_AND_BACK: u32 = 8u;

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var layer_tex: texture_2d<f32>;
@group(0) @binding(2) var sel_tex: texture_2d<f32>;
// Premultiplied colours in the first row, their places (0 to 1, rising) in the second.
@group(0) @binding(3) var stop_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

fn place(i: i32) -> f32 {
    return textureLoad(stop_tex, vec2(i, 1), 0).r;
}

fn colour_at(t: f32) -> vec4<f32> {
    var lo = 0;
    var hi = i32(u.stops) - 1;
    if (t <= place(lo)) { return textureLoad(stop_tex, vec2(lo, 0), 0); }
    if (t >= place(hi)) { return textureLoad(stop_tex, vec2(hi, 0), 0); }
    while (hi - lo > 1) {
        let mid = (lo + hi) / 2;
        if (place(mid) <= t) { lo = mid; } else { hi = mid; }
    }
    let p = place(lo);
    let q = place(hi);
    let f = clamp((t - p) / max(q - p, 1e-6), 0.0, 1.0);
    return mix(textureLoad(stop_tex, vec2(lo, 0), 0), textureLoad(stop_tex, vec2(hi, 0), 0), f);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let l = textureLoad(layer_tex, p, 0);
    let d = u.b - u.a;
    let len2 = max(dot(d, d), 1e-6);
    let v = pos.xy - u.a;
    // Along the drag and across it, in its lengths.
    let q = vec2(dot(v, d), v.y * d.x - v.x * d.y) / len2;
    var t = q.x;
    switch u.shape {
        case 1u: { t = length(q); }
        // The centre itself has no angle.
        case 2u: { if (any(q != vec2(0.0))) { t = fract(atan2(q.y, q.x) / 6.2831853); } }
        case 3u: { t = abs(q.x); }
        case 4u: { t = abs(q.x) + abs(q.y); }
        default: {}
    }
    if ((u.flags & REPEAT) != 0u) {
        t = fract(t);
    } else if ((u.flags & THERE_AND_BACK) != 0u) {
        t = 1.0 - abs(1.0 - 2.0 * fract(t * 0.5));
    }
    var g = colour_at(clamp(t, 0.0, 1.0));
    if (DEPTH < 2u) {
        // Half a step of the target either way.
        let step = select(255.0, 65535.0, DEPTH == 1u);
        g = clamp(g + vec4((hash(pos.xy) - 0.5) / step) * vec4(1.0, 1.0, 1.0, 0.0), vec4(0.0), vec4(1.0));
        g = vec4(min(g.rgb, vec3(g.a)), g.a);
    }
    var k = u.opacity;
    if ((u.flags & HAS_SEL) != 0u) {
        k = k * textureLoad(sel_tex, p, 0).r;
    }
    g = g * k;
    if ((u.flags & LOCK_ALPHA) != 0u) {
        var s = vec3(0.0);
        if (g.a > 0.0) {
            s = g.rgb / g.a;
        }
        return vec4(mix(l.rgb, s * l.a, g.a), l.a);
    }
    return g + l * (1.0 - g.a);
}
