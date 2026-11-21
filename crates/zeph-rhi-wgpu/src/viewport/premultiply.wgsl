@group(0) @binding(0) var straight_color: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4f(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let rgba = vec4u(round(textureLoad(straight_color, vec2i(position.xy), 0) * 255.0));
    let rgb = (rgba.rgb * rgba.a + vec3u(127u)) / vec3u(255u);
    return vec4f(vec3f(rgb), f32(rgba.a)) / 255.0;
}
