use anyhow::{Result, ensure};
use wgpu::util::DeviceExt;
use zeph_rhi::{
    AlphaMode, Draw, Frame, HdrMotion, MAX_LIGHTING_VERTICES, MAX_VERTICES, MaterialDetailVertex,
    MotionVertex,
};

use super::{
    DEPTH_FORMAT, DrawGeometry, HDR_FORMAT, Lighting, VERTEX_BUFFERS, bind_layout,
    materials::RADIANCE_VERTEX_BUFFERS, pipeline, texture_binding,
};
use crate::{
    attachments::color_attachment,
    gpu_errors,
    render::{MATERIAL_VERTEX_BUFFERS, VERTEX_ATTRIBUTES, vertex_layout},
};

const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(super) const FLAT_MOTION_BYTES: u64 =
    (MAX_LIGHTING_VERTICES * size_of::<MotionVertex>()) as u64;
const MATERIAL_MOTION_BYTES: u64 = (MAX_VERTICES * size_of::<MotionVertex>()) as u64;
const INDEX_COUNT: u32 = (MAX_LIGHTING_VERTICES / 3 * 3) as u32;
const DEPTH_BINDING: u32 = 4;
const SETTINGS_BINDING: u32 = 5;

pub(super) const MOTION_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<MotionVertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &[
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: std::mem::offset_of!(MotionVertex, previous_clip) as u64,
            shader_location: 5,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint32,
            offset: std::mem::offset_of!(MotionVertex, history_valid) as u64,
            shader_location: 6,
        },
    ],
};

const FLAT_LAYOUT: [wgpu::VertexBufferLayout<'static>; 2] = [
    wgpu::VertexBufferLayout {
        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        ..VERTEX_BUFFERS[0]
    },
    MOTION_LAYOUT,
];

const MATERIAL_LAYOUT: [wgpu::VertexBufferLayout<'static>; 3] = [
    vertex_layout(&[
        VERTEX_ATTRIBUTES[0],
        VERTEX_ATTRIBUTES[1],
        VERTEX_ATTRIBUTES[2],
        VERTEX_ATTRIBUTES[4],
    ]),
    wgpu::VertexBufferLayout {
        array_stride: size_of::<MaterialDetailVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32,
            offset: std::mem::offset_of!(MaterialDetailVertex, alpha_cutoff) as u64,
            shader_location: 8,
        }],
    },
    MOTION_LAYOUT,
];

pub(super) struct HdrVelocity {
    layout: wgpu::BindGroupLayout,
    indices: wgpu::Buffer,
    vertices: wgpu::Buffer,
    flat: Option<wgpu::RenderPipeline>,
    material: Option<wgpu::RenderPipeline>,
    shades: [VelocityShade; 2],
    inputs: Option<Inputs>,
}

#[derive(Default)]
pub(super) struct VelocityShade {
    pub(super) flat: Option<wgpu::RenderPipeline>,
    pub(super) material: Option<wgpu::RenderPipeline>,
    pub(super) material_radiance: Option<wgpu::RenderPipeline>,
}

struct Inputs {
    settings: wgpu::Buffer,
    depths: [wgpu::TextureView; 2],
    groups: [wgpu::BindGroup; 2],
}

