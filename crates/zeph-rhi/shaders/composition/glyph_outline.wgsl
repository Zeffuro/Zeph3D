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
    let uv = vertex.uv;
    let bounds = vertex.bounds;
    var coverage = outline_sample(atlas, sampling, uv, bounds);
    // Sample a disk at two distances to cover thin stems as the stroke grows.
    for (var ring = 1u; ring <= 2u; ring++) {
        let radius = vertex.radii * (f32(ring) * 0.5);
        let horizontal = vec2f(radius.x, 0.0);
        let vertical = vec2f(0.0, radius.y);
        let diagonal = radius * 0.707107;
        let crossed = vec2f(-diagonal.x, diagonal.y);
        coverage = max(coverage, outline_sample(atlas, sampling, uv + horizontal, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv + diagonal, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv + vertical, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv + crossed, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv - horizontal, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv - diagonal, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv - vertical, bounds));
        coverage = max(coverage, outline_sample(atlas, sampling, uv - crossed, bounds));
    }
    return coverage;
}
