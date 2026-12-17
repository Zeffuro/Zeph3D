fn shade_surface(
    vertex: LitVertex, ambient: f32, occlusion: f32, emission: vec3f, geometric: vec3f,
) -> vec4f {
    return shade_surface_base(vertex, ambient, occlusion, emission, geometric);
}

fn shade_projected_surface(
    vertex: LitVertex, ambient: f32, occlusion: f32, emission: vec3f,
    geometric: vec3f, projector_face: vec3f,
) -> vec4f {
    return shade_projected_surface_grad(vertex, ambient, occlusion, emission, geometric,
        projector_face, dpdx(vertex.position), dpdy(vertex.position), true);
}

fn shade_projected_surface_grad(
    vertex: LitVertex, ambient: f32, occlusion: f32, emission: vec3f,
    geometric: vec3f, projector_face: vec3f,
    world_dx: vec3f, world_dy: vec3f, receive_decals: bool,
) -> vec4f {
    return shade_surface_base(vertex, ambient, occlusion, emission, geometric);
}
