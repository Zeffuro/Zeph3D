use anyhow::{Context, Result};
use wgpu::{BindingResource, BufferUsages as Usage, ShaderStages as Stage};
use zeph_rhi::{AlphaMode, Draw, HDR_TERRAIN_SURFACE_SHADER, INDEXED_HDR_WGSL, MotionVertex};

use super::{
    HDR_FORMAT, Lighting, VERTEX_BUFFERS, bind_layout,
    indexed::RADIANCE_BINDING,
    pipeline::geometry_pipeline_targets,
    radiance::RADIANCE_BUFFERS,
    scene_uniform, texture_binding,
    velocity::{FLAT_MOTION_BYTES, MOTION_LAYOUT},
};
use crate::{
    gpu_errors,
    render::{radiance_3d::VERTEX_STRIDE, temporal_pose_capacity},
    visibility::{IndexedCamera, IndexedGeometry, IndexedShadeSubmission},
};

type Matrix = [[f32; 4]; 4];
type Pose = [f32; 4];
type Storage<'a> = Option<[&'a wgpu::Buffer; 2]>;
type Pipelines = [wgpu::RenderPipeline; 2];
const FLAT_MOTION_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] = {
    let [vertices] = VERTEX_BUFFERS;
    [vertices, MOTION_LAYOUT]
};
const FLAT_MOTION_RADIANCE_BUFFERS: [wgpu::VertexBufferLayout<'static>; 3] = {
    let [vertices, motion] = FLAT_MOTION_BUFFERS;
    [
        vertices,
        motion,
        wgpu::VertexBufferLayout {
            array_stride: VERTEX_STRIDE,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![7 => Float32x3],
        },
    ]
};
const SETTINGS_BINDING: u32 = 7;

pub(crate) struct IndexedMotionPrepare<'a> {
    pub(crate) camera: IndexedCamera<'a>,
    pub(crate) radiance: Option<&'a wgpu::Buffer>,
    pub(crate) settings: &'a wgpu::Buffer,
    pub(crate) depths: [&'a wgpu::TextureView; 2],
    pub(crate) candidates: usize,
    pub(crate) ao: bool,
    pub(crate) has_solid: bool,
    pub(crate) has_flat: bool,
    pub(crate) explicit_flat: bool,
    pub(crate) terrain: Option<&'a wgpu::BindGroupLayout>,
}

pub(super) struct IndexedMotion {
    shader: wgpu::ShaderModule,
    poses: wgpu::Buffer,
    previous_clip: wgpu::Buffer,
    flat_vertices: Option<wgpu::Buffer>,
    cameras: [Option<Camera>; 6],
}

struct Camera {
    layout: wgpu::BindGroupLayout,
    inputs: Option<Inputs>,
    shades: [Option<Pipelines>; 2],
    solid_shades: [Option<wgpu::RenderPipeline>; 2],
    flat_shades: [[Option<wgpu::RenderPipeline>; 2]; 2],
    terrain_shades: [[Option<wgpu::RenderPipeline>; 2]; 2],
}

struct Inputs {
    groups: [wgpu::BindGroup; 2],
    settings: wgpu::Buffer,
    depths: [wgpu::TextureView; 2],
    storage: Option<[wgpu::Buffer; 2]>,
    radiance: Option<wgpu::Buffer>,
}

