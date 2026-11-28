@group(0) @binding(0) var opaque_color: texture_2d<f32>;
@group(0) @binding(1) var weighted_color: texture_2d<f32>;
@group(0) @binding(2) var optical_depth: texture_2d<f32>;

@fragment
fn fs_oit_resolve(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(position.xy);
    return composite_oit(
        textureLoad(opaque_color, pixel, 0),
        textureLoad(weighted_color, pixel, 0),
        textureLoad(optical_depth, pixel, 0).r,
    );
}
