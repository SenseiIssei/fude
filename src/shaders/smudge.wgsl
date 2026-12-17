// Smudge: one pass per dab. Inside the tip every pixel moves toward the colour that sat
// `delta` behind it before this dab, which drags paint along the stroke. Reads a copy of
// the dab's surroundings (tmp) and writes the layer inside the dab's scissor rectangle.

struct U {
    pos: vec2<f32>,
    delta: vec2<f32>,
    radius: f32,
    roundness: f32,
    angle: f32,
    hardness: f32,
    strength: f32,
    flags: u32,
    // Document position of tmp's top left pixel.
    origin: vec2<i32>,
    // Wet mixing: brush colour (rgb) and paint load (a). The picked up paint is mixed with
    // the brush colour by the load before it is laid down; 0 is a plain smudge.
    paint: vec4<f32>,
    // Size of the copied part of tmp: at the document's right and bottom edge the copy is
    // smaller than tmp, and what lies beyond it is left over from earlier dabs.
    size: vec2<i32>,
    pad: vec2<i32>,
};

const HAS_SEL: u32 = 1u;
const LOCK_ALPHA: u32 = 2u;

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tmp_tex: texture_2d<f32>;
@group(0) @binding(2) var sel_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn texel(p: vec2<i32>) -> vec4<f32> {
    let d = min(vec2<i32>(textureDimensions(tmp_tex)), u.size);
    return textureLoad(tmp_tex, clamp(p, vec2(0), d - 1), 0);
}

fn bilinear(q: vec2<f32>) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    let a = mix(texel(i), texel(i + vec2(1, 0)), f.x);
    let b = mix(texel(i + vec2(0, 1)), texel(i + vec2(1, 1)), f.x);
    return mix(a, b, f.y);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let old = texel(p - u.origin);
    // Tip falloff, the same shape as a paint dab.
    let r = max(u.radius, 0.5);
    let ry = max(r * u.roundness, 0.5);
    let v = pos.xy - u.pos;
    let ca = cos(u.angle);
    let sa = sin(u.angle);
    let local = vec2(v.x * ca + v.y * sa, -v.x * sa + v.y * ca) / vec2(r, ry);
    let d = length(local);
    let edge = min(u.hardness, 1.0 - 1.0 / ry);
    var w = 1.0 - smoothstep(edge, 1.0, d);
    if (u.hardness < 0.5) {
        w = w * w * (3.0 - 2.0 * w);
    }
    w = clamp(w * u.strength, 0.0, 1.0);
    if ((u.flags & HAS_SEL) != 0u) {
        w = w * textureLoad(sel_tex, p, 0).r;
    }
    let pulled = mix(bilinear(pos.xy - u.delta - vec2<f32>(u.origin)), vec4(u.paint.rgb, 1.0), u.paint.a);
    var c = mix(old, pulled, w);
    if ((u.flags & LOCK_ALPHA) != 0u) {
        // Keep coverage: rescale the premultiplied colour to the old alpha.
        if (c.a > 0.0) {
            c = vec4(c.rgb * (old.a / c.a), old.a);
        } else {
            c = old;
        }
    }
    return c;
}
