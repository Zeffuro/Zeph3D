@group(0) @binding(0) var scene_color: texture_2d<f32>;
@group(0) @binding(1) var linear_clamp: sampler;

@vertex
fn vs_fxaa(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32(vertex & 1u), f32(vertex >> 1u));
    return vec4f(corner * 4.0 - 1.0, 0.0, 1.0);
}

fn perceptual_luma(color: vec3f, encoded: bool) -> f32 {
    let luma = dot(clamp(color, vec3f(0.0), vec3f(1.0)), vec3f(0.2126, 0.7152, 0.0722));
    return select(sqrt(luma), luma, encoded);
}

fn load_scene(pixel: vec2i, last: vec2i) -> vec4f {
    return textureLoad(scene_color, clamp(pixel, vec2i(0), last), 0);
}

fn filter_edge(position: vec2f, encoded: bool) -> vec4f {
    let size = textureDimensions(scene_color);
    let pixel = vec2i(position);
    let last = vec2i(size) - 1;
    let center = load_scene(pixel, last);
    let nw = load_scene(pixel + vec2i(-1, -1), last);
    let ne = load_scene(pixel + vec2i(1, -1), last);
    let sw = load_scene(pixel + vec2i(-1, 1), last);
    let se = load_scene(pixel + vec2i(1, 1), last);
    let luma = perceptual_luma(center.rgb, encoded);
    let corners = vec4f(perceptual_luma(nw.rgb, encoded), perceptual_luma(ne.rgb, encoded),
                         perceptual_luma(sw.rgb, encoded), perceptual_luma(se.rgb, encoded));
    let low = min(luma, min(min(corners.x, corners.y), min(corners.z, corners.w)));
    let high = max(luma, max(max(corners.x, corners.y), max(corners.z, corners.w)));
    if high - low < max(0.03125, high * 0.125) {
        return center;
    }

    let gradient = vec2f(corners.z + corners.w - corners.x - corners.y,
                         corners.x + corners.z - corners.y - corners.w);
    // Keep quantization noise from turning a nearly axial span across a sharp edge.
    let stable_gradient = gradient * smoothstep(vec2f(0.006), vec2f(0.012), abs(gradient));
    let reduce = max(dot(corners, vec4f(0.03125)), 0.0078125);
    let span = clamp(stable_gradient / (min(abs(stable_gradient.x), abs(stable_gradient.y)) + reduce),
                     vec2f(-8.0), vec2f(8.0)) / vec2f(size);
    let uv = position / vec2f(size);
    let narrow = 0.5 * (textureSampleLevel(scene_color, linear_clamp, uv - span / 6.0, 0.0)
                      + textureSampleLevel(scene_color, linear_clamp, uv + span / 6.0, 0.0));
    let wide = 0.5 * narrow + 0.25 * (
        textureSampleLevel(scene_color, linear_clamp, uv - span * 0.5, 0.0)
      + textureSampleLevel(scene_color, linear_clamp, uv + span * 0.5, 0.0));
    let wide_luma = perceptual_luma(wide.rgb, encoded);
    let filtered = select(wide, narrow, wide_luma < low || wide_luma > high);
    // Keep straight-alpha scene boundaries valid for viewport compositing.
    return select(center, vec4f(filtered.rgb, center.a), abs(filtered.a - center.a) < 0.001);
}

@fragment
fn fs_fxaa(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return filter_edge(position.xy, false);
}

@fragment
fn fs_fxaa_encoded(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return filter_edge(position.xy, true);
}