impl Lighting {
    pub(crate) fn prepare_indexed_motion(
        &mut self,
        device: &wgpu::Device,
        material_layout: &wgpu::BindGroupLayout,
        input: IndexedMotionPrepare<'_>,
    ) -> Result<()> {
        let storage = match input.camera {
            IndexedCamera::Empty if !input.has_flat => return Ok(()),
            IndexedCamera::Empty | IndexedCamera::Direct { .. } => None,
            IndexedCamera::Indirect { storage, .. } => Some(storage),
        };
        let capacity = temporal_pose_capacity(device, input.candidates)
            .context("indexed HDR motion poses exceed wgpu limits")?;

        if self.indexed_motion.is_none() {
            self.indexed_motion = Some(gpu_errors(
                device,
                "creating indexed HDR motion resources",
                || {
                    IndexedMotion::new(
                        device,
                        capacity,
                        self.screen_scale,
                        self.ray_shadows.is_some(),
                        self.material_decals.is_some(),
                    )
                },
            )?);
        }
        let motion = self.indexed_motion.as_mut().unwrap();
        if motion.poses.size() < capacity {
            motion.poses = gpu_errors(device, "growing indexed HDR motion poses", || {
                pose_buffer(device, capacity)
            })?;
            for camera in motion.cameras.iter_mut().flatten() {
                camera.inputs = None;
            }
        }
        if input.explicit_flat && motion.flat_vertices.is_none() {
            motion.flat_vertices = Some(gpu_errors(
                device,
                "creating mixed HDR motion buffer",
                || {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("Mixed HDR flat motion vertices"),
                        size: FLAT_MOTION_BYTES,
                        usage: Usage::VERTEX | Usage::COPY_DST,
                        mapped_at_creation: false,
                    })
                },
            )?);
        }

        let indirect = storage.is_some();
        let basis = matches!(input.camera, IndexedCamera::Direct { basis: Some(_), .. });
        let radiance = input.radiance.is_some();
        let camera = &mut motion.cameras[camera_index(indirect, radiance, basis)];
        if camera.is_none() {
            *camera = Some(gpu_errors(
                device,
                "creating indexed HDR motion layout",
                || Camera::new(device, indirect, radiance),
            )?);
        }
        let camera = camera.as_mut().unwrap();
        if camera.inputs.as_ref().is_none_or(|current| {
            &current.settings != input.settings
                || current.depths.each_ref() != input.depths
                || current.storage.as_ref().map(|buffers| buffers.each_ref()) != storage
                || current.radiance.as_ref() != input.radiance
        }) {
            camera.inputs = Some(gpu_errors(
                device,
                "binding indexed HDR motion inputs",
                || {
                    camera.bind(
                        device,
                        [&self.uniforms, &motion.poses, &motion.previous_clip],
                        &input,
                        storage,
                    )
                },
            )?);
        }
        let ao = usize::from(input.ao);
        let surface = input.ao.then(|| &self.surface.as_ref().unwrap().layout);
        let vertices = match (indirect, radiance, basis) {
            (_, false, true) => [
                "vs_hdr_indexed_motion_basis",
                "vs_hdr_indexed_motion_basis_mask",
            ],
            (_, true, true) => [
                "vs_hdr_indexed_motion_basis_radiance",
                "vs_hdr_indexed_motion_basis_radiance_mask",
            ],
            (true, false, false) => [
                "vs_hdr_indexed_motion_indirect",
                "vs_hdr_indexed_motion_indirect_mask",
            ],
            (false, false, false) => [
                "vs_hdr_indexed_motion_direct",
                "vs_hdr_indexed_motion_direct_mask",
            ],
            (true, true, false) => [
                "vs_hdr_indexed_motion_indirect_radiance",
                "vs_hdr_indexed_motion_indirect_radiance_mask",
            ],
            (false, true, false) => [
                "vs_hdr_indexed_motion_direct_radiance",
                "vs_hdr_indexed_motion_direct_radiance_mask",
            ],
        };
        let layout = self.indexed.packing.layout();
        let mut vertex_buffers = layout.buffers();
        if basis && crate::visibility::prepared_normals(device) {
            vertex_buffers[2].array_stride = crate::visibility::HDR_BASIS.array_stride;
        }
        let buffers = &vertex_buffers[..if basis {
            3
        } else if indirect {
            1
        } else {
            2
        }];
        let create = |vertex, fragment| {
            geometry_pipeline_targets(
                device,
                &motion.shader,
                &[
                    Some(&camera.layout),
                    Some(&self.shade_layout),
                    surface,
                    Some(material_layout),
                ],
                (vertex, buffers),
                Some((
                    fragment,
                    &[Some(HDR_FORMAT.into()), Some(HDR_FORMAT.into())],
                )),
                Some(AlphaMode::Opaque),
                1,
            )
        };
        let shade = &mut camera.shades[ao];
        if shade.is_none() {
            let fragment = ["fs_hdr_indexed_motion", "fs_hdr_indexed_motion_ao"][ao];
            *shade = Some(gpu_errors(
                device,
                "creating indexed HDR motion pipelines",
                || vertices.map(|vertex| create(vertex, fragment)),
            )?);
        }
        let solid = &mut camera.solid_shades[ao];
        if input.has_solid && solid.is_none() {
            let fragment = [
                "fs_hdr_indexed_solid_motion",
                "fs_hdr_indexed_solid_motion_ao",
            ][ao];
            *solid = Some(gpu_errors(
                device,
                "creating indexed HDR solid motion pipeline",
                || create(vertices[0], fragment),
            )?);
        }
        if input.has_flat {
            let surface = input.ao.then(|| &self.surface.as_ref().unwrap().layout);
            let (vertex, buffers, fragments, terrain_fragments) = if input.explicit_flat {
                let (vertex, buffers) = if radiance {
                    (
                        "vs_hdr_flat_motion_radiance",
                        &FLAT_MOTION_RADIANCE_BUFFERS[..],
                    )
                } else {
                    ("vs_hdr_flat_motion", &FLAT_MOTION_BUFFERS[..])
                };
                (
                    vertex,
                    buffers,
                    ["fs_hdr_flat_motion", "fs_hdr_flat_motion_ao"],
                    [
                        "fs_hdr_flat_terrain_motion",
                        "fs_hdr_flat_terrain_motion_ao",
                    ],
                )
            } else {
                let (vertex, buffers) = if radiance {
                    ("vs_lit_radiance", &RADIANCE_BUFFERS[..])
                } else {
                    ("vs_lit", &VERTEX_BUFFERS[..])
                };
                (
                    vertex,
                    buffers,
                    ["fs_hdr_static_motion", "fs_hdr_static_motion_ao"],
                    [
                        "fs_hdr_static_terrain_motion",
                        "fs_hdr_static_terrain_motion_ao",
                    ],
                )
            };
            let ao = usize::from(input.ao);
            let explicit = usize::from(input.explicit_flat);
            let layouts = [
                Some(&camera.layout),
                Some(&self.shade_layout),
                surface,
                input.terrain,
            ];
            let create = |fragment, layouts: &[Option<&wgpu::BindGroupLayout>]| {
                gpu_errors(device, "creating flat HDR motion pipeline", || {
                    geometry_pipeline_targets(
                        device,
                        &motion.shader,
                        layouts,
                        (vertex, buffers),
                        Some((
                            fragment,
                            &[Some(HDR_FORMAT.into()), Some(HDR_FORMAT.into())],
                        )),
                        Some(AlphaMode::Opaque),
                        1,
                    )
                })
            };
            if camera.flat_shades[explicit][ao].is_none() {
                camera.flat_shades[explicit][ao] = Some(create(fragments[ao], &layouts[..3])?);
            }
            if input.terrain.is_some() && camera.terrain_shades[explicit][ao].is_none() {
                camera.terrain_shades[explicit][ao] =
                    Some(create(terrain_fragments[ao], &layouts)?);
            }
        }
        Ok(())
    }

    pub(crate) fn write_indexed_motion(
        &self,
        queue: &wgpu::Queue,
        previous_clip: Matrix,
        past_poses: &[Pose],
    ) {
        if let Some(motion) = &self.indexed_motion {
            queue.write_buffer(&motion.previous_clip, 0, bytemuck::bytes_of(&previous_clip));
            if !past_poses.is_empty() {
                queue.write_buffer(&motion.poses, 0, bytemuck::cast_slice(past_poses));
            }
        }
    }

    pub(crate) fn write_mixed_motion(&self, queue: &wgpu::Queue, vertices: &[MotionVertex]) {
        let buffer = self
            .indexed_motion
            .as_ref()
            .and_then(|motion| motion.flat_vertices.as_ref())
            .expect("prepared mixed HDR motion vertices");
        queue.write_buffer(buffer, 0, bytemuck::cast_slice(vertices));
    }

    pub(super) fn draw_flat_hdr_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (camera, radiance): (IndexedCamera<'_>, Option<&wgpu::Buffer>),
        ao: bool,
        previous_slot: usize,
        (vertices, terrain): (u32, Option<(u32, &wgpu::BindGroup)>),
        explicit_flat: bool,
    ) {
        let indirect = matches!(camera, IndexedCamera::Indirect { .. });
        let basis = matches!(camera, IndexedCamera::Direct { basis: Some(_), .. });
        let motion = self
            .indexed_motion
            .as_ref()
            .expect("prepared mixed HDR motion");
        let camera = motion.cameras[camera_index(indirect, radiance.is_some(), basis)]
            .as_ref()
            .unwrap();
        let pipeline = camera.flat_shades[usize::from(explicit_flat)][usize::from(ao)]
            .as_ref()
            .unwrap();
        pass.set_bind_group(
            0,
            &camera.inputs.as_ref().unwrap().groups[previous_slot],
            &[],
        );
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        if explicit_flat {
            pass.set_vertex_buffer(1, motion.flat_vertices.as_ref().unwrap().slice(..));
        }
        if let Some(radiance) = radiance {
            pass.set_vertex_buffer(
                1 + u32::from(explicit_flat),
                radiance.slice(..u64::from(vertices) * VERTEX_STRIDE),
            );
        }
        let mut first_vertex = 0;
        if let Some((count, group)) = terrain {
            pass.set_pipeline(
                camera.terrain_shades[usize::from(explicit_flat)][usize::from(ao)]
                    .as_ref()
                    .expect("prepared mixed HDR terrain pipeline"),
            );
            pass.set_bind_group(3, group, &[]);
            pass.draw(0..count, 0..1);
            first_vertex = count;
        }
        if first_vertex < vertices {
            pass.set_pipeline(pipeline);
            pass.draw(first_vertex..vertices, 0..1);
        }
    }

    pub(crate) fn draw_indexed_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &IndexedGeometry<'_>,
        draws: &[Draw],
        ao: bool,
        (previous_slot, radiance): (usize, bool),
        mut submission: Option<&mut IndexedShadeSubmission>,
    ) {
        let (indirect, basis) = match geometry.camera {
            IndexedCamera::Empty => {
                if let Some(submission) = submission {
                    submission.record_empty_camera(draws);
                }
                return;
            }
            IndexedCamera::Direct {
                instances, basis, ..
            } => {
                pass.set_vertex_buffer(1, instances.slice(..));
                if let Some(basis) = basis {
                    pass.set_vertex_buffer(2, basis.slice(..));
                }
                (false, basis.is_some())
            }
            IndexedCamera::Indirect { .. } => (true, false),
        };
        let motion = self
            .indexed_motion
            .as_ref()
            .expect("prepared indexed HDR motion");
        let camera = motion.cameras[camera_index(indirect, radiance, basis)]
            .as_ref()
            .unwrap();
        let pipelines = camera.shades[usize::from(ao)].as_ref().unwrap();
        let inputs = camera.inputs.as_ref().unwrap();
        geometry.bind_mesh(pass);
        pass.set_bind_group(0, &inputs.groups[previous_slot], &[]);
        let mut last_pipeline = None;
        let mut last_material = None;
        for (range, &draw) in draws.iter().enumerate() {
            if draw.alpha == AlphaMode::Blend {
                continue;
            }
            if !geometry.camera.has_instances(range) {
                if let Some(submission) = &mut submission {
                    submission.record_range(0);
                }
                continue;
            }
            let pipeline = if draw.is_solid_hdr_material() {
                camera.solid_shades[usize::from(ao)]
                    .as_ref()
                    .expect("prepared solid motion pipeline")
            } else {
                &pipelines[usize::from(draw.alpha.is_masked())]
            };
            if last_pipeline != Some(pipeline) {
                pass.set_pipeline(pipeline);
                last_pipeline = Some(pipeline);
                last_material = None;
                if let Some(submission) = &mut submission {
                    submission.pipeline_binds += 1;
                }
            }
            let material = draw
                .lighting_material_bindings()
                .expect("indexed HDR material");
            if last_material != Some(material) {
                pass.set_bind_group(3, geometry.textures.lighting_material(material), &[]);
                last_material = Some(material);
                if let Some(submission) = &mut submission {
                    submission.material_binds += 1;
                }
            }
            let calls = geometry
                .camera
                .draw(pass, range, draw.first_vertex, draw.vertex_count);
            if let Some(submission) = &mut submission {
                submission.record_range(calls);
            }
        }
    }
}

