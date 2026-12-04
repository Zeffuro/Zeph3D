struct LocalLight {
    position_range: vec4<f32>,
    color_intensity: vec4<f32>,
    direction_inner_cos: vec4<f32>,
    cone: vec4<f32>,
};

struct FogUniform {
    view_depth: vec4<f32>,
    color_strength: vec4<f32>,
    distance: vec4<f32>,
};

struct GradeUniform {
    gain: vec4<f32>,
    contrast_saturation: vec4<f32>,
};

struct AoUniform {
    settings: vec4<f32>,
};

struct HeightFogUniform {
    color_density: vec4<f32>,
    profile: vec4<f32>,
};

struct ShadowCascadeUniform {
    far_matrix: mat4x4<f32>,
    depth: vec4<f32>,
    bias: vec4<f32>,
};

struct LightingUniforms {
    camera_matrix: mat4x4<f32>,
    light_matrix: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    settings: vec4<f32>,
    local_light_count: vec4<u32>,
    local_lights: array<LocalLight, 8>,
    fog: FogUniform,
    bloom: vec4<f32>,
    grade: GradeUniform,
    ao: AoUniform,
    view_depth: vec4<f32>,
    height_fog: HeightFogUniform,
    shadow_cascades: ShadowCascadeUniform,
    local_shadows: LocalShadowUniform,
    sky_matrix: mat4x4<f32>,
    environment_irradiance: array<vec4f, 9>,
};

@group(0) @binding(0) var<uniform> lighting: LightingUniforms;
@group(1) @binding(0) var shadow_map: texture_depth_2d;
@group(1) @binding(1) var environment_map: texture_2d_array<f32>;
@group(1) @binding(2) var environment_sampler: sampler;
@group(1) @binding(4) var environment_brdf: texture_2d<f32>;
@group(2) @binding(0) var surface_position: texture_2d<f32>;
@group(2) @binding(1) var ao_surface_depth: texture_depth_2d;

struct LitVertex {
    @builtin(position) /* invariant with HDR velocity */ clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_metallic: vec4<f32>,
    @location(3) roughness: f32,
    @location(4) emission: f32,
    @location(5) radiance: vec3f,
};

@vertex
fn vs_shadow(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return lighting.light_matrix * vec4<f32>(position, 1.0);
}

@vertex
fn vs_shadow_far(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return lighting.shadow_cascades.far_matrix * vec4<f32>(position, 1.0);
}

fn hdr_camera_clip(world: vec4f) -> vec4f {
    return lighting.camera_matrix * world;
}

@vertex
fn vs_lit(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_metallic: vec4<f32>,
    @location(3) roughness: f32,
    @location(4) emission: f32,
) -> LitVertex {
    return LitVertex(
        hdr_camera_clip(vec4<f32>(position, 1.0)),
        position, normal, albedo_metallic, roughness, emission, vec3f(0.0),
    );
}

@vertex
fn vs_lit_radiance(
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) albedo_metallic: vec4f,
    @location(3) roughness: f32,
    @location(4) emission: f32,
    @location(5) radiance: vec3f,
) -> LitVertex {
    return LitVertex(hdr_camera_clip(vec4f(position, 1.0)), position, normal,
                     albedo_metallic, roughness, emission, radiance);
}

fn unit(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-10));
}

fn filter_shadow(clip: vec4<f32>, extent: vec2<i32>, tile_x: i32, bias: f32, gradient: vec2<f32>) -> f32 {
    let ndc = clip.xyz / clip.w;
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + 0.5;
    if any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) || ndc.z <= 0.0 || ndc.z >= 1.0 {
        return 1.0;
    }

    let projected_texel = uv * vec2<f32>(extent);
    let center = vec2<i32>(projected_texel);
    var visibility = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(center + vec2<i32>(x, y), vec2<i32>(0), extent - 1);
            let occluder = textureLoad(shadow_map, texel + vec2<i32>(tile_x, 0), 0);
            let delta = vec2<f32>(texel) + 0.5 - projected_texel;
            visibility += select(0.0, 1.0, ndc.z + bias + dot(gradient, delta) >= occluder);
        }
    }
    return visibility / 9.0;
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

