@group(1) @binding(2) var previous_depth: texture_depth_2d;
@group(1) @binding(3) var<uniform> settings: TemporalSettings;

struct TemporalTerrainVertex {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) normal_roughness: vec4f,
    @location(2) view_metallic: vec4f,
    @location(3) previous_clip: vec4f,
    @location(4) @interpolate(flat) history_valid: u32,
    @location(5) world_xz: vec2f,
}

@vertex
fn vs_temporal_terrain(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) world_xz: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(5) previous_clip: vec4f,
    @location(6) history_valid: u32,
) -> TemporalTerrainVertex {
    let size = vec2f(textureDimensions(previous_depth));
    return TemporalTerrainVertex(jitter_clip(clip, settings.jitter.xy, size), color, normal_roughness,
        view_metallic, jitter_clip(previous_clip, settings.jitter.zw, size), history_valid, world_xz);
}

@fragment
fn fs_temporal_terrain(input: TemporalTerrainVertex) -> TemporalRaster {
    let paint = terrain_albedo(input.color.rgb, input.world_xz);
    let color = vertex_surface(vec4f(paint, 1.0), input.normal_roughness, input.view_metallic);
    let motion = motion_at_pixel(input.position, input.previous_clip, input.history_valid, previous_depth, settings);
    return TemporalRaster(vec4f(clamp(color.rgb, vec3f(0.0), vec3f(1.0)), 1.0), motion);
}
