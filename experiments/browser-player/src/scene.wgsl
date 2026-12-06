struct SceneVertex {
    @builtin(position) clip_position: vec4f,
    @location(0) uv: vec2f,
    @location(1) tint: vec3f,
}

@group(0) @binding(0) var<uniform> view_projection: mat4x4f;
@group(0) @binding(1) var scene_texture: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;

@vertex
fn vs_main(
    @location(0) position: vec3f,
    @location(1) uv: vec2f,
    @location(2) tint: vec3f,
) -> SceneVertex {
    return SceneVertex(view_projection * vec4f(position, 1.0), uv, tint);
}

@fragment
fn fs_main(vertex: SceneVertex) -> @location(0) vec4f {
    let texel = textureSample(scene_texture, scene_sampler, vertex.uv);
    return vec4f(texel.rgb * vertex.tint, 1.0);
}
