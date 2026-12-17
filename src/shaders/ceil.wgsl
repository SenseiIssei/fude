// Caps the stroke coverage by the stroke's ceiling (opacity from pressure). Drawn over
// the batch's bounds with a min blend into the coverage mask.

@group(0) @binding(0) var ceil_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(ceil_tex, vec2<i32>(pos.xy), 0).r;
    return vec4(c, 0.0, 0.0, c);
}
