fn static_hdr_motion(vertex: LitVertex) -> vec4f {
    let previous = indexed_motion_previous_clip * vec4f(vertex.position, 1.0);
    return motion_at_pixel(
        vertex.clip, previous, 1u, indexed_motion_depth, indexed_motion_settings,
    );
}

@fragment
fn fs_hdr_static_motion(vertex: LitVertex) -> TemporalRaster {
    return TemporalRaster(shade(vertex, 1.0), static_hdr_motion(vertex));
}

@fragment
fn fs_hdr_static_motion_ao(vertex: LitVertex) -> TemporalRaster {
    return TemporalRaster(shade(vertex, ambient_visibility(vertex)), static_hdr_motion(vertex));
}

struct FlatMotionVertex {
    @builtin(position) clip: vec4f,
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) albedo_metallic: vec4f,
    @location(3) roughness: f32,
    @location(4) emission: f32,
    @location(5) previous_clip: vec4f,
    @location(6) @interpolate(flat) history_valid: u32,
    @location(7) radiance: vec3f,
}

struct FlatMotionInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) albedo_metallic: vec4f,
    @location(3) roughness: f32,
    @location(4) emission: f32,
    @location(5) previous_clip: vec4f,
    @location(6) history_valid: u32,
}

fn flat_motion_vertex(input: FlatMotionInput, radiance: vec3f) -> FlatMotionVertex {
    return FlatMotionVertex(
        hdr_camera_clip(vec4f(input.position, 1.0)), input.position, input.normal,
        input.albedo_metallic, input.roughness, input.emission,
        jitter_clip(input.previous_clip, indexed_motion_settings.jitter.zw, indexed_motion_settings.extent),
        input.history_valid, radiance,
    );
}

@vertex
fn vs_hdr_flat_motion(input: FlatMotionInput) -> FlatMotionVertex {
    return flat_motion_vertex(input, vec3f(0.0));
}

@vertex
fn vs_hdr_flat_motion_radiance(input: FlatMotionInput, @location(7) radiance: vec3f) -> FlatMotionVertex {
    return flat_motion_vertex(input, radiance);
}

fn flat_motion_surface(vertex: FlatMotionVertex) -> LitVertex {
    return LitVertex(
        vertex.clip, vertex.position, vertex.normal, vertex.albedo_metallic,
        vertex.roughness, vertex.emission, vertex.radiance,
    );
}

fn flat_hdr_motion(vertex: FlatMotionVertex) -> vec4f {
    return motion_at_pixel(
        vertex.clip, vertex.previous_clip, vertex.history_valid,
        indexed_motion_depth, indexed_motion_settings,
    );
}

@fragment
fn fs_hdr_flat_motion(vertex: FlatMotionVertex) -> TemporalRaster {
    return TemporalRaster(shade(flat_motion_surface(vertex), 1.0), flat_hdr_motion(vertex));
}

@fragment
fn fs_hdr_flat_motion_ao(vertex: FlatMotionVertex) -> TemporalRaster {
    let surface = flat_motion_surface(vertex);
    return TemporalRaster(shade(surface, ambient_visibility(surface)), flat_hdr_motion(vertex));
}
