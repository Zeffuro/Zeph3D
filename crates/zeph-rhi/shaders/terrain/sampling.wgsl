struct TerrainPaint {
    origin_and_inverse_cell: vec4f,
    size_and_layers: vec4u,
    inverse_tile_sizes: array<vec4f, 4>,
    layer_colors: array<vec4f, 4>,
    weights: array<vec4f, 625>,
}

@group(TERRAIN_SET) @binding(10) var<uniform> terrain: TerrainPaint;
@group(TERRAIN_SET) @binding(11) var terrain_sampler: sampler;
@group(TERRAIN_SET) @binding(12) var terrain_0: texture_2d<f32>;
@group(TERRAIN_SET) @binding(13) var terrain_1: texture_2d<f32>;
@group(TERRAIN_SET) @binding(14) var terrain_2: texture_2d<f32>;
@group(TERRAIN_SET) @binding(15) var terrain_3: texture_2d<f32>;

fn corner_weight(cell: vec2u) -> vec4f {
    return terrain.weights[cell.y * terrain.size_and_layers.x + cell.x];
}

fn painted_weights(local_xz: vec2f) -> vec4f {
    let size = terrain.size_and_layers.xy;
    let grid = clamp(local_xz * terrain.origin_and_inverse_cell.z, vec2f(0), vec2f(size - 1u));
    let cell = min(vec2u(grid), size - 2u);
    let f = grid - vec2f(cell);
    let a = corner_weight(cell);
    let b = corner_weight(cell + vec2u(1, 0));
    let c = corner_weight(cell + vec2u(0, 1));
    let d = corner_weight(cell + vec2u(1, 1));
    if f.x + f.y <= 1.0 {
        return a + (b - a) * f.x + (c - a) * f.y;
    }
    return d + (c - d) * (1.0 - f.x) + (b - d) * (1.0 - f.y);
}

fn texture_delta(tex: texture_2d<f32>, local_xz: vec2f, dx: vec2f, dy: vec2f,
                 weight: f32, index: u32) -> vec3f {
    if (terrain.size_and_layers.z & (1u << index)) == 0u {
        return vec3f(0);
    }
    let inverse_size = terrain.inverse_tile_sizes[index].xy;
    let tiled = textureSampleGrad(tex, terrain_sampler, local_xz * inverse_size,
                                   dx * inverse_size, dy * inverse_size);
    return (tiled.rgb - terrain.layer_colors[index].rgb) * weight;
}

fn terrain_albedo(base: vec3f, world_xz: vec2f) -> vec3f {
    let local = world_xz - terrain.origin_and_inverse_cell.xy;
    let dx = dpdx(local);
    let dy = dpdy(local);
    let w = painted_weights(local);
    let delta0 = texture_delta(terrain_0, local, dx, dy, w.x, 0u);
    let delta1 = texture_delta(terrain_1, local, dx, dy, w.y, 1u);
    let delta2 = texture_delta(terrain_2, local, dx, dy, w.z, 2u);
    let delta3 = texture_delta(terrain_3, local, dx, dy, w.w, 3u);
    return clamp(base + delta0 + delta1 + delta2 + delta3, vec3f(0), vec3f(1));
}
