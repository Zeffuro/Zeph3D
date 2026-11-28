@group(0) @binding(0) var opaque_color: texture_multisampled_2d<f32>;
@group(0) @binding(1) var weighted_color: texture_multisampled_2d<f32>;
@group(0) @binding(2) var optical_depth: texture_multisampled_2d<f32>;

@fragment
fn fs_oit_resolve(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(position.xy);
    var color = vec4f(0.0);
    for (var sample = 0; sample < 4; sample++) {
        color += composite_oit(
            textureLoad(opaque_color, pixel, sample),
            textureLoad(weighted_color, pixel, sample),
            textureLoad(optical_depth, pixel, sample).r,
        );
    }
    return color * 0.25;
}
