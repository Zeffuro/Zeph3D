@group(0) @binding(0) var albedo_texture: texture_2d<f32>;
@group(0) @binding(1) var albedo_sampler: sampler;

struct RasterVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(@location(0) position: vec4<f32>, @location(1) color: vec4<f32>, @location(2) uv: vec2<f32>) -> RasterVertex {
    return RasterVertex(position, color, uv);
}

@fragment
fn fs_main(vertex: RasterVertex) -> @location(0) vec4<f32> {
    let color = vertex.color * textureSample(albedo_texture, albedo_sampler, vertex.uv);
    if color.a < 0.5 {
        discard;
    }
    return vec4<f32>(color.rgb, 1.0);
}

@fragment
fn fs_blend(vertex: RasterVertex) -> @location(0) vec4<f32> {
    return vertex.color * textureSample(albedo_texture, albedo_sampler, vertex.uv);
}
