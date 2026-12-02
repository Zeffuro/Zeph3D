
@fragment
fn fs_standard_terrain(vertex: MaterialVertex) -> @location(0) vec4f {
    let color = terrain_albedo(vertex.color.rgb, vertex.uv);
    return vertex_surface(vec4f(color, 1.0), vertex.normal_roughness, vertex.view_metallic);
}
