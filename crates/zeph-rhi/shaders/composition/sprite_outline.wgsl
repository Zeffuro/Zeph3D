fn sprite_outline(
    image: texture_2d<f32>,
    image_sampler: sampler,
    expanded_uv: vec2f,
    bounds: vec4f,
    radius: f32,
    pixelated: bool,
    dx: vec2f,
    dy: vec2f,
) -> bool {
    let dimensions = textureDimensions(image, 0);
    let size = vec2f(dimensions);
    let padding = vec2f(radius + select(0.0, 0.5, pixelated)) / size;
    let span = bounds.zw - bounds.xy + 2.0 * padding;
    let uv = bounds.xy - padding + expanded_uv * span;
    let grad_x = dx * span;
    let grad_y = dy * span;
    if all(uv >= bounds.xy) && all(uv <= bounds.zw)
        && textureSampleGrad(image, image_sampler, uv, grad_x, grad_y).a >= 0.5 {
        return false;
    }

    let low = vec2i(ceil(bounds.xy * size - 0.501));
    let high = vec2i(floor(bounds.zw * size - 0.499));
    let p = select(uv * size - 0.5, floor(uv * size), pixelated);
    let r = vec2f(radius);
    let first = max(low, vec2i(ceil(p - r)));
    let last = min(high, vec2i(floor(p + r)));
    let minified = max(length(grad_x * size), length(grad_y * size)) > 1.0;
    for (var y = first.y; y <= last.y; y += 1) {
        for (var x = first.x; x <= last.x; x += 1) {
            let q = vec2i(x, y);
            let delta = vec2f(q) - p;
            if dot(delta, delta) <= radius * radius {
                var alpha: f32;
                if minified {
                    let sample_uv = (vec2f(q) + 0.5) / size;
                    alpha = textureSampleGrad(image, image_sampler, sample_uv, grad_x, grad_y).a;
                } else {
                    alpha = textureLoad(image, q, 0).a;
                }
                if alpha >= 0.5 {
                    return true;
                }
            }
        }
    }
    return false;
}
