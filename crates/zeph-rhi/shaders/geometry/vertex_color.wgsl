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

fn shade(albedo: vec3<f32>, normal: vec3<f32>, view: vec3<f32>, metallic: f32, roughness: f32, ambient: f32) -> vec3<f32> {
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
    return ambient * albedo + (diffuse + specular) * (n_dot_l * 2.8);
}

fn vertex_surface(color: vec4f, normal_roughness: vec4f, view_metallic: vec4f) -> vec4f {
    let mode = normal_roughness.w;
    if abs(mode) < 0.5 {
        return color;
    }
    let normal = unit(normal_roughness.xyz);
    if mode < 0.0 {
        return vec4<f32>(normal * 0.5 + 0.5, 1.0);
    }
    let roughness = clamp(mode - 1.0, 0.045, 1.0);
    let surface = shade(color.rgb, normal, unit(view_metallic.xyz), view_metallic.w, roughness, 0.13);
    return vec4<f32>(surface, color.a);
}

@fragment
fn fs_main(vertex: RasterVertex) -> @location(0) vec4<f32> {
    return vertex_surface(vertex.color, vertex.normal_roughness, vertex.view_metallic);
}

@group(0) @binding(0) var base_color_map: texture_2d<f32>;
@group(0) @binding(1) var base_color_sampler: sampler;
@group(1) @binding(0) var metallic_roughness_map: texture_2d<f32>;
@group(1) @binding(1) var metallic_roughness_sampler: sampler;

struct MaterialVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) view_metallic: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

@vertex
fn vs_material(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
) -> MaterialVertex {
    return MaterialVertex(clip_position, color, normal_roughness, view_metallic, uv);
}

fn material_surface(vertex: MaterialVertex, metal_uv: vec2<f32>) -> vec4<f32> {
    let base = vertex.color * textureSample(base_color_map, base_color_sampler, vertex.uv);
    let packed = textureSample(metallic_roughness_map, metallic_roughness_sampler, metal_uv).gb;
    let roughness = clamp((vertex.normal_roughness.w - 1.0) * packed.x, 0.045, 1.0);
    let metallic = vertex.view_metallic.w * packed.y;
    let color = shade(base.rgb, unit(vertex.normal_roughness.xyz), unit(vertex.view_metallic.xyz), metallic, roughness, 0.13);
    return vec4<f32>(color, base.a);
}

@fragment
fn fs_material(vertex: MaterialVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(material_surface(vertex, vertex.uv).rgb, 1.0);
}

@fragment
fn fs_blend(vertex: MaterialVertex) -> @location(0) vec4<f32> {
    let surface = material_surface(vertex, vertex.uv);
    return vec4<f32>(surface.rgb * surface.a, surface.a);
}

struct MaskVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) view_metallic: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) alpha_cutoff: f32,
};

@vertex
fn vs_mask(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
    @location(8) alpha_cutoff: f32,
) -> MaskVertex {
    return MaskVertex(clip_position, color, normal_roughness, view_metallic, uv, alpha_cutoff);
}

@fragment
fn fs_mask(vertex: MaskVertex) -> @location(0) vec4<f32> {
    let surface = material_surface(MaterialVertex(vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv), vertex.uv);
    if surface.a < vertex.alpha_cutoff {
        discard;
    }
    return vec4<f32>(surface.rgb, 1.0);
}

@fragment
fn fs_coverage(vertex: MaskVertex) -> @location(0) vec4f {
    let surface = material_surface(MaterialVertex(vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv), vertex.uv);
    return coverage_output(surface, vertex.alpha_cutoff);
}

@group(2) @binding(0) var normal_map: texture_2d<f32>;
@group(2) @binding(1) var normal_sampler: sampler;
@group(2) @binding(2) var occlusion_map: texture_2d<f32>;
@group(2) @binding(3) var emissive_map: texture_2d<f32>;
@group(2) @binding(4) var occlusion_sampler: sampler;
@group(2) @binding(5) var emissive_sampler: sampler;

struct DetailVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) view_metallic: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) tangent: vec4<f32>,
    @location(5) @interpolate(flat) emissive_occlusion: vec4<f32>,
    @location(6) @interpolate(flat) normal_scale: f32,
    @location(7) @interpolate(flat) alpha_cutoff: f32,
};

