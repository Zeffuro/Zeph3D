use anyhow::{Context, Result};
use wgpu::{BindingResource, BufferUsages as Usage, ShaderStages as Stage};
use zeph_rhi::{
    AlphaMode, Extent, Frame, IndexedTransparency, MATERIAL_SHADER, VISIBILITY_MATERIAL_SHADER,
    VisibilityInstance,
};

use super::{
    INDEXED_BASIS_BUFFERS, INDEXED_MATERIAL_BUFFERS, INDEXED_PLAIN_BUFFERS, IndexedCamera, buffer,
    index_count, material::bind_textures, temporal_cull_view,
};
use crate::{
    attachments::{DEPTH_FORMAT, HDR_FORMAT},
    gpu_errors,
    render::{RenderDevice, temporal_pose_capacity},
};

type Matrix = [[f32; 4]; 4];
type Storage<'a> = Option<[&'a wgpu::Buffer; 2]>;
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Camera {
    current: Matrix,
    previous: Matrix,
    eye: [f32; 4],
}
const STATIC_POSE: &str = "fn indexed_prior_world(_local: vec3f, current: vec3f, _slot: u32) -> vec4f { return vec4f(current, 1.0); }";

#[derive(Default)]
pub(crate) struct IndexedTemporalPass {
    camera: Option<wgpu::Buffer>,
    shaders: [Option<wgpu::ShaderModule>; 2],
    inputs: [Option<Inputs>; 4],
    pipelines: [[Option<wgpu::RenderPipeline>; 2]; 10],
    poses: Option<wgpu::Buffer>,
    moving: bool,
}

impl IndexedTemporalPass {
    pub(crate) fn supported(
        render: &RenderDevice,
        frame: Frame<'_>,
        visualize_motion: bool,
    ) -> bool {
        let Some(batch) = frame.visibility else {
            return false;
        };
        let limits = render.device.limits();
        let indirect = render.uses_visibility_compute(frame);
        let textured = !frame.draws.is_empty();
        let blended = !visualize_motion
            && frame
                .draws
                .iter()
                .any(|draw| draw.alpha == AlphaMode::Blend);
        limits.max_bind_groups >= 4
            && (indirect
                || batch.instance_count() as u64 * size_of::<VisibilityInstance>() as u64
                    <= limits.max_buffer_size)
            && (!textured
                || (limits.max_inter_stage_shader_variables >= 10
                    && limits.max_vertex_attributes >= if indirect && !blended { 9 } else { 11 }
                    && limits.max_bindings_per_bind_group >= 6
                    && limits.max_sampled_textures_per_shader_stage >= 6
                    && limits.max_samplers_per_shader_stage >= 5))
    }

