// Mesh, cage and puppet transforms: the floating pixels on a net of triangles, drawn over
// what stays behind on the layer.

struct U {
    // Document size.
    size: vec2<f32>,
    way: u32,
    open: u32,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var src_tex: texture_2d<f32>;

struct V {
    @builtin(position) pos: vec4<f32>,
    // Place in the floating pixels.
    @location(0) q: vec2<f32>,
};

@vertex
fn vs_main(@location(0) at: vec2<f32>, @location(1) q: vec2<f32>) -> V {
    let p = at / u.size * 2.0 - 1.0;
    return V(vec4(p.x, -p.y, 0.0, 1.0), q);
}

fn texel(p: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(src_tex));
    if (any(p < vec2(0)) || any(p >= d)) {
        return vec4(0.0);
    }
    return textureLoad(src_tex, p, 0);
}

@fragment
fn fs_main(v: V) -> @location(0) vec4<f32> {
    let dx = dpdx(v.q);
    let dy = dpdy(v.q);
    let s = max(length(dx), length(dy));
    if (u.way == 1u || s <= 1.5) {
        return sample_at(v.q, u.way, u.open != 0u);
    }
    // Shrunk: the average of what the pixel covers.
    let n = clamp(i32(ceil(s * 0.5)), 2, 16);
    var c = vec4(0.0);
    for (var j = 0; j < n; j = j + 1) {
        for (var i = 0; i < n; i = i + 1) {
            let t = (vec2(f32(i), f32(j)) + 0.5) / f32(n) - 0.5;
            c = c + bilinear(v.q + dx * t.x + dy * t.y);
        }
    }
    return c / f32(n * n);
}
