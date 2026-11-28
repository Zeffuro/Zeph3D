
struct LocalShadowUniform {
    matrices: array<mat4x4f, 8>,
    counts: vec4u,
};

@group(1) @binding(3) var local_shadow_map: texture_depth_2d;

@vertex
fn vs_local_shadow(
    @location(0) position: vec3f,
    @builtin(instance_index) face: u32,
) -> @builtin(position) vec4f {
    return lighting.local_shadows.matrices[face] * vec4f(position, 1.0);
}

@vertex
fn vs_hdr_local_shadow(
    @location(0) world: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(4) flags_metallic: vec4f,
    @location(8) alpha_cutoff: f32,
    @builtin(instance_index) face: u32,
) -> HdrShadowVertex {
    return HdrShadowVertex(
        lighting.local_shadows.matrices[face] * world, uv, color.a,
        vec3f(flags_metallic.xy, alpha_cutoff),
    );
}

fn point_shadow_face(direction: vec3f) -> u32 {
    let m = abs(direction);
    if m.x >= max(m.y, m.z) {
        return u32(direction.x < 0.0);
    }
    if m.y >= m.z {
        return 2u + u32(direction.y < 0.0);
    }
    return 4u + u32(direction.z < 0.0);
}

fn local_shadow_visibility(local: LocalLight, position: vec3f, normal: vec3f) -> f32 {
    let from_light = position - local.position_range.xyz;
    let face = u32(local.cone.z) - 1u
        + select(point_shadow_face(from_light), 0u, local.cone.y == 1.0);
    let matrix = lighting.local_shadows.matrices[face];
    let clip = matrix * vec4f(position, 1.0);
    if clip.w <= 0.0 {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    if ndc.z < 0.0 || ndc.z > 1.0 || any(abs(ndc.xy) > vec2f(1.0)) {
        return 1.0;
    }

    let far = local.position_range.w;
    let near = clamp(far * 0.01, 0.001, 0.05);
    let depth_scale = near * far / (far - near);
    let bias = max(1e-6, depth_scale * (0.002 + clip.w * 0.0004) / (clip.w * clip.w));
    let side = i32(textureDimensions(local_shadow_map).x / 4u);
    let sample_point = (ndc.xy * vec2f(0.5, -0.5) + 0.5) * f32(side) - 0.5;
    let base = vec2i(floor(sample_point));
    let weight = fract(sample_point);
    let tile = side * vec2i(i32(face % 4u), i32(face / 4u));

    // The projected depth of a receiving plane varies linearly across shadow texels.
    let plane = dot(normal, from_light);
    var gradient = vec2f(0.0);
    if abs(plane) > 1e-5 {
        let x = vec3f(matrix[0].x, matrix[1].x, matrix[2].x);
        let y = vec3f(matrix[0].y, matrix[1].y, matrix[2].y);
        gradient = (2.0 * depth_scale / (f32(side) * plane))
            * vec2f(dot(normal, x) / dot(x, x), -dot(normal, y) / dot(y, y));
    }
    var rows = vec2f(0.0);
    for (var y = 0; y < 2; y++) {
        var values = vec2f(0.0);
        for (var x = 0; x < 2; x++) {
            let pixel = clamp(base + vec2i(x, y), vec2i(0), vec2i(side - 1));
            let occluder = textureLoad(local_shadow_map, tile + pixel, 0);
            let receiver = ndc.z + bias + dot(gradient, vec2f(pixel) - sample_point);
            values[x] = f32(receiver >= occluder);
        }
        rows[y] = mix(values.x, values.y, weight.x);
    }
    return mix(rows.x, rows.y, weight.y);
}

fn local_shadow_debug(position: vec3f, normal: vec3f) -> f32 {
    var sum = 0.0;
    var count = 0.0;
    for (var i = 0u; i < lighting.local_light_count.x; i++) {
        let light = lighting.local_lights[i];
        let delta = position - light.position_range.xyz;
        if light.cone.z == 0.0
            || dot(delta, delta) >= light.position_range.w * light.position_range.w
            || dot(normal, delta) >= 0.0
            || (light.cone.y == 1.0 && dot(light.direction_inner_cos.xyz, unit(delta)) <= light.cone.x) {
            continue;
        }
        sum += local_shadow_visibility(light, position, normal);
        count += 1.0;
    }
    return sum / max(1.0, count);
}
