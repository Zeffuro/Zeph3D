@group(0) @binding(1) var previous_depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> history_enabled: u32;

struct MotionVertex {
    @builtin(position) position: vec4f,
    @location(0) previous_clip: vec4f,
    @location(1) @interpolate(flat) history_valid: u32,
}

@vertex
fn vs_motion(
    @location(0) current_clip: vec4f,
    @location(1) previous_clip: vec4f,
    @location(2) history_valid: u32,
) -> MotionVertex {
    return MotionVertex(current_clip, previous_clip, history_valid);
}

@fragment
fn fs_motion(input: MotionVertex) -> @location(0) vec4f {
    let previous_ndc = input.previous_clip.xyz / max(input.previous_clip.w, 1e-6);
    let dx = dpdx(previous_ndc);
    let dy = dpdy(previous_ndc);
    let previous_uv = clip_to_uv(previous_ndc.xy);
    let invalid = vec4f(0.0, 0.0, 0.0, -1.0);
    if history_enabled == 0u || input.history_valid == 0u || input.previous_clip.w <= 1e-6
        || !all(previous_uv >= vec2f(0.0)) || !all(previous_uv < vec2f(1.0))
        || !(previous_ndc.z > 0.0 && previous_ndc.z <= 1.0) {
        return invalid;
    }

    let dimensions = textureDimensions(previous_depth);
    let texel = min(vec2u(previous_uv * vec2f(dimensions)), dimensions - 1u);
    if !depth_matches(previous_depth, previous_ndc, previous_uv, dx, dy, vec2i(texel)) {
        return invalid;
    }

    let current_uv = input.position.xy / vec2f(dimensions);
    return vec4f(current_uv - previous_uv, previous_ndc.z, 1.0);
}
