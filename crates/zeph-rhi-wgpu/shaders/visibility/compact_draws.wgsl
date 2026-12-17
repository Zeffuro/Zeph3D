struct Command {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
}

@group(0) @binding(0) var<storage, read> source: array<Command>;
@group(0) @binding(1) var<storage, read> runs: array<vec4u>;
@group(0) @binding(2) var<storage, read_write> commands: array<Command>;
@group(0) @binding(3) var<storage, read_write> counts: array<u32>;

@compute @workgroup_size(64)
fn compact(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&runs) {
        return;
    }
    // A single lane owns a bounded span so equal-depth geometry stays in draw order.
    let run = runs[id.x];
    var n = 0u;
    for (var i = run.x; i < run.y; i++) {
        if source[i].instance_count != 0u {
            commands[run.z + n] = source[i];
            n++;
        }
    }
    counts[id.x] = n;
}
