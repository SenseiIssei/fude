// A mask over the canvas: red film, on black, on white, or the mask itself.

struct V {
    m: vec4<f32>,
    t: vec2<f32>,
    doc_size: vec2<f32>,
    paste: vec4<f32>,
    target_size: vec2<f32>,
    scale: f32,
    checker: f32,
    // x: 1 red, 2 black, 3 white, 4 the mask
    look: vec4<f32>,
};

@group(0) @binding(0) var<uniform> v: V;
@group(0) @binding(1) var mask_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let d = vec2(v.m.x * pos.x + v.m.y * pos.y, v.m.z * pos.x + v.m.w * pos.y) + v.t;
    if (d.x < 0.0 || d.y < 0.0 || d.x >= v.doc_size.x || d.y >= v.doc_size.y) {
        return vec4(0.0);
    }
    let m = clamp(textureLoad(mask_tex, vec2<i32>(d), 0).r, 0.0, 1.0);
    if (v.look.x > 3.5) {
        return vec4(vec3(m), 1.0);
    }
    if (v.look.x > 2.5) {
        return vec4(1.0 - m);
    }
    if (v.look.x > 1.5) {
        return vec4(0.0, 0.0, 0.0, 1.0 - m);
    }
    let k = (1.0 - m) * 0.5;
    return vec4(vec3(0.95, 0.12, 0.1) * k, k);
}
