// Dual brush: the stroke mask is the first tip's coverage cut by the second tip's.
// texmode.wgsl comes before this file.

struct U {
    mode: u32,
    p0: u32,
    p1: u32,
    p2: u32,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var first_tex: texture_2d<f32>;
@group(0) @binding(2) var second_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let a = clamp(textureLoad(first_tex, p, 0).r, 0.0, 1.0);
    let t = clamp(textureLoad(second_tex, p, 0).r, 0.0, 1.0);
    let o = tex_mode(u.mode, a, t, 1.0);
    return vec4(o, 0.0, 0.0, o);
}
