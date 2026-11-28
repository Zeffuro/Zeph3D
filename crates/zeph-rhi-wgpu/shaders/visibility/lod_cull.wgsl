struct LodView {
    projection: LodProjection,
    errors: vec4f,
    params: vec4u,
}

@group(0) @binding(6) var<storage, read_write> prior_tiers: array<u32>;
@group(0) @binding(7) var<uniform> lod: LodView;
@group(0) @binding(8) var<storage, read_write> tier_counts: array<atomic<u32>, 4>;

@compute @workgroup_size(64)
fn cull_lods(@builtin(global_invocation_id) gid: vec3u) {
    let id = gid.x;
    if id >= lod.params.x {
        return;
    }
    let bounds = instances[id].center_half_size;
    if !frustum_contains(bounds) {
        prior_tiers[id] = 0u;
        return;
    }
    let tier = choose_tier(lod.projection, bounds, lod.errors, lod.params.y, vec2f(lod.params.zw) * 0.5);
    let packed_id = lod_id(id, prior_tiers[id], tier);
    prior_tiers[id] = tier + 1u;
    let slot = atomicAdd(&tier_counts[tier], 1u);
    visible[tier * arrayLength(&instances) + slot] = packed_id;
}

@compute @workgroup_size(64)
fn finalize_lod_draws(@builtin(global_invocation_id) gid: vec3u) {
    if gid.x < arrayLength(&material_draws) {
        atomicStore(&material_draws[gid.x].instance_count, atomicLoad(&tier_counts[gid.x % lod.params.y]));
    }
    if gid.x == 0u {
        let total = atomicLoad(&tier_counts[0]) + atomicLoad(&tier_counts[1])
            + atomicLoad(&tier_counts[2]) + atomicLoad(&tier_counts[3]);
        atomicStore(&draw.instance_count, total);
    }
}
