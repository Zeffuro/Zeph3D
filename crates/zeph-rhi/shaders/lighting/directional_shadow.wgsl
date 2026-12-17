struct ShadowFootprint {
    projected: vec2f,
    gradient: vec2f,
    depth: f32,
    tile_x: i32,
    extent: vec2i,
};

fn shadow_tap(area: ShadowFootprint, pixel: vec2i) -> f32 {
    let texel = clamp(pixel, vec2i(0), area.extent - 1);
    let occluder = textureLoad(shadow_map, texel + vec2i(area.tile_x, 0), 0);
    let delta = vec2f(texel) + 0.5 - area.projected;
    return select(0.0, 1.0, area.depth + dot(area.gradient, delta) >= occluder);
}

fn shadow_row(area: ShadowFootprint, center: vec2i, weights: vec3f) -> f32 {
    let offset = vec2i(1, 0);
    return dot(weights, vec3f(shadow_tap(area, center - offset), shadow_tap(area, center),
                              shadow_tap(area, center + offset)));
}

fn filter_shadow(clip: vec4<f32>, extent: vec2<i32>, tile_x: i32, bias: f32, gradient: vec2<f32>) -> f32 {
    let ndc = clip.xyz / clip.w;
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + 0.5;
    if any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) || ndc.z <= 0.0 || ndc.z >= 1.0 {
        return 1.0;
    }

    let projected_texel = uv * vec2<f32>(extent);
    let center = vec2<i32>(projected_texel);
    let area = ShadowFootprint(projected_texel, gradient, ndc.z + bias, tile_x, extent);
    let mode = lighting.shadow_cascades.bias.z;
    let cascaded = lighting.shadow_cascades.depth.w > 0.0;
    if cascaded && mode == 2.0 {
        let origin = projected_texel - 0.5;
        let base = vec2i(floor(origin));
        let f = fract(origin);
        let a = mix(shadow_tap(area, base), shadow_tap(area, base + vec2i(1, 0)), f.x);
        let b = mix(shadow_tap(area, base + vec2i(0, 1)), shadow_tap(area, base + vec2i(1, 1)), f.x);
        return mix(a, b, f.y);
    }

    // Blend adjacent two-texel boxes continuously across texel boundaries.
    let tent = cascaded && mode == 1.0;
    let f = fract(projected_texel);
    let wx = select(vec3f(1.0), vec3f(1.0 - f.x, 1.0, f.x), tent);
    let wy = select(vec3f(1.0), vec3f(1.0 - f.y, 1.0, f.y), tent);
    let offset = vec2i(0, 1);
    let rows = vec3f(shadow_row(area, center - offset, wx), shadow_row(area, center, wx),
                     shadow_row(area, center + offset, wx));
    return dot(rows, wy) / select(9.0, 4.0, tent);
}

fn cascade_blend(position: vec3<f32>) -> vec2<f32> {
    let view_depth = dot(lighting.view_depth, vec4<f32>(position, 1.0));
    let range = lighting.shadow_cascades.depth;
    return vec2<f32>(smoothstep(range.x, range.y, view_depth), smoothstep(range.z, range.w, view_depth));
}

fn sample_directional_shadow(
    matrix: mat4x4<f32>, world: vec4<f32>, normal: vec3<f32>,
    extent: vec2<i32>, tile_x: i32, bias: f32,
) -> f32 {
    let x = vec3<f32>(matrix[0].x, matrix[1].x, matrix[2].x);
    let y = vec3<f32>(matrix[0].y, matrix[1].y, matrix[2].y);
    let z = vec3<f32>(matrix[0].z, matrix[1].z, matrix[2].z);
    let slope = dot(normal, z);
    let denominator = select(-1.0, 1.0, slope >= 0.0) * max(abs(slope), 0.15 * length(z));
    // Predict the receiver's depth at each PCF tap to avoid biasing the whole footprint.
    let gradient = vec2<f32>(dot(normal, x) / dot(x, x), -dot(normal, y) / dot(y, y))
        * (vec2<f32>(-2.0 * dot(z, z)) / (vec2<f32>(extent) * denominator));
    return filter_shadow(matrix * world, extent, tile_x, bias, gradient);
}

fn cascade_visibility(position: vec3<f32>, normal: vec3<f32>, n_dot_l: f32, blend: vec2<f32>) -> f32 {
    if blend.y >= 1.0 {
        return 1.0;
    }
    let side = i32(textureDimensions(shadow_map).y);
    let world = vec4<f32>(position, 1.0);
    let bias = max(vec2<f32>(0.00015), lighting.shadow_cascades.bias.xy * (0.30 + (1.0 - n_dot_l) * 0.45));
    var visibility = 1.0;
    if blend.x < 1.0 {
        visibility = sample_directional_shadow(lighting.light_matrix, world, normal, vec2<i32>(side), 0, bias.x);
    }
    if blend.x > 0.0 {
        let far = sample_directional_shadow(lighting.shadow_cascades.far_matrix, world, normal, vec2<i32>(side), side, bias.y);
        visibility = mix(visibility, far, blend.x);
    }
    return mix(visibility, 1.0, blend.y);
}

fn shadow_visibility(position: vec3<f32>, normal: vec3<f32>, geometric: vec3<f32>, n_dot_l: f32) -> f32 {
    if lighting.local_light_count.y != 0u {
        return 1.0;
    }
    if lighting.shadow_cascades.depth.w > 0.0 {
        return cascade_visibility(position, normal, n_dot_l, cascade_blend(position));
    }
    let bias = 0.0007 + (1.0 - n_dot_l) * 0.0015;
    return sample_directional_shadow(
        lighting.light_matrix, vec4<f32>(position, 1.0), unit(geometric),
        vec2<i32>(textureDimensions(shadow_map)), 0, bias,
    );
}
