var<immediate> indexed_shadow_face: u32;

@vertex
fn vs_hdr_indexed_local_shadow(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    let matrix = lighting.local_shadows.matrices[indexed_shadow_face];
    return indexed_hdr_shadow(input, center_half_size, tint, matrix);
}

@vertex
fn vs_hdr_indexed_local_shadow_basis(
    input: VisibilityMaterialInput,
    @location(9) center_half_size: vec4f,
    @location(10) tint: vec4f,
    basis: IndexedBasisInput,
) -> HdrShadowVertex {
    let matrix = lighting.local_shadows.matrices[indexed_shadow_face];
    return indexed_hdr_basis_shadow(input, center_half_size, tint, basis, matrix);
}
