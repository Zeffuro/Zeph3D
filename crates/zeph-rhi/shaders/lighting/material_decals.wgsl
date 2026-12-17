struct MaterialStamp {
    local_from_world: mat4x4f,
    direction: vec4f,
    weights: vec4f,
    color: vec4u,
    normal: vec4u,
    orm: vec4u,
    emission: vec4u,
};

struct MaterialStamps {
    count_and_grid: vec4u,
    projectors: array<MaterialStamp, 12>,
    rects: array<vec4u, 624>,
};

@group(1) @binding(6) var stamp_color_atlas: texture_2d<f32>;
@group(1) @binding(7) var stamp_data_atlas: texture_2d<f32>;
@group(1) @binding(8) var stamp_sampler: sampler;
@group(1) @binding(9) var<uniform> stamps: MaterialStamps;
@group(1) @binding(10) var<uniform> stamp_tiles: array<vec4u, 1024>;

fn projector_mask(pixel: vec2f) -> u32 {
    let active_mask = (1u << stamps.count_and_grid.x) - 1u;
    let grid = stamps.count_and_grid.yzw;
    if grid.y == 0u {
        return active_mask;
    }
    let tile = vec2u(pixel) >> vec2u(grid.x);
    if any(tile >= grid.yz) {
        return active_mask;
    }
    let index = tile.y * grid.y + tile.x;
    let word = stamp_tiles[index >> 3u][(index >> 1u) & 3u];
    return active_mask & (word >> ((index & 1u) * 16u));
}

fn stamp_atlas_uv(atlas: texture_2d<f32>, index: u32, uv: vec2f) -> vec2f {
    let rect = stamps.rects[index];
    let size = vec2f(rect.zw);
    let texel = clamp(uv * size, vec2f(0.5), size - vec2f(0.5));
    return (vec2f(rect.xy) + texel) / vec2f(textureDimensions(atlas));
}

fn sample_stamp(
    atlas: texture_2d<f32>, map: vec4u, uv: vec2f, uv_dx: vec2f, uv_dy: vec2f,
) -> vec4f {
    let size = vec2f(map.zw);
    let footprint = max(length(uv_dx * size), length(uv_dy * size));
    let mip = clamp(log2(max(footprint, 1.0)), 0.0, f32(map.y - 1u));
    let first = u32(mip);
    let second = min(first + 1u, map.y - 1u);
    let a = textureSampleLevel(atlas, stamp_sampler, stamp_atlas_uv(atlas, map.x + first, uv), 0.0);
    let b = textureSampleLevel(atlas, stamp_sampler, stamp_atlas_uv(atlas, map.x + second, uv), 0.0);
    return mix(a, b, fract(mip));
}

fn stamp_normal(original: vec3f, geometric: vec3f, local: mat4x4f, strength: f32, sample: vec3f) -> vec3f {
    let grad_u = vec3f(local[0].x, local[1].x, local[2].x);
    let grad_v = -vec3f(local[0].y, local[1].y, local[2].y);
    let tangent = unit(cross(grad_v, geometric));
    let u_direction = select(-1.0, 1.0, dot(tangent, grad_u) >= 0.0);
    let u = tangent * u_direction;
    let v = cross(geometric, u);
    let v_direction = select(-1.0, 1.0, dot(v, grad_v) >= 0.0);
    let offset = u * sample.x + v * (sample.y * v_direction);
    return unit(original * max(sample.z, 0.0) + offset * strength);
}

fn shade_surface(
    vertex: LitVertex, ambient: f32, material_occlusion: f32, emission: vec3f, geometric: vec3f,
) -> vec4f {
    return shade_projected_surface(vertex, ambient, material_occlusion, emission, geometric, geometric);
}

fn shade_projected_surface(
    vertex: LitVertex, ambient: f32, material_occlusion: f32, emission: vec3f,
    geometric: vec3f, projector_face: vec3f,
) -> vec4f {
    return shade_projected_surface_grad(vertex, ambient, material_occlusion, emission, geometric,
        projector_face, dpdx(vertex.position), dpdy(vertex.position), true);
}

