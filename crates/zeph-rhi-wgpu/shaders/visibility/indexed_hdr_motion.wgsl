struct IndexedMotionInstance {
    center_half_size: vec4f,
    tint: vec4f,
}

@group(0) @binding(1) var<storage, read> indexed_motion_instances: array<IndexedMotionInstance>;
@group(0) @binding(2) var<storage, read> indexed_motion_visible: array<u32>;
@group(0) @binding(3) var<storage, read> indexed_motion_poses: array<vec4f>;
@group(0) @binding(7) var<uniform> indexed_motion_settings: TemporalSettings;
@group(0) @binding(5) var indexed_motion_depth: texture_depth_2d;
@group(0) @binding(6) var<uniform> indexed_motion_previous_clip: mat4x4f;

struct IndexedMotionVertex {
    @builtin(position) clip: vec4f,
    @location(0) position: vec3f,
    @location(1) color: vec4f,
    @location(2) normal_roughness: vec4f,
    @location(3) @interpolate(flat) flags_metallic: vec3f,
    @location(4) uv: vec2f,
    @location(5) tangent: vec4f,
    @location(6) @interpolate(flat) emissive_occlusion: vec4f,
    @location(7) @interpolate(flat) scale_cutoff: vec2f,
    @location(8) metal_normal_uv: vec4f,
    @location(9) occlusion_emissive_uv: vec4f,
    @location(10) previous_clip: vec4f,
    @location(11) radiance_front: vec3f,
    @location(12) radiance_back: vec3f,
}

fn indexed_motion_vertex(
    current: HdrMaterialVertex, local_position: vec3f, slot: u32,
) -> IndexedMotionVertex {
    var previous = vec4f(0.0);
    if indexed_motion_settings.history_enabled != 0u && slot < 0x80000000u {
        let pose = indexed_motion_poses[slot];
        if pose.w > 0.0 {
            let world = pose.xyz + local_position * pose.w;
            previous = indexed_motion_previous_clip * vec4f(world, 1.0);
        } else if pose.w < 0.0 {
            let tail = u32(-pose.w) - 1u;
            let basis = mat3x3f(indexed_motion_poses[tail].xyz, indexed_motion_poses[tail + 1u].xyz,
                indexed_motion_poses[tail + 2u].xyz);
            previous = indexed_motion_previous_clip * vec4f(pose.xyz + basis * local_position, 1.0);
        }
    }
    return IndexedMotionVertex(
        current.clip, current.position, current.color, current.normal_roughness,
        current.flags_metallic, current.uv, current.tangent, current.emissive_occlusion,
        current.scale_cutoff, current.metal_normal_uv, current.occlusion_emissive_uv,
        previous, current.radiance_front, current.radiance_back,
    );
}

fn indexed_motion_indirect(input: VisibilityMaterialInput, index: u32, masked: bool) -> IndexedMotionVertex {
    let slot = indexed_motion_visible[index];
    let instance = indexed_motion_instances[slot & 0x7fffffffu];
    let current = indexed_hdr_material(input, instance.center_half_size, instance.tint, masked);
    return indexed_motion_vertex(current, input.position, slot);
}

@vertex
fn vs_hdr_indexed_motion_indirect(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
) -> IndexedMotionVertex {
    return indexed_motion_indirect(input, index, false);
}

@vertex
fn vs_hdr_indexed_motion_indirect_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
) -> IndexedMotionVertex {
    return indexed_motion_indirect(input, index, true);
}

