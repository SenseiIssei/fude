// Shows the composited document in the window (and draws layer thumbnails): any affine
// view transform, a checkerboard under transparency and a box filter when zoomed out.

struct V {
    // screen pixel -> document pixel: doc = m * screen + t
    m: vec4<f32>,
    t: vec2<f32>,
    doc_size: vec2<f32>,
    paste: vec4<f32>,
    target_size: vec2<f32>,
    // document pixels per screen pixel
    scale: f32,
    checker: f32,
};

@group(0) @binding(0) var<uniform> v: V;
@group(0) @binding(1) var doc_tex: texture_2d<f32>;
@group(0) @binding(2) var lin: sampler;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn to_doc(s: vec2<f32>) -> vec2<f32> {
    return vec2(v.m.x * s.x + v.m.y * s.y, v.m.z * s.x + v.m.w * s.y) + v.t;
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4(shade(pos.xy).rgb, 1.0);
}

// Colour at a screen pixel. Alpha 0 marks what is not the picture (surround, masks).
fn shade(pos: vec2<f32>) -> vec4<f32> {
    var d = to_doc(pos);
    // Tile mode: the picture repeats on every side.
    let tile = v.paste.a > 1.5;
    if (tile) {
        d = d - floor(d / v.doc_size) * v.doc_size;
    }
    let outside = d.x < 0.0 || d.y < 0.0 || d.x >= v.doc_size.x || d.y >= v.doc_size.y;
    if (outside && v.paste.a > 0.5) {
        // Soft shadow just outside the page.
        let out = max(max(-d.x, d.x - v.doc_size.x), max(-d.y, d.y - v.doc_size.y)) / max(v.scale, 0.001);
        let sh = (1.0 - smoothstep(0.0, 14.0, out)) * 0.35;
        return vec4(v.paste.rgb * (1.0 - sh), 0.0);
    }
    var c = vec4(0.0);
    if (outside) {
        // A layer kept small: transparent around its paint.
    } else if (v.scale <= 0.25 && abs(v.m.y) < 1e-6) {
        // Strongly magnified and not rotated: crisp pixels.
        c = textureLoad(doc_tex, vec2<i32>(d), 0);
    } else if (v.scale <= 1.0) {
        c = textureSampleLevel(doc_tex, lin, d / v.doc_size, 0.0);
    } else {
        // Minified: average the footprint so fine lines do not shimmer.
        let n = i32(clamp(ceil(v.scale), 2.0, 6.0));
        let step = vec2(v.m.x, v.m.z) / f32(n);
        let step2 = vec2(v.m.y, v.m.w) / f32(n);
        let start = d - (step + step2) * (f32(n) - 1.0) * 0.5;
        for (var j = 0; j < n; j = j + 1) {
            for (var i = 0; i < n; i = i + 1) {
                var q = start + step * f32(i) + step2 * f32(j);
                if (tile) {
                    q = q - floor(q / v.doc_size) * v.doc_size;
                }
                c = c + textureSampleLevel(doc_tex, lin, q / v.doc_size, 0.0);
            }
        }
        c = c / f32(n * n);
    }
    if (v.checker < 0.0) {
        // A layer mask (one channel): show it as grey.
        return vec4(vec3(c.r), 0.0);
    }
    let cs = max(v.checker, 1.0);
    let cell = vec2<i32>(floor(pos / cs));
    let k = select(0.82, 1.0, ((cell.x + cell.y) & 1) == 0);
    return vec4(c.rgb + vec3(k) * (1.0 - c.a), 1.0);
}