fn sample_environment(direction: vec3<f32>, mip: f32) -> vec3<f32> {
    let pi = 3.14159265;
    // At either pole the direction has no longitude.
    var longitude = 0.5;
    if abs(direction.x) + abs(direction.z) > 1e-5 {
        longitude = atan2(direction.z, direction.x) * (0.5 / pi) + 0.5;
    }
    let uv = vec2<f32>(
        longitude,
        acos(clamp(direction.y, -1.0, 1.0)) / pi,
    );
    let imported = lighting.settings.y >= 2.0;
    let layer = select(i32(lighting.settings.y), 0, imported);
    return textureSampleLevel(environment_map, environment_sampler, uv, layer, mip).rgb
        * select(8.0, 1.0, imported);
}

struct SkyVertex {
    @builtin(position) position: vec4f,
    @location(0) clip: vec2f,
};

@vertex
fn vs_sky(@builtin(vertex_index) vertex: u32) -> SkyVertex {
    let uv = vec2f(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    let clip = uv * 2.0 - 1.0;
    return SkyVertex(vec4f(clip, 0.0, 1.0), clip);
}

@fragment
fn fs_sky(input: SkyVertex) -> @location(0) vec4f {
    var direction = -lighting.eye.xyz;
    if lighting.eye.w == 0.0 {
        let world = lighting.sky_matrix * vec4f(input.clip, 1.0, 1.0);
        direction = world.xyz - lighting.eye.xyz * world.w;
    }
    return vec4f(sample_environment(unit(direction), 0.0), 1.0);
}

fn diffuse_irradiance(n: vec3f) -> vec3f {
    let c = lighting.environment_irradiance;
    return max(vec3f(0.0),
        c[0].rgb
        + n.x * (c[1].rgb + n.y * c[4].rgb + n.z * c[6].rgb)
        + n.y * (c[2].rgb + n.z * c[5].rgb)
        + n.z * c[3].rgb
        + (3.0 * n.y * n.y - 1.0) * c[7].rgb
        + (n.x * n.x - n.z * n.z) * c[8].rgb);
}

fn environment_response(nv: f32, roughness: f32, f0: vec3f) -> vec3f {
    let dims = vec2f(textureDimensions(environment_brdf));
    let uv = (vec2f(nv, roughness) * (dims - 1.0) + 0.5) / dims;
    let brdf = textureSampleLevel(environment_brdf, environment_sampler, uv, 0.0).rg;
    return min(vec3f(1.0), f0 * brdf.x + brdf.y);
}

fn smith(n_dot_direction: f32, k: f32) -> f32 {
    return n_dot_direction / (n_dot_direction * (1.0 - k) + k);
}

fn schlick(f0: vec3<f32>, cosine: f32) -> vec3<f32> {
    let x = 1.0 - cosine;
    return f0 + (1.0 - f0) * (x * x * x * x * x);
}

fn direct_light(
    view: vec3<f32>, normal: vec3<f32>, light: vec3<f32>,
    albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>,
) -> vec3<f32> {
    let halfway = unit(view + light);
    let n_dot_l = max(dot(normal, light), 0.0);
    let n_dot_v = max(dot(normal, view), 0.0);
    let n_dot_h = max(dot(normal, halfway), 0.0);
    let alpha = roughness * roughness;
    let alpha2 = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 / (3.14159265 * denominator * denominator);
    let k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    let visibility = smith(n_dot_l, k) * smith(n_dot_v, k);
    let fresnel = schlick(f0, clamp(dot(view, halfway), 0.0, 1.0));
    let specular = fresnel * (distribution * visibility / max(4.0 * n_dot_v * n_dot_l, 1e-4));
    let diffuse = (1.0 - fresnel) * (1.0 - metallic) * albedo * (1.0 / 3.14159265);
    return (diffuse + specular) * n_dot_l;
}

fn local_lighting(
    position: vec3<f32>, view: vec3<f32>, normal: vec3<f32>,
    albedo: vec3<f32>, metallic: f32, roughness: f32, f0: vec3<f32>, geometric: vec3f,
) -> vec3<f32> {
    var color = vec3<f32>(0.0);
    for (var i = 0u; i < lighting.local_light_count.x; i++) {
        let local = lighting.local_lights[i];
        let to_light = local.position_range.xyz - position;
        let distance_squared = dot(to_light, to_light);
        let range_squared = local.position_range.w * local.position_range.w;
        if distance_squared >= range_squared || dot(normal, to_light) <= 0.0 {
            continue;
        }

        let light = unit(to_light);
        let fade = 1.0 - distance_squared / range_squared;
        var attenuation = fade * fade / max(distance_squared, 0.01);
        if local.cone.y == 1.0 {
            let cosine = dot(local.direction_inner_cos.xyz, -light);
            if cosine <= local.cone.x {
                continue;
            }
            attenuation *= smoothstep(local.cone.x, local.direction_inner_cos.w, cosine);
        }
        if local.cone.z > 0.0 {
            attenuation *= local_shadow_visibility(local, position, geometric);
        }
        color += direct_light(view, normal, light, albedo, metallic, roughness, f0)
            * local.color_intensity.rgb * (local.color_intensity.w * attenuation);
    }
    return color;
}

fn fog_factor(position: vec3<f32>) -> f32 {
    let fog = lighting.fog;
    if fog.color_strength.w == 0.0 {
        return 0.0;
    }
    let depth = dot(fog.view_depth, vec4<f32>(position, 1.0));
    let ramp = (depth - fog.distance.x) / (fog.distance.y - fog.distance.x);
    return fog.color_strength.w * clamp(ramp, 0.0, 1.0);
}

// Mean exponential density over an above-base height interval measured in half-heights.
fn mean_height_density(start: f32, interval: f32) -> f32 {
    let k = 0.69314718 * interval;
    var mean = 1.0 - k * (0.5 - k / 6.0);
    if k > 0.005 {
        mean = (1.0 - exp(-k)) / k;
    }
    return exp2(-start) * mean;
}

fn height_fog_factor(position: vec3<f32>) -> f32 {
    let fog = lighting.height_fog;
    if fog.color_density.w == 0.0 {
        return 0.0;
    }
    var start_y = lighting.eye.y;
    var distance: f32;
    if lighting.eye.w == 1.0 {
        distance = max(dot(lighting.view_depth, vec4<f32>(position, 1.0)), 0.0);
        start_y = position.y - distance * lighting.view_depth.y;
    } else {
        distance = length(position - lighting.eye.xyz);
    }
    let bottom = (min(start_y, position.y) - fog.profile.x) / fog.profile.y;
    let top = (max(start_y, position.y) - fog.profile.x) / fog.profile.y;
    var mean = 1.0;
    if bottom >= 0.0 {
        mean = mean_height_density(bottom, top - bottom);
    } else if top > 0.0 {
        mean = (-bottom + top * mean_height_density(0.0, top)) / (top - bottom);
    }
    return 1.0 - exp(-fog.color_density.w * distance * mean);
}

fn fogged(color: vec3<f32>, position: vec3<f32>) -> vec3<f32> {
    var result = color;
    if lighting.fog.color_strength.w > 0.0 {
        result = mix(result, lighting.fog.color_strength.rgb, fog_factor(position));
    }
    if lighting.height_fog.color_density.w > 0.0 {
        result = mix(result, lighting.height_fog.color_density.rgb, height_fog_factor(position));
    }
    return result;
}

@fragment
fn fs_surface(vertex: LitVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(vertex.position, 1.0);
}

fn occluder(pixel: vec2<i32>, extent: vec2<i32>, position: vec3<f32>, normal: vec3<f32>, radius2: f32, bias: f32) -> f32 {
    if any(pixel < vec2<i32>(0)) || any(pixel >= extent) {
        return 0.0;
    }
    let stored = textureLoad(surface_position, pixel, 0);
    let delta = stored.xyz - position;
    let distance2 = dot(delta, delta);
    let height = dot(normal, delta) - bias;
    if stored.w == 0.0 || distance2 <= bias * bias || distance2 >= radius2 || height <= 0.0 {
        return 0.0;
    }
    let horizon = height * inverseSqrt(distance2);
    let falloff = 1.0 - distance2 / radius2;
    return horizon * falloff * falloff;
}

fn ambient_visibility(vertex: LitVertex) -> f32 {
    let extent = vec2<i32>(textureDimensions(surface_position));
    let pixel = vec2<i32>(vertex.clip.xy);
    let matrix = lighting.camera_matrix;
    let projection_scale = vec2<f32>(
        length(vec3<f32>(matrix[0].x, matrix[1].x, matrix[2].x)),
        length(vec3<f32>(matrix[0].y, matrix[1].y, matrix[2].y)),
    );
    let radius = lighting.ao.settings.x;
    let radius2 = radius * radius;
    let bias = 0.025 * radius;
    // Fragment position W differs across graphics backends.
    let clip_w = dot(vec4f(matrix[0].w, matrix[1].w, matrix[2].w, matrix[3].w), vec4f(vertex.position, 1.0));
    let screen = clamp(0.5 * vec2<f32>(extent) * projection_scale * (radius / clip_w),
        vec2<f32>(2.0), vec2<f32>(80.0));
    let normal = unit(vertex.normal);
    var occlusion = 0.0;
    // A stable screen-space rotation spreads silhouette transitions over the sample pattern.
    var pattern = u32(pixel.x) ^ (u32(pixel.y) * 0x9e3779b9u);
    pattern = (pattern ^ (pattern >> 16u)) * 0x7feb352du;
    pattern = (pattern ^ (pattern >> 15u)) * 0x846ca68bu;
    let phase = (pattern ^ (pattern >> 16u)) & 15u;
    let angle = f32(phase) * 0.09817477;
    var direction = vec2<f32>(cos(angle), sin(angle));
    for (var ring = 0u; ring < 4u; ring += 1u) {
        let distance = 0.18 + 0.18 * f32(ring);
        let tangent = vec2<f32>(-direction.y, direction.x);
        let a = vec2<i32>(round(distance * screen * direction));
        let b = vec2<i32>(round(distance * screen * tangent));
        occlusion += occluder(pixel + a, extent, vertex.position, normal, radius2, bias);
        occlusion += occluder(pixel - a, extent, vertex.position, normal, radius2, bias);
        occlusion += occluder(pixel + b, extent, vertex.position, normal, radius2, bias);
        occlusion += occluder(pixel - b, extent, vertex.position, normal, radius2, bias);
        direction = 0.92387953 * direction + 0.38268343 * tangent;
    }
    return clamp(1.0 - lighting.ao.settings.y * occlusion / 10.0, 0.0, 1.0);
}

@fragment
fn fs_lit(vertex: LitVertex) -> @location(0) vec4<f32> {
    return shade(vertex, 1.0);
}

@fragment
fn fs_lit_ao(vertex: LitVertex) -> @location(0) vec4<f32> {
    return shade(vertex, ambient_visibility(vertex));
}

fn hidden_by_opaque_surface(clip: vec4f) -> bool {
    let nearest = textureLoad(ao_surface_depth, vec2i(clip.xy), 0);
    // Leave nearly coplanar fragments to the camera depth test.
    let margin = max(nearest * 0.00000024, 0.00000002);
    return nearest > clip.z + margin;
}

@fragment
fn fs_lit_ao_depth(vertex: LitVertex) -> @location(0) vec4<f32> {
    if hidden_by_opaque_surface(vertex.clip) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    return shade(vertex, ambient_visibility(vertex));
}

fn shade(vertex: LitVertex, ambient: f32) -> vec4<f32> {
    return shade_surface(vertex, ambient, 1.0, vec3<f32>(0.0), vertex.normal);
}

// Diffuse interreflection fit from Jimenez et al., ATVI-TR-16-01, section 5.
fn diffuse_ao_multi_bounce(visibility: f32, albedo: vec3f) -> vec3f {
    let reflectance = clamp(albedo, vec3f(0.0), vec3f(1.0));
    let a = 2.0404 * reflectance - vec3f(0.3324);
    let b = vec3f(0.6417) - 4.7951 * reflectance;
    let c = 2.7552 * reflectance + vec3f(0.6903);
    let fit = ((a * visibility + b) * visibility + c) * visibility;
    return clamp(fit, vec3f(visibility), vec3f(1.0));
}

fn shade_surface_base(
    vertex: LitVertex, ambient: f32, material_occlusion: f32, emission: vec3<f32>,
    geometric: vec3f,
) -> vec4<f32> {
    if lighting.settings.z == 12.0 {
        return vec4<f32>(vec3<f32>(local_shadow_debug(vertex.position, geometric)), 1.0);
    }
    if lighting.settings.z == 11.0 {
        let normal = unit(vertex.normal);
        let n_dot_l = clamp(dot(normal, lighting.sun.xyz), 0.0, 1.0);
        let outside = vec3<f32>(0.38, 0.38, 0.40);
        if lighting.shadow_cascades.depth.w == 0.0 {
            return vec4<f32>(outside * (0.45 + 0.55 * shadow_visibility(vertex.position, normal, geometric, n_dot_l)), 1.0);
        }
        let blend = cascade_blend(vertex.position);
        let tint = mix(vec3<f32>(0.20, 0.70, 0.33), vec3<f32>(0.25, 0.50, 0.95), blend.x);
        let visibility = cascade_visibility(vertex.position, normal, n_dot_l, blend);
        return vec4<f32>(mix(tint, outside, blend.y) * (0.45 + 0.55 * visibility), 1.0);
    }
    if lighting.settings.z == 9.0 {
        return vec4<f32>(vec3<f32>(ambient), 1.0);
    }
    if lighting.settings.z == 10.0 {
        let depth = dot(lighting.view_depth, vec4<f32>(vertex.position, 1.0));
        return vec4<f32>(vec3<f32>(clamp(1.0 - depth / 24.0, 0.0, 1.0)), 1.0);
    }
    if lighting.settings.z == 6.0 {
        let distance = fog_factor(vertex.position);
        let factor = distance + (1.0 - distance) * height_fog_factor(vertex.position);
        return vec4<f32>(vec3<f32>(factor), 1.0);
    }
    let n = unit(vertex.normal);
    if lighting.settings.z == 2.0 {
        return vec4<f32>(n * 0.5 + 0.5, 1.0);
    }

    let v = unit(select(lighting.eye.xyz - vertex.position, lighting.eye.xyz, lighting.eye.w == 1.0));
    let l = lighting.sun.xyz;
    let albedo = vertex.albedo_metallic.rgb;
    let metallic = vertex.albedo_metallic.w;
    let roughness = clamp(vertex.roughness, 0.08, 1.0);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    if lighting.settings.z == 5.0 {
        let local = local_lighting(vertex.position, v, n, albedo, metallic, roughness, f0, geometric);
        return vec4<f32>(min(local, vec3<f32>(65000.0)), 1.0);
    }

    let nv = clamp(dot(n, v), 0.0, 1.0);
    let last_mip = f32(textureNumLevels(environment_map) - 1u);
    var diffuse: vec3f;
    var ibl: vec3f;
    if lighting.settings.y == 3.0 {
        let response = environment_response(nv, roughness, f0);
        let filtered_mip = max(1.0, last_mip - 4.0);
        diffuse = diffuse_irradiance(n) * albedo * (1.0 - metallic) * (1.0 - response);
        let specular = sample_environment(reflect(-v, n), roughness * filtered_mip) * response;
        ibl = diffuse + specular;
    } else {
        let fresnel = schlick(f0, max(dot(n, v), 0.0));
        diffuse = sample_environment(n, last_mip) * albedo * (1.0 - metallic) * (1.0 - fresnel);
        let specular = sample_environment(reflect(-v, n), roughness * last_mip)
            * fresnel * (1.0 - 0.38 * roughness);
        ibl = diffuse + specular;
    }
    var color = ibl * (ambient * material_occlusion);
    if lighting.ao.settings.z != 0.0 && ambient > 0.0 && ambient < 1.0 {
        let visibility = diffuse_ao_multi_bounce(ambient, albedo * (1.0 - metallic));
        color += diffuse * (visibility - vec3f(ambient)) * material_occlusion;
    }
    let n_dot_l = max(dot(n, l), 0.0);
    if lighting.sun.w > 0.0 && lighting.settings.z != 4.0 && n_dot_l > 0.0 {
        color += direct_light(v, n, l, albedo, metallic, roughness, f0)
            * shadow_visibility(vertex.position, n, geometric, n_dot_l)
            * lighting.sun.w * vec3<f32>(1.0, 0.94, 0.84);
    }
    if lighting.local_light_count.x > 0u && lighting.settings.z != 4.0 {
        color += local_lighting(vertex.position, v, n, albedo, metallic, roughness, f0, geometric);
    }
    if vertex.emission > 0.0 && lighting.settings.z != 4.0 {
        color += albedo * vertex.emission;
    }
    if lighting.settings.z != 4.0 {
        color += emission;
        if any(vertex.radiance > vec3f(0.0)) {
            color += vertex.radiance * albedo * (1.0 - metallic);
        }
    }
    if lighting.settings.z == 0.0 || lighting.settings.z == 3.0 || lighting.settings.z == 7.0 || lighting.settings.z == 8.0 {
        color = fogged(color, vertex.position);
    }
    return vec4<f32>(min(color, vec3<f32>(65000.0)), 1.0);
}

struct HdrParticleVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
};

