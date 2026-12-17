@fragment
fn fs_hdr_indexed_opaque_ao(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return hdr_shade_ao(vertex, front, false);
}

struct IndexedHdrInstance {
    center_half_size: vec4f,
    tint: vec4f,
}

@group(0) @binding(1) var<storage, read> indexed_hdr_instances: array<IndexedHdrInstance>;
@group(0) @binding(2) var<storage, read> indexed_hdr_visible: array<u32>;
@group(0) @binding(3) var<uniform> indexed_hdr_face: vec4u;

struct IndexedNormalBasis {
    @location(14) u: vec4f,
    @location(15) v: vec4f,
}

fn indexed_hdr_prepared(
    input: VisibilityMaterialInput, center: vec4f, tint: vec4f, basis: IndexedBasisInput,
    normals: IndexedNormalBasis, mode: f32,
) -> HdrMaterialVertex {
    if basis.x.w == 0.0 {
        return indexed_hdr_surface(input, center, tint, mode);
    }
    let w = vec3f(normals.u.w, normals.v.w, basis.z.w);
    let normal_basis = mat3x3f(normals.u.xyz, normals.v.xyz, w);
    let tangent_basis = mat3x3f(basis.x.xyz / basis.y.w, basis.y.xyz / basis.y.w, basis.z.xyz / basis.y.w);
    var surface = input;
    surface.position = indexed_basis_offset(input.position, basis);
    surface.normal_roughness = vec4f(indexed_basis_unit(normal_basis * input.normal_roughness.xyz), input.normal_roughness.w);
    surface.tangent = vec4f(indexed_basis_unit(tangent_basis * input.tangent.xyz), input.tangent.w);
    return indexed_hdr_surface(surface, vec4f(center.xyz, 1.0), tint, mode);
}

@vertex
fn vs_hdr_indexed_prepared(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f,
    basis: IndexedBasisInput, normals: IndexedNormalBasis,
) -> HdrMaterialVertex {
    return indexed_hdr_prepared(input, center, tint, basis, normals, 0.0);
}

@vertex
fn vs_hdr_indexed_prepared_mask(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f,
    basis: IndexedBasisInput, normals: IndexedNormalBasis,
) -> HdrMaterialVertex {
    return indexed_hdr_prepared(input, center, tint, basis, normals, 1.0);
}

@vertex
fn vs_hdr_slot(input: VisibilityMaterialInput, @location(9) slot: u32) -> HdrMaterialVertex {
    let instance = indexed_hdr_instances[slot];
    return indexed_hdr_material(input, instance.center_half_size, instance.tint, false);
}

@vertex
fn vs_hdr_slot_mask(input: VisibilityMaterialInput, @location(9) slot: u32) -> HdrMaterialVertex {
    let instance = indexed_hdr_instances[slot];
    return indexed_hdr_material(input, instance.center_half_size, instance.tint, true);
}

@vertex
fn vs_hdr_slot_radiance(
    input: VisibilityMaterialInput, @location(9) slot: u32, @builtin(vertex_index) vertex: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_slot_radiance(input, slot, vertex, false);
}

@vertex
fn vs_hdr_slot_radiance_mask(
    input: VisibilityMaterialInput, @location(9) slot: u32, @builtin(vertex_index) vertex: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_slot_radiance(input, slot, vertex, true);
}

@vertex
fn vs_hdr_indexed_indirect(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
) -> HdrMaterialVertex {
    let instance = indexed_hdr_instances[indexed_hdr_visible[index] & 0x7fffffffu];
    return indexed_hdr_material(input, instance.center_half_size, instance.tint, false);
}

@vertex
fn vs_hdr_indexed_indirect_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
) -> HdrMaterialVertex {
    let instance = indexed_hdr_instances[indexed_hdr_visible[index] & 0x7fffffffu];
    return indexed_hdr_material(input, instance.center_half_size, instance.tint, true);
}

