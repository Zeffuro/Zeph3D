@group(1) @binding(5) var lantern_occlusion: texture_2d<u32>;

fn lantern_ray_visibility(light: u32, position: vec3f) -> f32 {
    if lighting.local_shadows.counts.w == 0u { return 1.0; }
    let clip = lighting.camera_matrix * vec4f(position, 1.0);
    if clip.w <= 0.0 { return 1.0; }
    let ndc = clip.xyz / clip.w;
    let uv = ndc.xy * vec2f(0.5, -0.5) + 0.5;
    if any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) { return 1.0; }
    let pixel = vec2i(uv * vec2f(textureDimensions(lantern_occlusion, 0)));
    let sample = textureLoad(lantern_occlusion, pixel, 0).x;
    let z = bitcast<f32>(sample & 0xffffff00u);
    let matched = z > 0.0 && abs(z - ndc.z) <= max(0.0000001, z * 0.0005);
    return f32(!matched || (sample & (1u << light)) == 0u);
}