@vertex
fn vs_hdr_particle(
    @location(0) clip: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world: vec4<f32>,
) -> HdrParticleVertex {
    return HdrParticleVertex(clip, color, uv, world.xyz);
}

@fragment
fn fs_hdr_particle(vertex: HdrParticleVertex) -> @location(0) vec4<f32> {
    let offset = vertex.uv * 2.0 - 1.0;
    let coverage = 1.0 - smoothstep(0.0, 1.0, dot(offset, offset));
    let opacity = clamp(vertex.color.a, 0.0, 1.0) * coverage;
    let color = fogged(vertex.color.rgb, vertex.world);
    return vec4<f32>(color * opacity, opacity);
}

@group(3) @binding(0) var hdr_base_map: texture_2d<f32>;
@group(3) @binding(1) var hdr_base_sampler: sampler;
@group(3) @binding(2) var hdr_metal_map: texture_2d<f32>;
@group(3) @binding(3) var hdr_metal_sampler: sampler;
@group(3) @binding(4) var hdr_normal_map: texture_2d<f32>;
@group(3) @binding(5) var hdr_normal_sampler: sampler;
@group(3) @binding(6) var hdr_occlusion_map: texture_2d<f32>;
@group(3) @binding(7) var hdr_occlusion_sampler: sampler;
@group(3) @binding(8) var hdr_emissive_map: texture_2d<f32>;
@group(3) @binding(9) var hdr_emissive_sampler: sampler;

