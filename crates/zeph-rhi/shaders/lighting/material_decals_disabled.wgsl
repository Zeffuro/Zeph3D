fn shade_surface(
    vertex: LitVertex, ambient: f32, occlusion: f32, emission: vec3f, geometric: vec3f,
) -> vec4f {
    return shade_surface_base(vertex, ambient, occlusion, emission, geometric);
}

fn shade_projected_surface(
    vertex: LitVertex, ambient: f32, occlusion: f32, emission: vec3f,
    geometric: vec3f, projector_face: vec3f,
) -> vec4f {
    return shade_surface_base(vertex, ambient, occlusion, emission, geometric);
}
