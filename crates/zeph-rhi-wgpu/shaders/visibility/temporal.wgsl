struct IndexedTemporalCamera {
    current: mat4x4f,
    previous: mat4x4f,
    eye: vec4f,
}

struct IndexedTemporalInstance {
    center_half_size: vec4f,
    color: vec4f,
}

@group(3) @binding(0) var<uniform> indexed_camera: IndexedTemporalCamera;
@group(3) @binding(1) var<uniform> indexed_settings: TemporalSettings;
@group(3) @binding(2) var indexed_previous_depth: texture_depth_2d;
@group(3) @binding(3) var<storage, read> indexed_instances: array<IndexedTemporalInstance>;
@group(3) @binding(4) var<storage, read> indexed_visible: array<u32>;

override indexed_masked: bool = false;

struct IndexedTemporalVertex {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) previous_clip: vec4f,
}

struct IndexedTemporalMaterialVertex {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) normal_roughness: vec4f,
    @location(2) view_metallic: vec4f,
    @location(3) uv: vec2f,
    @location(4) tangent: vec4f,
    @location(5) @interpolate(flat) emissive_occlusion: vec4f,
    @location(6) @interpolate(flat) surface: vec3f,
    @location(7) metal_normal_uv: vec4f,
    @location(8) occlusion_emissive_uv: vec4f,
    @location(9) previous_clip: vec4f,
}

fn indexed_world(position: vec3f, pose: vec4f) -> vec3f {
    return pose.xyz + position * pose.w;
}

fn indexed_previous_clip(local: vec3f, current: vec3f, slot: u32) -> vec4f {
    if slot >= 0x80000000u {
        return vec4f(0.0);
    }
    let clip = indexed_camera.previous * indexed_prior_world(local, current, slot);
    return jitter_clip(clip, indexed_settings.jitter.zw, indexed_settings.extent);
}

fn indexed_temporal_vertex(vertex_data: vec4f, instance: IndexedTemporalInstance, slot: u32) -> IndexedTemporalVertex {
    let world = indexed_world(vertex_data.xyz, instance.center_half_size);
    let clip = indexed_camera.current * vec4f(world, 1.0);
    return IndexedTemporalVertex(
        jitter_clip(clip, indexed_settings.jitter.xy, indexed_settings.extent),
        instance.color * vec4f(vec3f(vertex_data.w), 1.0),
        indexed_previous_clip(vertex_data.xyz, world, slot),
    );
}

fn indexed_temporal_material_vertex(
    input: VisibilityMaterialInput,
    world: vec3f, local: vec3f, tint: vec4f, slot: u32,
) -> IndexedTemporalMaterialVertex {
    let material = indexed_material_vertex(input, world, tint, indexed_camera.current, indexed_camera.eye);
    return IndexedTemporalMaterialVertex(
        jitter_clip(material.position, indexed_settings.jitter.xy, indexed_settings.extent),
        material.color, material.normal_roughness, material.view_metallic, material.uv, material.tangent,
        material.emissive_occlusion, material.surface, material.metal_normal_uv, material.occlusion_emissive_uv,
        indexed_previous_clip(local, world, slot),
    );
}

@vertex
fn vs_temporal_indexed_direct(
    @location(0) vertex_data: vec4f,
    @location(1) center_half_size: vec4f,
    @location(2) color: vec4f,
    @builtin(instance_index) index: u32,
) -> IndexedTemporalVertex {
    return indexed_temporal_vertex(vertex_data, IndexedTemporalInstance(center_half_size, color), index);
}

@vertex
fn vs_temporal_indexed_indirect(
    @location(0) vertex_data: vec4f,
    @builtin(instance_index) index: u32,
) -> IndexedTemporalVertex {
    let slot = indexed_visible[index];
    return indexed_temporal_vertex(vertex_data, indexed_instances[slot & 0x7fffffffu], slot);
}

@vertex
fn vs_temporal_material_direct(
    input: VisibilityMaterialInput,
    @location(9) center_half_size: vec4f,
    @location(10) color: vec4f,
    @builtin(instance_index) index: u32,
) -> IndexedTemporalMaterialVertex {
    return indexed_temporal_material_vertex(input, indexed_world(input.position, center_half_size),
        input.position, color, index);
}

@vertex
fn vs_temporal_material_basis(
    input: VisibilityMaterialInput,
    @location(9) center_half_size: vec4f,
    @location(10) color: vec4f,
    basis: IndexedBasisInput,
    @builtin(instance_index) index: u32,
) -> IndexedTemporalMaterialVertex {
    if basis.x.w == 0.0 {
        return indexed_temporal_material_vertex(input, indexed_world(input.position, center_half_size),
            input.position, color, index);
    }
    let surface = indexed_basis_surface(input, basis);
    return indexed_temporal_material_vertex(surface, center_half_size.xyz + surface.position,
        input.position, color, index);
}

@vertex
fn vs_temporal_material_indirect(
    input: VisibilityMaterialInput,
    @builtin(instance_index) index: u32,
) -> IndexedTemporalMaterialVertex {
    let slot = indexed_visible[index];
    let instance = indexed_instances[slot & 0x7fffffffu];
    return indexed_temporal_material_vertex(input, indexed_world(input.position, instance.center_half_size),
        input.position, instance.color, slot);
}

@fragment
fn fs_temporal_indexed(vertex: IndexedTemporalVertex) -> TemporalRaster {
    let motion = motion_at_pixel(vertex.position, vertex.previous_clip, 1u, indexed_previous_depth, indexed_settings);
    return TemporalRaster(vertex.color, motion);
}

@fragment
fn fs_temporal_indexed_material(
    vertex: IndexedTemporalMaterialVertex,
    @builtin(front_facing) front: bool,
) -> TemporalRaster {
    let motion = motion_at_pixel(vertex.position, vertex.previous_clip, 1u, indexed_previous_depth, indexed_settings);
    let material = VisibilityMaterialOutput(
        vertex.position, vertex.color, vertex.normal_roughness, vertex.view_metallic, vertex.uv, vertex.tangent,
        vertex.emissive_occlusion, vertex.surface, vertex.metal_normal_uv, vertex.occlusion_emissive_uv,
    );
    let color = indexed_surface(material, front);
    if (!front && vertex.surface.z == 1.0) || (indexed_masked && color.a < vertex.surface.y) {
        discard;
    }
    return TemporalRaster(vec4f(clamp(color.rgb, vec3f(0.0), vec3f(1.0)), 1.0), motion);
}