struct HdrMaterialVertex {
    @builtin(position) /* invariant with HDR velocity */ clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal_roughness: vec4<f32>,
    @location(3) @interpolate(flat) flags_metallic: vec3<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) @interpolate(flat) emissive_occlusion: vec4<f32>,
    @location(7) @interpolate(flat) scale_cutoff: vec2<f32>,
    @location(8) metal_normal_uv: vec4<f32>,
    @location(9) occlusion_emissive_uv: vec4<f32>,
    @location(10) radiance_front: vec3f,
    @location(11) radiance_back: vec3f,
};

struct HdrShadowVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) @interpolate(flat) side_mode_cutoff: vec3<f32>,
};

struct HdrMaterialInput {
    @location(0) world: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) flags_metallic: vec4<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) emissive_occlusion: vec4<f32>,
    @location(7) normal_scale: f32,
    @location(8) alpha_cutoff: f32,
    @location(9) metal_uv: vec2<f32>,
    @location(10) normal_uv: vec2<f32>,
    @location(11) occlusion_uv: vec2<f32>,
    @location(12) emissive_uv: vec2<f32>,
};

fn hdr_material_vertex(input: HdrMaterialInput, radiance_front: vec3f, radiance_back: vec3f) -> HdrMaterialVertex {
    return HdrMaterialVertex(
        hdr_camera_clip(input.world), input.world.xyz, input.color, input.normal_roughness,
        input.flags_metallic.xyw, input.uv, input.tangent, input.emissive_occlusion,
        vec2f(input.normal_scale, input.alpha_cutoff), vec4f(input.metal_uv, input.normal_uv),
        vec4f(input.occlusion_uv, input.emissive_uv), radiance_front, radiance_back,
    );
}

