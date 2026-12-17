@group(0) @binding(7) var<storage, read> authored_groups: array<vec4u>;

@compute @workgroup_size(64)
fn cull_authored(@builtin(global_invocation_id) gid: vec3u) {
    if gid.x >= arrayLength(&authored_groups) {
        return;
    }
    // A group owns its source span. Preserve slot order for coincident surfaces.
    let span = authored_groups[gid.x];
    var count = 0u;
    for (var id = span.x; id < span.y; id++) {
        if frustum_contains(instances[id].center_half_size) {
            visible[span.x + count] = id;
            count++;
        }
    }
    for (var index = span.z; index < span.w; index++) {
        atomicStore(&material_draws[index].instance_count, count);
    }
    if count > 0u {
        atomicAdd(&draw.instance_count, count);
    }
}
