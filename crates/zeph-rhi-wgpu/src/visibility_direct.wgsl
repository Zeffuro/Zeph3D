@vertex
fn vertex(
    @location(0) vertex_data: vec4f,
    @location(1) center_half_size: vec4f,
    @location(2) color: vec4f,
) -> WorldVertex {
    return world_vertex(vertex_data, Instance(center_half_size, color));
}