impl Lighting {
    pub(crate) fn prepare_velocity(
        &mut self,
        device: &wgpu::Device,
        (material_layout, ao, radiance): (Option<&wgpu::BindGroupLayout>, bool, bool),
        motion: HdrMotion<'_>,
        settings: &wgpu::Buffer,
        depths: [&wgpu::TextureView; 2],
    ) -> Result<()> {
        ensure!(
            motion.flat.len() <= MAX_LIGHTING_VERTICES && motion.materials.len() <= MAX_VERTICES,
            "HDR velocity stream exceeds supported capacity"
        );
        if self.velocity.is_none() {
            self.velocity = Some(gpu_errors(
                device,
                "creating HDR temporal velocity buffers",
                || HdrVelocity::new(device),
            )?);
        }
        let velocity = self.velocity.as_mut().unwrap();
        let draws_flat = !motion.flat.is_empty();
        let flat = draws_flat && velocity.flat.is_none();
        let material = material_layout.filter(|_| velocity.material.is_none());
        let shade = &mut velocity.shades[usize::from(ao)];
        let flat_shade = draws_flat && shade.flat.is_none();
        let material_shade = material_layout.filter(|_| shade.material.is_none());
        let material_radiance =
            material_layout.filter(|_| radiance && shade.material_radiance.is_none());
        if flat
            || material.is_some()
            || flat_shade
            || material_shade.is_some()
            || material_radiance.is_some()
        {
            let (new_flat, new_material, solid, textured, textured_radiance) =
                gpu_errors(device, "creating HDR temporal velocity pipelines", || {
                    let shader =
                        velocity_shader(device, self.screen_scale, self.material_decals.is_some());
                    let layouts = [Some(&self.scene_layout), Some(&velocity.layout)];
                    let flat = flat.then(|| {
                        velocity_pipeline(
                            device,
                            &shader,
                            &layouts,
                            ("vs_hdr_flat_velocity", "fs_hdr_flat_velocity"),
                            &FLAT_LAYOUT,
                        )
                    });
                    let material = material.map(|layout| {
                        velocity_pipeline(
                            device,
                            &shader,
                            &[layouts[0], layouts[1], None, Some(layout)],
                            ("vs_hdr_material_velocity", "fs_hdr_material_velocity"),
                            &MATERIAL_LAYOUT,
                        )
                    });
                    let surface = ao.then(|| &self.surface.as_ref().unwrap().layout);
                    let shade_layouts =
                        [Some(&self.scene_layout), Some(&self.shade_layout), surface];
                    let solid = flat_shade.then(|| {
                        pipeline(
                            device,
                            &shader,
                            &shade_layouts,
                            ("vs_lit", &VERTEX_BUFFERS),
                            Some((if ao { "fs_lit_ao" } else { "fs_lit" }, HDR_FORMAT)),
                            true,
                            1,
                        )
                    });
                    let textured = |layout, vertex| {
                        pipeline(
                            device,
                            &shader,
                            &[shade_layouts[0], shade_layouts[1], surface, Some(layout)],
                            vertex,
                            Some((
                                if ao {
                                    "fs_hdr_material_ao"
                                } else {
                                    "fs_hdr_material"
                                },
                                HDR_FORMAT,
                            )),
                            true,
                            1,
                        )
                    };
                    let material_shade = material_shade.map(|layout| {
                        textured(layout, ("vs_hdr_material", &MATERIAL_VERTEX_BUFFERS))
                    });
                    let material_radiance = material_radiance.map(|layout| {
                        textured(
                            layout,
                            ("vs_hdr_material_radiance", &RADIANCE_VERTEX_BUFFERS),
                        )
                    });
                    (flat, material, solid, material_shade, material_radiance)
                })?;
            if new_flat.is_some() {
                velocity.flat = new_flat;
            }
            if new_material.is_some() {
                velocity.material = new_material;
            }
            if solid.is_some() {
                shade.flat = solid;
            }
            if textured.is_some() {
                shade.material = textured;
            }
            if textured_radiance.is_some() {
                shade.material_radiance = textured_radiance;
            }
        }
        velocity.prepare_inputs(device, settings, depths)?;
        Ok(())
    }

    pub(crate) fn write_velocity(&self, queue: &wgpu::Queue, motion: HdrMotion<'_>) {
        let velocity = self.velocity.as_ref().expect("prepared HDR velocity");
        for (offset, vertices) in [(0, motion.flat), (FLAT_MOTION_BYTES, motion.materials)] {
            if !vertices.is_empty() {
                queue.write_buffer(&velocity.vertices, offset, bytemuck::cast_slice(vertices));
            }
        }
    }

    pub(super) fn velocity_shade(&self, ao: bool) -> &VelocityShade {
        &self
            .velocity
            .as_ref()
            .expect("prepared HDR velocity")
            .shades[usize::from(ao)]
    }

