// Filter layers (fxlayer.rs), added to composite.wgsl in the pipeline made for them.
// `to` is what is below, filtered; coverage changes along with the colour.
fn filtered(below: vec4<f32>, to: vec4<f32>, k: f32) -> vec4<f32> {
    var o = to;
    if (u.mode != 0u && u.mode != 26u && to.a > 0.0 && below.a > 0.0) {
        let c = unpremul(to);
        o = vec4(((1.0 - below.a) * c + below.a * blend_rgb(u.mode, unit(unpremul(below)), unit(c))) * to.a, to.a);
    }
    return mix(below, o, k);
}
