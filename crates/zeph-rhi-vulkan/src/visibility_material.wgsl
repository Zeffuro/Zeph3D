struct IndexedMaterialView {
    clip: mat4x4f,
    eye: vec4f,
}

var<immediate> indexed_view: IndexedMaterialView;

@vertex
fn vs_indexed_material(
    input: VisibilityMaterialInput,
    @location(9) center_half_size: vec4f,
    @location(10) tint: vec4f,
) -> VisibilityMaterialOutput {
    let world = center_half_size.xyz + input.position * center_half_size.w;
    return indexed_material_vertex(input, world, tint, indexed_view.clip, indexed_view.eye);
}
