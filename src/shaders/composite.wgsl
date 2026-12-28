// Layer compositing. One pass per visible layer, ping-ponging between two document sized
// targets. The same shader also bakes a finished stroke into its layer (OUT_LAYER).

struct U {
    color: vec4<f32>,
    layer_opacity: f32,
    stroke_opacity: f32,
    mode: u32,
    flags: u32,
    offset: vec2<i32>,
    // Document position of the render target's top left corner (small commit targets).
    origin: vec2<i32>,
    // Document position of the clipping base's texture.
    clip_off: vec2<i32>,
    // x: how an adjustment layer (ADJUST) uses its table: 0 per channel, 1 by
    // brightness, 2 hue / saturation / lightness from color.yzw, 3 per channel with the
    // brightness from before, 4 and up adjust.wgsl. y: 1 when the table has steps that
    // must not be smoothed (posterize).
    pad: vec2<i32>,
};

// Bits per channel of the target: 0 for 8, 1 for 16, 2 for 32 bit float.
override DEPTH: u32 = 0u;

const HAS_BELOW: u32 = 1u;
const STROKE: u32 = 2u;
const ERASE: u32 = 4u;
const LOCK_ALPHA: u32 = 8u;
const HAS_SEL: u32 = 16u;
const OUT_LAYER: u32 = 32u;
const MASK_FULL: u32 = 64u;
const HIDDEN: u32 = 128u;
const CLIP: u32 = 256u;
const LMASK: u32 = 512u;
const STROKE_MASK: u32 = 1024u;
const ADJUST: u32 = 2048u;
// The stroke's colour comes per pixel from scol_tex (colour dynamics).
const STROKE_COLORS: u32 = 4096u;
// Layer styles: writes the layer times its mask, nothing else.
const BAKE: u32 = 8192u;
// layer_tex is a coverage picture (MASK_FULL: everywhere), drawn in u.color.
const COVER: u32 = 16384u;
// Colours what is below and keeps its coverage; below_tex starts at u.origin.
const ATOP: u32 = 32768u;
// A fill layer: worked out per pixel (fill.rs, Fill::setup).
const FILL: u32 = 65536u;
// With OUT_LAYER: cuts colours above full off (a float layer on its way down).
const CUT: u32 = 131072u;
// The picture of a group: its mask starts at u.clip_off.
const GROUP: u32 = 262144u;
// A filter layer: `layer_tex` is what is below, filtered, its corner at `pad`.
const FILTERED: u32 = 524288u;

@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var below_tex: texture_2d<f32>;
@group(1) @binding(1) var layer_tex: texture_2d<f32>;
@group(1) @binding(2) var mask_tex: texture_2d<f32>;
@group(1) @binding(3) var sel_tex: texture_2d<f32>;
@group(1) @binding(4) var clip_tex: texture_2d<f32>;
@group(1) @binding(5) var lmask_tex: texture_2d<f32>;
@group(1) @binding(6) var scol_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn blend_ch(mode: u32, b: f32, s: f32) -> f32 {
    switch mode {
        case 1u: { return b * s; }
        case 2u: { return b + s - b * s; }
        case 3u: { // overlay
            if (b <= 0.5) { return 2.0 * b * s; }
            return 1.0 - 2.0 * (1.0 - b) * (1.0 - s);
        }
        case 4u: { return min(b, s); }
        case 5u: { return max(b, s); }
        case 6u: { // color dodge
            if (b <= 0.0) { return 0.0; }
            if (s >= 1.0) { return 1.0; }
            return min(1.0, b / (1.0 - s));
        }
        case 7u: { // color burn
            if (b >= 1.0) { return 1.0; }
            if (s <= 0.0) { return 0.0; }
            return 1.0 - min(1.0, (1.0 - b) / s);
        }
        case 8u: { // hard light
            if (s <= 0.5) { return 2.0 * b * s; }
            return 1.0 - 2.0 * (1.0 - b) * (1.0 - s);
        }
        case 9u: { // soft light (W3C)
            if (s <= 0.5) { return b - (1.0 - 2.0 * s) * b * (1.0 - b); }
            var d: f32;
            if (b <= 0.25) { d = ((16.0 * b - 12.0) * b + 4.0) * b; } else { d = sqrt(b); }
            return b + (2.0 * s - 1.0) * (d - b);
        }
        case 10u: { return abs(b - s); }
        case 11u: { return b + s - 2.0 * b * s; }
        case 12u: { return min(1.0, b + s); }
        case 13u: { return max(0.0, b - s); }
        case 18u: { return max(0.0, b + s - 1.0); } // linear burn
        case 19u: { return clamp(b + 2.0 * s - 1.0, 0.0, 1.0); } // linear light
        case 20u: { // vivid light: burn below the middle, dodge above
            if (s <= 0.5) {
                if (b >= 1.0) { return 1.0; }
                if (s <= 0.0) { return 0.0; }
                return max(0.0, 1.0 - (1.0 - b) / (2.0 * s));
            }
            if (s >= 1.0) { return select(0.0, 1.0, b > 0.0); }
            return min(1.0, b / (2.0 * (1.0 - s)));
        }
        case 21u: { // pin light
            if (s <= 0.5) { return min(b, 2.0 * s); }
            return max(b, 2.0 * s - 1.0);
        }
        case 22u: { return select(0.0, 1.0, b + s >= 1.0); } // hard mix
        case 23u: { // divide
            if (s <= 0.0) { return select(0.0, 1.0, b > 0.0); }
            return min(1.0, b / s);
        }
        case 27u: { return clamp(b + s - 0.5, 0.0, 1.0); } // grain merge
        case 28u: { return clamp(b - s + 0.5, 0.0, 1.0); } // grain extract
        case 29u: { // easy dodge
            if (s >= 1.0) { return 1.0; }
            return pow(clamp(b, 0.0, 1.0), (1.0 - s) * 1.04);
        }
        case 30u: { // gamma dark
            if (s <= 0.0 || b <= 0.0) { return 0.0; }
            return pow(min(b, 1.0), 1.0 / max(s, 1e-4));
        }
        default: { return s; }
    }
}

