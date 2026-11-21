struct Instance {
    center_half_size: vec4f,
    color: vec4f,
}

struct WorldVertex {
    @builtin(position) clip: vec4f,
    @location(0) color: vec4f,
}

@group(0) @binding(0) var<uniform> clip_from_world: mat4x4f;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<storage, read> visible: array<u32>;

@vertex
fn vertex(@location(0) vertex_data: vec4f, @builtin(instance_index) index: u32) -> WorldVertex {
    let instance = instances[visible[index]];
    let world = instance.center_half_size.xyz + vertex_data.xyz * instance.center_half_size.w;
    let shade = vec4f(vec3f(vertex_data.w), 1.0);
    return WorldVertex(clip_from_world * vec4f(world, 1.0), instance.color * shade);
}

@fragment
fn fragment(vertex: WorldVertex) -> @location(0) vec4f {
    return vertex.color;
}
