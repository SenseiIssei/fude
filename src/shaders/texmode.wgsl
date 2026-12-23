// How a texture, or the second tip of a dual brush, cuts into coverage: `a` the coverage,
// `t` the texture (bright lets paint through), `d` how strongly. Kept in step with
// `tex_mode` in dual.rs. Where there is no coverage no mode adds any.
fn tex_mode(mode: u32, a: f32, t: f32, d: f32) -> f32 {
    if (a <= 0.0) {
        return 0.0;
    }
    var r = a * t;
    switch mode {
        case 1u: { return max(a - t * d, 0.0); }
        case 2u: { r = min(a, t); }
        case 3u: { r = select(1.0 - 2.0 * (1.0 - a) * (1.0 - t), 2.0 * a * t, a <= 0.5); }
        case 4u: { r = min(a / max(1.0 - t, 1e-4), 1.0); }
        case 5u: { r = max(1.0 - (1.0 - a) / max(t, 1e-4), 0.0); }
        case 6u: { r = max(a + t - 1.0, 0.0); }
        case 7u: { r = select(0.0, 1.0, a + t >= 1.0); }
        // Height: only the peaks the pressure reaches take paint.
        case 8u: { return clamp((a - (1.0 - t) * d) / max(1.0 - d, 0.1), 0.0, 1.0); }
        default: {}
    }
    return clamp(mix(a, r, d), 0.0, 1.0);
}

