struct IndexedMaterialView {
    clip: mat4x4f,
    planes: array<vec4f, 6>,
    eye: vec4f,
}

struct IndexedMaterialInstance {
    center_half_size: vec4f,
    color: vec4f,
}

@group(3) @binding(0) var<uniform> indexed_view: IndexedMaterialView;
@group(3) @binding(1) var<storage, read> indexed_instances: array<IndexedMaterialInstance>;
@group(3) @binding(2) var<storage, read> indexed_visible: array<u32>;

fn material_instance_vertex(
    input: VisibilityMaterialInput,
    instance: IndexedMaterialInstance,
) -> VisibilityMaterialOutput {
    let world = instance.center_half_size.xyz + input.position * instance.center_half_size.w;
    return indexed_material_vertex(input, world, instance.color, indexed_view.clip, indexed_view.eye);
}

@vertex
fn vs_indexed_material_indirect(
    input: VisibilityMaterialInput,
    @builtin(instance_index) index: u32,
) -> VisibilityMaterialOutput {
    return material_instance_vertex(input, indexed_instances[indexed_visible[index] & 0x7fffffffu]);
}

@vertex
fn vs_indexed_material_direct(
    input: VisibilityMaterialInput,
    @location(9) center_half_size: vec4f,
    @location(10) color: vec4f,
) -> VisibilityMaterialOutput {
    return material_instance_vertex(input, IndexedMaterialInstance(center_half_size, color));
}

@vertex
fn vs_indexed_material_basis(
    input: VisibilityMaterialInput,
    @location(9) center_half_size: vec4f,
    @location(10) color: vec4f,
    basis: IndexedBasisInput,
) -> VisibilityMaterialOutput {
    var position = input.position * center_half_size.w;
    var normal = input.normal_roughness.xyz;
    var tangent = input.tangent.xyz;
    if basis.x.w != 0.0 {
        let surface = indexed_basis_surface_vectors(input.position, normal, tangent, basis);
        position = surface.position;
        normal = surface.normal;
        tangent = surface.tangent;
    }
    let world = center_half_size.xyz + position;
    var output = indexed_material_vertex(input, world, color, indexed_view.clip, indexed_view.eye);
    output.normal_roughness = vec4f(normal, input.normal_roughness.w);
    output.tangent = vec4f(tangent, input.tangent.w);
    return output;
}
