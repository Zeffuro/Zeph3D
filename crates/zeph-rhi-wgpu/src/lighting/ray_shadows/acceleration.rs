use anyhow::Result;
use glam::{Vec3, Vec4};
use zeph_rhi::{
    AlphaMode, Draw, Frame, LightingFrame, MAX_LOCAL_LIGHTS, ResidentVisibilityInstances,
    VisibilityMaterialVertex, VisibilityMesh,
};

use crate::visibility::RayMesh;

pub(super) struct RayScene {
    mesh: VisibilityMesh,
    placements: ResidentVisibilityInstances,
    draws: Box<[Draw]>,
    bounds: [[f32; 4]; MAX_LOCAL_LIGHTS],
    pub top: Option<wgpu::Tlas>,
}

impl RayScene {
    pub(super) fn prepare(
        cached: &mut Option<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Frame<'_>,
        raster: RayMesh<'_>,
    ) -> Result<bool> {
        let Some(batch) = frame.visibility else {
            return Ok(false);
        };
        let (Some(mesh), Some(placements), Some(lighting)) =
            (batch.mesh(), batch.resident_instances(), frame.lighting)
        else {
            return Ok(false);
        };
        let Some(indices) = mesh.wide_indices() else {
            return Ok(false);
        };
        if placements.has_motion_slots()
            || mesh.draw_group_ends().is_empty()
            || mesh.draw_group_ends().len() != placements.group_ends().len()
        {
            return Ok(false);
        }
        let bounds = light_bounds(lighting);
        if bounds.iter().all(|sphere| sphere[3] == 0.0) {
            return Ok(false);
        }
        if cached.as_ref().is_some_and(|scene| {
            scene.mesh.same_allocation(mesh)
                && scene.placements.same_allocation(placements)
                && scene.draws.as_ref() == frame.draws
                && scene.bounds == bounds
        }) {
            return Ok(cached.as_ref().unwrap().top.is_some());
        }
        let groups = collect_groups(mesh, placements, indices, frame.draws, &bounds);
        let top = crate::gpu_errors(device, "building indexed ray shadow geometry", || {
            build(device, queue, raster, groups)
        })?;
        let active = top.is_some();
        *cached = Some(Self {
            mesh: mesh.clone(),
            placements: placements.clone(),
            draws: frame.draws.into(),
            bounds,
            top,
        });
        Ok(active)
    }
}

fn light_bounds(frame: LightingFrame<'_>) -> [[f32; 4]; MAX_LOCAL_LIGHTS] {
    std::array::from_fn(|i| {
        if i >= frame.uniforms.local_light_count[0] as usize {
            return [0.0; 4];
        }
        let light = frame.uniforms.local_lights[i];
        if light.cone[1] != 1.0 || light.cone[2] == 0.0 {
            return [0.0; 4];
        }
        let [x, y, z, range] = light.position_range;
        [x, y, z, range + 0.007]
    })
}

struct Group {
    sizes: Vec<wgpu::BlasTriangleGeometrySizeDescriptor>,
    starts: Vec<u32>,
    placements: Vec<[f32; 4]>,
}

