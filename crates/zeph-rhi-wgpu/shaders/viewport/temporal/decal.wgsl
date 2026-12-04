@group(1) @binding(0) var<uniform> decal_settings: TemporalSettings;

@vertex
fn vs_temporal_decal(
    @location(0) position: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
) -> BlendVertex {
    let clip = jitter_clip(position, decal_settings.jitter.xy, decal_settings.extent);
    return BlendVertex(clip, color, uv, vec4f(0.0), vec2f(0.0));
}
