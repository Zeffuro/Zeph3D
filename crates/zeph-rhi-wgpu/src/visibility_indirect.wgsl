@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<storage, read> visible: array<u32>;

@vertex
fn vertex(@location(0) vertex_data: vec4f, @builtin(instance_index) index: u32) -> WorldVertex {
    return world_vertex(vertex_data, instances[visible[index] & 0x7fffffffu]);
}