    pub(crate) fn prepare(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
        settings: &wgpu::Buffer,
        previous_depths: [&wgpu::TextureView; 2],
        visualize_motion: bool,
        prior_bases: usize,
    ) -> Result<Option<IndexedTransparency>> {
        let mut batch = frame.visibility.unwrap();
        let texture = previous_depths[0].texture();
        let extent = Extent {
            width: texture.width(),
            height: texture.height(),
        };
        if !visualize_motion {
            batch.view = temporal_cull_view(batch.view, extent)?;
        }
        let mode = render.prepare_temporal_visibility(
            extent,
            Frame {
                visibility: Some(batch),
                ..frame
            },
            visualize_motion,
        )?;
        self.moving = render.indexed_pose_motion_supported(frame, prior_bases != 0);
        let (storage, basis) = match render.indexed_geometry(frame).camera {
            IndexedCamera::Indirect { storage, .. } => (Some(storage), false),
            IndexedCamera::Direct { basis, .. } => (None, basis.is_some()),
            IndexedCamera::Empty => return Ok(mode),
        };

        let device = &render.device;
        if self.moving {
            let capacity = temporal_pose_capacity(device, batch.instance_count() + 3 * prior_bases)
                .context("indexed temporal poses exceed wgpu limits")?;
            if self
                .poses
                .as_ref()
                .is_none_or(|buffer| buffer.size() < capacity)
            {
                self.poses = Some(gpu_errors(
                    device,
                    "creating indexed temporal poses",
                    || {
                        buffer(
                            device,
                            "Indexed temporal previous poses",
                            capacity,
                            Usage::STORAGE | Usage::COPY_DST,
                        )
                    },
                )?);
                self.inputs[2..].fill_with(|| None);
            }
        }
        if self.camera.is_none() {
            self.camera = Some(gpu_errors(
                device,
                "creating indexed temporal camera",
                || {
                    buffer(
                        device,
                        "Indexed temporal camera",
                        size_of::<Camera>() as u64,
                        Usage::UNIFORM | Usage::COPY_DST,
                    )
                },
            )?);
        }
        let camera = self.camera.as_ref().unwrap();
        let indirect = storage.is_some();
        let poses = self.poses.as_ref().filter(|_| self.moving);
        let input = &mut self.inputs[input_index(indirect, self.moving)];
        if input.as_ref().is_none_or(|current| {
            current.settings != *settings
                || current.depths.each_ref() != previous_depths
                || current.storage.as_ref().map(|buffers| buffers.each_ref()) != storage
        }) {
            *input = Some(gpu_errors(
                device,
                "binding indexed temporal inputs",
                || Inputs::new(device, camera, settings, previous_depths, storage, poses),
            )?);
        }
        let input = input.as_ref().unwrap();
        let textured = !frame.draws.is_empty();
        let slots = &mut self.pipelines[pipeline_index(textured, indirect, self.moving, basis)];
        let shader = &mut self.shaders[usize::from(self.moving)];
        for (masked, slot) in [false, true].into_iter().zip(slots) {
            let needed = (!textured && !masked)
                || frame
                    .draws
                    .iter()
                    .any(|draw| draw.alpha != AlphaMode::Blend && draw.alpha.is_masked() == masked);
            if slot.is_some() || !needed {
                continue;
            }
            if shader.is_none() {
                let pose_shader = if self.moving {
                    include_str!("../../shaders/visibility/temporal_poses.wgsl")
                } else {
                    STATIC_POSE
                };
                *shader = Some(gpu_errors(
                    device,
                    "creating indexed temporal shader",
                    || {
                        device.create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("Indexed temporal shader"),
                            source: wgpu::ShaderSource::Wgsl(
                                [
                                    MATERIAL_SHADER,
                                    VISIBILITY_MATERIAL_SHADER,
                                    concat!(
                                        include_str!("../../shaders/viewport/reprojection.wgsl"),
                                        include_str!(
                                            "../../shaders/viewport/temporal/settings.wgsl"
                                        ),
                                        include_str!("../../shaders/viewport/temporal/motion.wgsl"),
                                        include_str!("../../shaders/visibility/temporal.wgsl"),
                                    ),
                                    pose_shader,
                                ]
                                .join("\n")
                                .into(),
                            ),
                        })
                    },
                )?);
            }
            let maps = if textured {
                let texture = render.textures.layout().clone();
                let detail = render.textures.detail_layout(device)?.clone();
                [Some(texture.clone()), Some(texture), Some(detail)]
            } else {
                [None, None, None]
            };
            *slot = Some(gpu_errors(
                device,
                "creating indexed temporal raster",
                || {
                    let [base, metal, detail] = maps.each_ref().map(Option::as_ref);
                    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("Indexed temporal pipeline layout"),
                        bind_group_layouts: &[base, metal, detail, Some(&input.layout)],
                        immediate_size: 0,
                    });
                    pipeline(
                        device,
                        shader.as_ref().unwrap(),
                        &layout,
                        (textured, indirect, masked, basis),
                    )
                },
            )?);
        }
        Ok(mode)
    }

    pub(crate) fn write_camera(
        &self,
        queue: &wgpu::Queue,
        current: Matrix,
        previous: Matrix,
        eye: [f32; 4],
    ) {
        let camera = self
            .camera
            .as_ref()
            .expect("prepared indexed temporal camera");
        queue.write_buffer(
            camera,
            0,
            bytemuck::bytes_of(&Camera {
                current,
                previous,
                eye,
            }),
        );
    }

    pub(crate) fn moving(&self) -> bool {
        self.moving
    }

    pub(crate) fn write_poses(&self, queue: &wgpu::Queue, poses: &[[f32; 4]]) {
        if let Some(buffer) = self.poses.as_ref().filter(|_| !poses.is_empty()) {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(poses));
        }
    }

    pub(crate) fn draw(
        &self,
        render: &RenderDevice,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
        previous: usize,
    ) {
        let geometry = render.indexed_geometry(frame);
        let (indirect, basis) = match geometry.camera {
            IndexedCamera::Indirect { .. } => (true, false),
            IndexedCamera::Direct {
                instances, basis, ..
            } => {
                pass.set_vertex_buffer(1, instances.slice(..));
                if let Some(basis) = basis {
                    pass.set_vertex_buffer(2, basis.slice(..));
                }
                (false, basis.is_some())
            }
            IndexedCamera::Empty => return,
        };
        let textured = !frame.draws.is_empty();
        let pipelines = &self.pipelines[pipeline_index(textured, indirect, self.moving, basis)];
        let inputs = self.inputs[input_index(indirect, self.moving)]
            .as_ref()
            .unwrap();
        geometry.bind_mesh(pass);
        pass.set_bind_group(3, &inputs.groups[previous], &[]);
        if textured {
            for (range, &draw) in frame.draws.iter().enumerate() {
                if draw.alpha == AlphaMode::Blend {
                    continue;
                }
                pass.set_pipeline(
                    pipelines[usize::from(draw.alpha.is_masked())]
                        .as_ref()
                        .unwrap(),
                );
                bind_textures(pass, geometry.textures, draw);
                geometry
                    .camera
                    .draw(pass, range, draw.first_vertex, draw.vertex_count);
            }
        } else {
            pass.set_pipeline(pipelines[0].as_ref().unwrap());
            geometry
                .camera
                .draw(pass, 0, 0, index_count(frame.visibility.unwrap()) as u32);
        }
    }
}