@vertex
fn vs_detail(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) emissive_occlusion: vec4<f32>,
    @location(7) normal_scale: f32,
    @location(8) alpha_cutoff: f32,
) -> DetailVertex {
    return DetailVertex(clip_position, color, normal_roughness, view_metallic, uv, tangent, emissive_occlusion, normal_scale, alpha_cutoff);
}

fn mapped_normal(geometric: vec3<f32>, tangent: vec4<f32>, encoded: vec3<f32>, scale: f32) -> vec3<f32> {
    if abs(tangent.w) < 0.5 || scale == 0.0 {
        return geometric;
    }
    let orthogonal = tangent.xyz - geometric * dot(geometric, tangent.xyz);
    if dot(orthogonal, orthogonal) < 1e-10 {
        return geometric;
    }
    let t = unit(orthogonal);
    let bitangent = cross(geometric, t) * sign(tangent.w);
    let sample = encoded * 2.0 - 1.0;
    let divisor = max(1.0, abs(scale));
    let mapped = t * (sample.x * (scale / divisor))
        + bitangent * (sample.y * (scale / divisor)) + geometric * (sample.z / divisor);
    if dot(mapped, mapped) < 1e-10 {
        return geometric;
    }
    return unit(mapped);
}

fn detail_surface(vertex: DetailVertex, metal_normal_uv: vec4<f32>, occlusion_emissive_uv: vec4<f32>) -> vec4<f32> {
    let base = vertex.color * textureSample(base_color_map, base_color_sampler, vertex.uv);
    let packed = textureSample(metallic_roughness_map, metallic_roughness_sampler, metal_normal_uv.xy).gb;
    let encoded = textureSample(normal_map, normal_sampler, metal_normal_uv.zw).rgb;
    let occlusion = textureSample(occlusion_map, occlusion_sampler, occlusion_emissive_uv.xy).r;
    let emission = textureSample(emissive_map, emissive_sampler, occlusion_emissive_uv.zw).rgb * vertex.emissive_occlusion.rgb;
    let ambient = 0.13 * mix(1.0, occlusion, vertex.emissive_occlusion.w);
    let normal = mapped_normal(unit(vertex.normal_roughness.xyz), vertex.tangent, encoded, vertex.normal_scale);
    let roughness = clamp((vertex.normal_roughness.w - 1.0) * packed.x, 0.045, 1.0);
    let metallic = vertex.view_metallic.w * packed.y;
    let color = shade(base.rgb, normal, unit(vertex.view_metallic.xyz), metallic, roughness, ambient);
    return vec4<f32>(color + emission, base.a);
}

@fragment
fn fs_detail(vertex: DetailVertex) -> @location(0) vec4<f32> {
    let uvs = vec4<f32>(vertex.uv, vertex.uv);
    return vec4<f32>(detail_surface(vertex, uvs, uvs).rgb, 1.0);
}

@fragment
fn fs_mask_detail(vertex: DetailVertex) -> @location(0) vec4<f32> {
    let uvs = vec4<f32>(vertex.uv, vertex.uv);
    let surface = detail_surface(vertex, uvs, uvs);
    if surface.a < vertex.alpha_cutoff {
        discard;
    }
    return vec4<f32>(surface.rgb, 1.0);
}

@fragment
fn fs_coverage_detail(vertex: DetailVertex) -> @location(0) vec4f {
    let uvs = vec4f(vertex.uv, vertex.uv);
    return coverage_output(detail_surface(vertex, uvs, uvs), vertex.alpha_cutoff);
}

@fragment
fn fs_blend_detail(vertex: DetailVertex) -> @location(0) vec4<f32> {
    let uvs = vec4<f32>(vertex.uv, vertex.uv);
    let surface = detail_surface(vertex, uvs, uvs);
    return vec4<f32>(surface.rgb * surface.a, surface.a);
}

struct UvMaterialVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) view_metallic: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) metal_uv: vec2<f32>,
    @location(5) @interpolate(flat) alpha_cutoff: f32,
};

