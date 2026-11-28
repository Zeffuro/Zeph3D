@group(3) @binding(5) var<storage, read> indexed_previous_poses: array<vec4f>;

fn indexed_prior_pose(current: vec4f, slot: u32) -> vec4f {
    if indexed_settings.history_enabled == 0u {
        return current;
    }
    return indexed_previous_poses[slot];
}
