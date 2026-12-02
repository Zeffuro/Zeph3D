@group(3) @binding(0) var sprite: texture_2d<f32>;
@group(3) @binding(1) var sprite_sampler: sampler;

struct SpriteVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) outline: vec3f,
    @location(3) @interpolate(flat) bounds: vec4f,
};

@vertex
fn vs_main(
    @location(0) clip: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) auxiliary: vec4f,
    @location(4) bounds: vec4f,
) -> SpriteVertex {
    return SpriteVertex(clip, color, uv, auxiliary.xyw, bounds);
}

@fragment
fn fs_main(vertex: SpriteVertex) -> @location(0) vec4<f32> {
    let color = vertex.color * textureSample(sprite, sprite_sampler, vertex.uv);
    return vec4<f32>(color.rgb * color.a, color.a);
}

@fragment
fn fs_cutout(vertex: SpriteVertex) -> @location(0) vec4<f32> {
    let dx = dpdx(vertex.uv);
    let dy = dpdy(vertex.uv);
    if vertex.outline.z == -2.0 {
        if !sprite_outline(sprite, sprite_sampler, vertex.uv, vertex.bounds, vertex.outline.x, vertex.outline.y != 0.0, dx, dy) {
            discard;
        }
        return vertex.color;
    }
    let color = vertex.color * textureSampleGrad(sprite, sprite_sampler, vertex.uv, dx, dy);
    if color.a < 0.5 {
        discard;
    }
    return vec4<f32>(color.rgb, 1.0);
}
