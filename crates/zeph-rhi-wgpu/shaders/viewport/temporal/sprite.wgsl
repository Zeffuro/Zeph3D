@group(1) @binding(0) var sprite_previous_depth: texture_depth_2d;
@group(1) @binding(1) var<uniform> sprite_settings: TemporalSettings;

struct TemporalSprite {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) uv: vec2f,
    @location(2) previous_clip: vec4f,
    @location(3) @interpolate(flat) history_valid: u32,
    @location(4) @interpolate(flat) outline: vec3f,
    @location(5) @interpolate(flat) bounds: vec4f,
}

@vertex
fn vs_temporal_sprite(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) auxiliary: vec4f,
    @location(4) bounds: vec4f,
    @location(5) previous_clip: vec4f,
    @location(6) history_valid: u32,
) -> TemporalSprite {
    let settings = sprite_settings;
    return TemporalSprite(
        jitter_clip(clip, settings.jitter.xy, settings.extent),
        color, uv,
        jitter_clip(previous_clip, settings.jitter.zw, settings.extent),
        history_valid,
        auxiliary.xyw, bounds,
    );
}

@fragment
fn fs_temporal_sprite(vertex: TemporalSprite) -> TemporalRaster {
    let motion = motion_at_pixel(
        vertex.position, vertex.previous_clip, vertex.history_valid, sprite_previous_depth, sprite_settings,
    );
    let color = sprite_opaque(vertex.color, vertex.uv, vertex.outline, vertex.bounds);
    return TemporalRaster(vec4f(clamp(color.rgb, vec3f(0.0), vec3f(1.0)), color.a), motion);
}
