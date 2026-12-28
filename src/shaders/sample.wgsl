// Reading `src_tex` between its pixels; put behind the shaders that move pixels.
// Ways: 0 bilinear, 1 nearest pixel, 2 bicubic, 3 Lanczos.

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

// Weight of a pixel `x` away, Catmull-Rom or Lanczos with three lobes.
fn reach_weight(x: f32, lanczos: bool) -> f32 {
    let t = abs(x);
    if (lanczos) {
        if (t < 1e-4) { return 1.0; }
        if (t >= 3.0) { return 0.0; }
        let p = 3.14159265 * t;
        return 3.0 * sin(p) * sin(p / 3.0) / (p * p);
    }
    if (t < 1.0) { return (1.5 * t - 2.5) * t * t + 1.0; }
    if (t < 2.0) { return ((-0.5 * t + 2.5) * t - 4.0) * t + 2.0; }
    return 0.0;
}

// `open`: colours may be brighter than white.
fn sharp(q: vec2<f32>, lanczos: bool, open: bool) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    let n = select(2, 3, lanczos);
    var sum = vec4(0.0);
    var all = 0.0;
    var top = 0.0;
    for (var y = 1 - n; y <= n; y = y + 1) {
        let wy = reach_weight(f32(y) - f.y, lanczos);
        for (var x = 1 - n; x <= n; x = x + 1) {
            let w = wy * reach_weight(f32(x) - f.x, lanczos);
            let t = texel(i + vec2(x, y));
            sum = sum + t * w;
            all = all + w;
            top = max(top, max(t.r, max(t.g, t.b)));
        }
    }
    let c = sum / all;
    let a = clamp(c.a, 0.0, 1.0);
    // Both overshoot at hard edges; premultiplied colour stays inside its alpha.
    return vec4(clamp(c.rgb, vec3(0.0), vec3(select(a, max(a, top), open))), a);
}

fn sample_at(q: vec2<f32>, way: u32, open: bool) -> vec4<f32> {
    if (way == 1u) { return texel(vec2<i32>(floor(q))); }
    if (way >= 2u) { return sharp(q, way == 3u, open); }
    return bilinear(q);
}
