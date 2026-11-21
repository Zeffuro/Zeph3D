struct View {
    clip: mat4x4f,
    planes: array<vec4f, 6>,
}

struct Instance {
    center_half_size: vec4f,
    color: vec4f,
}

struct DrawIndexed {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> counts: vec4u;
@group(0) @binding(2) var<storage, read> instances: array<Instance>;
@group(0) @binding(3) var<storage, read_write> visible: array<u32>;
@group(0) @binding(4) var<storage, read_write> draw: DrawIndexed;

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) gid: vec3u) {
    let id = gid.x;
    if id >= counts.x {
        return;
    }
    let bounds = instances[id].center_half_size;
    for (var i = 0u; i < 6u; i++) {
        let p = view.planes[i];
        let distance = p.x * bounds.x + p.y * bounds.y + p.z * bounds.z + p.w;
        let reach = bounds.w * (abs(p.x) + abs(p.y) + abs(p.z));
        if !(distance + reach >= 0.0) {
            return;
        }
    }
    let slot = atomicAdd(&draw.instance_count, 1u);
    visible[slot] = id;
}
