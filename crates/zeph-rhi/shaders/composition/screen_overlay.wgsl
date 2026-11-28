struct RasterVertex {
    @builtin(position) clip: vec4f,
    @location(0) color: vec4f,
}

@vertex
fn vs_main(@location(0) clip: vec2f, @location(1) color: vec4f) -> RasterVertex {
    return RasterVertex(vec4f(clip, 0.0, 1.0), color);
}

@fragment
fn fs_main(vertex: RasterVertex) -> @location(0) vec4f {
    return vertex.color;
}