// Hue, saturation, colour and luminosity as in the W3C compositing spec (what Photoshop
// and Krita's svg modes do).
fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.3, 0.59, 0.11));
}

fn clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = lum(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    var o = c;
    if (n < 0.0) { o = l + (o - l) * l / max(l - n, 1e-6); }
    if (x > 1.0) { o = l + (o - l) * (1.0 - l) / max(x - l, 1e-6); }
    return o;
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    return clip_color(c + (l - lum(c)));
}

fn sat(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    if (x <= n) { return vec3(0.0); }
    return (c - n) * s / (x - n);
}

fn blend_rgb(mode: u32, b: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    switch mode {
        case 14u: { return set_lum(set_sat(s, sat(b)), lum(b)); } // hue
        case 15u: { return set_lum(set_sat(b, sat(s)), lum(b)); } // saturation
        case 16u: { return set_lum(s, lum(b)); } // colour
        case 17u: { return set_lum(b, lum(s)); } // luminosity
        case 24u: { return select(b, s, lum(s) < lum(b)); } // darker colour
        case 25u: { return select(b, s, lum(s) > lum(b)); } // lighter colour
        default: { return vec3(blend_ch(mode, b.r, s.r), blend_ch(mode, b.g, s.g), blend_ch(mode, b.b, s.b)); }
    }
}

// Dissolve: a fixed random threshold per pixel, so partly covered pixels turn fully on or off.
fn dissolve(p: vec2<i32>, a: f32) -> f32 {
    var h = u32(p.x) * 0x9E3779B1u ^ u32(p.y) * 0x85EBCA77u;
    h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    h = h ^ (h >> 12u);
    return select(0.0, 1.0, f32(h & 0xFFFFu) / 65536.0 < a);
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
    let t = fract(t0);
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

fn lut(v: f32) -> vec4<f32> {
    if (DEPTH > 0u && u.pad.y == 0) {
        // Finer than the table: between two of its entries.
        let at = clamp(v, 0.0, 1.0) * 255.0;
        let i = min(i32(at), 254);
        return mix(textureLoad(layer_tex, vec2(i, 0), 0), textureLoad(layer_tex, vec2(i + 1, 0), 0), at - f32(i));
    }
    return textureLoad(layer_tex, vec2(i32(clamp(v, 0.0, 1.0) * 255.0 + 0.5), 0), 0);
}

// The adjustment applied to an unpremultiplied colour; the same formulas as filter.wgsl.
fn adjusted(c: vec3<f32>) -> vec3<f32> {
    switch u.pad.x {
        case 1: {
            return lut(dot(c, vec3(0.299, 0.587, 0.114))).rgb;
        }
        case 2: {
            var h = rgb2hsl(c);
            h.x = fract(h.x + u.color.y);
            h.y = clamp(h.y * (1.0 + u.color.z), 0.0, 1.0);
            var rgb = hsl2rgb(h);
            let l = u.color.w;
            if (l > 0.0) { rgb = mix(rgb, vec3(1.0), l); } else { rgb = rgb * (1.0 + l); }
            return clamp(rgb, vec3(0.0), vec3(1.0));
        }
        case 3: {
            return set_lum(vec3(lut(c.r).r, lut(c.g).g, lut(c.b).b), lum(c));
        }
        default: {
            return vec3(lut(c.r).r, lut(c.g).g, lut(c.b).b);
        }
    }
}

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

// The pattern tile at q (texels), repeated and smoothed between texels.
fn tile_at(q: vec2<f32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(layer_tex));
    let i = floor(q - 0.5);
    let w = q - 0.5 - i;
    let a = ((vec2<i32>(i) % d) + d) % d;
    let b = (a + 1) % d;
    return mix(
        mix(textureLoad(layer_tex, a, 0), textureLoad(layer_tex, vec2(b.x, a.y), 0), w.x),
        mix(textureLoad(layer_tex, vec2(a.x, b.y), 0), textureLoad(layer_tex, b, 0), w.x),
        w.y);
}

