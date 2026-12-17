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
        input.metal_normal_uv, input.occlusion_emissive_uv, vec3f(0.0), vec3f(0.0),
    );
}

@group(0) @binding(4) var<storage, read> indexed_radiance_vertices: array<vec4u>;

fn indexed_radiance_mix(hash: u32, word: u32) -> u32 {
    return (hash ^ word) * 0x85ebca6bu;
}

fn indexed_hdr_radiance(surface: HdrMaterialVertex, center: vec4f, index: u32) -> HdrMaterialVertex {
    let key = select(bitcast<vec4u>(center), vec4u(0), center == vec4f(0.0));
    return indexed_hdr_radiance_key(surface, key, index);
}

fn indexed_hdr_radiance_key(surface: HdrMaterialVertex, key: vec4u, index: u32) -> HdrMaterialVertex {
    var hash = indexed_radiance_mix(0x9e3779b9u, key.x);
    hash = indexed_radiance_mix(hash, key.y);
    hash = indexed_radiance_mix(hash, key.z);
    hash = indexed_radiance_mix(hash, key.w);
    hash = indexed_radiance_mix(hash, index);
    let header = indexed_radiance_vertices[arrayLength(&indexed_radiance_vertices) - 1u];
    var slot = (hash ^ (hash >> 16u)) & header.y;
    for (var probe = 0u; probe < header.z; probe++) {
        let row = header.x + 2u * slot;
        let values = indexed_radiance_vertices[row + 1u];
        if values.x == 0xffffffffu {
            break;
        }
        if values.x == index && all(indexed_radiance_vertices[row] == key) {
            let front = bitcast<vec4f>(indexed_radiance_vertices[values.y]).rgb;
            let back = bitcast<vec4f>(indexed_radiance_vertices[values.y + 1u]).rgb;
            return HdrMaterialVertex(
                surface.clip, surface.position, surface.color, surface.normal_roughness,
                surface.flags_metallic, surface.uv, surface.tangent, surface.emissive_occlusion,
                surface.scale_cutoff, surface.metal_normal_uv, surface.occlusion_emissive_uv,
                front, back,
            );
        }
        slot = (slot + 1u) & header.y;
    }
    return surface;
}

fn indexed_hdr_basis_surface(
    input: VisibilityMaterialInput, center: vec4f, tint: vec4f, basis: IndexedBasisInput, mode: f32,
) -> HdrMaterialVertex {
    if basis.x.w == 0.0 {
        return indexed_hdr_surface(input, center, tint, mode);
    }
    return indexed_hdr_surface(
        indexed_basis_surface(input, basis), vec4f(center.xyz, 1.0), tint, mode,
    );
}

fn indexed_hdr_basis_radiance(
    input: VisibilityMaterialInput, center: vec4f, tint: vec4f, basis: IndexedBasisInput,
    index: u32, mode: f32,
) -> HdrMaterialVertex {
    let surface = indexed_hdr_basis_surface(input, center, tint, basis, mode);
    if basis.x.w == 0.0 {
        return indexed_hdr_radiance(surface, center, index);
    }
    let key = vec4u(0x7f800000u, u32(basis.x.w) - 1u, 0u, 0u);
    return indexed_hdr_radiance_key(surface, key, index);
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

fn indexed_hdr_basis_shadow(
    input: VisibilityMaterialInput, center: vec4f, tint: vec4f, basis: IndexedBasisInput, matrix: mat4x4f,
) -> HdrShadowVertex {
    if basis.x.w == 0.0 {
        return indexed_hdr_shadow(input, center, tint, matrix);
    }
    var surface = input;
    surface.position = indexed_basis_offset(input.position, basis);
    return indexed_hdr_shadow(surface, vec4f(center.xyz, 1.0), tint, matrix);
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
fn vs_hdr_indexed_radiance(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f,
    @builtin(vertex_index) index: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_radiance(indexed_hdr_material(input, center, tint, false), center, index);
}

@vertex
fn vs_hdr_indexed_radiance_mask(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f,
    @builtin(vertex_index) index: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_radiance(indexed_hdr_material(input, center, tint, true), center, index);
}

@vertex
fn vs_hdr_indexed_blend(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrMaterialVertex {
    return indexed_hdr_surface(input, center_half_size, tint, 2.0);
}

@vertex
fn vs_hdr_indexed_material_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrMaterialVertex {
    return indexed_hdr_basis_surface(input, center, tint, basis, 0.0);
}

@vertex
fn vs_hdr_indexed_mask_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrMaterialVertex {
    return indexed_hdr_basis_surface(input, center, tint, basis, 1.0);
}

@vertex
fn vs_hdr_indexed_radiance_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f,
    basis: IndexedBasisInput, @builtin(vertex_index) index: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_basis_radiance(input, center, tint, basis, index, 0.0);
}

@vertex
fn vs_hdr_indexed_radiance_mask_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f,
    basis: IndexedBasisInput, @builtin(vertex_index) index: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_basis_radiance(input, center, tint, basis, index, 1.0);
}

@vertex
fn vs_hdr_indexed_blend_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrMaterialVertex {
    return indexed_hdr_basis_surface(input, center, tint, basis, 2.0);
}

@fragment
fn fs_hdr_opaque_depth(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    if vertex.flags_metallic.x == 1.0 && !front {
        discard;
    }
    return vec4f(0.0);
}

fn hdr_shade_solid(vertex: HdrMaterialVertex, front: bool, ambient: f32) -> vec4f {
    let geometric = unit(vertex.normal_roughness.xyz);
    let normal = hdr_normal_direction(vertex, front) * geometric;
    let albedo = vec4f(vertex.color.rgb, vertex.flags_metallic.z);
    let radiance = select(vertex.radiance_front, vertex.radiance_back, hdr_normal_direction(vertex, front) < 0.0);
    let surface = LitVertex(vertex.clip, vertex.position, normal, albedo, vertex.normal_roughness.w - 1.0, 0.0, radiance);
    let color = shade_projected_surface(surface, ambient, 1.0, vertex.emissive_occlusion.rgb, normal, geometric);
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

@vertex
fn vs_hdr_indexed_shadow_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrShadowVertex {
    return indexed_hdr_basis_shadow(input, center, tint, basis, lighting.light_matrix);
}

@vertex
fn vs_hdr_indexed_shadow_far_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrShadowVertex {
    return indexed_hdr_basis_shadow(input, center, tint, basis, lighting.shadow_cascades.far_matrix);
}

@fragment
fn fs_hdr_indexed_shadow_mask(vertex: HdrShadowVertex, @builtin(front_facing) front: bool) {
    hdr_coverage(vertex.uv, vertex.alpha, vec3f(vertex.side_mode_cutoff.x, 1.0, vertex.side_mode_cutoff.z), front);
}
