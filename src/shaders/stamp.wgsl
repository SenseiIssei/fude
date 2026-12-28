// Brush stamps. Every dab of a stroke is one instanced quad that adds coverage to the
// stroke mask (R16Float). The mask is combined with the layer only when it is shown or
// committed, so overlapping dabs inside one stroke never go past the stroke opacity.

struct Globals {
    doc_size: vec2<f32>,
    grain_scale: f32,
    grain: f32,
    // 0 round tip from the hardness, 1 the tip texture.
    tip: u32,
    // 0 built-in noise grain, 1 the paper texture.
    paper: u32,
    // How the grain cuts in (texmode.wgsl), and whether it is inverted.
    grain_mode: u32,
    grain_invert: u32,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var tip_tex: texture_2d<f32>;
@group(0) @binding(2) var paper_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

// Only in the pipelines of dynamics.rs.
struct Dyn {
    fg: vec4<f32>,
    bg: vec4<f32>,
    // Hue (fraction of the wheel), saturation, brightness, towards the background.
    jitter: vec4<f32>,
    // Speckles; 1 when the dabs bring their colours along in the seed.
    more: vec4<f32>,
};
@group(1) @binding(0) var<uniform> dy: Dyn;

struct Stamp {
    @location(0) pos: vec2<f32>,
    @location(1) radius: f32,
    @location(2) angle: f32,
    @location(3) roundness: f32,
    @location(4) hardness: f32,
    @location(5) flow: f32,
    // Highest coverage this dab may leave (opacity from pressure); 1 without.
    @location(6) opacity: f32,
    @location(7) seed: f32,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) aa: f32,
    @location(2) hardness: f32,
    @location(3) flow: f32,
    @location(4) opacity: f32,
    @location(5) seed: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, s: Stamp) -> VOut {
    return corner(vi, s);
}

