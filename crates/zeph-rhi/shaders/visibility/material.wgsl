struct VisibilityMaterialOutput {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) normal_roughness: vec4f,
    @location(2) view_metallic: vec4f,
    @location(3) uv: vec2f,
    @location(4) tangent: vec4f,
    @location(5) @interpolate(flat) emissive_occlusion: vec4f,
    @location(6) @interpolate(flat) surface: vec3f,
    @location(7) metal_normal_uv: vec4f,
    @location(8) occlusion_emissive_uv: vec4f,
}

fn indexed_material_vertex(
    input: VisibilityMaterialInput,
    world: vec3f,
    tint: vec4f,
    clip: mat4x4f,
    eye: vec4f,
) -> VisibilityMaterialOutput {
    return VisibilityMaterialOutput(
        clip * vec4f(world, 1.0),
        input.color * tint,
        input.normal_roughness,
        vec4f(eye.xyz - world * eye.w, input.surface.x),
        input.uv,
        input.tangent,
        input.emissive_occlusion,
        input.surface.yzw,
        input.metal_normal_uv,
        input.occlusion_emissive_uv,
    );
}

fn indexed_surface(vertex: VisibilityMaterialOutput, front: bool) -> vec4f {
    let facing = select(-1.0, 1.0, front || vertex.surface.z != 2.0);
    let material = DetailVertex(
        vertex.position,
        vertex.color,
        vec4f(vertex.normal_roughness.xyz * facing, vertex.normal_roughness.w),
        vertex.view_metallic,
        vertex.uv,
        vertex.tangent * facing,
        vertex.emissive_occlusion,
        vertex.surface.x,
        vertex.surface.y,
    );
    return detail_surface(material, vertex.metal_normal_uv, vertex.occlusion_emissive_uv);
}

@fragment
fn fs_indexed_material(vertex: VisibilityMaterialOutput, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let color = indexed_surface(vertex, front);
    if !front && vertex.surface.z == 1.0 {
        discard;
    }
    return vec4f(color.rgb, 1.0);
}

@fragment
fn fs_indexed_mask(vertex: VisibilityMaterialOutput, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let color = indexed_surface(vertex, front);
    if (!front && vertex.surface.z == 1.0) || color.a < vertex.surface.y {
        discard;
    }
    return vec4f(color.rgb, 1.0);
}

@fragment
fn fs_indexed_coverage(vertex: VisibilityMaterialOutput, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let result = coverage_output(indexed_surface(vertex, front), vertex.surface.y);
    if !front && vertex.surface.z == 1.0 {
        discard;
    }
    return result;
}

@fragment
fn fs_indexed_blend(vertex: VisibilityMaterialOutput, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let color = indexed_surface(vertex, front);
    if !front && vertex.surface.z == 1.0 {
        discard;
    }
    return vec4f(color.rgb * color.a, color.a);
}

@fragment
fn fs_indexed_weighted(vertex: VisibilityMaterialOutput, @builtin(front_facing) front: bool) -> IndexedOitOutput {
    let color = indexed_surface(vertex, front);
    if !front && vertex.surface.z == 1.0 {
        discard;
    }
    return accumulate_oit(vec4f(color.rgb * color.a, color.a), vertex.position.z);
}
