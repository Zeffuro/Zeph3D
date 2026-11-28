struct TemporalRaster {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn jitter_clip(clip: vec4f, jitter: vec2f, size: vec2f) -> vec4f {
    return clip + vec4f(jitter / size * vec2f(2.0, -2.0) * clip.w, 0.0, 0.0);
}

fn motion_at_pixel(
    position: vec4f,
    previous_clip: vec4f,
    history_valid: u32,
    previous_depth: texture_depth_2d,
    settings: TemporalSettings,
) -> vec4f {
    let previous_ndc = previous_clip.xyz / max(previous_clip.w, 1e-6);
    let dx = dpdx(previous_ndc);
    let dy = dpdy(previous_ndc);
    let previous_uv = clip_to_uv(previous_ndc.xy);
    let invalid = vec4f(0.0, 0.0, position.z, -1.0);
    if settings.history_enabled == 0u || history_valid == 0u || previous_clip.w <= 1e-6
        || !all(previous_uv >= vec2f(0.0)) || !all(previous_uv < vec2f(1.0))
        || !(previous_ndc.z > 0.0 && previous_ndc.z <= 1.0) {
        return invalid;
    }

    let size = vec2f(textureDimensions(previous_depth));
    let previous_raster = previous_uv * size;
    let raster_texel = vec2i(previous_raster);
    let matches_depth = depth_matches(previous_depth, previous_ndc, previous_uv, dx, dy, raster_texel);
    if settings.stationary != 0u {
        // Jitter can cross a stationary silhouette without moving either surface.
        return vec4f(0.0, 0.0, position.z, select(0.5, 1.0, matches_depth));
    }
    if !matches_depth {
        return invalid;
    }

    // Resolved color stays on the pixel grid while the raster depth is jittered.
    let history_position = previous_raster + settings.jitter.xy - settings.jitter.zw;
    if !all(history_position >= vec2f(0.0)) || !all(history_position < size) {
        return invalid;
    }
    let history_texel = vec2i(history_position);
    if any(history_texel != raster_texel)
        && !depth_matches(previous_depth, previous_ndc, previous_uv, dx, dy, history_texel) {
        return invalid;
    }
    let delta = vec2f(vec2i(position.xy) - history_texel);
    // Integer offsets through 2048 are exact in the motion texture's FP16 channels.
    if any(abs(delta) > vec2f(2048.0)) {
        return invalid;
    }
    return vec4f(delta, position.z, 1.0);
}