fn corner(vi: u32, s: Stamp) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
        vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0),
    );
    let c = corners[vi];
    let r = max(s.radius, 0.5);
    // Below zero the tip is mirrored sideways.
    let ry = max(r * abs(s.roundness), 0.5);
    // One extra pixel around the tip so the anti aliased edge is never cut off.
    let half = vec2(r + 1.0, ry + 1.0);
    let local = c * half;
    // Dabs of whole pixels stay upright and on them, also when symmetry turned them.
    let whole = s.hardness > 1.5;
    let odd = fract(round(s.radius * 2.0) * 0.5);
    let pos = select(s.pos, floor(s.pos - odd + 0.5) + odd, whole);
    let ca = select(cos(s.angle), 1.0, whole);
    let sa = select(sin(s.angle), 0.0, whole);
    let p = pos + vec2(local.x * ca - local.y * sa, local.x * sa + local.y * ca);
    var o: VOut;
    o.clip = vec4(p.x / g.doc_size.x * 2.0 - 1.0, 1.0 - p.y / g.doc_size.y * 2.0, 0.0, 1.0);
    o.uv = local / vec2(select(r, -r, s.roundness < 0.0), ry);
    o.aa = 1.0 / ry;
    o.hardness = s.hardness;
    // Tips smaller than a pixel fade instead of flickering in and out.
    o.flow = s.flow * select(clamp(s.radius * 1.4, 0.0, 1.0), 1.0, s.hardness > 1.5);
    o.opacity = s.opacity;
    o.seed = s.seed;
    return o;
}

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2(123.34, 456.21));
    let r = q + dot(q, q + 45.32);
    return fract(r.x * r.y);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash(i);
    let b = hash(i + vec2(1.0, 0.0));
    let c = hash(i + vec2(0.0, 1.0));
    let d = hash(i + vec2(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Paper grain, fixed to the document so it does not swim along with the brush.
fn grain(p: vec2<f32>) -> f32 {
    let s = p / max(g.grain_scale, 0.5);
    let n = value_noise(s) * 0.6 + value_noise(s * 2.13 + 17.0) * 0.3 + hash(floor(p)) * 0.1;
    return smoothstep(0.25, 0.75, n);
}

// Tip coverage at this pixel times `k` (the flow, or the ceiling), cut by the texture.
fn tip_cover(v: VOut, k: f32) -> f32 {
    // Pixel art (pixelart.rs): a pixel is covered or it is not, by a disc or a square.
    if (v.hardness > 1.5) {
        let far = select(length(v.uv), max(abs(v.uv.x), abs(v.uv.y)), v.hardness > 2.5);
        return select(0.0, k, far <= 1.0);
    }
    let d = length(v.uv);
    let edge = min(v.hardness, 1.0 - v.aa);
    var a = 1.0 - smoothstep(edge, 1.0, d);
    if (v.hardness < 0.5) {
        // Soft tips get a smoother, gaussian like falloff.
        a = a * a * (3.0 - 2.0 * a);
    }
    // Both textures are read with explicit level 0, so this stays valid outside uniform
    // control flow.
    if (g.tip != 0u) {
        let t = v.uv * 0.5 + 0.5;
        let inside = all(t >= vec2(0.0)) && all(t <= vec2(1.0));
        let half_texel = 0.5 / 128.0;
        let tv = textureSampleLevel(tip_tex, samp, clamp(t, vec2(half_texel), vec2(1.0 - half_texel)), 0.0).r;
        a = select(0.0, tv, inside);
        if (v.hardness > 1.5) {
            // Hairs: the picture says how far down each one reaches, the hardness (from 2
            // on) how low the brush is held.
            let up = 3.1 - v.hardness;
            a = smoothstep(up - 0.1, up + 0.1, a);
        }
    }
    if (g.grain > 0.0) {
        var gv = 0.0;
        if (g.paper != 0u) {
            gv = textureSampleLevel(paper_tex, samp, v.clip.xy / (48.0 * max(g.grain_scale, 0.25)), 0.0).r;
        } else {
            gv = grain(v.clip.xy);
        }
        if (g.grain_invert != 0u) {
            gv = 1.0 - gv;
        }
        if (g.grain_mode != 0u) {
            return tex_mode(g.grain_mode, clamp(a * k, 0.0, 1.0), gv, g.grain);
        }
        a = a * mix(1.0, gv, g.grain);
    }
    return a * k;
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    let o = clamp(tip_cover(v, v.flow), 0.0, 1.0);
    return vec4(o, 0.0, 0.0, o);
}

struct Two {
    @location(0) cover: vec4<f32>,
    @location(1) ceiling: vec4<f32>,
};

// Opacity from pressure: the coverage builds up as always, and a second target keeps the
// highest ceiling any dab set at each pixel (tip shape times the dab's opacity, blended
// with max). The stroke is then capped by it, so a light dab never lightens what a
// firmer one painted before.
@fragment
fn fs_ceil(v: VOut) -> Two {
    let o = clamp(tip_cover(v, v.flow), 0.0, 1.0);
    let c = clamp(tip_cover(v, v.opacity), 0.0, 1.0);
    return Two(vec4(o, 0.0, 0.0, o), vec4(c, 0.0, 0.0, c));
}

// Four independent numbers in 0..1 from the dab's seed.
fn rand4(seed: f32) -> vec4<f32> {
    var x = u32(seed * 16777216.0) * 747796405u + 2891336453u;
    var r = vec4<f32>();
    for (var i = 0; i < 4; i++) {
        x = x * 747796405u + 2891336453u;
        var w = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
        w = (w >> 22u) ^ w;
        r[i] = f32(w >> 8u) / 16777216.0;
    }
    return r;
}

fn rgb2hsv(c: vec3<f32>) -> vec3<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    let d = mx - mn;
    var h = 0.0;
    if (d > 0.0) {
        if (mx == c.r) {
            h = (c.g - c.b) / d;
        } else if (mx == c.g) {
            h = (c.b - c.r) / d + 2.0;
        } else {
            h = (c.r - c.g) / d + 4.0;
        }
        h = fract(h / 6.0 + 1.0);
    }
    return vec3(h, select(0.0, d / mx, mx > 0.0), mx);
}

fn hsv2rgb(c: vec3<f32>) -> vec3<f32> {
    let k = vec3(1.0, 2.0 / 3.0, 1.0 / 3.0);
    let p = abs(fract(vec3(c.x) + k) * 6.0 - 3.0);
    return c.z * mix(vec3(1.0), clamp(p - 1.0, vec3(0.0), vec3(1.0)), c.y);
}

// The dab's own colour: towards the background colour, then hue, saturation and
// brightness moved by up to the jitter either way.
fn dab_color(seed: f32) -> vec3<f32> {
    let r = rand4(seed);
    let base = mix(dy.fg.rgb, dy.bg.rgb, r.x * dy.jitter.w);
    var hsv = rgb2hsv(base);
    hsv.x = fract(hsv.x + (r.y - 0.5) * dy.jitter.x + 1.0);
    hsv.y = clamp(hsv.y + (r.z - 0.5) * dy.jitter.y, 0.0, 1.0);
    hsv.z = clamp(hsv.z + (r.w - 0.5) * dy.jitter.z, 0.0, 1.0);
    return hsv2rgb(hsv);
}

struct TwoC {
    @location(0) cover: vec4<f32>,
    @location(1) color: vec4<f32>,
};

@fragment
fn fs_color(v: VOut) -> TwoC {
    let o = clamp(tip_cover(v, v.flow), 0.0, 1.0);
    return TwoC(vec4(o, 0.0, 0.0, o), vec4(dab_color(v.seed) * o, o));
}

struct Three {
    @location(0) cover: vec4<f32>,
    @location(1) ceiling: vec4<f32>,
    @location(2) color: vec4<f32>,
};

@fragment
fn fs_both(v: VOut) -> Three {
    let o = clamp(tip_cover(v, v.flow), 0.0, 1.0);
    let c = clamp(tip_cover(v, v.opacity), 0.0, 1.0);
    return Three(vec4(o, 0.0, 0.0, o), vec4(c, 0.0, 0.0, c), vec4(dab_color(v.seed) * o, o));
}

// The same outputs for dabs with speckles or with colours of their own.

struct VDyn {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) aa: f32,
    @location(2) hardness: f32,
    @location(3) flow: f32,
    @location(4) opacity: f32,
    @location(5) @interpolate(flat) seed: u32,
};

