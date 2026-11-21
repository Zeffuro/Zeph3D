use anyhow::{Result, bail};
use zeph_rhi::{
    ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS, ENVIRONMENT_LEVELS, ENVIRONMENT_WIDTH, Extent, Frame,
    LIGHTING_SHADER, LightingFrame, LightingStage, LightingUniforms, LightingVertex,
    MAX_LIGHTING_VERTICES, SHADOW_SIZE, TONEMAP_SHADER, environment_bytes, lighting_steps,
};

use crate::{
    attachments::{DEPTH_FORMAT, HDR_FORMAT, attachment, color_attachment},
    gpu_errors,
    timing::Timing,
};

const SAMPLED_ATTACHMENT: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

pub(super) struct Lighting {
    uniforms: wgpu::Buffer,
    vertices: wgpu::Buffer,
    scene_group: wgpu::BindGroup,
    shade_group: wgpu::BindGroup,
    resolve_layout: wgpu::BindGroupLayout,
    shadow_map: wgpu::TextureView,
    shadow: wgpu::RenderPipeline,
    shade: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    targets: Targets,
}

struct Targets {
    extent: Extent,
    hdr: wgpu::TextureView,
    multisampled: Option<wgpu::TextureView>,
    resolve_group: wgpu::BindGroup,
}

impl Lighting {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        extent: Extent,
        color_format: wgpu::TextureFormat,
        samples: u32,
    ) -> Result<Self> {
        gpu_errors(device, "creating wgpu lighting resources", || {
            let scene_layout = bind_layout(
                device,
                "Lighting scene layout",
                &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            size_of::<LightingUniforms>() as u64
                        ),
                    },
                    count: None,
                }],
            );
            let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lighting uniforms"),
                size: size_of::<LightingUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let scene_group = bind_group(
                device,
                "Lighting scene",
                &scene_layout,
                &[uniforms.as_entire_binding()],
            );
            let vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lighting vertices"),
                size: (MAX_LIGHTING_VERTICES * size_of::<LightingVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let shadow_map = attachment(
                device,
                "Directional shadow map",
                Extent {
                    width: SHADOW_SIZE,
                    height: SHADOW_SIZE,
                },
                DEPTH_FORMAT,
                1,
                SAMPLED_ATTACHMENT,
            );
            let depth = wgpu::TextureSampleType::Depth;
            let shade_layout = bind_layout(
                device,
                "Lighting shade layout",
                &[
                    texture_binding(0, depth, wgpu::TextureViewDimension::D2),
                    texture_binding(
                        1,
                        wgpu::TextureSampleType::Float { filterable: true },
                        wgpu::TextureViewDimension::D2Array,
                    ),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            );
            let environment = upload_environment(device, queue);
            let environment_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Lighting environment sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });
            let shade_group = bind_group(
                device,
                "Lighting shade textures",
                &shade_layout,
                &[
                    wgpu::BindingResource::TextureView(&shadow_map),
                    wgpu::BindingResource::TextureView(&environment),
                    wgpu::BindingResource::Sampler(&environment_sampler),
                ],
            );
            let resolve_layout = bind_layout(
                device,
                "Lighting resolve layout",
                &[
                    texture_binding(
                        0,
                        wgpu::TextureSampleType::Float { filterable: false },
                        wgpu::TextureViewDimension::D2,
                    ),
                    texture_binding(1, depth, wgpu::TextureViewDimension::D2),
                ],
            );
            let targets = Targets::new(device, extent, &shadow_map, &resolve_layout, samples);
            let geometry = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Lighting geometry shader"),
                source: wgpu::ShaderSource::Wgsl(LIGHTING_SHADER.into()),
            });
            let tonemap = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Lighting tone-map shader"),
                source: wgpu::ShaderSource::Wgsl(TONEMAP_SHADER.into()),
            });
            let attributes = wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32
            ];
            let buffers = [wgpu::VertexBufferLayout {
                array_stride: size_of::<LightingVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            }];
            let shadow = pipeline(
                device,
                &geometry,
                &[Some(&scene_layout)],
                ("vs_shadow", &buffers),
                None,
                true,
                1,
            );
            let shade = pipeline(
                device,
                &geometry,
                &[Some(&scene_layout), Some(&shade_layout)],
                ("vs_lit", &buffers),
                Some(("fs_lit", HDR_FORMAT)),
                true,
                samples,
            );
            let resolve = pipeline(
                device,
                &tonemap,
                &[Some(&scene_layout), Some(&resolve_layout)],
                ("vs_resolve", &[]),
                Some(("fs_resolve", color_format)),
                false,
                1,
            );
            queue.submit([]);
            Self {
                uniforms,
                vertices,
                scene_group,
                shade_group,
                resolve_layout,
                shadow_map,
                shadow,
                shade,
                resolve,
                targets,
            }
        })
    }

    pub(super) fn resize(
        &mut self,
        device: &wgpu::Device,
        extent: Extent,
        samples: u32,
    ) -> Result<()> {
        if self.targets.extent != extent {
            self.targets = gpu_errors(device, "resizing wgpu lighting targets", || {
                Targets::new(
                    device,
                    extent,
                    &self.shadow_map,
                    &self.resolve_layout,
                    samples,
                )
            })?;
        }
        Ok(())
    }

    pub(super) fn write(&self, queue: &wgpu::Queue, lighting: LightingFrame<'_>) {
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&lighting.uniforms));
        queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(lighting.vertices));
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
        timing: Option<&Timing>,
        offscreen: bool,
    ) -> Result<()> {
        let vertices = frame
            .lighting
            .expect("lighting frame was uploaded")
            .vertices
            .len() as u32;
        let [r, g, b, a] = frame.clear.map(f64::from);
        let clear = wgpu::Color { r, g, b, a };
        for (stage, _) in lighting_steps(offscreen) {
            let (label, index, pipeline, color, depth, group) = match stage {
                LightingStage::Shadow => (
                    "Directional shadow",
                    0,
                    &self.shadow,
                    None,
                    Some(depth_attachment(&self.shadow_map, wgpu::StoreOp::Store)),
                    None,
                ),
                LightingStage::Shade => (
                    "HDR shade",
                    1,
                    &self.shade,
                    Some(color_attachment(
                        &self.targets.hdr,
                        self.targets.multisampled.as_ref(),
                        clear,
                    )),
                    Some(depth_attachment(depth, wgpu::StoreOp::Discard)),
                    Some(&self.shade_group),
                ),
                LightingStage::ToneMap => (
                    "HDR resolve",
                    2,
                    &self.resolve,
                    Some(color_attachment(output, None, wgpu::Color::BLACK)),
                    None,
                    Some(&self.targets.resolve_group),
                ),
                LightingStage::Readback if offscreen => return Ok(()),
                LightingStage::Present if !offscreen => return Ok(()),
                LightingStage::Readback | LightingStage::Present => {
                    bail!("unexpected wgpu lighting graph output stage")
                }
            };
            let colors = [color];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: if colors[0].is_some() { &colors } else { &[] },
                depth_stencil_attachment: depth,
                timestamp_writes: timing.map(|timing| timing.pass_writes(index)),
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.scene_group, &[]);
            if let Some(group) = group {
                pass.set_bind_group(1, group, &[]);
            }
            if stage == LightingStage::ToneMap {
                pass.draw(0..3, 0..1);
            } else {
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.draw(0..vertices, 0..1);
            }
        }
        bail!("wgpu lighting graph is missing an output stage")
    }
}

