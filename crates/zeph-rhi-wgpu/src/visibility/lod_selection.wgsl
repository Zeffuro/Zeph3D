struct LodProjection {
    x: vec4f,
    y: vec4f,
    w: vec4f,
    reach: vec4f,
    norms: vec4f,
}

fn derivative(row: vec4f, norm: f32, reach: f32, bounds: vec4f, min_w: f32, pixels: f32, w_norm: f32) -> f32 {
    let maximum = abs(dot(row, vec4f(bounds.xyz, 1.0))) + reach * bounds.w;
    return (norm + maximum * w_norm / min_w) * (pixels * bounds.w / min_w);
}

fn choose_tier(projection: LodProjection, bounds: vec4f, errors: vec4f, levels: u32, pixels: vec2f) -> u32 {
    let min_w = dot(projection.w, vec4f(bounds.xyz, 1.0)) - projection.reach.z * bounds.w;
    if !(min_w > 0.00000011920928955078125 && min_w <= 3.402823466e38) {
        return 0u;
    }
    let scale = max(
        derivative(projection.x, projection.norms.x, projection.reach.x, bounds, min_w, pixels.x, projection.norms.z),
        derivative(projection.y, projection.norms.y, projection.reach.y, bounds, min_w, pixels.y, projection.norms.z),
    );
    if !(scale <= 3.402823466e38) {
        return 0u;
    }
    for (var tier = levels - 1u; tier > 0u; tier--) {
        if errors[tier] * scale <= 1.0 {
            return tier;
        }
    }
    return 0u;
}

fn lod_id(slot: u32, prior_tier: u32, tier: u32) -> u32 {
    // The high bit records a topology change for the motion pass.
    return slot | select(0u, 0x80000000u, prior_tier != tier + 1u);
}