// A fill layer's colour (premultiplied) at document pixel p. u.pad.x: 0 colour, 1 linear,
// 2 radial, 3 angle, 4 reflected, 5 diamond, 6 pattern.
fn filled(p: vec2<i32>) -> vec4<f32> {
    if (u.pad.x == 0) { return textureLoad(layer_tex, vec2(0), 0); }
    let c = vec2<f32>(p) + 0.5;
    let s = u.color.yz;
    let q = vec2(c.x * s.x + c.y * s.y + u.color.w, c.y * s.x - c.x * s.y + bitcast<f32>(u.pad.y));
    if (u.pad.x == 6) {
        // Shrunk patterns take several samples per pixel so they do not flicker.
        let n = i32(clamp(ceil(length(s) * 0.5 - 0.01), 1.0, 4.0));
        var sum = vec4(0.0);
        for (var y = 0; y < n; y++) {
            for (var x = 0; x < n; x++) {
                let o = (vec2(f32(x), f32(y)) + 0.5) / f32(n) - 0.5;
                sum += tile_at(q + vec2(o.x * s.x + o.y * s.y, o.y * s.x - o.x * s.y));
            }
        }
        return sum / f32(n * n);
    }
    var t = q.x;
    switch u.pad.x {
        case 2: { t = length(q); }
        // The centre itself has no angle.
        case 3: { if (any(q != vec2(0.0))) { t = fract(atan2(-q.y, q.x) / 6.2831853); } }
        case 4: { t = abs(q.x); }
        case 5: { t = abs(q.x) + abs(q.y); }
        default: {}
    }
    let x = clamp(t, 0.0, 1.0) * 255.0;
    let i = i32(floor(x));
    var g = mix(textureLoad(layer_tex, vec2(i, 0), 0), textureLoad(layer_tex, vec2(min(i + 1, 255), 0), 0), fract(x));
    // The same light dither as the gradient tool: no bands in long gradients.
    if (DEPTH > 0u) { return g; }
    let dither = vec3((hash(c) - 0.5) / 255.0);
    g = vec4(clamp(g.rgb + dither * g.a, vec3(0.0), vec3(g.a)), g.a);
    return g;
}

// Float layers keep what is brighter than white; the formulas below only take 0..1.
fn unpremul(c: vec4<f32>) -> vec3<f32> {
    if (c.a <= 0.0) { return vec3(0.0); }
    if (DEPTH == 2u) { return c.rgb / c.a; }
    return clamp(c.rgb / c.a, vec3(0.0), vec3(1.0));
}

