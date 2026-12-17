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
    p0: u32,
    p1: u32,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var tip_tex: texture_2d<f32>;
@group(0) @binding(2) var paper_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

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
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, s: Stamp) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
        vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0),
    );
    let c = corners[vi];
    let r = max(s.radius, 0.5);
    let ry = max(r * s.roundness, 0.5);
    // One extra pixel around the tip so the anti aliased edge is never cut off.
    let half = vec2(r + 1.0, ry + 1.0);
    let local = c * half;
    let ca = cos(s.angle);
    let sa = sin(s.angle);
    let p = s.pos + vec2(local.x * ca - local.y * sa, local.x * sa + local.y * ca);
    var o: VOut;
    o.clip = vec4(p.x / g.doc_size.x * 2.0 - 1.0, 1.0 - p.y / g.doc_size.y * 2.0, 0.0, 1.0);
    o.uv = local / vec2(r, ry);
    o.aa = 1.0 / ry;
    o.hardness = s.hardness;
    // Tips smaller than a pixel fade instead of flickering in and out.
    o.flow = s.flow * clamp(s.radius * 1.4, 0.0, 1.0);
    o.opacity = s.opacity;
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

// Tip coverage at this pixel, before the flow.
fn tip_cover(v: VOut) -> f32 {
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
    }
    if (g.grain > 0.0) {
        var gv = 0.0;
        if (g.paper != 0u) {
            gv = textureSampleLevel(paper_tex, samp, v.clip.xy / (48.0 * max(g.grain_scale, 0.25)), 0.0).r;
        } else {
            gv = grain(v.clip.xy);
        }
        a = a * mix(1.0, gv, g.grain);
    }
    return a;
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    let o = clamp(tip_cover(v) * v.flow, 0.0, 1.0);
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
    let a = tip_cover(v);
    let o = clamp(a * v.flow, 0.0, 1.0);
    let c = clamp(a * v.opacity, 0.0, 1.0);
    return Two(vec4(o, 0.0, 0.0, o), vec4(c, 0.0, 0.0, c));
}
