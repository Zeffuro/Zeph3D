struct MeshGroups {
    counts: vec4u,
    ranges: array<vec4u, 32>,
}

@group(0) @binding(6) var<uniform> mesh_groups: MeshGroups;
@group(0) @binding(7) var<storage, read_write> group_counts: array<atomic<u32>, 32>;

fn mesh_group(index: u32, column: u32) -> u32 {
    var low = 0u;
    var high = mesh_groups.counts.y;
    while low < high {
        let mid = low + (high - low) / 2u;
        if index < mesh_groups.ranges[mid][column] {
            high = mid;
        } else {
            low = mid + 1u;
        }
    }
    return low;
}

@compute @workgroup_size(64)
fn cull_mesh_groups(@builtin(global_invocation_id) gid: vec3u) {
    let id = gid.x;
    if id >= mesh_groups.counts.x || !frustum_contains(instances[id].center_half_size) {
        return;
    }
    let group = mesh_group(id, 1u);
    // Each group compacts into its own source span.
    let slot = atomicAdd(&group_counts[group], 1u);
    visible[mesh_groups.ranges[group].x + slot] = id;
}

@compute @workgroup_size(64)
fn finalize_group_draws(@builtin(global_invocation_id) gid: vec3u) {
    if gid.x < arrayLength(&material_draws) {
        let group = mesh_group(gid.x, 2u);
        atomicStore(&material_draws[gid.x].instance_count, atomicLoad(&group_counts[group]));
    }
    if gid.x == 0u {
        var total = 0u;
        for (var group = 0u; group < mesh_groups.counts.y; group++) {
            total += atomicLoad(&group_counts[group]);
        }
        atomicStore(&draw.instance_count, total);
    }
}