fn unit(c: vec3<f32>) -> vec3<f32> {
    if (DEPTH == 2u) { return clamp(c, vec3(0.0), vec3(1.0)); }
    return c;
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy) + u.origin;
    var below = vec4(0.0);
    if ((u.flags & HAS_BELOW) != 0u) {
        below = textureLoad(below_tex, select(p, vec2<i32>(pos.xy), (u.flags & ATOP) != 0u), 0);
    }
    if ((u.flags & HIDDEN) != 0u) {
        return below;
    }
    // An adjustment layer's texture is its table, not pixels.
    let adjust = (u.flags & ADJUST) != 0u;
    let lp = p - u.offset;
    var l = vec4(0.0);
    if (!adjust && all(lp >= vec2(0)) && all(lp < vec2<i32>(textureDimensions(layer_tex)))) {
        l = textureLoad(layer_tex, lp, 0);
    }
    if ((u.flags & FILL) != 0u) {
        l = filled(p);
    }
    if ((u.flags & COVER) != 0u) {
        let c = select(l.r, 1.0, (u.flags & MASK_FULL) != 0u);
        l = vec4(u.color.rgb * c, c);
    }
    // The mask has its own size: a masked layer is document sized, an adjustment
    // layer's table is not.
    var mv = 1.0;
    if ((u.flags & LMASK) != 0u) {
        // Beyond its edges a mask goes on as it ends there (a layer being moved).
        let mp = select(lp, p - u.clip_off, (u.flags & GROUP) != 0u);
        mv = textureLoad(lmask_tex, clamp(mp, vec2(0), vec2<i32>(textureDimensions(lmask_tex)) - 1), 0).r;
    }
    if ((u.flags & STROKE_MASK) != 0u) {
        // Painting on the layer mask: the stroke changes the mask value, grey from the colour.
        var m = textureLoad(mask_tex, p, 0).r;
        if ((u.flags & MASK_FULL) != 0u) {
            m = 1.0;
        }
        if ((u.flags & HAS_SEL) != 0u) {
            m = m * textureLoad(sel_tex, p, 0).r;
        }
        let a = clamp(m, 0.0, 1.0) * u.stroke_opacity;
        if ((u.flags & ERASE) != 0u) {
            mv = mv * (1.0 - a);
        } else {
            mv = u.color.r * a + mv * (1.0 - a);
        }
    } else if ((u.flags & STROKE) != 0u) {
        var m = 1.0;
        if ((u.flags & MASK_FULL) == 0u) {
            m = textureLoad(mask_tex, p, 0).r;
        }
        if ((u.flags & HAS_SEL) != 0u) {
            m = m * textureLoad(sel_tex, p, 0).r;
        }
        let a = clamp(m, 0.0, 1.0) * u.stroke_opacity;
        var sc = u.color.rgb;
        if ((u.flags & STROKE_COLORS) != 0u) {
            let c = textureLoad(scol_tex, p, 0);
            if (c.a > 0.0) {
                sc = clamp(c.rgb / c.a, vec3(0.0), vec3(1.0));
            }
        }
        if ((u.flags & ERASE) != 0u) {
            l = l * (1.0 - a);
        } else if ((u.flags & LOCK_ALPHA) != 0u) {
            l = vec4(mix(l.rgb, sc * l.a, a), l.a);
        } else {
            l = vec4(sc * a, a) + l * (1.0 - a);
        }
    }
    if ((u.flags & OUT_LAYER) != 0u) {
        if ((u.flags & STROKE_MASK) != 0u) {
            return vec4(mv, 0.0, 0.0, 1.0);
        }
        if ((u.flags & CUT) != 0u) {
            let a = clamp(l.a, 0.0, 1.0);
            return vec4(clamp(l.rgb, vec3(0.0), vec3(a)), a);
        }
        return l;
    }
    if ((u.flags & BAKE) != 0u) {
        return l * mv;
    }
    var ca = 1.0;
    if ((u.flags & CLIP) != 0u) {
        let cp = p - u.clip_off;
        ca = 0.0;
        if (all(cp >= vec2(0)) && all(cp < vec2<i32>(textureDimensions(clip_tex)))) {
            ca = textureLoad(clip_tex, cp, 0).a;
        }
    }
    if ((u.flags & FILTERED) != 0u) {
        var k = clamp(mv * ca * u.layer_opacity, 0.0, 1.0);
        if (u.mode == 26u) { k = dissolve(p, k); }
        if (k <= 0.0) {
            return below;
        }
        return filtered(below, textureLoad(layer_tex, p - u.pad, 0), k);
    }
    let atop = (u.flags & ATOP) != 0u;
    if (adjust || atop) {
        // Changes the colour below and keeps its coverage.
        var k = clamp(mv * ca * u.layer_opacity * select(1.0, l.a, atop), 0.0, 1.0);
        if (u.mode == 26u) { k = dissolve(p, k); }
        if (below.a <= 0.0 || k <= 0.0) {
            return below;
        }
        let cb = unpremul(below);
        var cs = u.color.rgb;
        // A gradient or pattern laid into the layer brings its own colour.
        if ((u.flags & FILL) != 0u) { cs = unpremul(l); }
        if (adjust) {
            // The kinds from 4 on need more than a table (adjust.wgsl).
            if (u.pad.x >= 4) { cs = rich(u.pad.x, cb, layer_tex); } else { cs = adjusted(unit(cb)); }
        }
        if (u.mode != 0u && u.mode != 26u) {
            cs = blend_rgb(u.mode, unit(cb), unit(cs));
        }
        return vec4(mix(cb, cs, k) * below.a, below.a);
    }
    l = l * mv * ca;
    var as_ = l.a * u.layer_opacity;
    if (u.mode == 26u) { as_ = dissolve(p, as_); }
    if (as_ <= 0.0) {
        return below;
    }
    let cs = unpremul(l);
    let ab = below.a;
    var cr = cs;
    if (u.mode != 0u && u.mode != 26u && ab > 0.0) {
        let cb = unpremul(below);
        let bl = blend_rgb(u.mode, unit(cb), unit(cs));
        cr = (1.0 - ab) * cs + ab * bl;
    }
    let co = as_ * cr + below.rgb * (1.0 - as_);
    let ao = as_ + ab * (1.0 - as_);
    return vec4(co, ao);
}