@vertex
fn vs_dyn(@builtin(vertex_index) vi: u32, s: Stamp) -> VDyn {
    let o = corner(vi, s);
    return VDyn(o.clip, o.uv, o.aa, o.hardness, o.flow, o.opacity, bitcast<u32>(s.seed));
}

// White noise fixed to the picture's pixels.
fn speck(p: vec2<f32>) -> f32 {
    var h = u32(p.x) * 1597334677u ^ u32(p.y) * 3812015801u;
    h = (h ^ (h >> 15u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return f32((h ^ (h >> 16u)) >> 8u) / 16777216.0;
}

// `tip_cover` with speckles: where the dab is not solid, pixels take the paint or do not. The
// texture may depend on the flow, so the share of pixels comes from what is left after both.
fn dyn_cover(d: VDyn, k: f32) -> f32 {
    let v = VOut(d.clip, d.uv, d.aa, d.hardness, d.flow, d.opacity, 0.0);
    let a = clamp(tip_cover(v, k), 0.0, 1.0);
    if (dy.more.x <= 0.0) {
        return a;
    }
    let full = max(a, min(k, 1.0));
    let s = select(0.0, full, speck(d.clip.xy) * full < a);
    return clamp(mix(a, s, dy.more.x), 0.0, 1.0);
}

fn dyn_color(d: VDyn) -> vec3<f32> {
    if (dy.more.y == 0.0) {
        return dab_color(bitcast<f32>(d.seed));
    }
    // `pack_colour` backwards: ten bits for each channel.
    let v = (d.seed & 0x7fffffu) | (((((d.seed >> 23u) & 0xffu) - 64u) & 0x3fu) << 23u) | ((d.seed >> 31u) << 29u);
    return vec3<f32>(vec3(v, v >> 10u, v >> 20u) & vec3(1023u)) / 1023.0;
}

@fragment
fn fs_dyn(d: VDyn) -> @location(0) vec4<f32> {
    let o = dyn_cover(d, d.flow);
    return vec4(o, 0.0, 0.0, o);
}

@fragment
fn fs_dyn_ceil(d: VDyn) -> Two {
    let o = dyn_cover(d, d.flow);
    let c = dyn_cover(d, d.opacity);
    return Two(vec4(o, 0.0, 0.0, o), vec4(c, 0.0, 0.0, c));
}

@fragment
fn fs_dyn_color(d: VDyn) -> TwoC {
    let o = dyn_cover(d, d.flow);
    return TwoC(vec4(o, 0.0, 0.0, o), vec4(dyn_color(d) * o, o));
}

@fragment
fn fs_dyn_both(d: VDyn) -> Three {
    let o = dyn_cover(d, d.flow);
    let c = dyn_cover(d, d.opacity);
    return Three(vec4(o, 0.0, 0.0, o), vec4(c, 0.0, 0.0, c), vec4(dyn_color(d) * o, o));
}
