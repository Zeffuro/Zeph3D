struct BlendVertex {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) uv: vec2f,
    @location(2) @interpolate(flat) bounds: vec4f,
    @location(3) @interpolate(flat) radii: vec2f,
}

@vertex
fn vs_blend(
    @location(0) position: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) bounds: vec4f,
    @location(4) effect: vec4f,
) -> BlendVertex {
    let radii = select(vec2f(0.0), effect.xy, effect.w == 2.0);
    return BlendVertex(position, color, uv, bounds, radii);
}

fn outline_sample(atlas: texture_2d<f32>, sampling: sampler, uv: vec2f, bounds: vec4f) -> f32 {
    if any(uv < bounds.xy) || any(uv > bounds.zw) {
        return 0.0;
    }
    return textureSampleLevel(atlas, sampling, uv, 0.0).a;
}

fn outline_coverage(atlas: texture_2d<f32>, sampling: sampler, vertex: BlendVertex) -> f32 {
    var coverage = outline_sample(atlas, sampling, vertex.uv, vertex.bounds);
    let directions = array<vec2f, 8>(
        vec2f(1.0, 0.0), vec2f(0.707107, 0.707107),
        vec2f(0.0, 1.0), vec2f(-0.707107, 0.707107),
        vec2f(-1.0, 0.0), vec2f(-0.707107, -0.707107),
        vec2f(0.0, -1.0), vec2f(0.707107, -0.707107),
    );
    // Sample a disk at two distances to cover thin stems as the stroke grows.
    for (var ring = 1u; ring <= 2u; ring++) {
        let radius = vertex.radii * (f32(ring) * 0.5);
        for (var i = 0u; i < 8u; i++) {
            let uv = vertex.uv + directions[i] * radius;
            coverage = max(coverage, outline_sample(atlas, sampling, uv, vertex.bounds));
        }
    }
    return coverage;
}