@vertex
fn vs_uv_material(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
    @location(9) metal_uv: vec2<f32>,
) -> UvMaterialVertex {
    return UvMaterialVertex(clip_position, color, normal_roughness, view_metallic, uv, metal_uv, 0.0);
}

@vertex
fn vs_uv_mask(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
    @location(8) alpha_cutoff: f32,
    @location(9) metal_uv: vec2<f32>,
) -> UvMaterialVertex {
    return UvMaterialVertex(clip_position, color, normal_roughness, view_metallic, uv, metal_uv, alpha_cutoff);
}

fn uv_material_surface(vertex: UvMaterialVertex) -> vec4<f32> {
    let material = MaterialVertex(vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv);
    return material_surface(material, vertex.metal_uv);
}

@fragment
fn fs_uv_material(vertex: UvMaterialVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(uv_material_surface(vertex).rgb, 1.0);
}

@fragment
fn fs_uv_mask(vertex: UvMaterialVertex) -> @location(0) vec4<f32> {
    let surface = uv_material_surface(vertex);
    if surface.a < vertex.alpha_cutoff {
        discard;
    }
    return vec4<f32>(surface.rgb, 1.0);
}

@fragment
fn fs_uv_coverage(vertex: UvMaterialVertex) -> @location(0) vec4f {
    return coverage_output(uv_material_surface(vertex), vertex.alpha_cutoff);
}

@fragment
fn fs_uv_blend(vertex: UvMaterialVertex) -> @location(0) vec4<f32> {
    let surface = uv_material_surface(vertex);
    return vec4<f32>(surface.rgb * surface.a, surface.a);
}

struct UvDetailVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal_roughness: vec4<f32>,
    @location(2) view_metallic: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) tangent: vec4<f32>,
    @location(5) @interpolate(flat) emissive_occlusion: vec4<f32>,
    @location(6) @interpolate(flat) normal_scale: f32,
    @location(7) @interpolate(flat) alpha_cutoff: f32,
    @location(8) metal_normal_uv: vec4<f32>,
    @location(9) occlusion_emissive_uv: vec4<f32>,
};

@vertex
fn vs_uv_detail(
    @location(0) clip_position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal_roughness: vec4<f32>,
    @location(4) view_metallic: vec4<f32>,
    @location(5) tangent: vec4<f32>,
    @location(6) emissive_occlusion: vec4<f32>,
    @location(7) normal_scale: f32,
    @location(8) alpha_cutoff: f32,
    @location(9) metal_uv: vec2<f32>,
    @location(10) normal_uv: vec2<f32>,
    @location(11) occlusion_uv: vec2<f32>,
    @location(12) emissive_uv: vec2<f32>,
) -> UvDetailVertex {
    return UvDetailVertex(clip_position, color, normal_roughness, view_metallic, uv, tangent, emissive_occlusion, normal_scale, alpha_cutoff, vec4<f32>(metal_uv, normal_uv), vec4<f32>(occlusion_uv, emissive_uv));
}

fn uv_detail_surface(vertex: UvDetailVertex) -> vec4<f32> {
    let material = DetailVertex(vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv, vertex.tangent, vertex.emissive_occlusion, vertex.normal_scale, vertex.alpha_cutoff);
    return detail_surface(material, vertex.metal_normal_uv, vertex.occlusion_emissive_uv);
}

@fragment
fn fs_uv_detail(vertex: UvDetailVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(uv_detail_surface(vertex).rgb, 1.0);
}

@fragment
fn fs_uv_mask_detail(vertex: UvDetailVertex) -> @location(0) vec4<f32> {
    let surface = uv_detail_surface(vertex);
    if surface.a < vertex.alpha_cutoff {
        discard;
    }
    return vec4<f32>(surface.rgb, 1.0);
}

@fragment
fn fs_uv_coverage_detail(vertex: UvDetailVertex) -> @location(0) vec4f {
    return coverage_output(uv_detail_surface(vertex), vertex.alpha_cutoff);
}

@fragment
fn fs_uv_blend_detail(vertex: UvDetailVertex) -> @location(0) vec4<f32> {
    let surface = uv_detail_surface(vertex);
    return vec4<f32>(surface.rgb * surface.a, surface.a);
}