@vertex
fn vs_hdr_indexed_motion_direct(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
    @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> IndexedMotionVertex {
    return indexed_motion_vertex(indexed_hdr_material(input, center_half_size, tint, false), input.position, index);
}

@vertex
fn vs_hdr_indexed_motion_direct_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
    @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> IndexedMotionVertex {
    return indexed_motion_vertex(indexed_hdr_material(input, center_half_size, tint, true), input.position, index);
}

@vertex
fn vs_hdr_indexed_motion_basis(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
    @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> IndexedMotionVertex {
    return indexed_motion_vertex(indexed_hdr_basis_surface(input, center, tint, basis, 0.0), input.position, index);
}

@vertex
fn vs_hdr_indexed_motion_basis_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32,
    @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> IndexedMotionVertex {
    return indexed_motion_vertex(indexed_hdr_basis_surface(input, center, tint, basis, 1.0), input.position, index);
}

@vertex
fn vs_hdr_indexed_motion_basis_radiance(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32, @builtin(vertex_index) vertex: u32,
    @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> IndexedMotionVertex {
    let surface = indexed_hdr_basis_radiance(input, center, tint, basis, vertex, 0.0);
    return indexed_motion_vertex(surface, input.position, index);
}

@vertex
fn vs_hdr_indexed_motion_basis_radiance_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32, @builtin(vertex_index) vertex: u32,
    @location(9) center: vec4f, @location(10) tint: vec4f, basis: IndexedBasisInput,
) -> IndexedMotionVertex {
    let surface = indexed_hdr_basis_radiance(input, center, tint, basis, vertex, 1.0);
    return indexed_motion_vertex(surface, input.position, index);
}

fn indexed_motion_radiance(
    input: VisibilityMaterialInput, center_half_size: vec4f, tint: vec4f,
    slot: u32, vertex: u32, masked: bool,
) -> IndexedMotionVertex {
    let current = indexed_hdr_material(input, center_half_size, tint, masked);
    return indexed_motion_vertex(indexed_hdr_radiance(current, center_half_size, vertex), input.position, slot);
}

fn indexed_motion_indirect_radiance(
    input: VisibilityMaterialInput, index: u32, vertex: u32, masked: bool,
) -> IndexedMotionVertex {
    let slot = indexed_motion_visible[index];
    let instance = indexed_motion_instances[slot & 0x7fffffffu];
    return indexed_motion_radiance(input, instance.center_half_size, instance.tint, slot, vertex, masked);
}

@vertex
fn vs_hdr_indexed_motion_indirect_radiance(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32, @builtin(vertex_index) vertex: u32,
) -> IndexedMotionVertex {
    return indexed_motion_indirect_radiance(input, index, vertex, false);
}

@vertex
fn vs_hdr_indexed_motion_indirect_radiance_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32, @builtin(vertex_index) vertex: u32,
) -> IndexedMotionVertex {
    return indexed_motion_indirect_radiance(input, index, vertex, true);
}

@vertex
fn vs_hdr_indexed_motion_direct_radiance(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32, @builtin(vertex_index) vertex: u32,
    @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> IndexedMotionVertex {
    return indexed_motion_radiance(input, center_half_size, tint, index, vertex, false);
}

@vertex
fn vs_hdr_indexed_motion_direct_radiance_mask(
    input: VisibilityMaterialInput, @builtin(instance_index) index: u32, @builtin(vertex_index) vertex: u32,
    @location(9) center_half_size: vec4f, @location(10) tint: vec4f,
) -> IndexedMotionVertex {
    return indexed_motion_radiance(input, center_half_size, tint, index, vertex, true);
}

fn indexed_motion_material(vertex: IndexedMotionVertex) -> HdrMaterialVertex {
    return HdrMaterialVertex(
        vertex.clip, vertex.position, vertex.color, vertex.normal_roughness, vertex.flags_metallic,
        vertex.uv, vertex.tangent, vertex.emissive_occlusion, vertex.scale_cutoff,
        vertex.metal_normal_uv, vertex.occlusion_emissive_uv, vertex.radiance_front, vertex.radiance_back,
    );
}

fn indexed_motion_at_pixel(vertex: IndexedMotionVertex) -> vec4f {
    return motion_at_pixel(
        vertex.clip, vertex.previous_clip, 1u, indexed_motion_depth, indexed_motion_settings,
    );
}

@fragment
fn fs_hdr_indexed_motion(vertex: IndexedMotionVertex, @builtin(front_facing) front: bool) -> TemporalRaster {
    let motion = indexed_motion_at_pixel(vertex);
    return TemporalRaster(hdr_shade(indexed_motion_material(vertex), front, 1.0), motion);
}

@fragment
fn fs_hdr_indexed_motion_ao(vertex: IndexedMotionVertex, @builtin(front_facing) front: bool) -> TemporalRaster {
    let motion = indexed_motion_at_pixel(vertex);
    let material = indexed_motion_material(vertex);
    return TemporalRaster(hdr_shade(material, front, hdr_material_ambient(material, front)), motion);
}

@fragment
fn fs_hdr_indexed_solid_motion(vertex: IndexedMotionVertex, @builtin(front_facing) front: bool) -> TemporalRaster {
    return TemporalRaster(hdr_shade_solid(indexed_motion_material(vertex), front, 1.0), indexed_motion_at_pixel(vertex));
}

@fragment
fn fs_hdr_indexed_solid_motion_ao(vertex: IndexedMotionVertex, @builtin(front_facing) front: bool) -> TemporalRaster {
    let material = indexed_motion_material(vertex);
    return TemporalRaster(hdr_shade_solid(material, front, hdr_material_ambient(material, front)), indexed_motion_at_pixel(vertex));
}