impl Targets {
    fn new(
        device: &wgpu::Device,
        extent: Extent,
        shadow_map: &wgpu::TextureView,
        resolve_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        let hdr = attachment(
            device,
            "Lighting HDR color",
            extent,
            HDR_FORMAT,
            1,
            SAMPLED_ATTACHMENT,
        );
        let multisampled = (samples > 1).then(|| {
            attachment(
                device,
                "Lighting multisampled HDR color",
                extent,
                HDR_FORMAT,
                samples,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
        });
        let resolve_group = bind_group(
            device,
            "Lighting resolve textures",
            resolve_layout,
            &[
                wgpu::BindingResource::TextureView(&hdr),
                wgpu::BindingResource::TextureView(shadow_map),
            ],
        );
        Self {
            extent,
            hdr,
            multisampled,
            resolve_group,
        }
    }
}

fn upload_environment(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Lighting environment maps"),
        size: extent_3d(ENVIRONMENT_WIDTH, ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS),
        mip_level_count: ENVIRONMENT_LEVELS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for level in 0..ENVIRONMENT_LEVELS {
        let width = (ENVIRONMENT_WIDTH >> level).max(1);
        let height = (ENVIRONMENT_HEIGHT >> level).max(1);
        for layer in 0..ENVIRONMENT_LAYERS {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &environment_bytes(layer, level),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                extent_3d(width, height, 1),
            );
        }
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn extent_3d(width: u32, height: u32, depth_or_array_layers: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers,
    }
}

fn texture_binding(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn bind_layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

fn bind_group(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    bindings: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = bindings
        .iter()
        .cloned()
        .enumerate()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource,
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    (vertex_entry, buffers): (&str, &[wgpu::VertexBufferLayout<'_>]),
    fragment: Option<(&str, wgpu::TextureFormat)>,
    depth: bool,
    samples: u32,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(vertex_entry),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    let targets = fragment.map(|(_, format)| wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vertex_entry),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: depth.then_some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: fragment.map(|(entry, _)| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: std::slice::from_ref(&targets),
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn depth_attachment(
    view: &wgpu::TextureView,
    store: wgpu::StoreOp,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(0.0),
            store,
        }),
        stencil_ops: None,
    }
}
