// Wet edges: paint runs to the rim of the stroke and leaves its middle thinner. Works on
// the finished coverage: a place is at the rim when what lies around it is lower than the
// highest coverage nearby.

struct U {
    // How much the middle loses, and the width of the rim in pixels.
    amount: f32,
    rim: f32,
    p0: f32,
    p1: f32,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var raw_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let c = clamp(textureLoad(raw_tex, p, 0).r, 0.0, 1.0);
    if (c <= 0.0) {
        return vec4(0.0);
    }
    // At the border of the picture the paint goes on as it is.
    let hi = vec2<i32>(textureDimensions(raw_tex)) - 1;
    var sum = 0.0;
    var top = c;
    for (var i = 0; i < 18; i++) {
        // Twelve places on the rim's width, six halfway.
        let far = i < 12;
        let a = f32(i) * select(1.0471976, 0.5235988, far) + select(0.26, 0.0, far);
        let r = u.rim * select(0.5, 1.0, far);
        let q = clamp(vec2<i32>(round(pos.xy - 0.5 + vec2(cos(a), sin(a)) * r)), vec2(0), hi);
        let v = clamp(textureLoad(raw_tex, q, 0).r, 0.0, 1.0);
        sum += v;
        top = max(top, v);
    }
    let edge = 1.0 - smoothstep(0.55, 0.98, sum / (18.0 * max(top, 1e-4)));
    let o = c * mix(1.0 - 0.65 * u.amount, 1.0, edge);
    return vec4(o, 0.0, 0.0, o);
}