@vertex
fn vs_hdr_material(input: HdrMaterialInput) -> HdrMaterialVertex {
    return hdr_material_vertex(input, vec3f(0.0), vec3f(0.0));
}

@vertex
fn vs_hdr_material_radiance(
    input: HdrMaterialInput,
    @location(13) radiance_front: vec3f,
    @location(14) radiance_back: vec3f,
) -> HdrMaterialVertex {
    return hdr_material_vertex(input, radiance_front, radiance_back);
}

@vertex
fn vs_hdr_shadow(
    @location(0) world: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) flags_metallic: vec4<f32>,
    @location(8) alpha_cutoff: f32,
) -> HdrShadowVertex {
    return HdrShadowVertex(
        lighting.light_matrix * world, uv, color.a, vec3<f32>(flags_metallic.xy, alpha_cutoff),
    );
}

@vertex
fn vs_hdr_shadow_far(
    @location(0) world: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) flags_metallic: vec4<f32>,
    @location(8) alpha_cutoff: f32,
) -> HdrShadowVertex {
    return HdrShadowVertex(
        lighting.shadow_cascades.far_matrix * world, uv, color.a,
        vec3<f32>(flags_metallic.xy, alpha_cutoff),
    );
}

fn hdr_coverage(uv: vec2<f32>, vertex_alpha: f32, side_mode_cutoff: vec3<f32>, front: bool) {
    let uv_dx = dpdx(uv);
    let uv_dy = dpdy(uv);
    if side_mode_cutoff.x == 1.0 && !front {
        discard;
    }
    if side_mode_cutoff.y == 1.0 {
        let alpha = textureSampleGrad(hdr_base_map, hdr_base_sampler, uv, uv_dx, uv_dy).a * vertex_alpha;
        if alpha < side_mode_cutoff.z {
            discard;
        }
    }
}

