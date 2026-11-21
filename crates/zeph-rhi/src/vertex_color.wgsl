struct RasterVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) view_metallic: vec4<f32>,
};

@vertex
fn vs_main(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
) -> RasterVertex {
    return RasterVertex(clip_position, color, normal_roughness, view_metallic);
}

fn unit(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-10));
}

fn smith(n_dot_direction: f32, k: f32) -> f32 {
    return n_dot_direction / (n_dot_direction * (1.0 - k) + k);
}

fn shade(albedo: vec3<f32>, normal: vec3<f32>, view: vec3<f32>, metallic: f32, roughness: f32) -> vec3<f32> {
    let light = normalize(vec3<f32>(-0.42, 0.62, 0.67));
    let halfway = unit(view + light);
    let n_dot_l = max(dot(normal, light), 0.0);
    let n_dot_v = max(dot(normal, view), 0.0);
    let n_dot_h = max(dot(normal, halfway), 0.0);
    let v_dot_h = clamp(dot(view, halfway), 0.0, 1.0);
    let pi = 3.14159265;

    let alpha = roughness * roughness;
    let alpha2 = alpha * alpha;
    let denominator = (n_dot_h * n_dot_h) * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 / (pi * denominator * denominator);
    let k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    let visibility = smith(n_dot_l, k) * smith(n_dot_v, k);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let schlick = 1.0 - v_dot_h;
    let schlick2 = schlick * schlick;
    let fresnel = f0 + (1.0 - f0) * (schlick2 * schlick2 * schlick);

    let specular = fresnel * (distribution * visibility / max(4.0 * n_dot_v * n_dot_l, 1e-4));
    let diffuse = (1.0 - fresnel) * (1.0 - metallic) * albedo / pi;
    return 0.13 * albedo + (diffuse + specular) * (n_dot_l * 2.8);
}

@fragment
fn fs_main(vertex: RasterVertex) -> @location(0) vec4<f32> {
    let mode = vertex.normal_roughness.w;
    if abs(mode) < 0.5 {
        return vertex.color;
    }
    let normal = unit(vertex.normal_roughness.xyz);
    if mode < 0.0 {
        return vec4<f32>(normal * 0.5 + 0.5, 1.0);
    }
    let roughness = clamp(mode - 1.0, 0.045, 1.0);
    let surface = shade(vertex.color.rgb, normal, unit(vertex.view_metallic.xyz), vertex.view_metallic.w, roughness);
    return vec4<f32>(surface, vertex.color.a);
}