fn collect_groups(
    mesh: &VisibilityMesh,
    placements: &ResidentVisibilityInstances,
    indices: &[u32],
    draws: &[Draw],
    bounds: &[[f32; 4]; MAX_LOCAL_LIGHTS],
) -> Vec<Group> {
    let mut vertex = mesh
        .material_vertex_reader()
        .expect("authored visibility vertices");
    let mut groups = Vec::new();
    let (mut draw_start, mut placement_start) = (0, 0);
    for (&draw_end, &placement_end) in mesh.draw_group_ends().iter().zip(placements.group_ends()) {
        let draw_end = draw_end as usize;
        let placement_end = placement_end as usize;
        let group_draws = &draws[draw_start..draw_end];
        let group_placements = &placements.as_slice()[placement_start..placement_end];
        draw_start = draw_end;
        placement_start = placement_end;
        let placements = group_placements
            .iter()
            .map(|instance| instance.center_half_size)
            .filter(|&[x, y, z, half]| {
                half > 0.0
                    && bounds.iter().any(|sphere| {
                        if sphere[3] == 0.0 {
                            return false;
                        }
                        let delta = (Vec4::from_array(*sphere).truncate() - Vec3::new(x, y, z))
                            .abs()
                            - Vec3::splat(half * 1.00001);
                        delta.max(Vec3::ZERO).length_squared() <= sphere[3] * sphere[3]
                    })
            })
            .collect::<Vec<_>>();
        if placements.is_empty() {
            continue;
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for draw in group_draws
            .iter()
            .filter(|draw| draw.alpha == AlphaMode::Opaque)
        {
            let end = draw.first_vertex + draw.vertex_count;
            // The raster atlas retains authored front-face coverage.
            if indices[draw.first_vertex as usize..end as usize]
                .iter()
                .any(|&i| vertex(i as usize).surface[3] == 1.0)
            {
                continue;
            }
            if let Some((_, prior_end)) = ranges
                .last_mut()
                .filter(|(_, last)| *last == draw.first_vertex)
            {
                *prior_end = end;
            } else {
                ranges.push((draw.first_vertex, end));
            }
        }
        let (starts, sizes): (Vec<_>, Vec<_>) = ranges
            .into_iter()
            .filter_map(|(first, end)| {
                let max_index = indices[first as usize..end as usize]
                    .iter()
                    .copied()
                    .max()?;
                Some((
                    first,
                    wgpu::BlasTriangleGeometrySizeDescriptor {
                        vertex_format: wgpu::VertexFormat::Float32x3,
                        vertex_count: max_index + 1,
                        index_format: Some(wgpu::IndexFormat::Uint32),
                        index_count: Some(end - first),
                        flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
                    },
                ))
            })
            .unzip();
        if !starts.is_empty() {
            groups.push(Group {
                sizes,
                starts,
                placements,
            });
        }
    }
    groups
}

fn build(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    raster: RayMesh<'_>,
    groups: Vec<Group>,
) -> Option<wgpu::Tlas> {
    let count = groups
        .iter()
        .map(|group| group.placements.len() as u32)
        .sum::<u32>();
    let limits = device.limits();
    if count == 0
        || count > limits.max_tlas_instance_count
        || groups.iter().any(|group| {
            group.sizes.len() as u32 > limits.max_blas_geometry_count
                || group
                    .sizes
                    .iter()
                    .map(|size| size.index_count.unwrap() / 3)
                    .sum::<u32>()
                    > limits.max_blas_primitive_count
        })
    {
        return None;
    }
    let flags = wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE;
    let update_mode = wgpu::AccelerationStructureUpdateMode::Build;
    let bottom = groups
        .iter()
        .map(|group| {
            device.create_blas(
                &wgpu::CreateBlasDescriptor {
                    label: Some("Indexed lantern occluders"),
                    flags,
                    update_mode,
                },
                wgpu::BlasGeometrySizeDescriptors::Triangles {
                    descriptors: group.sizes.clone(),
                },
            )
        })
        .collect::<Vec<_>>();
    let mut top = device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("Lantern occluder instances"),
        max_instances: count,
        flags,
        update_mode,
    });
    for (i, (blas, [x, y, z, s])) in groups
        .iter()
        .zip(&bottom)
        .flat_map(|(group, blas)| {
            group
                .placements
                .iter()
                .copied()
                .map(move |placement| (blas, placement))
        })
        .enumerate()
    {
        top[i] = Some(wgpu::TlasInstance::new(
            blas,
            [s, 0., 0., x, 0., s, 0., y, 0., 0., s, z],
            0,
            0xff,
        ));
    }
    let entries = groups
        .iter()
        .zip(&bottom)
        .map(|(group, blas)| wgpu::BlasBuildEntry {
            blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(
                group
                    .sizes
                    .iter()
                    .zip(&group.starts)
                    .map(|(size, start)| wgpu::BlasTriangleGeometry {
                        size,
                        vertex_buffer: raster.buffer,
                        vertex_stride: size_of::<VisibilityMaterialVertex>() as u64,
                        first_vertex: 0,
                        index_buffer: Some(raster.buffer),
                        first_index: Some(raster.first_index + start),
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    })
                    .collect(),
            ),
        })
        .collect::<Vec<_>>();
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.build_acceleration_structures(&entries, [&top]);
    queue.submit([encoder.finish()]);
    Some(top)
}
