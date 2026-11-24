struct IndexedHdrInstance {
    center_half_size: vec4f,
    tint: vec4f,
}

@group(0) @binding(1) var<storage, read> indexed_hdr_instances: array<IndexedHdrInstance>;
@group(0) @binding(2) var<storage, read> indexed_hdr_visible: array<u32>;
@group(0) @binding(3) var<uniform> indexed_hdr_face: vec4u;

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

@vertex
fn vs_hdr_indexed_local_shadow(
    input: VisibilityMaterialInput, @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> HdrShadowVertex {
    return indexed_hdr_shadow(input, center_half_size, tint, lighting.local_shadows.matrices[indexed_hdr_face.x]);
}
