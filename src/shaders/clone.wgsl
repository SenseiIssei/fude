// Clone stamp and healing brush: one pass per dab. Inside the tip every pixel moves
// toward the layer as it was before the stroke (orig), `delta` away. The healing brush
// also lifts the copy by the difference between the blurred surroundings of the spot and
// of the source, so the copied detail takes on the spot's colour and brightness.

struct U {
    pos: vec2<f32>,
    // From the spot to the source is minus this.
    delta: vec2<f32>,
    radius: f32,
    roundness: f32,
    angle: f32,
    hardness: f32,
    strength: f32,
    flags: u32,
    // Document position of tmp's top left pixel.
    origin: vec2<i32>,
    paint: vec4<f32>,
    // Size of the copied part of tmp.
    size: vec2<i32>,
    pad: vec2<i32>,
};

// Bits per channel of the target: 0 for 8, 1 for 16, 2 for 32 bit float.
override DEPTH: u32 = 0u;

const HAS_SEL: u32 = 1u;
const LOCK_ALPHA: u32 = 2u;
const HEAL: u32 = 4u;
const WRAP: u32 = 8u;

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tmp_tex: texture_2d<f32>;
@group(0) @binding(2) var sel_tex: texture_2d<f32>;
@group(0) @binding(3) var orig_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn orig(p: vec2<i32>) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(orig_tex));
    if ((u.flags & WRAP) != 0u) {
        return textureLoad(orig_tex, ((p % d) + d) % d, 0);
    }
    return textureLoad(orig_tex, clamp(p, vec2(0), d - 1), 0);
}

fn bilinear(q: vec2<f32>) -> vec4<f32> {
    let g = q - 0.5;
    let i = vec2<i32>(floor(g));
    let f = g - floor(g);
    let a = mix(orig(i), orig(i + vec2(1, 0)), f.x);
    let b = mix(orig(i + vec2(0, 1)), orig(i + vec2(1, 1)), f.x);
    return mix(a, b, f.y);
}

// Soft average of the surroundings out to `r`: 64 points on a sunflower spiral, weighted
// towards the middle so a small feature fades in and out smoothly as the spot moves.
fn blurred(q: vec2<f32>, r: f32) -> vec4<f32> {
    var s = vec4<f32>();
    var wsum = 0.0;
    for (var k = 0; k < 64; k++) {
        let t = (f32(k) + 0.5) / 64.0;
        let a = f32(k) * 2.39996323;
        let w = 1.0 - t * 0.85;
        s += bilinear(q + vec2(cos(a), sin(a)) * sqrt(t) * r) * w;
        wsum += w;
    }
    return s / wsum;
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let d = min(vec2<i32>(textureDimensions(tmp_tex)), u.size);
    let old = textureLoad(tmp_tex, clamp(p - u.origin, vec2(0), d - 1), 0);
    let r = max(u.radius, 0.5);
    let ry = max(r * u.roundness, 0.5);
    let v = pos.xy - u.pos;
    let ca = cos(u.angle);
    let sa = sin(u.angle);
    let local = vec2(v.x * ca + v.y * sa, -v.x * sa + v.y * ca) / vec2(r, ry);
    let dist = length(local);
    let edge = min(u.hardness, 1.0 - 1.0 / ry);
    var w = 1.0 - smoothstep(edge, 1.0, dist);
    if (u.hardness < 0.5) {
        w = w * w * (3.0 - 2.0 * w);
    }
    w = clamp(w * u.strength, 0.0, 1.0);
    if ((u.flags & HAS_SEL) != 0u) {
        w = w * textureLoad(sel_tex, p, 0).r;
    }
    if (w <= 0.0) {
        return old;
    }
    let at = pos.xy - u.delta;
    var s = bilinear(at);
    if ((u.flags & HEAL) != 0u) {
        let br = max(r * 0.75, 3.0);
        s = s + blurred(pos.xy, br) - blurred(at, br);
        s.a = clamp(s.a, 0.0, 1.0);
        s = vec4(clamp(s.rgb, vec3(0.0), vec3(select(s.a, 1e9, DEPTH == 2u))), s.a);
    }
    var c = mix(old, s, w);
    if ((u.flags & LOCK_ALPHA) != 0u) {
        if (c.a > 0.0) {
            c = vec4(c.rgb * (old.a / c.a), old.a);
        } else {
            c = old;
        }
    }
    return c;
}
