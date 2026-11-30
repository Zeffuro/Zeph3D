struct Probe {
    radiance: vec4f,
    bounce: vec4f,
}

@group(0) @binding(0) var<storage, read> receivers: array<Probe>;
@group(0) @binding(1) var<storage, read> vertex_receivers: array<u32>;
@group(0) @binding(2) var<storage, read_write> vertices: array<vec4f>;

@compute @workgroup_size(64)
fn scatter(@builtin(global_invocation_id) invocation: vec3u) {
    let vertex = invocation.x;
    if vertex < arrayLength(&vertex_receivers) {
        let receiver = vertex_receivers[vertex];
        if receiver == 0xffffffffu {
            vertices[vertex] = vec4f(0.0);
        } else {
            vertices[vertex] = receivers[receiver].radiance;
        }
    }
}
