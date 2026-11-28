fn indexed_hdr_material(
    input: VisibilityMaterialInput, center_half_size: vec4f, tint: vec4f, mask: bool,
) -> HdrMaterialVertex {
    return indexed_hdr_surface(input, center_half_size, tint, f32(mask));
}

fn indexed_hdr_surface(
    input: VisibilityMaterialInput, center_half_size: vec4f, tint: vec4f, mode: f32,
) -> HdrMaterialVertex {
    let world = center_half_size.xyz + input.position * center_half_size.w;
    return HdrMaterialVertex(
        lighting.camera_matrix * vec4f(world, 1.0), world, input.color * tint,
        input.normal_roughness, vec3f(input.surface.w, mode, input.surface.x),
        input.uv, input.tangent, input.emissive_occlusion, input.surface.yz,
        input.metal_normal_uv, input.occlusion_emissive_uv,
    );
}

fn indexed_hdr_shadow(
    input: VisibilityMaterialInput, center_half_size: vec4f, tint: vec4f, matrix: mat4x4f,
) -> HdrShadowVertex {
    let world = center_half_size.xyz + input.position * center_half_size.w;
    return HdrShadowVertex(
        matrix * vec4f(world, 1.0), input.uv, input.color.a * tint.a,
        vec3f(input.surface.w, 0.0, input.surface.z),
    );
}

@vertex
fn vs_hdr_indexed_material(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrMaterialVertex {
    return indexed_hdr_material(input, center_half_size, tint, false);
}

@vertex
fn vs_hdr_indexed_mask(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrMaterialVertex {
    return indexed_hdr_material(input, center_half_size, tint, true);
}

@vertex
fn vs_hdr_indexed_blend(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrMaterialVertex {
    return indexed_hdr_surface(input, center_half_size, tint, 2.0);
}

fn hdr_shade_solid(vertex: HdrMaterialVertex, front: bool, ambient: f32) -> vec4f {
    let normal = hdr_normal_direction(vertex, front) * unit(vertex.normal_roughness.xyz);
    let albedo = vec4f(vertex.color.rgb, vertex.flags_metallic.z);
    let surface = LitVertex(vertex.clip, vertex.position, normal, albedo, vertex.normal_roughness.w - 1.0, 0.0);
    let color = shade_surface(surface, ambient, 1.0, vertex.emissive_occlusion.rgb, normal);
    return vec4f(color.rgb, 1.0);
}

@fragment
fn fs_hdr_indexed_solid(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return hdr_shade_solid(vertex, front, 1.0);
}

@fragment
fn fs_hdr_indexed_solid_ao(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return hdr_shade_solid(vertex, front, hdr_material_ambient(vertex, front));
}

@fragment
fn fs_hdr_indexed_solid_ao_depth(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return hdr_shade_solid(vertex, front, hdr_material_ambient_depth(vertex, front));
}

@fragment
fn fs_hdr_indexed_weighted(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> IndexedOitOutput {
    return accumulate_oit(hdr_shade(vertex, front, 1.0), vertex.clip.z);
}

@fragment
fn fs_hdr_indexed_weighted_ao(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> IndexedOitOutput {
    return accumulate_oit(hdr_shade(vertex, front, hdr_material_ambient(vertex, front)), vertex.clip.z);
}

@vertex
fn vs_hdr_indexed_shadow(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(input, center_half_size, tint, lighting.light_matrix);
}

@vertex
fn vs_hdr_indexed_shadow_far(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(input, center_half_size, tint, lighting.shadow_cascades.far_matrix);
}

@fragment
fn fs_hdr_indexed_shadow_mask(vertex: HdrShadowVertex, @builtin(front_facing) front: bool) {
    hdr_coverage(vertex.uv, vertex.alpha, vec3f(vertex.side_mode_cutoff.x, 1.0, vertex.side_mode_cutoff.z), front);
}
