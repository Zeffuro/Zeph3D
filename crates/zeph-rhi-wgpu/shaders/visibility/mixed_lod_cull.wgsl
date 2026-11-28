struct MeshLods {
    bins: vec4u,
    draws: vec4u,
    errors: vec4f,
}

struct MixedLodView {
    projection: LodProjection,
    params: vec4u,
    groups: array<MeshLods, 32>,
}

@group(0) @binding(6) var<uniform> mixed_lod: MixedLodView;
@group(0) @binding(7) var<storage, read_write> mixed_counts: array<atomic<u32>, 128>;
@group(0) @binding(8) var<storage, read_write> mixed_prior_tiers: array<u32>;

fn lod_mesh_group(index: u32, by_draw: bool) -> u32 {
    var low = 0u;
    var high = mixed_lod.params.y;
    while low < high {
        let mid = low + (high - low) / 2u;
        if index < select(mixed_lod.groups[mid].bins.y, mixed_lod.groups[mid].draws.w, by_draw) {
            high = mid;
        } else {
            low = mid + 1u;
        }
    }
    return low;
}

@compute @workgroup_size(64)
fn cull_mixed_lods(@builtin(global_invocation_id) gid: vec3u) {
    let id = gid.x;
    if id >= mixed_lod.params.x {
        return;
    }
    classify_mixed_lod(id, instances[id].center_half_size);
}

fn classify_mixed_lod(id: u32, bounds: vec4f) {
    if !frustum_contains(bounds) {
        mixed_prior_tiers[id] = 0u;
        return;
    }
    let group = lod_mesh_group(id, false);
    let mesh = mixed_lod.groups[group];
    var tier = 0u;
    if mesh.draws.x > 1u {
        tier = choose_tier(mixed_lod.projection, bounds, mesh.errors, mesh.draws.x, vec2f(mixed_lod.params.zw) * 0.5);
    }
    let packed_id = lod_id(id, mixed_prior_tiers[id], tier);
    mixed_prior_tiers[id] = tier + 1u;
    let slot = atomicAdd(&mixed_counts[group * 4u + tier], 1u);
    visible[mesh.bins.z + tier * (mesh.bins.y - mesh.bins.x) + slot] = packed_id;
}

@compute @workgroup_size(64)
fn finalize_mixed_lod_draws(@builtin(global_invocation_id) gid: vec3u) {
    if gid.x < arrayLength(&material_draws) {
        let group = lod_mesh_group(gid.x, true);
        let mesh = mixed_lod.groups[group];
        let tier = (gid.x - mesh.bins.w) % mesh.draws.x;
        atomicStore(&material_draws[gid.x].instance_count, atomicLoad(&mixed_counts[group * 4u + tier]));
    }
    if gid.x == 0u {
        var total = 0u;
        for (var bin = 0u; bin < mixed_lod.params.y * 4u; bin++) {
            total += atomicLoad(&mixed_counts[bin]);
        }
        atomicStore(&draw.instance_count, total);
    }
}
