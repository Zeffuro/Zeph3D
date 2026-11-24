@group(1) @binding(4) var velocity_previous_depth: texture_depth_2d;
@group(1) @binding(5) var<uniform> velocity_settings: TemporalSettings;

struct HdrFlatVelocity {
    @builtin(position) @invariant clip: vec4f,
    @location(0) previous_clip: vec4f,
    @location(1) @interpolate(flat) history_valid: u32,
}

@vertex
fn vs_hdr_flat_velocity(
    @location(0) world: vec3f,
    @location(5) previous_clip: vec4f,
    @location(6) history_valid: u32,
) -> HdrFlatVelocity {
    return HdrFlatVelocity(
        hdr_camera_clip(vec4f(world, 1.0)),
        jitter_clip(previous_clip, velocity_settings.jitter.zw, velocity_settings.extent),
        history_valid,
    );
}

@fragment
fn fs_hdr_flat_velocity(vertex: HdrFlatVelocity) -> @location(0) vec4f {
    return hdr_velocity_at_pixel(vertex.clip, vertex.previous_clip, vertex.history_valid);
}

struct HdrMaterialVelocity {
    @builtin(position) @invariant clip: vec4f,
    @location(0) previous_clip: vec4f,
    @location(1) @interpolate(flat) history_valid: u32,
    @location(2) color: vec4f,
    @location(3) uv: vec2f,
    @location(4) @interpolate(flat) side_mode_cutoff: vec3f,
}

@vertex
fn vs_hdr_material_velocity(
    @location(0) world: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(4) flags_metallic: vec4f,
    @location(5) previous_clip: vec4f,
    @location(6) history_valid: u32,
    @location(8) alpha_cutoff: f32,
) -> HdrMaterialVelocity {
    return HdrMaterialVelocity(
        hdr_camera_clip(world),
        jitter_clip(previous_clip, velocity_settings.jitter.zw, velocity_settings.extent),
        history_valid, color, uv, vec3f(flags_metallic.xy, alpha_cutoff),
    );
}

@fragment
fn fs_hdr_material_velocity(vertex: HdrMaterialVelocity, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let base = vertex.color * textureSample(hdr_base_map, hdr_base_sampler, vertex.uv);
    let motion = hdr_velocity_at_pixel(vertex.clip, vertex.previous_clip, vertex.history_valid);
    let flags = vertex.side_mode_cutoff;
    hdr_shade_discard(flags.x, flags.y == 1.0, front, base.a, flags.z);
    return motion;
}

fn hdr_velocity_at_pixel(position: vec4f, previous_clip: vec4f, history_valid: u32) -> vec4f {
    let motion = motion_at_pixel(
        position, previous_clip, history_valid, velocity_previous_depth, velocity_settings,
    );
    if position.z <= 0.0 {
        discard;
    }
    return motion;
}
