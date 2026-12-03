// Free transform preview and commit: the floating pixels, scaled and rotated about their
// centre, drawn over what stays behind on the layer. Writes a whole layer.

struct U {
    // Inverse of the 2x2 scale/rotate matrix, column major: (a, b) first column, (c, d) second.
    inv: vec4<f32>,
    // Document position of the floating pixels' centre after the transform.
    center: vec2<f32>,
    // Size of the floating pixels.
    size: vec2<f32>,
    has_base: u32,
    p0: u32,
    p1: u32,
    p2: u32,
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

fn texel(p: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(src_tex));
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

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    var base = vec4(0.0);
    if (u.has_base != 0u) {
        base = textureLoad(base_tex, vec2<i32>(pos.xy), 0);
    }
    let v = pos.xy - u.center;
    let q = vec2(u.inv.x * v.x + u.inv.z * v.y, u.inv.y * v.x + u.inv.w * v.y) + u.size * 0.5;
    // Shrinking a lot: average four bilinear taps a quarter pixel apart (cheap supersampling).
    let s = max(length(u.inv.xy), length(u.inv.zw));
    var c: vec4<f32>;
    if (s > 1.5) {
        let dx = vec2(u.inv.x, u.inv.y) * 0.25;
        let dy = vec2(u.inv.z, u.inv.w) * 0.25;
        c = (bilinear(q - dx - dy) + bilinear(q + dx - dy) + bilinear(q - dx + dy) + bilinear(q + dx + dy)) * 0.25;
    } else {
        c = bilinear(q);
    }
    return c + base * (1.0 - c.a);
}
