// The adjustments that need more than a table per channel (rich.rs). Added to
// composite.wgsl (adjustment layers) and filter.wgsl (on a layer's pixels), so both give
// the same colours. `t` holds the settings; rgb2hsl, hsl2rgb, lum and set_lum come from
// the shader this is added to.

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn from_linear(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(max(c, vec3(1e-9)), vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

fn sorted(c: vec3<f32>) -> vec3<f32> {
    let hi = max(c.r, max(c.g, c.b));
    let lo = min(c.r, min(c.g, c.b));
    return vec3(hi, c.r + c.g + c.b - hi - lo, lo);
}

// Hue in degrees, 0 for greys.
fn hue_of(c: vec3<f32>) -> f32 {
    return rgb2hsl(c).x * 360.0;
}

fn turn(a: f32) -> f32 {
    return a - floor(a / 360.0) * 360.0;
}

// 1 between b and c, falling to 0 at a and d, around the colour circle.
fn hue_weight(h: f32, at: vec4<f32>) -> f32 {
    let x = turn(h - at.x);
    let b = turn(at.y - at.x);
    let c = turn(at.z - at.x);
    let d = turn(at.w - at.x);
    if (x >= d) { return 0.0; }
    if (x < b) { return x / max(b, 1e-3); }
    if (x <= c) { return 1.0; }
    return (d - x) / max(d - c, 1e-3);
}

fn ink(v: f32, a: f32, k: f32, absolute: bool) -> f32 {
    var r = (-1.0 - a) * k - a;
    if (!absolute) { r = r * (1.0 - v); }
    return clamp(r, -v, 1.0 - v);
}

fn selective(c: vec3<f32>, t: texture_2d<f32>) -> vec3<f32> {
    let absolute = textureLoad(t, vec2(9, 0), 0).x > 0.5;
    let s = sorted(c);
    let first = s.x - s.y;
    let second = s.y - s.z;
    var w = array<f32, 9>();
    if (first > 0.0) {
        if (c.r == s.x) { w[0] = first; } else if (c.g == s.x) { w[2] = first; } else { w[4] = first; }
    }
    if (second > 0.0) {
        if (c.b == s.z) { w[1] = second; } else if (c.r == s.z) { w[3] = second; } else { w[5] = second; }
    }
    w[6] = max(s.z - 0.5, 0.0) * 2.0;
    w[7] = max(1.0 - abs(s.x - 0.5) - abs(s.z - 0.5), 0.0);
    w[8] = max(0.5 - s.x, 0.0) * 2.0;
    var o = c;
    for (var i = 0; i < 9; i++) {
        if (w[i] > 0.0) {
            let a = textureLoad(t, vec2(i, 0), 0);
            o += w[i] * vec3(ink(c.r, a.x, a.w, absolute), ink(c.g, a.y, a.w, absolute), ink(c.b, a.z, a.w, absolute));
        }
    }
    return clamp(o, vec3(0.0), vec3(1.0));
}

fn black_white(c: vec3<f32>, t: texture_2d<f32>) -> vec3<f32> {
    let a = textureLoad(t, vec2(0, 0), 0); // red, yellow, green, cyan
    let b = textureLoad(t, vec2(1, 0), 0); // blue, magenta, tinted
    let s = sorted(c);
    var one = b.x;
    if (c.r == s.x) { one = a.x; } else if (c.g == s.x) { one = a.z; }
    var two = b.y;
    if (c.b == s.z) { two = a.y; } else if (c.r == s.z) { two = a.w; }
    let g = clamp(s.z + (s.x - s.y) * one + (s.y - s.z) * two, 0.0, 1.0);
    if (b.z > 0.5) { return set_lum(textureLoad(t, vec2(2, 0), 0).rgb, g); }
    return vec3(g);
}

fn hue_ranges(c: vec3<f32>, t: texture_2d<f32>) -> vec3<f32> {
    let all = textureLoad(t, vec2(0, 0), 0);
    var move_by = all.xyz;
    var rgb: vec3<f32>;
    if (all.w > 0.5) { // colorize
        rgb = hsl2rgb(vec3(fract(all.x), clamp(all.y, 0.0, 1.0), lum(c)));
    } else {
        var h = rgb2hsl(c);
        let hi = max(c.r, max(c.g, c.b));
        let strong = (hi - min(c.r, min(c.g, c.b))) / max(hi, 1e-6);
        if (strong > 0.0) {
            for (var i = 0; i < 6; i++) {
                let w = hue_weight(h.x * 360.0, textureLoad(t, vec2(1 + i * 2, 0), 0));
                let v = textureLoad(t, vec2(2 + i * 2, 0), 0).xyz;
                move_by += w * vec3(v.xy, v.z * strong);
            }
        }
        h.x = fract(h.x + move_by.x);
        h.y = clamp(h.y * max(1.0 + move_by.y, 0.0), 0.0, 1.0);
        rgb = hsl2rgb(h);
    }
    let l = clamp(move_by.z, -1.0, 1.0);
    if (l > 0.0) { rgb = mix(rgb, vec3(1.0), l); } else { rgb = rgb * (1.0 + l); }
    return clamp(rgb, vec3(0.0), vec3(1.0));
}

// Row 0: size and 1 for a table per channel; lowest input; highest input. Then the entries,
// blue slices side by side.
fn looked_up(c: vec3<f32>, t: texture_2d<f32>) -> vec3<f32> {
    let head = textureLoad(t, vec2(0, 0), 0);
    let n = i32(head.x + 0.5);
    if (n < 2) { return c; }
    let lo = textureLoad(t, vec2(1, 0), 0).rgb;
    let hi = textureLoad(t, vec2(2, 0), 0).rgb;
    let at = clamp((c - lo) / max(hi - lo, vec3(1e-6)), vec3(0.0), vec3(1.0)) * f32(n - 1);
    let i = min(vec3<i32>(at), vec3(n - 2));
    let f = at - vec3<f32>(i);
    if (head.y > 0.5) {
        let a = vec3(textureLoad(t, vec2(i.r, 1), 0).r, textureLoad(t, vec2(i.g, 1), 0).g, textureLoad(t, vec2(i.b, 1), 0).b);
        let b = vec3(textureLoad(t, vec2(i.r + 1, 1), 0).r, textureLoad(t, vec2(i.g + 1, 1), 0).g, textureLoad(t, vec2(i.b + 1, 1), 0).b);
        return mix(a, b, f);
    }
    // Between the four corners of the tetrahedron the colour is in: greys stay grey.
    var p = vec3(0, 0, 0);
    var q = vec3(0, 0, 0);
    var s: vec3<f32>;
    if (f.r >= f.g) {
        if (f.g >= f.b) { p = vec3(1, 0, 0); q = vec3(1, 1, 0); s = f.rgb; }
        else if (f.r >= f.b) { p = vec3(1, 0, 0); q = vec3(1, 0, 1); s = f.rbg; }
        else { p = vec3(0, 0, 1); q = vec3(1, 0, 1); s = f.brg; }
    } else {
        if (f.r >= f.b) { p = vec3(0, 1, 0); q = vec3(1, 1, 0); s = f.grb; }
        else if (f.g >= f.b) { p = vec3(0, 1, 0); q = vec3(0, 1, 1); s = f.gbr; }
        else { p = vec3(0, 0, 1); q = vec3(0, 1, 1); s = f.bgr; }
    }
    return cube_at(t, n, i) * (1.0 - s.x) + cube_at(t, n, i + p) * (s.x - s.y) + cube_at(t, n, i + q) * (s.y - s.z) + cube_at(t, n, i + vec3(1)) * s.z;
}

fn cube_at(t: texture_2d<f32>, n: i32, i: vec3<i32>) -> vec3<f32> {
    return textureLoad(t, vec2(i.b * n + i.r, 1 + i.g), 0).rgb;
}

// `c0` is not premultiplied and, in 32 bit, may be above 1.
fn rich(kind: i32, c0: vec3<f32>, t: texture_2d<f32>) -> vec3<f32> {
    let c = clamp(c0, vec3(0.0), vec3(1.0));
    var o = c;
    switch kind {
        case 4: { // exposure
            let v = textureLoad(t, vec2(0, 0), 0);
            let l = max(to_linear(max(c0, vec3(0.0))) * v.x + v.y, vec3(0.0));
            o = from_linear(select(pow(max(l, vec3(1e-9)), vec3(v.z)), l, (l <= vec3(0.0)) | vec3(v.z == 1.0)));
        }
        case 5: { // vibrance
            let v = textureLoad(t, vec2(0, 0), 0);
            let s = sorted(c);
            let strong = (s.x - s.z) / max(s.x, 1e-6);
            var k = v.x * (1.0 - strong);
            // Skin keeps most of its colour as it is.
            if (v.x > 0.0) { k = k * (1.0 - 0.6 * hue_weight(hue_of(c), vec4(0.0, 15.0, 35.0, 55.0))); }
            o = set_lum(lum(c) + (c - lum(c)) * (1.0 + k) * (1.0 + v.y), lum(c));
        }
        case 6: { // channel mixer
            let r = textureLoad(t, vec2(0, 0), 0);
            let g = textureLoad(t, vec2(1, 0), 0);
            let b = textureLoad(t, vec2(2, 0), 0);
            o = max(vec3(dot(c0, r.rgb) + r.a, dot(c0, g.rgb) + g.a, dot(c0, b.rgb) + b.a), vec3(0.0));
        }
        case 7: { o = selective(c, t); }
        case 8: { o = black_white(c, t); }
        case 9: { o = hue_ranges(c, t); }
        case 10: { o = looked_up(c, t); }
        default: {}
    }
    if (DEPTH == 2u) { return o; }
    return clamp(o, vec3(0.0), vec3(1.0));
}
