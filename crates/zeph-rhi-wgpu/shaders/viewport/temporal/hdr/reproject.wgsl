@group(0) @binding(0) var current_depth: texture_depth_2d;
@group(0) @binding(1) var prior_depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> previous_clip_from_current_clip: mat4x4f;

fn local_slope(before: f32, center: f32, after: f32) -> f32 {
    // Use a plane only where both sides support the same slope.
    let tolerance = max(0.000002, center * 0.0005);
    if min(before, after) <= 0.0 || abs((after - center) - (center - before)) > tolerance {
        return 0.0;
    }
    return (after - before) * 0.5;
}

fn reprojected_depth_plane(
    texel: vec2i,
    dimensions: vec2u,
    center: f32,
    previous_clip: vec4f,
    previous_ndc: vec3f,
) -> vec3f {
    let edge = vec2i(dimensions) - 1;
    let right = vec2i(1, 0);
    let down = vec2i(0, 1);
    let slope_x = local_slope(
        textureLoad(current_depth, max(texel - right, vec2i(0)), 0),
        center,
        textureLoad(current_depth, min(texel + right, edge), 0),
    );
    let slope_y = local_slope(
        textureLoad(current_depth, max(texel - down, vec2i(0)), 0),
        center,
        textureLoad(current_depth, min(texel + down, edge), 0),
    );
    let step = vec2f(2.0, -2.0) / vec2f(dimensions);
    let dx = previous_clip_from_current_clip * vec4f(step.x, 0.0, slope_x, 0.0);
    let dy = previous_clip_from_current_clip * vec4f(0.0, step.y, slope_y, 0.0);
    return cross(
        (dx.xyz - previous_ndc * dx.w) / previous_clip.w,
        (dy.xyz - previous_ndc * dy.w) / previous_clip.w,
    );
}

fn prior_depth_matches(
    texel: vec2i,
    size: vec2f,
    previous_raster: vec2f,
    depth: f32,
    plane: vec3f,
) -> bool {
    var expected = depth;
    if abs(plane.z) > 1e-10 {
        let offset = (vec2f(texel) + 0.5 - previous_raster) / size * vec2f(2.0, -2.0);
        expected -= dot(plane.xy, offset) / plane.z;
    }
    let previous = textureLoad(prior_depth, texel, 0);
    let tolerance = clamp(expected * 0.002, 0.000002, 0.001);
    return expected > 0.0 && expected <= 1.0
        && previous > 0.0 && abs(previous - expected) <= tolerance;
}

@fragment
fn fs_reproject(@builtin(position) position: vec4f) -> @location(0) vec4f {
    if settings.history_enabled == 0u {
        return vec4f(0.0, 0.0, 0.0, -1.0);
    }
    if settings.stationary != 0u {
        // Jitter can cross stationary silhouettes, including the clear background.
        return vec4f(0.0, 0.0, 0.0, 0.5);
    }
    let texel = vec2i(position.xy);
    let depth = textureLoad(current_depth, texel, 0);
    let invalid = vec4f(0.0, 0.0, depth, -1.0);
    if !(depth > 0.0 && depth <= 1.0) {
        return invalid;
    }

    let dimensions = textureDimensions(current_depth);
    let size = vec2f(dimensions);
    let current_ndc = position.xy / size * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    let previous_clip = previous_clip_from_current_clip * vec4f(current_ndc, depth, 1.0);
    if !(previous_clip.w > 1e-6) {
        return invalid;
    }
    let previous_ndc = previous_clip.xyz / previous_clip.w;
    let previous_raster = clip_to_uv(previous_ndc.xy) * size;
    if !(previous_ndc.z > 0.0 && previous_ndc.z <= 1.0)
        || !all(previous_raster >= vec2f(0.0)) || !all(previous_raster < size) {
        return invalid;
    }

    let plane = reprojected_depth_plane(texel, dimensions, depth, previous_clip, previous_ndc);
    let raster_texel = vec2i(previous_raster);
    if !prior_depth_matches(raster_texel, size, previous_raster, previous_ndc.z, plane) {
        return invalid;
    }

    let history_position = previous_raster + settings.jitter.xy - settings.jitter.zw;
    if !all(history_position >= vec2f(0.0)) || !all(history_position < size) {
        return invalid;
    }
    let history_texel = vec2i(history_position);
    if any(history_texel != raster_texel)
        && !prior_depth_matches(history_texel, size, previous_raster, previous_ndc.z, plane) {
        return invalid;
    }

    let delta = vec2f(texel - history_texel);
    if any(abs(delta) > vec2f(2048.0)) {
        return invalid;
    }
    return vec4f(delta, depth, 1.0);
}