fn indexed_hdr_indirect_radiance(
    input: VisibilityMaterialInput, instance_index: u32, vertex_index: u32, masked: bool,
) -> HdrMaterialVertex {
    return indexed_hdr_slot_radiance(input, indexed_hdr_visible[instance_index] & 0x7fffffffu, vertex_index, masked);
}

fn indexed_hdr_slot_radiance(
    input: VisibilityMaterialInput, slot: u32, vertex_index: u32, masked: bool,
) -> HdrMaterialVertex {
    let instance = indexed_hdr_instances[slot];
    let vertex = indexed_hdr_material(input, instance.center_half_size, instance.tint, masked);
    return indexed_hdr_radiance(vertex, instance.center_half_size, vertex_index);
}

@vertex
fn vs_hdr_indexed_indirect_radiance(
    input: VisibilityMaterialInput, @builtin(instance_index) instance: u32, @builtin(vertex_index) vertex: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_indirect_radiance(input, instance, vertex, false);
}

@vertex
fn vs_hdr_indexed_indirect_radiance_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) instance: u32, @builtin(vertex_index) vertex: u32,
) -> HdrMaterialVertex {
    return indexed_hdr_indirect_radiance(input, instance, vertex, true);
}

@vertex
fn vs_hdr_indexed_local_shadow(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(input, center_half_size, tint, lighting.local_shadows.matrices[indexed_hdr_face.x]);
}

@vertex
fn vs_hdr_indexed_local_shadow_basis(
    input: VisibilityMaterialInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrShadowVertex {
    return indexed_hdr_basis_shadow(input, center, tint, basis, lighting.local_shadows.matrices[indexed_hdr_face.x]);
}

struct CompactShadowInput {
    @location(0) position_alpha: vec4f,
    @location(1) uv_cutoff_side: vec4f,
}

fn shadow_material(input: CompactShadowInput) -> VisibilityMaterialInput {
    var v: VisibilityMaterialInput;
    v.position = input.position_alpha.xyz;
    v.color.a = input.position_alpha.w;
    v.uv = input.uv_cutoff_side.xy;
    v.surface = vec4f(0.0, 0.0, input.uv_cutoff_side.zw);
    return v;
}

@vertex
fn vs_compact_depth(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f,
) -> HdrMaterialVertex {
    return indexed_hdr_surface(shadow_material(input), center, tint, 0.0);
}

@vertex
fn vs_compact_depth_basis(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrMaterialVertex {
    var surface = shadow_material(input);
    if basis.x.w == 0.0 {
        return indexed_hdr_surface(surface, center, tint, 0.0);
    }
    surface.position = indexed_basis_offset(surface.position, basis);
    return indexed_hdr_surface(surface, vec4f(center.xyz, 1.0), tint, 0.0);
}

@vertex
fn vs_compact_shadow(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(shadow_material(input), center, tint, lighting.light_matrix);
}

@vertex
fn vs_compact_shadow_basis(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrShadowVertex {
    return indexed_hdr_basis_shadow(shadow_material(input), center, tint, basis, lighting.light_matrix);
}

@vertex
fn vs_compact_shadow_far(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(shadow_material(input), center, tint, lighting.shadow_cascades.far_matrix);
}

@vertex
fn vs_compact_shadow_far_basis(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrShadowVertex {
    return indexed_hdr_basis_shadow(shadow_material(input), center, tint, basis, lighting.shadow_cascades.far_matrix);
}

@vertex
fn vs_compact_local_shadow(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(shadow_material(input), center, tint, lighting.local_shadows.matrices[indexed_hdr_face.x]);
}

@vertex
fn vs_compact_local_shadow_basis(
    input: CompactShadowInput, @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> HdrShadowVertex {
    return indexed_hdr_basis_shadow(shadow_material(input), center, tint, basis, lighting.local_shadows.matrices[indexed_hdr_face.x]);
}