@fragment
fn fs_hdr_shadow(vertex: HdrShadowVertex, @builtin(front_facing) front: bool) {
    hdr_coverage(vertex.uv, vertex.alpha, vertex.side_mode_cutoff, front);
}

@fragment
fn fs_hdr_surface(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    hdr_coverage(vertex.uv, vertex.color.a, vec3<f32>(vertex.flags_metallic.xy, vertex.scale_cutoff.y), front);
    return vec4<f32>(vertex.position, 1.0);
}

fn hdr_mapped_normal(geometric: vec3<f32>, tangent: vec4<f32>, encoded: vec3<f32>, scale: f32) -> vec3<f32> {
    let orthogonal = tangent.xyz - geometric * dot(geometric, tangent.xyz);
    if abs(tangent.w) < 0.5 || scale == 0.0 || dot(orthogonal, orthogonal) < 1e-10 {
        return geometric;
    }
    let t = unit(orthogonal);
    let bitangent = cross(geometric, t) * sign(tangent.w);
    let sample = encoded * 2.0 - 1.0;
    let divisor = max(1.0, abs(scale));
    let mapped = t * (sample.x * (scale / divisor))
        + bitangent * (sample.y * (scale / divisor)) + geometric * (sample.z / divisor);
    return select(unit(mapped), geometric, dot(mapped, mapped) < 1e-10);
}