impl IndexedMotion {
    fn new(
        device: &wgpu::Device,
        capacity: u64,
        screen_scale: Option<u32>,
        ray_shadows: bool,
        material_decals: bool,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Indexed HDR motion shader"),
            source: wgpu::ShaderSource::Wgsl(
                [
                    super::lighting_source(screen_scale, ray_shadows, material_decals).as_ref(),
                    INDEXED_HDR_WGSL,
                    concat!(
                        include_str!("../../shaders/viewport/reprojection.wgsl"),
                        include_str!("../../shaders/viewport/temporal/settings.wgsl"),
                        include_str!("../../shaders/viewport/temporal/motion.wgsl"),
                        include_str!("../../shaders/visibility/indexed_hdr_motion.wgsl"),
                        include_str!("../../shaders/lighting/static_motion.wgsl"),
                        include_str!("../../shaders/lighting/terrain_motion.wgsl"),
                    ),
                    HDR_TERRAIN_SURFACE_SHADER,
                ]
                .join("\n")
                .into(),
            ),
        });
        Self {
            shader,
            poses: pose_buffer(device, capacity),
            previous_clip: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Indexed HDR previous camera"),
                size: size_of::<Matrix>() as u64,
                usage: Usage::UNIFORM | Usage::COPY_DST,
                mapped_at_creation: false,
            }),
            flat_vertices: None,
            cameras: Default::default(),
        }
    }
}

