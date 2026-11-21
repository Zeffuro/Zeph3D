struct LightingUniforms {
    camera_matrix: mat4x4<f32>,
    light_matrix: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lighting: LightingUniforms;
@group(1) @binding(0) var shadow_map: texture_depth_2d;
@group(1) @binding(1) var environment_map: texture_2d_array<f32>;
@group(1) @binding(2) var environment_sampler: sampler;

struct LitVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_metallic: vec4<f32>,
    @location(3) roughness: f32,
};

@vertex
fn vs_shadow(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return lighting.light_matrix * vec4<f32>(position, 1.0);
}

@vertex
fn vs_lit(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) albedo_metallic: vec4<f32>,
    @location(3) roughness: f32,
) -> LitVertex {
    return LitVertex(
        lighting.camera_matrix * vec4<f32>(position, 1.0),
        position, normal, albedo_metallic, roughness,
    );
}

fn unit(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-10));
}

fn shadow_visibility(position: vec3<f32>, n_dot_l: f32) -> f32 {
    let clip = lighting.light_matrix * vec4<f32>(position, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + 0.5;
    if any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) || ndc.z <= 0.0 || ndc.z >= 1.0 {
        return 1.0;
    }

    let extent = vec2<i32>(textureDimensions(shadow_map));
    let center = vec2<i32>(uv * vec2<f32>(extent));
    let bias = 0.0007 + (1.0 - n_dot_l) * 0.0015;
    var visibility = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(center + vec2<i32>(x, y), vec2<i32>(0), extent - 1);
            let occluder = textureLoad(shadow_map, texel, 0);
            visibility += select(0.0, 1.0, ndc.z + bias >= occluder);
        }
    }
    return visibility / 9.0;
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
    return textureSampleLevel(
        environment_map, environment_sampler, uv, i32(lighting.settings.y), mip,
    ).rgb * 8.0;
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

@fragment
fn fs_lit(vertex: LitVertex) -> @location(0) vec4<f32> {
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
    let fresnel = schlick(f0, max(dot(n, v), 0.0));
    let last_mip = f32(textureNumLevels(environment_map) - 1u);
    let diffuse_ibl = sample_environment(n, last_mip) * albedo * (1.0 - metallic) * (1.0 - fresnel);
    let specular_ibl = sample_environment(reflect(-v, n), roughness * last_mip)
        * fresnel * (1.0 - 0.38 * roughness);
    var color = diffuse_ibl + specular_ibl;
    let n_dot_l = max(dot(n, l), 0.0);
    if lighting.settings.z != 4.0 && n_dot_l > 0.0 {
        color += direct_light(v, n, l, albedo, metallic, roughness, f0)
            * shadow_visibility(vertex.position, n_dot_l)
            * lighting.sun.w * vec3<f32>(1.0, 0.94, 0.84);
    }
    return vec4<f32>(min(color, vec3<f32>(65000.0)), 1.0);
}
