@group(0) @binding(0) var motion_vectors: texture_2d<f32>;
@group(0) @binding(3) var motion_coverage: texture_depth_2d;

@vertex
fn vs_display(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4f(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn motion_color(displacement: vec2f, validity: f32) -> vec4f {
    if validity == 0.0 {
        return vec4f(0.07, 0.08, 0.10, 1.0);
    }
    if validity < 0.0 {
        return vec4f(0.90, 0.14, 0.60, 1.0);
    }
    return vec4f(clamp(vec2f(0.5) + displacement * 12.0, vec2f(0.0), vec2f(1.0)), 0.5, 1.0);
}

@fragment
fn fs_display(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let motion = textureLoad(motion_vectors, vec2i(position.xy), 0);
    return motion_color(motion.rg, motion.a);
}

@fragment
fn fs_temporal_motion_display(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let texel = vec2i(position.xy);
    if textureLoad(motion_coverage, texel, 0) <= 0.0 {
        return motion_color(vec2f(0.0), 0.0);
    }
    let motion = textureLoad(motion_vectors, texel, 0);
    return motion_color(motion.rg / vec2f(textureDimensions(motion_vectors)), select(-1.0, 1.0, motion.a > 0.0));
}
