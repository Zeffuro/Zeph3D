struct MaterialDecalHistory {
    current_world_from_clip: mat4x4f,
    previous_world_from_clip: mat4x4f,
    count_and_grid: vec4u,
    local_from_world: array<mat4x4f, 12>,
};

@group(0) @binding(5) var decal_current_depth: texture_depth_2d;
@group(0) @binding(6) var decal_previous_depth: texture_depth_2d;
@group(0) @binding(7) var<uniform> decal_history: MaterialDecalHistory;
@group(0) @binding(8) var<uniform> decal_history_tiles: array<vec4u, 1024>;

fn decal_tile_mask(pixel: vec2i) -> u32 {
    let grid = decal_history.count_and_grid.yzw;
    let active_mask = (1u << decal_history.count_and_grid.x) - 1u;
    if grid.y == 0u {
        return active_mask;
    }
    let tile = vec2u(pixel) >> vec2u(grid.x);
    if any(tile >= grid.yz) {
        return active_mask;
    }
    let index = tile.y * grid.y + tile.x;
    let word = decal_history_tiles[index >> 3u][(index >> 1u) & 3u];
    return active_mask & (word >> ((index & 1u) * 16u));
}

fn decal_contains(projector: u32, world: vec3f) -> bool {
    let local = (decal_history.local_from_world[projector] * vec4f(world, 1.0)).xyz;
    return all(abs(local) <= vec3f(1.0));
}

fn decal_crossed(texel: vec2i, prior_texel: vec2i, jitter: vec4f) -> bool {
    let dimensions = vec2i(textureDimensions(decal_current_depth));
    let current_position = vec2f(texel) + 0.5 - jitter.xy;
    let prior_position = vec2f(prior_texel) + 0.5 - jitter.zw;
    var possible = decal_tile_mask(texel) | decal_tile_mask(prior_texel);
    if possible == 0u {
        return false;
    }
    if any(prior_texel < vec2i(0)) || any(prior_texel >= dimensions) {
        return true;
    }
    let depth = textureLoad(decal_current_depth, texel, 0);
    let previous_depth = textureLoad(decal_previous_depth, prior_texel, 0);
    let ndc_scale = vec2f(2.0, -2.0) / vec2f(dimensions);
    let ndc_bias = vec2f(-1.0, 1.0);
    let current = decal_history.current_world_from_clip
        * vec4f(current_position * ndc_scale + ndc_bias, depth, 1.0);
    let previous = decal_history.previous_world_from_clip
        * vec4f(prior_position * ndc_scale + ndc_bias, previous_depth, 1.0);
    if min(current.w, previous.w) <= 1e-6 || min(depth, previous_depth) <= 0.0 {
        return true;
    }
    let world = current.xyz / current.w;
    let old_world = previous.xyz / previous.w;
    while possible != 0u {
        let projector = countTrailingZeros(possible);
        possible &= possible - 1u;
        if decal_contains(projector, world) != decal_contains(projector, old_world) {
            return true;
        }
    }
    return false;
}

@fragment
fn fs_resolve_decal_history(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let texel = vec2i(position.xy);
    let fresh = vec4f(textureLoad(raster_color, texel, 0).rgb, 1.0);
    if settings.history_enabled == 0u {
        return fresh;
    }
    let motion = textureLoad(motion_vectors, texel, 0);
    if !valid_history_motion(motion) || decal_crossed(texel, texel - vec2i(motion.xy), settings.jitter) {
        return fresh;
    }
    return accumulate_history(texel, motion, fresh);
}

@fragment
fn fs_decal_response(@builtin(position) position: vec4f) -> @location(0) f32 {
    let texel = vec2i(position.xy);
    let motion = textureLoad(motion_vectors, texel, 0);
    // XeSS uses unjittered camera positions.
    return select(0.0, 0.9, valid_history_motion(motion) && any(motion.xy != vec2f(0.0))
        && decal_crossed(texel, texel - vec2i(motion.xy), vec4f(0.0)));
}
