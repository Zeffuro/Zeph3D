@group(3) @binding(5) var<storage, read> indexed_previous_poses: array<vec4f>;

fn indexed_prior_world(local: vec3f, current: vec3f, slot: u32) -> vec4f {
    if indexed_settings.history_enabled == 0u {
        return vec4f(current, 1.0);
    }
    let pose = indexed_previous_poses[slot];
    if pose.w > 0.0 {
        return vec4f(indexed_world(local, pose), 1.0);
    }
    if pose.w == 0.0 {
        return vec4f(0.0);
    }
    let tail = u32(-pose.w) - 1u;
    let basis = mat3x3f(indexed_previous_poses[tail].xyz, indexed_previous_poses[tail + 1u].xyz,
        indexed_previous_poses[tail + 2u].xyz);
    return vec4f(pose.xyz + basis * local, 1.0);
}
