
// The same picture through a 3D table: document colours in, monitor colours out.
@group(1) @binding(0) var table: texture_3d<f32>;

@fragment
fn fs_table(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = shade(pos.xy);
    if (c.a < 0.5) {
        return vec4(c.rgb, 1.0);
    }
    let n = vec3<f32>(textureDimensions(table));
    return vec4(textureSampleLevel(table, lin, (clamp(c.rgb, vec3(0.0), vec3(1.0)) * (n - 1.0) + 0.5) / n, 0.0).rgb, 1.0);
}
