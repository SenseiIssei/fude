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
    pad: vec2<i32>,
};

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

@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var below_tex: texture_2d<f32>;
@group(1) @binding(1) var layer_tex: texture_2d<f32>;
@group(1) @binding(2) var mask_tex: texture_2d<f32>;
@group(1) @binding(3) var sel_tex: texture_2d<f32>;
@group(1) @binding(4) var clip_tex: texture_2d<f32>;
@group(1) @binding(5) var lmask_tex: texture_2d<f32>;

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
        default: { return s; }
    }
}

fn unpremul(c: vec4<f32>) -> vec3<f32> {
    if (c.a <= 0.0) { return vec3(0.0); }
    return clamp(c.rgb / c.a, vec3(0.0), vec3(1.0));
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy) + u.origin;
    var below = vec4(0.0);
    if ((u.flags & HAS_BELOW) != 0u) {
        below = textureLoad(below_tex, p, 0);
    }
    if ((u.flags & HIDDEN) != 0u) {
        return below;
    }
    let dims = vec2<i32>(textureDimensions(layer_tex));
    let lp = p - u.offset;
    var l = vec4(0.0);
    let inside = all(lp >= vec2(0)) && all(lp < dims);
    if (inside) {
        l = textureLoad(layer_tex, lp, 0);
    }
    var mv = 1.0;
    if ((u.flags & LMASK) != 0u) {
        mv = 0.0;
        if (inside) {
            mv = textureLoad(lmask_tex, lp, 0).r;
        }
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
        if ((u.flags & ERASE) != 0u) {
            l = l * (1.0 - a);
        } else if ((u.flags & LOCK_ALPHA) != 0u) {
            l = vec4(mix(l.rgb, u.color.rgb * l.a, a), l.a);
        } else {
            l = vec4(u.color.rgb * a, a) + l * (1.0 - a);
        }
    }
    if ((u.flags & OUT_LAYER) != 0u) {
        if ((u.flags & STROKE_MASK) != 0u) {
            return vec4(mv, 0.0, 0.0, 1.0);
        }
        return l;
    }
    l = l * mv;
    if ((u.flags & CLIP) != 0u) {
        let cp = p - u.clip_off;
        var ca = 0.0;
        if (all(cp >= vec2(0)) && all(cp < vec2<i32>(textureDimensions(clip_tex)))) {
            ca = textureLoad(clip_tex, cp, 0).a;
        }
        l = l * ca;
    }
    let as_ = l.a * u.layer_opacity;
    if (as_ <= 0.0) {
        return below;
    }
    let cs = unpremul(l);
    let ab = below.a;
    var cr = cs;
    if (u.mode != 0u && ab > 0.0) {
        let cb = unpremul(below);
        let bl = vec3(blend_ch(u.mode, cb.r, cs.r), blend_ch(u.mode, cb.g, cs.g), blend_ch(u.mode, cb.b, cs.b));
        cr = (1.0 - ab) * cs + ab * bl;
    }
    let co = as_ * cr + below.rgb * (1.0 - as_);
    let ao = as_ + ab * (1.0 - as_);
    return vec4(co, ao);
}
