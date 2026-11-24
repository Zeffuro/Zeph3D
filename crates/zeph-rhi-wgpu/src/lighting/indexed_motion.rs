use anyhow::{Context, Result};
use wgpu::{BindingResource, BufferUsages as Usage, ShaderStages as Stage};
use zeph_rhi::{AlphaMode, Draw, INDEXED_HDR_WGSL};

use super::{
    HDR_FORMAT, Lighting, bind_layout, indexed::bind_material, pipeline::geometry_pipeline_targets,
    scene_uniform, texture_binding,
};
use crate::{
    gpu_errors,
    render::temporal_pose_capacity,
    visibility::{INDEXED_MATERIAL_BUFFERS, IndexedCamera, IndexedGeometry},
};

type Matrix = [[f32; 4]; 4];
type Pose = [f32; 4];
type Storage<'a> = Option<[&'a wgpu::Buffer; 2]>;
type Pipelines = [wgpu::RenderPipeline; 2];

pub(crate) struct IndexedMotionPrepare<'a> {
    pub(crate) camera: IndexedCamera<'a>,
    pub(crate) settings: &'a wgpu::Buffer,
    pub(crate) depths: [&'a wgpu::TextureView; 2],
    pub(crate) candidates: usize,
    pub(crate) ao: bool,
}

pub(super) struct IndexedMotion {
    shader: wgpu::ShaderModule,
    poses: wgpu::Buffer,
    previous_clip: wgpu::Buffer,
    cameras: [Option<Camera>; 2],
}

struct Camera {
    layout: wgpu::BindGroupLayout,
    inputs: Option<Inputs>,
    shades: [Option<Pipelines>; 2],
}

struct Inputs {
    groups: [wgpu::BindGroup; 2],
    settings: wgpu::Buffer,
    depths: [wgpu::TextureView; 2],
    storage: Option<[wgpu::Buffer; 2]>,
}

