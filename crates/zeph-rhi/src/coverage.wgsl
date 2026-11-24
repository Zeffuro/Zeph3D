fn alpha_coverage_value(alpha: f32, cutoff: f32) -> f32 {
    let width = max(fwidth(alpha), 0.125);
    let edge_coverage = clamp(0.5 + (alpha - cutoff) / width, 0.0, 1.0);
    let binary = alpha <= 0.0 || alpha >= 1.0 || cutoff <= 0.0 || cutoff > 1.0;
    return select(edge_coverage, f32(alpha >= cutoff), binary);
}

fn coverage_output(surface: vec4f, cutoff: f32) -> vec4f {
    return vec4f(surface.rgb, alpha_coverage_value(surface.a, cutoff));
}
