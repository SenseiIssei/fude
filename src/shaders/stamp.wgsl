// Brush stamps. Every dab of a stroke is one instanced quad that adds coverage to the
// stroke mask (R16Float). The mask is combined with the layer only when it is shown or
// committed, so overlapping dabs inside one stroke never go past the stroke opacity.

struct Globals {
    doc_size: vec2<f32>,
    grain_scale: f32,
    grain: f32,
};

@group(0) @binding(0) var<uniform> g: Globals;

struct Stamp {
    @location(0) pos: vec2<f32>,
    @location(1) radius: f32,
    @location(2) angle: f32,
    @location(3) roundness: f32,
    @location(4) hardness: f32,
    @location(5) flow: f32,
    @location(6) pad: f32,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) aa: f32,
    @location(2) hardness: f32,
    @location(3) flow: f32,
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

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    let d = length(v.uv);
    let edge = min(v.hardness, 1.0 - v.aa);
    var a = 1.0 - smoothstep(edge, 1.0, d);
    if (v.hardness < 0.5) {
        // Soft tips get a smoother, gaussian like falloff.
        a = a * a * (3.0 - 2.0 * a);
    }
    if (g.grain > 0.0) {
        a = a * mix(1.0, grain(v.clip.xy), g.grain);
    }
    let o = clamp(a * v.flow, 0.0, 1.0);
    return vec4(o, 0.0, 0.0, o);
}
