// Image adjustments and filters on one layer. Writes the filtered layer to a scratch
// target; the app shows it as a live preview and copies it back on apply.

struct F {
    params: vec4<f32>,
    mode: u32,
    flags: u32,
    radius: i32,
    dir: u32,
};

// Bits per channel of the target: 0 for 8, 1 for 16, 2 for 32 bit float.
override DEPTH: u32 = 0u;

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

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.3, 0.59, 0.11));
}

// The colour with another brightness, as in composite.wgsl.
fn set_lum(c: vec3<f32>, to: f32) -> vec3<f32> {
    var o = c + (to - lum(c));
    let n = min(o.r, min(o.g, o.b));
    let x = max(o.r, max(o.g, o.b));
    if (n < 0.0) { o = to + (o - to) * to / max(to - n, 1e-6); }
    if (x > 1.0) { o = to + (o - to) * (1.0 - to) / max(x - to, 1e-6); }
    return o;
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

// The table at 0..1; a finer layer reads between two of its entries.
fn look(v: f32) -> vec3<f32> {
    if (DEPTH > 0u) {
        let at = clamp(v, 0.0, 1.0) * 255.0;
        let i = min(i32(at), 254);
        return mix(textureLoad(lut, vec2(i, 0), 0), textureLoad(lut, vec2(i + 1, 0), 0), at - f32(i)).rgb;
    }
    return textureLoad(lut, vec2(i32(round(v * 255.0)), 0), 0).rgb;
}

fn nhash(q: vec2<f32>) -> f32 {
    let r = fract(q * vec2(0.1031, 0.1030));
    let s = r + dot(r, r.yx + 33.33);
    return fract((s.x + s.y) * s.x);
}

fn load_or_clear(t: texture_2d<f32>, p: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(t));
    if (any(p < vec2(0)) || any(p >= d)) { return vec4(0.0); }
    return textureLoad(t, p, 0);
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
        case 9u: { // one table lookup per channel; params.x puts the brightness back
            if (c.a > 0.0) {
                let v = clamp(c.rgb / c.a, vec3(0.0), vec3(1.0));
                var rgb = vec3(look(v.r).r, look(v.g).g, look(v.b).b);
                if (f.params.x > 0.5) { rgb = set_lum(rgb, lum(v)); }
                out = vec4(rgb * c.a, c.a);
            }
        }
        case 10u: { // motion blur: params.xy direction (unit), params.z length in px
            let n = clamp(i32(f.params.z), 1, 96);
            let step = f.params.z / f32(n);
            var acc = vec4(0.0);
            for (var i = -n; i <= n; i = i + 1) {
                let q = vec2<f32>(p) + f.params.xy * (f32(i) * step * 0.5);
                acc = acc + load_clamped(src, vec2<i32>(round(q)));
            }
            out = acc / f32(2 * n + 1);
        }
        case 11u: { // noise: params.x amount, params.y 1 for grey noise, params.z seed
            if (c.a > 0.0) {
                let h = vec3(nhash(vec2<f32>(p) + f.params.z), nhash(vec2<f32>(p) + f.params.z + 17.31), nhash(vec2<f32>(p) + f.params.z + 41.7));
                var n = h - 0.5;
                if (f.params.y > 0.5) { n = vec3(n.x); }
                let rgb = clamp(c.rgb / c.a + n * f.params.x, vec3(0.0), vec3(1.0));
                out = vec4(rgb * c.a, c.a);
            }
        }
        case 12u: { // unsharp mask: src is the blurred layer, orig the layer itself
            let o = textureLoad(orig, p, 0);
            let d = o - c;
            let lum = abs(dot(d.rgb, vec3(0.299, 0.587, 0.114)));
            if (lum * 255.0 >= f.params.z) {
                out = clamp(o + d * f.params.y, vec4(0.0), vec4(1.0));
                out = vec4(min(out.rgb, vec3(out.a)), out.a);
            } else {
                out = o;
            }
        }
        case 13u: { // pixelate: average of each params.x sized cell
            let size = max(i32(f.params.x), 1);
            let cell = (p / size) * size;
            let k = min(size, 12);
            var acc = vec4(0.0);
            for (var y = 0; y < k; y = y + 1) {
                for (var x = 0; x < k; x = x + 1) {
                    let q = cell + vec2((x * size) / k, (y * size) / k);
                    acc = acc + load_clamped(src, q);
                }
            }
            out = acc / f32(k * k);
        }
        case 14u: { // gradient map: brightness picks a colour from the table, whose steps
            // stay sharp when params.x is set (threshold)
            if (c.a > 0.0) {
                let y = dot(clamp(c.rgb / c.a, vec3(0.0), vec3(1.0)), vec3(0.299, 0.587, 0.114));
                var rgb = look(y);
                if (f.params.x > 0.5) { rgb = textureLoad(lut, vec2(i32(y * 255.0 + 0.5), 0), 0).rgb; }
                out = vec4(rgb * c.a, c.a);
            }
        }
        case 15u: { // liquify: the table slot holds the displacement grid (RG32F, one
            // point every params.x px); each pixel takes its colour from where it points.
            let cell = f.params.x;
            let gd = vec2<i32>(textureDimensions(lut)) - vec2(1);
            let g = vec2<f32>(p) / cell;
            let g0 = vec2<i32>(floor(g));
            let gt = g - floor(g);
            let d00 = textureLoad(lut, clamp(g0, vec2(0), gd), 0).xy;
            let d10 = textureLoad(lut, clamp(g0 + vec2(1, 0), vec2(0), gd), 0).xy;
            let d01 = textureLoad(lut, clamp(g0 + vec2(0, 1), vec2(0), gd), 0).xy;
            let d11 = textureLoad(lut, clamp(g0 + vec2(1, 1), vec2(0), gd), 0).xy;
            let d = mix(mix(d00, d10, gt.x), mix(d01, d11, gt.x), gt.y);
            if (dot(d, d) > 1e-8) {
                // Premultiplied bilinear; outside the layer is empty.
                let q = vec2<f32>(p) + d;
                let q0 = vec2<i32>(floor(q));
                let w = q - floor(q);
                let a = load_or_clear(src, q0);
                let b = load_or_clear(src, q0 + vec2(1, 0));
                let cc = load_or_clear(src, q0 + vec2(0, 1));
                let e = load_or_clear(src, q0 + vec2(1, 1));
                out = mix(mix(a, b, w.x), mix(cc, e, w.x), w.y);
            }
        }
        case 16u: { // adjust.wgsl, params.x says which
            if (c.a > 0.0) { out = vec4(rich(i32(f.params.x), c.rgb / c.a, lut) * c.a, c.a); }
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
