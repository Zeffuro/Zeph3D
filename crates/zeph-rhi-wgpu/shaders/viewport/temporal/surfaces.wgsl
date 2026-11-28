@group(3) @binding(0) var surface_previous_depth: texture_depth_2d;
@group(3) @binding(1) var<uniform> surface_settings: TemporalSettings;

override temporal_masked: bool = false;

struct SurfaceVertex {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) normal_roughness: vec4f,
    @location(2) view_metallic: vec4f,
    @location(3) uv: vec2f,
    @location(4) tangent: vec4f,
    @location(5) @interpolate(flat) emissive_occlusion: vec4f,
    @location(6) @interpolate(flat) normal_scale: f32,
    @location(7) @interpolate(flat) alpha_cutoff: f32,
    @location(8) metal_normal_uv: vec4f,
    @location(9) occlusion_emissive_uv: vec4f,
    @location(10) previous_clip: vec4f,
    @location(11) @interpolate(flat) history_valid: u32,
}

fn surface_vertex(
    material: DetailVertex,
    metal_normal_uv: vec4f,
    occlusion_emissive_uv: vec4f,
    previous_clip: vec4f,
    history_valid: u32,
) -> SurfaceVertex {
    let settings = surface_settings;
    return SurfaceVertex(
        jitter_clip(material.position, settings.jitter.xy, settings.extent),
        material.color, material.normal_roughness, material.view_metallic, material.uv,
        material.tangent, material.emissive_occlusion, material.normal_scale, material.alpha_cutoff,
        metal_normal_uv, occlusion_emissive_uv,
        jitter_clip(previous_clip, settings.jitter.zw, settings.extent), history_valid,
    );
}

fn simple_surface_vertex(
    material: MaterialVertex,
    metal_uv: vec2f,
    cutoff: f32,
    previous_clip: vec4f,
    history_valid: u32,
) -> SurfaceVertex {
    let detail = DetailVertex(
        material.position, material.color, material.normal_roughness, material.view_metallic, material.uv,
        vec4f(0.0), vec4f(0.0), 0.0, cutoff,
    );
    return surface_vertex(detail, vec4f(metal_uv, material.uv), vec4f(material.uv, material.uv), previous_clip, history_valid);
}

@vertex
fn vs_temporal_material(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(13) previous_clip: vec4f,
    @location(14) history_valid: u32,
) -> SurfaceVertex {
    let material = MaterialVertex(clip, color, normal_roughness, view_metallic, uv);
    return simple_surface_vertex(material, uv, 0.0, previous_clip, history_valid);
}

@vertex
fn vs_temporal_uv_material(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(9) metal_uv: vec2f,
    @location(13) previous_clip: vec4f,
    @location(14) history_valid: u32,
) -> SurfaceVertex {
    let material = MaterialVertex(clip, color, normal_roughness, view_metallic, uv);
    return simple_surface_vertex(material, metal_uv, 0.0, previous_clip, history_valid);
}

@vertex
fn vs_temporal_mask(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(8) cutoff: f32,
    @location(13) previous_clip: vec4f,
    @location(14) history_valid: u32,
) -> SurfaceVertex {
    let material = MaterialVertex(clip, color, normal_roughness, view_metallic, uv);
    return simple_surface_vertex(material, uv, cutoff, previous_clip, history_valid);
}

@vertex
fn vs_temporal_uv_mask(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(8) cutoff: f32,
    @location(9) metal_uv: vec2f,
    @location(13) previous_clip: vec4f,
    @location(14) history_valid: u32,
) -> SurfaceVertex {
    let material = MaterialVertex(clip, color, normal_roughness, view_metallic, uv);
    return simple_surface_vertex(material, metal_uv, cutoff, previous_clip, history_valid);
}

@vertex
fn vs_temporal_detail(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(5) tangent: vec4f,
    @location(6) emissive_occlusion: vec4f,
    @location(7) normal_scale: f32,
    @location(8) cutoff: f32,
    @location(13) previous_clip: vec4f,
    @location(14) history_valid: u32,
) -> SurfaceVertex {
    let material = DetailVertex(clip, color, normal_roughness, view_metallic, uv, tangent, emissive_occlusion, normal_scale, cutoff);
    let uvs = vec4f(uv, uv);
    return surface_vertex(material, uvs, uvs, previous_clip, history_valid);
}

@vertex
fn vs_temporal_uv_detail(
    @location(0) clip: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal_roughness: vec4f,
    @location(4) view_metallic: vec4f,
    @location(5) tangent: vec4f,
    @location(6) emissive_occlusion: vec4f,
    @location(7) normal_scale: f32,
    @location(8) cutoff: f32,
    @location(9) metal_uv: vec2f,
    @location(10) normal_uv: vec2f,
    @location(11) occlusion_uv: vec2f,
    @location(12) emissive_uv: vec2f,
    @location(13) previous_clip: vec4f,
    @location(14) history_valid: u32,
) -> SurfaceVertex {
    let material = DetailVertex(clip, color, normal_roughness, view_metallic, uv, tangent, emissive_occlusion, normal_scale, cutoff);
    return surface_vertex(material, vec4f(metal_uv, normal_uv), vec4f(occlusion_uv, emissive_uv), previous_clip, history_valid);
}

fn surface_color(vertex: SurfaceVertex) -> vec4f {
    let material = MaterialVertex(vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv);
    return material_surface(material, vertex.metal_normal_uv.xy);
}

fn detailed_surface_color(vertex: SurfaceVertex) -> vec4f {
    let material = DetailVertex(vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv,
        vertex.tangent, vertex.emissive_occlusion, vertex.normal_scale, vertex.alpha_cutoff);
    return detail_surface(material, vertex.metal_normal_uv, vertex.occlusion_emissive_uv);
}

fn raster_surface(surface: vec4f, cutoff: f32, motion: vec4f) -> TemporalRaster {
    if temporal_masked && surface.a < cutoff {
        discard;
    }
    return TemporalRaster(vec4f(clamp(surface.rgb, vec3f(0.0), vec3f(1.0)), 1.0), motion);
}

@fragment
fn fs_temporal_material(vertex: SurfaceVertex) -> TemporalRaster {
    let motion = motion_at_pixel(vertex.position, vertex.previous_clip, vertex.history_valid, surface_previous_depth, surface_settings);
    return raster_surface(surface_color(vertex), vertex.alpha_cutoff, motion);
}

@fragment
fn fs_temporal_detail(vertex: SurfaceVertex) -> TemporalRaster {
    let motion = motion_at_pixel(vertex.position, vertex.previous_clip, vertex.history_valid, surface_previous_depth, surface_settings);
    return raster_surface(detailed_surface_color(vertex), vertex.alpha_cutoff, motion);
}

@fragment
fn fs_temporal_blend(vertex: SurfaceVertex) -> @location(0) vec4f {
    let surface = surface_color(vertex);
    return vec4f(surface.rgb * surface.a, surface.a);
}

@fragment
fn fs_temporal_blend_detail(vertex: SurfaceVertex) -> @location(0) vec4f {
    let surface = detailed_surface_color(vertex);
    return vec4f(surface.rgb * surface.a, surface.a);
}
