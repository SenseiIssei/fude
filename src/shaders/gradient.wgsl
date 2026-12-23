// Linear or radial gradient painted over a whole layer (inside the selection), written to
// the preview texture. A little dither keeps long, soft gradients free of banding.

struct U {
    a: vec2<f32>,
    b: vec2<f32>,
    // Premultiplied colours at the start and the end.
    c0: vec4<f32>,
    c1: vec4<f32>,
    radial: u32,
    flags: u32,
    opacity: f32,
    pad: u32,
};

// Bits per channel of the target: 0 for 8, 1 for 16, 2 for 32 bit float.
override DEPTH: u32 = 0u;

const HAS_SEL: u32 = 1u;
const LOCK_ALPHA: u32 = 2u;

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var layer_tex: texture_2d<f32>;
@group(0) @binding(2) var sel_tex: texture_2d<f32>;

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

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let l = textureLoad(layer_tex, p, 0);
    let d = u.b - u.a;
    let len2 = max(dot(d, d), 1e-6);
    var t: f32;
    if (u.radial != 0u) {
        t = length(pos.xy - u.a) / sqrt(len2);
    } else {
        t = dot(pos.xy - u.a, d) / len2;
    }
    t = clamp(t, 0.0, 1.0);
    var g = mix(u.c0, u.c1, t);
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