fn input_index(indirect: bool, moving: bool) -> usize {
    2 * usize::from(moving) + usize::from(indirect)
}

fn pipeline_index(textured: bool, indirect: bool, moving: bool, basis: bool) -> usize {
    if basis {
        8 + usize::from(moving)
    } else {
        4 * usize::from(textured) + input_index(indirect, moving)
    }
}

struct Inputs {
    layout: wgpu::BindGroupLayout,
    groups: [wgpu::BindGroup; 2],
    settings: wgpu::Buffer,
    depths: [wgpu::TextureView; 2],
    storage: Option<[wgpu::Buffer; 2]>,
}

impl Inputs {
    fn new(
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        settings: &wgpu::Buffer,
        depths: [&wgpu::TextureView; 2],
        storage: Storage<'_>,
        poses: Option<&wgpu::Buffer>,
    ) -> Self {
        let storage_type = buffer_binding(wgpu::BufferBindingType::Storage { read_only: true });
        let types = [
            (
                Stage::VERTEX,
                buffer_binding(wgpu::BufferBindingType::Uniform),
            ),
            (
                Stage::VERTEX_FRAGMENT,
                buffer_binding(wgpu::BufferBindingType::Uniform),
            ),
            (
                Stage::FRAGMENT,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
            (Stage::VERTEX, storage_type),
            (Stage::VERTEX, storage_type),
        ];
        let entries: [_; 5] = std::array::from_fn(|binding| {
            let (visibility, ty) = types[binding];
            wgpu::BindGroupLayoutEntry {
                binding: binding as u32,
                visibility,
                ty,
                count: None,
            }
        });
        let count = if storage.is_some() { 5 } else { 3 };
        let mut layout_entries = entries[..count].to_vec();
        if poses.is_some() {
            layout_entries.push(wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: Stage::VERTEX,
                ty: storage_type,
                count: None,
            });
        }
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Indexed temporal input layout"),
            entries: &layout_entries,
        });
        let groups = depths.map(|depth| {
            let resources = [
                camera.as_entire_binding(),
                settings.as_entire_binding(),
                BindingResource::TextureView(depth),
                storage.map_or_else(
                    || camera.as_entire_binding(),
                    |[instances, _]| instances.as_entire_binding(),
                ),
                storage.map_or_else(
                    || camera.as_entire_binding(),
                    |[_, visible]| visible.as_entire_binding(),
                ),
            ];
            let mut binding = 0;
            let entries = resources.map(|resource| {
                let entry = wgpu::BindGroupEntry { binding, resource };
                binding += 1;
                entry
            });
            let mut entries = entries[..count].to_vec();
            if let Some(poses) = poses {
                entries.push(wgpu::BindGroupEntry {
                    binding: 5,
                    resource: poses.as_entire_binding(),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Indexed temporal raster inputs"),
                layout: &layout,
                entries: &entries,
            })
        });
        Self {
            layout,
            groups,
            settings: settings.clone(),
            depths: depths.map(Clone::clone),
            storage: storage.map(|buffers| buffers.map(Clone::clone)),
        }
    }
}

fn buffer_binding(ty: wgpu::BufferBindingType) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    (textured, indirect, masked, basis): (bool, bool, bool, bool),
) -> wgpu::RenderPipeline {
    let (vertex, buffers) = match (textured, indirect, basis) {
        (_, _, true) => ("vs_temporal_material_basis", &INDEXED_BASIS_BUFFERS[..]),
        (false, false, false) => ("vs_temporal_indexed_direct", &INDEXED_PLAIN_BUFFERS[..2]),
        (false, true, false) => ("vs_temporal_indexed_indirect", &INDEXED_PLAIN_BUFFERS[..1]),
        (true, false, false) => (
            "vs_temporal_material_direct",
            &INDEXED_MATERIAL_BUFFERS[..2],
        ),
        (true, true, false) => (
            "vs_temporal_material_indirect",
            &INDEXED_MATERIAL_BUFFERS[..1],
        ),
    };
    let fragment = if textured {
        "fs_temporal_indexed_material"
    } else {
        "fs_temporal_indexed"
    };
    let mask_constant = [("indexed_masked", f64::from(u8::from(masked)))];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Indexed temporal raster"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: if textured { &mask_constant } else { &[] },
                ..Default::default()
            },
            targets: &[Some(HDR_FORMAT.into()), Some(HDR_FORMAT.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}
