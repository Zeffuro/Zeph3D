struct ParticleVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
) -> ParticleVertex {
    return ParticleVertex(clip_position, color, uv);
}

@fragment
fn fs_main(vertex: ParticleVertex) -> @location(0) vec4<f32> {
    let offset = vertex.uv * 2.0 - 1.0;
    let coverage = 1.0 - smoothstep(0.0, 1.0, dot(offset, offset));
    let opacity = clamp(vertex.color.a, 0.0, 1.0) * coverage;
    return vec4<f32>(vertex.color.rgb * opacity, opacity);
}