fn hdr_normal_direction(vertex: HdrMaterialVertex, front: bool) -> f32 {
    return select(1.0, -1.0, vertex.flags_metallic.x == 2.0 && !front);
}

fn hdr_shade(vertex: HdrMaterialVertex, front: bool, ambient: f32) -> vec4<f32> {
    let base = vertex.color * textureSample(hdr_base_map, hdr_base_sampler, vertex.uv);
    return hdr_shade_sample(vertex, front, ambient, base, true);
}

fn hdr_shade_discard(side: f32, masked: bool, front: bool, alpha: f32, cutoff: f32) {
    if (side == 1.0 && !front) || (masked && alpha < cutoff) {
        discard;
    }
}

fn hdr_shade_sample(vertex: HdrMaterialVertex, front: bool, ambient: f32, base: vec4f, use_cutoff: bool) -> vec4f {
    let packed = textureSample(hdr_metal_map, hdr_metal_sampler, vertex.metal_normal_uv.xy).gb;
    let encoded = textureSample(hdr_normal_map, hdr_normal_sampler, vertex.metal_normal_uv.zw).rgb;
    let occlusion = textureSample(hdr_occlusion_map, hdr_occlusion_sampler, vertex.occlusion_emissive_uv.xy).r;
    let emission = textureSample(hdr_emissive_map, hdr_emissive_sampler, vertex.occlusion_emissive_uv.zw).rgb
        * vertex.emissive_occlusion.rgb;
    let side = vertex.flags_metallic.x;
    let mode = vertex.flags_metallic.y;
    hdr_shade_discard(side, use_cutoff && mode == 1.0, front, base.a, vertex.scale_cutoff.y);
    let geometric = unit(vertex.normal_roughness.xyz);
    let direction = hdr_normal_direction(vertex, front);
    let normal = direction * hdr_mapped_normal(geometric, vertex.tangent, encoded, vertex.scale_cutoff.x);
    let albedo = vec4<f32>(base.rgb, vertex.flags_metallic.z * packed.y);
    let roughness = (vertex.normal_roughness.w - 1.0) * packed.x;
    let radiance = select(vertex.radiance_front, vertex.radiance_back, direction < 0.0);
    let surface = LitVertex(vertex.clip, vertex.position, normal, albedo, roughness, 0.0, radiance);
    let visibility = mix(1.0, occlusion, vertex.emissive_occlusion.w);
    var color: vec4f;
    if mode == 2.0 {
        color = shade_surface_base(surface, ambient, visibility, emission, geometric * direction);
    } else {
        color = shade_projected_surface(surface, ambient, visibility, emission, geometric * direction, geometric);
    }
    let alpha = select(1.0, base.a, mode == 2.0);
    return vec4<f32>(color.rgb * alpha, alpha);
}

