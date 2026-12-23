// Dodge, burn and sponge. The stroke's coverage builds up in the mask like any stroke;
// this pass writes the layer afresh from the pixels before the stroke (orig), so weak
// strokes lose nothing to 8 bit rounding and dabs never work on their own result.

struct U {
    // 0 dodge, 1 burn, 2 sponge.
    kind: u32,
    // 0 shadows, 1 midtones, 2 highlights; for the sponge 1 saturates, 0 desaturates.
    range: u32,
    exposure: f32,
    pad: f32,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var orig_tex: texture_2d<f32>;
@group(0) @binding(2) var mask_tex: texture_2d<f32>;
@group(0) @binding(3) var sel_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// Every curve keeps black and white in order: it never turns downward.
fn dodge(c: vec3<f32>, a: f32) -> vec3<f32> {
    switch u.range {
        case 0u: { return c + (1.0 - c) * (1.0 - c) * a * 0.5; }
        case 2u: { return c * (1.0 + a * 0.5 * c); }
        default: { return c + c * (1.0 - c) * a; }
    }
}

fn burn(c: vec3<f32>, a: f32) -> vec3<f32> {
    switch u.range {
        case 0u: { return c - c * (1.0 - c) * (1.0 - c) * (1.0 - c) * a; }
        case 2u: { return c * (1.0 - a * 0.5 * c); }
        default: { return c - c * (1.0 - c) * a; }
    }
}

// Moves the colour away from or towards its grey, at the same brightness.
fn sponge(c: vec3<f32>, a: f32) -> vec3<f32> {
    let y = dot(c, vec3(0.299, 0.587, 0.114));
    let d = c - y;
    if (u.range == 0u) {
        return y + d * (1.0 - a);
    }
    // As far as the nearest channel's end, so no channel clips and shifts the hue.
    let room = min((1.0 - y) / max(max(d.r, max(d.g, d.b)), 1e-5), y / max(-min(d.r, min(d.g, d.b)), 1e-5));
    return y + d * min(1.0 + a, max(room, 1.0));
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let old = textureLoad(orig_tex, p, 0);
    var sel_at = p;
    if (textureDimensions(sel_tex).x == 1u) {
        sel_at = vec2(0);
    }
    let a = clamp(textureLoad(mask_tex, p, 0).r * u.exposure * textureLoad(sel_tex, sel_at, 0).r, 0.0, 1.0);
    if (a <= 0.0 || old.a <= 0.0) {
        return old;
    }
    let all = old.rgb / old.a;
    let c = clamp(all, vec3(0.0), vec3(1.0));
    var n = c;
    switch u.kind {
        case 0u: { n = dodge(c, a); }
        case 1u: { n = burn(c, a); }
        default: { n = sponge(c, a); }
    }
    // What a float layer has beyond white stays on top.
    return vec4((clamp(n, vec3(0.0), vec3(1.0)) + (all - c)) * old.a, old.a);
}
