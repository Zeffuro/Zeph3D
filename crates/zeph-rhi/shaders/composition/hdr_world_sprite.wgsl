@group(3) @binding(0) var sprite: texture_2d<f32>;
@group(3) @binding(1) var sprite_sampler: sampler;

struct SpriteVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) clip: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
) -> SpriteVertex {
    return SpriteVertex(clip, color, uv);
}

@fragment
fn fs_main(vertex: SpriteVertex) -> @location(0) vec4<f32> {
    let color = vertex.color * textureSample(sprite, sprite_sampler, vertex.uv);
    return vec4<f32>(color.rgb * color.a, color.a);
}