@fragment
fn fs_hdr_material(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return hdr_shade(vertex, front, 1.0);
}

fn hdr_material_ambient(vertex: HdrMaterialVertex, front: bool) -> f32 {
    let geometric = hdr_normal_direction(vertex, front) * unit(vertex.normal_roughness.xyz);
    let surface = LitVertex(vertex.clip, vertex.position, geometric, vec4<f32>(0.0), 0.0, 0.0, vec3f(0.0));
    return ambient_visibility(surface);
}

@fragment
fn fs_hdr_material_ao(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return hdr_shade(vertex, front, hdr_material_ambient(vertex, front));
}

fn hdr_material_ambient_depth(vertex: HdrMaterialVertex, front: bool) -> f32 {
    if hidden_by_opaque_surface(vertex.clip) {
        return 1.0;
    }
    return hdr_material_ambient(vertex, front);
}

@fragment
fn fs_hdr_material_ao_depth(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return hdr_shade(vertex, front, hdr_material_ambient_depth(vertex, front));
}

fn hdr_coverage_shade(vertex: HdrMaterialVertex, front: bool, ambient: f32) -> vec4f {
    let base = vertex.color * textureSample(hdr_base_map, hdr_base_sampler, vertex.uv);
    let coverage = alpha_coverage_value(base.a, vertex.scale_cutoff.y);
    let color = hdr_shade_sample(vertex, front, ambient, base, false);
    return vec4f(color.rgb, coverage);
}

@fragment
fn fs_hdr_coverage(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return hdr_coverage_shade(vertex, front, 1.0);
}

@fragment
fn fs_hdr_coverage_ao(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return hdr_coverage_shade(vertex, front, hdr_material_ambient(vertex, front));
}