impl Camera {
    fn new(device: &wgpu::Device, indirect: bool, radiance: bool) -> Self {
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let uniform = wgpu::BufferBindingType::Uniform;
        let mut entries = vec![
            scene_uniform(),
            buffer_binding(3, storage, Stage::VERTEX),
            buffer_binding(SETTINGS_BINDING, uniform, Stage::VERTEX_FRAGMENT),
            texture_binding(
                5,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2,
            ),
            buffer_binding(6, uniform, Stage::VERTEX_FRAGMENT),
        ];
        if indirect {
            entries.extend([1, 2].map(|binding| buffer_binding(binding, storage, Stage::VERTEX)));
        }
        if radiance {
            entries.push(buffer_binding(RADIANCE_BINDING, storage, Stage::VERTEX));
        }
        Self {
            layout: bind_layout(device, "Indexed HDR motion layout", &entries),
            inputs: None,
            shades: [None, None],
            solid_shades: [None, None],
            flat_shades: Default::default(),
            terrain_shades: Default::default(),
        }
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        [uniforms, poses, previous_clip]: [&wgpu::Buffer; 3],
        input: &IndexedMotionPrepare<'_>,
        storage: Storage<'_>,
    ) -> Inputs {
        let groups = input.depths.map(|depth| {
            let mut entries = vec![
                (0, uniforms.as_entire_binding()),
                (3, poses.as_entire_binding()),
                (SETTINGS_BINDING, input.settings.as_entire_binding()),
                (5, BindingResource::TextureView(depth)),
                (6, previous_clip.as_entire_binding()),
            ];
            if let Some([instances, visible]) = storage {
                entries.extend([
                    (1, instances.as_entire_binding()),
                    (2, visible.as_entire_binding()),
                ]);
            }
            if let Some(radiance) = input.radiance {
                entries.push((RADIANCE_BINDING, radiance.as_entire_binding()));
            }
            let entries: Vec<_> = entries
                .into_iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Indexed HDR motion scene"),
                layout: &self.layout,
                entries: &entries,
            })
        });
        Inputs {
            groups,
            settings: input.settings.clone(),
            depths: input.depths.map(Clone::clone),
            storage: storage.map(|buffers| buffers.map(Clone::clone)),
            radiance: input.radiance.cloned(),
        }
    }
}

fn camera_index(indirect: bool, radiance: bool, basis: bool) -> usize {
    if basis {
        4 + usize::from(radiance)
    } else {
        usize::from(indirect) + 2 * usize::from(radiance)
    }
}

fn buffer_binding(
    binding: u32,
    ty: wgpu::BufferBindingType,
    visibility: Stage,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn pose_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Indexed HDR previous poses"),
        size,
        usage: Usage::STORAGE | Usage::COPY_DST,
        mapped_at_creation: false,
    })
}
