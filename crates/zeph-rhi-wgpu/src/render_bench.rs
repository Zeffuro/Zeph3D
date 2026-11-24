use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use wgpu::util::DeviceExt;
use zeph_rhi::render_bench::{SHADER, Sample, UNIFORM_SIZE, UNIFORM_STRIDE, Workload};

use crate::{gpu_errors, new_instance, request_adapter};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const ENCODER: wgpu::CommandEncoderDescriptor<'static> = wgpu::CommandEncoderDescriptor {
    label: Some("Render benchmark"),
};

pub struct WgpuRenderBench {
    workload: Workload,
    adapter: String,
    driver: String,
    device: wgpu::Device,
    queue: wgpu::Queue,
    shader: wgpu::ShaderModule,
    bindings: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    uniforms: wgpu::Buffer,
    image: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
}

impl WgpuRenderBench {
    pub fn new(workload: Workload, validation: bool) -> Result<Self> {
        let instance = new_instance(
            wgpu::InstanceDescriptor::new_without_display_handle(),
            validation,
        )?;
        let adapter = request_adapter(&instance, None)?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        ensure!(
            UNIFORM_STRIDE.is_multiple_of(u64::from(
                device.limits().min_uniform_buffer_offset_alignment
            )),
            "wgpu benchmark uniform alignment exceeds the shared stride"
        );
        let extent = workload.extent();
        gpu_errors(&device, "creating wgpu render benchmark resources", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Render benchmark shader"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
            let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Render benchmark binding"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(UNIFORM_SIZE),
                    },
                    count: None,
                }],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Render benchmark pipeline layout"),
                bind_group_layouts: &[Some(&bindings)],
                immediate_size: 0,
            });
            let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Render benchmark uniforms"),
                contents: &workload.uniform_bytes(),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let image = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Render benchmark image"),
                size: wgpu::Extent3d {
                    width: extent.width,
                    height: extent.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = image.create_view(&Default::default());
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Render benchmark readback"),
                size: u64::from(extent.width * extent.height * 4),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            Self {
                workload,
                adapter: format!("{} ({})", info.name, info.backend.to_str()),
                driver: info.driver_info,
                device: device.clone(),
                queue,
                shader,
                bindings,
                layout,
                uniforms,
                image,
                view,
                readback,
            }
        })
    }

    pub fn adapter(&self) -> (&str, &str) {
        (&self.adapter, &self.driver)
    }

    pub fn sample(&self, rotation: u32, verify: bool) -> Result<(Sample, Option<Vec<u8>>)> {
        gpu_errors(&self.device, "running wgpu render benchmark", || {
            let start = Instant::now();
            let pipeline = self.create_pipeline();
            let pipeline_ns = start.elapsed().as_nanos().try_into()?;
            let start = Instant::now();
            let bindings: Vec<_> = (0..self.workload.draws())
                .map(|index| self.create_binding(index, rotation))
                .collect();
            let bindings_ns = start.elapsed().as_nanos().try_into()?;
            let start = Instant::now();
            let command = self.record(&pipeline, &bindings);
            let recording_ns = start.elapsed().as_nanos().try_into()?;
            let pixels = if verify {
                Some(self.read_pixels(command)?)
            } else {
                None
            };
            Ok((
                Sample {
                    pipeline_ns,
                    bindings_ns,
                    recording_ns,
                },
                pixels,
            ))
        })?
    }

    fn create_pipeline(&self) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Render benchmark pipeline"),
                layout: Some(&self.layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
    }

    fn create_binding(&self, index: u32, rotation: u32) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.bindings,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.uniforms,
                    offset: self.workload.offset(index, rotation),
                    size: wgpu::BufferSize::new(UNIFORM_SIZE),
                }),
            }],
        })
    }

    fn record(
        &self,
        pipeline: &wgpu::RenderPipeline,
        bindings: &[wgpu::BindGroup],
    ) -> wgpu::CommandBuffer {
        let mut encoder = self.device.create_command_encoder(&ENCODER);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(crate::attachments::color_attachment(
                    &self.view,
                    None,
                    wgpu::Color::TRANSPARENT,
                ))],
                ..Default::default()
            });
            let extent = self.workload.extent();
            pass.set_viewport(
                0.0,
                0.0,
                extent.width as f32,
                extent.height as f32,
                0.0,
                1.0,
            );
            pass.set_pipeline(pipeline);
            for (index, binding) in bindings.iter().enumerate() {
                let (x, y) = Workload::coordinate(index as u32);
                pass.set_scissor_rect(x, y, 1, 1);
                pass.set_bind_group(0, binding, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        encoder.finish()
    }

    fn read_pixels(&self, render: wgpu::CommandBuffer) -> Result<Vec<u8>> {
        let mut copy = self.device.create_command_encoder(&ENCODER);
        copy.copy_texture_to_buffer(
            self.image.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.workload.extent().width * 4),
                    rows_per_image: None,
                },
            },
            self.image.size(),
        );
        let submission = self.queue.submit([render, copy.finish()]);
        let slice = self.readback.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let pixels = (|| {
            self.device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })?;
            receiver
                .try_recv()
                .context("missing wgpu render benchmark map result")??;
            Ok(slice.get_mapped_range().to_vec())
        })();
        self.readback.unmap();
        pixels
    }
}
