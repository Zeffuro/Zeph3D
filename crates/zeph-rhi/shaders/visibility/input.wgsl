struct VisibilityMaterialInput {
    @location(0) position: vec3f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) tangent: vec4f,
    @location(5) emissive_occlusion: vec4f,
    @location(6) surface: vec4f,
    @location(7) metal_normal_uv: vec4f,
    @location(8) occlusion_emissive_uv: vec4f,
}

struct IndexedBasisInput {
    @location(11) x: vec4f,
    // The CPU packs the largest absolute basis coefficient in y.w.
    @location(12) y: vec4f,
    @location(13) z: vec4f,
}

fn indexed_basis_unit(value: vec3f) -> vec3f {
    let m = max(abs(value.x), max(abs(value.y), abs(value.z)));
    if m == 0.0 {
        return value;
    }
    return normalize(value / m);
}

struct IndexedBasisSurface {
    position: vec3f,
    normal: vec3f,
    tangent: vec3f,
}

fn indexed_basis_surface_vectors(
    position: vec3f,
    normal: vec3f,
    tangent: vec3f,
    basis: IndexedBasisInput,
) -> IndexedBasisSurface {
    let x = basis.x.xyz;
    let y = basis.y.xyz;
    let z = basis.z.xyz;
    let divisor = basis.y.w;
    let a = x / divisor;
    let b = y / divisor;
    let c = z / divisor;
    let normal_basis = mat3x3f(cross(b, c), cross(c, a), cross(a, b));
    return IndexedBasisSurface(
        mat3x3f(x, y, z) * position,
        indexed_basis_unit(normal_basis * normal),
        indexed_basis_unit(mat3x3f(a, b, c) * tangent),
    );
}

fn indexed_basis_surface(input: VisibilityMaterialInput, basis: IndexedBasisInput) -> VisibilityMaterialInput {
    let surface = indexed_basis_surface_vectors(input.position, input.normal_roughness.xyz, input.tangent.xyz, basis);
    var output = input;
    output.position = surface.position;
    output.normal_roughness = vec4f(surface.normal, input.normal_roughness.w);
    output.tangent = vec4f(surface.tangent, input.tangent.w);
    return output;
}

fn indexed_basis_offset(position: vec3f, basis: IndexedBasisInput) -> vec3f {
    return mat3x3f(basis.x.xyz, basis.y.xyz, basis.z.xyz) * position;
}