impl Lighting {
    pub(crate) fn prepare_indexed_motion(
        &mut self,
        device: &wgpu::Device,
        material_layout: &wgpu::BindGroupLayout,
        input: IndexedMotionPrepare<'_>,
    ) -> Result<()> {
        let storage = match input.camera {
            IndexedCamera::Empty => return Ok(()),
            IndexedCamera::Direct { .. } => None,
            IndexedCamera::Indirect { storage, .. } => Some(storage),
        };
        let capacity = temporal_pose_capacity(device, input.candidates)
            .context("indexed HDR motion poses exceed wgpu limits")?;

        if self.indexed_motion.is_none() {
            self.indexed_motion = Some(gpu_errors(
                device,
                "creating indexed HDR motion resources",
                || IndexedMotion::new(device, capacity, self.ray_shadows.is_some()),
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

        let indirect = storage.is_some();
        let camera = &mut motion.cameras[usize::from(indirect)];
        if camera.is_none() {
            *camera = Some(gpu_errors(
                device,
                "creating indexed HDR motion layout",
                || Camera::new(device, indirect),
            )?);
        }
        let camera = camera.as_mut().unwrap();
        if camera.inputs.as_ref().is_none_or(|current| {
            &current.settings != input.settings
                || current.depths.each_ref() != input.depths
                || current.storage.as_ref().map(|buffers| buffers.each_ref()) != storage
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
        let shade = &mut camera.shades[usize::from(input.ao)];
        if shade.is_none() {
            let surface = input.ao.then(|| &self.surface.as_ref().unwrap().layout);
            let fragment = if input.ao {
                "fs_hdr_indexed_motion_ao"
            } else {
                "fs_hdr_indexed_motion"
            };
            let vertices = if indirect {
                [
                    "vs_hdr_indexed_motion_indirect",
                    "vs_hdr_indexed_motion_indirect_mask",
                ]
            } else {
                [
                    "vs_hdr_indexed_motion_direct",
                    "vs_hdr_indexed_motion_direct_mask",
                ]
            };
            let buffers = &INDEXED_MATERIAL_BUFFERS[..if indirect { 1 } else { 2 }];
            *shade = Some(gpu_errors(
                device,
                "creating indexed HDR motion pipelines",
                || {
                    vertices.map(|vertex| {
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
                    })
                },
            )?);
        }
        Ok(())
    }

    pub(crate) fn write_indexed_motion(
        &self,
        queue: &wgpu::Queue,
        previous_clip: Matrix,
        past_poses: &[Pose],
    ) {
        if let Some(motion) = &self.indexed_motion
            && !past_poses.is_empty()
        {
            queue.write_buffer(&motion.previous_clip, 0, bytemuck::bytes_of(&previous_clip));
            queue.write_buffer(&motion.poses, 0, bytemuck::cast_slice(past_poses));
        }
    }

    pub(crate) fn draw_indexed_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &IndexedGeometry<'_>,
        draws: &[Draw],
        ao: bool,
        previous_slot: usize,
    ) {
        let indirect = match geometry.camera {
            IndexedCamera::Empty => return,
            IndexedCamera::Direct { instances, .. } => {
                pass.set_vertex_buffer(1, instances.slice(..));
                false
            }
            IndexedCamera::Indirect { .. } => true,
        };
        let motion = self
            .indexed_motion
            .as_ref()
            .expect("prepared indexed HDR motion");
        let camera = motion.cameras[usize::from(indirect)].as_ref().unwrap();
        let pipelines = camera.shades[usize::from(ao)].as_ref().unwrap();
        let inputs = camera.inputs.as_ref().unwrap();
        geometry.bind_mesh(pass);
        pass.set_bind_group(0, &inputs.groups[previous_slot], &[]);
        let mut active = None;
        for (range, &draw) in draws.iter().enumerate() {
            if draw.alpha == AlphaMode::Blend {
                continue;
            }
            let pipeline = &pipelines[usize::from(draw.alpha.is_masked())];
            if active != Some(pipeline) {
                pass.set_pipeline(pipeline);
                active = Some(pipeline);
            }
            bind_material(pass, geometry, draw);
            geometry
                .camera
                .draw(pass, range, draw.first_vertex, draw.vertex_count);
        }
    }
}

impl IndexedMotion {
    fn new(device: &wgpu::Device, capacity: u64, ray_shadows: bool) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Indexed HDR motion shader"),
            source: wgpu::ShaderSource::Wgsl(
                [
                    super::lighting_source(ray_shadows).as_ref(),
                    INDEXED_HDR_WGSL,
                    concat!(
                        include_str!("../viewport/reprojection.wgsl"),
                        include_str!("../viewport/temporal/settings.wgsl"),
                        include_str!("../viewport/temporal/motion.wgsl"),
                        include_str!("indexed_motion.wgsl"),
                    ),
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
            cameras: [None, None],
        }
    }
}

impl Camera {
    fn new(device: &wgpu::Device, indirect: bool) -> Self {
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let uniform = wgpu::BufferBindingType::Uniform;
        let mut entries = vec![
            scene_uniform(),
            buffer_binding(3, storage, Stage::VERTEX),
            buffer_binding(4, uniform, Stage::VERTEX_FRAGMENT),
            texture_binding(
                5,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2,
            ),
            buffer_binding(6, uniform, Stage::VERTEX),
        ];
        if indirect {
            entries.extend([1, 2].map(|binding| buffer_binding(binding, storage, Stage::VERTEX)));
        }
        Self {
            layout: bind_layout(device, "Indexed HDR motion layout", &entries),
            inputs: None,
            shades: [None, None],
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
                (4, input.settings.as_entire_binding()),
                (5, BindingResource::TextureView(depth)),
                (6, previous_clip.as_entire_binding()),
            ];
            if let Some([instances, visible]) = storage {
                entries.extend([
                    (1, instances.as_entire_binding()),
                    (2, visible.as_entire_binding()),
                ]);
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
        }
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
