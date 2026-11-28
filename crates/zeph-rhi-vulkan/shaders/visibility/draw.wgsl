var<immediate> clip_from_world: mat4x4<f32>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_main(
    @location(0) position_shade: vec4<f32>,
    @location(1) center_half_size: vec4<f32>,
    @location(2) color: vec4<f32>,
) -> Vertex {
    let world = center_half_size.xyz + position_shade.xyz * center_half_size.w;
    return Vertex(
        clip_from_world * vec4<f32>(world, 1.0),
        vec4<f32>(color.rgb * position_shade.w, color.a),
    );
}

@fragment
fn fs_main(vertex: Vertex) -> @location(0) vec4<f32> {
    return vertex.color;
}
