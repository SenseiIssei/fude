// Image adjustments and filters on one layer. Writes the filtered layer to a scratch
// target; the app shows it as a live preview and copies it back on apply.

struct F {
    params: vec4<f32>,
    mode: u32,
    flags: u32,
    radius: i32,
    dir: u32,
};

const HAS_SEL: u32 = 1u;

@group(0) @binding(0) var<uniform> f: F;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var orig: texture_2d<f32>;
@group(0) @binding(3) var sel_tex: texture_2d<f32>;
@group(0) @binding(4) var lut: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn rgb2hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    let l = (mx + mn) * 0.5;
    if (mx == mn) { return vec3(0.0, 0.0, l); }
    let d = mx - mn;
    var s: f32;
    if (l > 0.5) { s = d / (2.0 - mx - mn); } else { s = d / (mx + mn); }
    var h: f32;
    if (mx == c.r) {
        h = (c.g - c.b) / d + select(0.0, 6.0, c.g < c.b);
    } else if (mx == c.g) {
        h = (c.b - c.r) / d + 2.0;
    } else {
        h = (c.r - c.g) / d + 4.0;
    }
    return vec3(h / 6.0, s, l);
}

fn hue2rgb(p: f32, q: f32, t0: f32) -> f32 {
    var t = fract(t0);
    if (t < 1.0 / 6.0) { return p + (q - p) * 6.0 * t; }
    if (t < 0.5) { return q; }
    if (t < 2.0 / 3.0) { return p + (q - p) * (2.0 / 3.0 - t) * 6.0; }
    return p;
}

fn hsl2rgb(h: vec3<f32>) -> vec3<f32> {
    if (h.y <= 0.0) { return vec3(h.z); }
    var q: f32;
    if (h.z < 0.5) { q = h.z * (1.0 + h.y); } else { q = h.z + h.y - h.z * h.y; }
    let p = 2.0 * h.z - q;
    return vec3(hue2rgb(p, q, h.x + 1.0 / 3.0), hue2rgb(p, q, h.x), hue2rgb(p, q, h.x - 1.0 / 3.0));
}

fn load_clamped(t: texture_2d<f32>, p: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(t)) - vec2(1);
    return textureLoad(t, clamp(p, vec2(0), d), 0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let dims = vec2<i32>(textureDimensions(src));
    var c = textureLoad(src, p, 0);
    var out = c;
    switch f.mode {
        case 0u: { // hue / saturation / lightness
            if (c.a > 0.0) {
                var h = rgb2hsl(c.rgb / c.a);
                h.x = fract(h.x + f.params.x);
                h.y = clamp(h.y * (1.0 + f.params.y), 0.0, 1.0);
                var rgb = hsl2rgb(h);
                let l = f.params.z;
                if (l > 0.0) { rgb = mix(rgb, vec3(1.0), l); } else { rgb = rgb * (1.0 + l); }
                out = vec4(clamp(rgb, vec3(0.0), vec3(1.0)) * c.a, c.a);
            }
        }
        case 1u: { // brightness / contrast
            if (c.a > 0.0) {
                var rgb = c.rgb / c.a;
                rgb = (rgb - 0.5) * (1.0 + f.params.y) + 0.5 + f.params.x;
                out = vec4(clamp(rgb, vec3(0.0), vec3(1.0)) * c.a, c.a);
            }
        }
        case 2u: { // invert
            out = vec4(c.a - c.rgb, c.a);
        }
        case 3u: { // desaturate
            let y = dot(c.rgb, vec3(0.299, 0.587, 0.114));
            out = vec4(vec3(y), c.a);
        }
        case 4u: { // separable gaussian blur, premultiplied so edges do not darken
            let r = max(f.radius, 1);
            let sigma = f32(r) / 2.5;
            var dir = vec2(1, 0);
            if (f.dir == 1u) { dir = vec2(0, 1); }
            var acc = vec4(0.0);
            var wsum = 0.0;
            for (var i = -r; i <= r; i = i + 1) {
                let w = exp(-f32(i * i) / (2.0 * sigma * sigma));
                acc = acc + load_clamped(src, p + dir * i) * w;
                wsum = wsum + w;
            }
            out = acc / wsum;
        }
        case 5u: { // flip horizontal
            out = textureLoad(src, vec2(dims.x - 1 - p.x, p.y), 0);
        }
        case 6u: { // flip vertical
            out = textureLoad(src, vec2(p.x, dims.y - 1 - p.y), 0);
        }
        case 7u: { // posterize
            if (c.a > 0.0) {
                let n = max(f.params.x, 2.0) - 1.0;
                let rgb = floor(c.rgb / c.a * n + 0.5) / n;
                out = vec4(rgb * c.a, c.a);
            }
        }
        case 8u: { // sharpen (unsharp, 3x3)
            let n = load_clamped(src, p + vec2(0, -1)) + load_clamped(src, p + vec2(0, 1))
                + load_clamped(src, p + vec2(-1, 0)) + load_clamped(src, p + vec2(1, 0));
            out = clamp(c + (c * 4.0 - n) * f.params.x, vec4(0.0), vec4(1.0));
            out = vec4(min(out.rgb, vec3(out.a)), out.a);
        }
        case 9u: { // levels and curves: one table lookup per channel
            if (c.a > 0.0) {
                let i = vec3<i32>(round(clamp(c.rgb / c.a, vec3(0.0), vec3(1.0)) * 255.0));
                let rgb = vec3(textureLoad(lut, vec2(i.r, 0), 0).r, textureLoad(lut, vec2(i.g, 0), 0).g, textureLoad(lut, vec2(i.b, 0), 0).b);
                out = vec4(rgb * c.a, c.a);
            }
        }
        default: {}
    }
    // Only the last pass of a filter blends with the selection, against the untouched layer.
    if ((f.flags & HAS_SEL) != 0u) {
        let s = textureLoad(sel_tex, p, 0).r;
        out = mix(textureLoad(orig, p, 0), out, s);
    }
    return out;
}
