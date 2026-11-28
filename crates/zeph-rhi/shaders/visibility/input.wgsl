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
