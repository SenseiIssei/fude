// Quick mask: the selection as a red film over the canvas, with the stroke being drawn
// mixed in the same way it will be baked into the selection.

struct V {
    m: vec4<f32>,
    t: vec2<f32>,
    doc_size: vec2<f32>,
    paste: vec4<f32>,
    target_size: vec2<f32>,
    scale: f32,
    checker: f32,
    // grey of the stroke, its opacity, 1 while a stroke is drawn
    stroke: vec4<f32>,
};

@group(0) @binding(0) var<uniform> v: V;
@group(0) @binding(1) var sel_tex: texture_2d<f32>;
@group(0) @binding(2) var stroke_tex: texture_2d<f32>;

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
    let p = vec2<i32>(d);
    var m = textureLoad(sel_tex, p, 0).r;
    if (v.stroke.z > 0.5) {
        let a = clamp(textureLoad(stroke_tex, p, 0).r, 0.0, 1.0) * v.stroke.y;
        m = v.stroke.x * a + m * (1.0 - a);
    }
    // Half strong red where nothing is selected, like the usual quick mask.
    let k = (1.0 - clamp(m, 0.0, 1.0)) * 0.5;
    return vec4(vec3(0.95, 0.12, 0.1) * k, k);
}