struct ProjectedMaterial {
    vertex: LitVertex,
    occlusion: f32,
    emission: vec3f,
};

fn shade_projected_surface_grad(
    vertex: LitVertex, ambient: f32, material_occlusion: f32, emission: vec3f,
    geometric: vec3f, projector_face: vec3f,
    world_dx: vec3f, world_dy: vec3f, receive_decals: bool,
) -> vec4f {
    // Keep a single lighting call so DXC does not inline it for every decal exit.
    var material = ProjectedMaterial(vertex, material_occlusion, emission);
    if receive_decals && stamps.count_and_grid.x != 0u {
        let mask = projector_mask(vertex.clip.xy);
        if mask != 0u {
            material = apply_projectors(material, geometric, projector_face, world_dx, world_dy, mask);
        }
    }
    return shade_surface_base(material.vertex, ambient, material.occlusion, material.emission, geometric);
}

fn apply_projectors(
    material: ProjectedMaterial, geometric: vec3f, projector_face: vec3f,
    world_dx: vec3f, world_dy: vec3f, mask: u32,
) -> ProjectedMaterial {
    var candidates = mask;
    let vertex = material.vertex;
    let raw_face = unit(cross(world_dx, world_dy));
    let face = select(-raw_face, raw_face, dot(raw_face, projector_face) >= 0.0);
    let facing = select(-1.0, 1.0, dot(geometric, face) >= 0.0);
    var albedo_metallic = vertex.albedo_metallic;
    var surface_normal = vertex.normal;
    var roughness = vertex.roughness;
    var occlusion = material.occlusion;
    var radiance = material.emission;
    while candidates != 0u {
        let index = countTrailingZeros(candidates);
        candidates &= candidates - 1u;
        let transform = stamps.projectors[index].local_from_world;
        let direction = stamps.projectors[index].direction.xyz;
        let local = (transform * vec4f(vertex.position, 1.0)).xyz;
        if any(abs(local) > vec3f(1.0)) || dot(face, direction) < 0.1 {
            continue;
        }
        let weights = stamps.projectors[index].weights;
        let xy = vec2f(0.5, -0.5);
        let uv = local.xy * xy + vec2f(0.5);
        let uv_dx = (transform * vec4f(world_dx, 0.0)).xy * xy;
        let uv_dy = (transform * vec4f(world_dy, 0.0)).xy * xy;
        let base = sample_stamp(stamp_color_atlas, stamps.projectors[index].color, uv, uv_dx, uv_dy);
        let coverage = base.a * weights.x;
        if coverage == 0.0 {
            continue;
        }
        let color = mix(albedo_metallic.rgb, base.rgb, coverage * weights.y);
        albedo_metallic = vec4f(color, albedo_metallic.w);
        let normal_map = stamps.projectors[index].normal;
        if normal_map.y != 0u && weights.z != 0.0 {
            let encoded = sample_stamp(stamp_data_atlas, normal_map, uv, uv_dx, uv_dy);
            let original = unit(surface_normal);
            let normal = facing * stamp_normal(facing * original, face, transform, weights.z, 2.0 * encoded.xyz - 1.0);
            surface_normal = unit(mix(original, normal, coverage));
        }
        let orm_map = stamps.projectors[index].orm;
        if orm_map.y != 0u {
            let orm = sample_stamp(stamp_data_atlas, orm_map, uv, uv_dx, uv_dy);
            occlusion = mix(occlusion, orm.r, coverage);
            roughness = mix(roughness, orm.g, coverage);
            albedo_metallic.w = mix(albedo_metallic.w, orm.b, coverage);
        }
        let emission_map = stamps.projectors[index].emission;
        if emission_map.y != 0u {
            let glow = sample_stamp(stamp_color_atlas, emission_map, uv, uv_dx, uv_dy);
            radiance = mix(radiance, glow.rgb * weights.w, coverage);
        }
    }
    let surface = LitVertex(vertex.clip, vertex.position, surface_normal, albedo_metallic, roughness,
        vertex.emission, vertex.radiance);
    return ProjectedMaterial(surface, occlusion, radiance);
}
