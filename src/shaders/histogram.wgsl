// Every n-th pixel of the picture, unmixed, into a small target the histogram is counted
// from. Averages would hide the darkest and lightest pixels.

@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let size = textureDimensions(src);
    // The same sum as `step_of` in histogram.rs.
    let n = max((max(size.x, size.y) + 511u) / 512u, 1u);
    return textureLoad(src, min(vec2<u32>(pos.xy) * n, size - 1u), 0);
}