    pub(crate) fn encode_velocity(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: Frame<'_>,
        geometry: &DrawGeometry<'_>,
        (depth, output): (&wgpu::TextureView, &wgpu::TextureView),
        previous: usize,
    ) {
        let velocity = self.velocity.as_ref().expect("prepared HDR velocity");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("HDR temporal velocity"),
            color_attachments: &[Some(color_attachment(
                output,
                None,
                wgpu::Color::TRANSPARENT,
            ))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                // Vulkan tracks the attachment store as a write even with depth writes disabled.
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_index_buffer(velocity.indices.slice(..), wgpu::IndexFormat::Uint16);
        pass.set_bind_group(0, &self.scene_group, &[]);
        let inputs = velocity
            .inputs
            .as_ref()
            .expect("prepared HDR velocity inputs");
        pass.set_bind_group(1, &inputs.groups[previous], &[]);

        // HDR shade keeps the first fragment on depth ties, so equal-depth motion draws run in reverse.
        let materials = frame
            .draws
            .iter()
            .rev()
            .filter_map(|draw| opaque_material(draw).map(|bindings| (draw, bindings)));
        if let Some([detail, _]) = geometry.material_buffers
            && let Some(pipeline) = &velocity.material
        {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, geometry.vertices.slice(..));
            pass.set_vertex_buffer(1, detail.slice(..));
            pass.set_vertex_buffer(2, velocity.vertices.slice(FLAT_MOTION_BYTES..));
            for (draw, bindings) in materials {
                let end = draw.first_vertex + draw.vertex_count;
                pass.set_bind_group(3, geometry.textures.lighting_material(bindings), &[]);
                pass.draw_indexed(INDEX_COUNT - end..INDEX_COUNT - draw.first_vertex, 0, 0..1);
            }
        }
        let flat_count = frame.lighting.unwrap().vertices.len() as u32;
        if flat_count != 0 {
            pass.set_pipeline(velocity.flat.as_ref().expect("prepared flat HDR velocity"));
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_vertex_buffer(1, velocity.vertices.slice(..FLAT_MOTION_BYTES));
            pass.draw_indexed(INDEX_COUNT - flat_count..INDEX_COUNT, 0, 0..1);
        }
    }
}

impl HdrVelocity {
    fn new(device: &wgpu::Device) -> Self {
        let layout = bind_layout(
            device,
            "HDR temporal velocity inputs",
            &[
                texture_binding(
                    DEPTH_BINDING,
                    wgpu::TextureSampleType::Depth,
                    wgpu::TextureViewDimension::D2,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: SETTINGS_BINDING,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        );
        let reverse_indices: Vec<_> = (0..INDEX_COUNT as u16)
            .step_by(3)
            .rev()
            .flat_map(|first| [first, first + 1, first + 2])
            .collect();
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("HDR temporal reverse triangle order"),
            contents: bytemuck::cast_slice(&reverse_indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("HDR temporal velocity vertices"),
            size: FLAT_MOTION_BYTES + MATERIAL_MOTION_BYTES,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            indices,
            vertices,
            flat: None,
            material: None,
            shades: std::array::from_fn(|_| VelocityShade::default()),
            inputs: None,
        }
    }

    fn prepare_inputs(
        &mut self,
        device: &wgpu::Device,
        settings: &wgpu::Buffer,
        depths: [&wgpu::TextureView; 2],
    ) -> Result<()> {
        if self.inputs.as_ref().is_some_and(|inputs| {
            &inputs.settings == settings && inputs.depths.each_ref() == depths
        }) {
            return Ok(());
        }
        self.inputs = Some(gpu_errors(
            device,
            "binding HDR temporal velocity inputs",
            || Inputs {
                settings: settings.clone(),
                depths: depths.map(Clone::clone),
                groups: depths.map(|depth| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("HDR temporal velocity inputs"),
                        layout: &self.layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: DEPTH_BINDING,
                                resource: wgpu::BindingResource::TextureView(depth),
                            },
                            wgpu::BindGroupEntry {
                                binding: SETTINGS_BINDING,
                                resource: settings.as_entire_binding(),
                            },
                        ],
                    })
                }),
            },
        )?);
        Ok(())
    }
}

pub(crate) fn opaque_material(draw: &Draw) -> Option<zeph_rhi::LightingMaterialBindings> {
    (draw.alpha != AlphaMode::Blend)
        .then(|| draw.lighting_material_bindings())
        .flatten()
}

fn velocity_shader(
    device: &wgpu::Device,
    screen_scale: Option<u32>,
    material_decals: bool,
) -> wgpu::ShaderModule {
    let temporal = concat!(
        include_str!("../../shaders/viewport/reprojection.wgsl"),
        include_str!("../../shaders/viewport/temporal/settings.wgsl"),
        include_str!("../../shaders/viewport/temporal/motion.wgsl"),
        include_str!("../../shaders/lighting/velocity.wgsl"),
    );
    let lighting = super::lighting_source(screen_scale, false, material_decals)
        .replace("/* invariant with HDR velocity */", "@invariant");
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("HDR temporal velocity shader"),
        source: wgpu::ShaderSource::Wgsl(format!("{lighting}\n{temporal}").into()),
    })
}

fn velocity_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    (vertex, fragment): (&str, &str),
    buffers: &[wgpu::VertexBufferLayout<'_>],
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("HDR temporal velocity"),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("HDR temporal velocity"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Equal),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: MOTION_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
