use anyhow::{Result, ensure};
use zeph_rhi::{
    AlphaMode, AntiAliasing, ClipMotionPlan, ClipMotionStage, Extent, Frame, HdrMotion,
    MotionVertex, clip_motion_plan, graph::CompiledGraph,
};

use crate::{attachments, gpu_errors, render::RenderDevice};

use super::{
    COLOR_USAGE, DISPLAY_FORMAT, TemporalSubmission, ViewportSubmission, WgpuViewport,
    temporal::HdrReprojection,
};

#[cfg(test)]
mod tests;

const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const CLIP_PAIR: wgpu::VertexBufferLayout<'_> = wgpu::VertexBufferLayout {
    array_stride: size_of::<MotionVertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Uint32],
};

pub(super) fn supported(adapter: &wgpu::Adapter, device: &wgpu::Device) -> bool {
    [MOTION_FORMAT, attachments::DEPTH_FORMAT]
        .into_iter()
        .all(|format| {
            attachments::supports_format(adapter, device, format, |features| {
                features.allowed_usages.contains(COLOR_USAGE)
            })
        })
}

pub(super) struct MotionDebug {
    raster: wgpu::RenderPipeline,
    display: wgpu::RenderPipeline,
    vectors: wgpu::TextureView,
    vector_input: wgpu::BindGroup,
    depth: [wgpu::TextureView; 2],
    depth_input: [wgpu::BindGroup; 2],
    history_enabled: wgpu::Buffer,
    write_depth: usize,
    has_history: bool,
    vertices: Option<wgpu::Buffer>,
}

impl MotionDebug {
    pub(super) fn new(device: &wgpu::Device, extent: Extent) -> Result<Self> {
        gpu_errors(device, "creating viewport motion resources", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport motion shader"),
                source: wgpu::ShaderSource::Wgsl(
                    concat!(
                        include_str!("../../shaders/viewport/reprojection.wgsl"),
                        include_str!("../../shaders/viewport/motion.wgsl"),
                        include_str!("../../shaders/viewport/motion_display.wgsl"),
                    )
                    .into(),
                ),
            });
            let raster = pipeline(
                device,
                &shader,
                "Viewport motion vectors",
                ("vs_motion", "fs_motion"),
                &[CLIP_PAIR],
                MOTION_FORMAT,
                Some(wgpu::DepthStencilState {
                    format: attachments::DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
            );
            let display = pipeline(
                device,
                &shader,
                "Viewport motion visualization",
                ("vs_display", "fs_display"),
                &[],
                DISPLAY_FORMAT,
                None,
            );
            let vectors = attachments::attachment(
                device,
                "Viewport motion vectors",
                extent,
                MOTION_FORMAT,
                1,
                vector_usage(),
            );
            let vector_input = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Viewport motion input"),
                layout: &display.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&vectors),
                }],
            });
            let depth = ["Viewport motion depth A", "Viewport motion depth B"].map(|label| {
                attachments::attachment(
                    device,
                    label,
                    extent,
                    attachments::DEPTH_FORMAT,
                    1,
                    COLOR_USAGE,
                )
            });
            let history_enabled = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Viewport motion history validity"),
                size: size_of::<u32>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let depth_layout = raster.get_bind_group_layout(0);
            let depth_input = std::array::from_fn(|index| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Viewport motion history input"),
                    layout: &depth_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&depth[index]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: history_enabled.as_entire_binding(),
                        },
                    ],
                })
            });
            Self {
                raster,
                display,
                vectors,
                vector_input,
                depth,
                depth_input,
                history_enabled,
                write_depth: 0,
                has_history: false,
                vertices: None,
            }
        })
    }

    pub(super) fn invalidate(&mut self) {
        self.has_history = false;
    }

    fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (encoder, output): (&mut wgpu::CommandEncoder, &wgpu::TextureView),
        vertices: &[MotionVertex],
        continuous: bool,
    ) -> Result<&'static ClipMotionPlan> {
        ensure!(
            vertices.len().is_multiple_of(3),
            "incomplete motion triangle"
        );
        let count = u32::try_from(vertices.len())?;
        let plan = clip_motion_plan(count > 0);
        for stage in plan.steps() {
            match stage {
                ClipMotionStage::Upload => {
                    self.upload_vertices(device, queue, bytemuck::cast_slice(vertices))?;
                    let history_enabled = u32::from(self.has_history && continuous);
                    queue.write_buffer(
                        &self.history_enabled,
                        0,
                        bytemuck::bytes_of(&history_enabled),
                    );
                }
                ClipMotionStage::Raster => self.rasterize(encoder, count),
                ClipMotionStage::Display => self.display(encoder, output),
            }
        }
        Ok(plan)
    }

    fn rasterize(&self, encoder: &mut wgpu::CommandEncoder, count: u32) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport motion vectors"),
            color_attachments: &[Some(attachments::color_attachment(
                &self.vectors,
                None,
                wgpu::Color::TRANSPARENT,
            ))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth[self.write_depth],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if count > 0 {
            let buffer = self.vertices.as_ref().unwrap();
            pass.set_pipeline(&self.raster);
            pass.set_bind_group(0, &self.depth_input[self.write_depth ^ 1], &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..count, 0..1);
        }
    }

    fn display(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport motion visualization"),
            color_attachments: &[Some(attachments::color_attachment(
                output,
                None,
                wgpu::Color::BLACK,
            ))],
            ..Default::default()
        });
        pass.set_pipeline(&self.display);
        pass.set_bind_group(0, &self.vector_input, &[]);
        pass.draw(0..3, 0..1);
    }

    fn upload_vertices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: &[u8],
    ) -> Result<()> {
        let size = bytes.len() as u64;
        let limit = device.limits().max_buffer_size;
        ensure!(
            size <= limit,
            "viewport motion vertices exceed GPU buffer limit"
        );
        if self
            .vertices
            .as_ref()
            .is_none_or(|buffer| buffer.size() < size)
        {
            self.vertices = Some(gpu_errors(
                device,
                "allocating viewport motion vertices",
                || {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("Viewport motion vertices"),
                        size: size.next_power_of_two().min(limit),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                },
            )?);
        }
        let buffer = self.vertices.as_ref().unwrap();
        queue.write_buffer(buffer, 0, bytes);
        Ok(())
    }
}

impl WgpuViewport {
    pub fn draw_ldr_motion_debug_with_diagnostics(
        &mut self,
        frame: Frame<'_>,
        vertices: &[MotionVertex],
        continuous: bool,
        sample: Option<u64>,
    ) -> Result<Option<TemporalSubmission>> {
        if frame.lighting.is_some() {
            return Ok(None);
        }
        self.draw_temporal_frame(frame, vertices, None, continuous, sample, true)
    }

    pub fn draw_hdr_motion_debug_with_diagnostics(
        &mut self,
        frame: Frame<'_>,
        motion: Option<HdrMotion<'_>>,
        continuous: bool,
        sample: Option<u64>,
    ) -> Result<Option<TemporalSubmission>> {
        if frame.lighting.is_none() {
            return Ok(None);
        }
        self.draw_temporal_frame(frame, &[], motion, continuous, sample, true)
    }

    pub fn draw_motion_debug_with_diagnostics(
        &mut self,
        vertices: &[MotionVertex],
        continuous: bool,
        sample: Option<u64>,
    ) -> Result<Option<ViewportSubmission>> {
        if self.ascii.is_some() || !self.motion_supported {
            return Ok(None);
        }
        zeph_profile::scope!("wgpu viewport motion encode and submit");
        self.render.release_static_local_shadows();
        let render = &self.render;
        if self.motion.is_none() {
            self.motion = Some(MotionDebug::new(&render.device, self.extent)?);
        }
        let motion = self.motion.as_mut().unwrap();
        let mut encoder = render
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Viewport motion commands"),
            });
        let readback = sample.and_then(|id| {
            self.diagnostics
                .start(&render.device, &render.queue, &mut encoder, false)
                .map(|slot| (id, slot))
        });
        let plan = motion.encode(
            &render.device,
            &render.queue,
            (&mut encoder, &self.targets.color.display),
            vertices,
            continuous,
        )?;
        let gpu_sampled = readback
            .as_ref()
            .is_some_and(|(_, slot)| slot.has_timestamps());
        if let Some((id, slot)) = readback {
            slot.finish(&mut encoder, id, None);
        }
        render.queue.submit([encoder.finish()]);
        motion.write_depth ^= 1;
        motion.has_history = true;
        if let Some(temporal) = &mut self.temporal {
            temporal.invalidate();
        }
        Ok(Some(ViewportSubmission {
            graph: Some(plan.graph()),
            motion_vectors: true,
            draw_calls: usize::from(!vertices.is_empty()) + 1,
            vertices: Some(vertices.len() + 3),
            gpu_sampled,
            ..ViewportSubmission::default()
        }))
    }
}

impl ViewportSubmission {
    pub(super) fn record_scene_motion(
        render: &RenderDevice,
        frame: Frame<'_>,
        (reprojection, motion): (HdrReprojection, Option<HdrMotion<'_>>),
        graph: Option<&'static CompiledGraph>,
        (gpu_sampled, gpu_visibility_sampled): (bool, bool),
    ) -> Self {
        let draws: Vec<_> = frame
            .draws
            .iter()
            .copied()
            .filter(|draw| {
                draw.alpha != AlphaMode::Blend
                    && (frame.lighting.is_none() || draw.lighting_material_bindings().is_some())
            })
            .collect();
        let draw_vertices = draws
            .iter()
            .map(|draw| draw.vertex_count as usize)
            .sum::<usize>();
        let mut report = Self::record(
            Frame {
                draws: &draws,
                vertices: &[],
                ..frame
            },
            frame.visibility.map(|batch| batch.instance_count()),
            render.direct_visibility_index_count(frame),
            render.indexed_shadow_work(frame),
            None,
            AntiAliasing::Off,
            (false, gpu_sampled, false),
        );
        report.indexed_visibility = render.indexed_visibility(frame, None);
        report.graph = graph;
        report.passes = &[];
        report.motion_vectors = true;
        report.gpu_visibility_sampled = gpu_visibility_sampled;
        if let Some(lighting) = frame.lighting {
            let (motion_draws, motion_vertices) = match reprojection {
                HdrReprojection::Camera => (1, 3),
                HdrReprojection::Indexed | HdrReprojection::Mixed => (0, 0),
                HdrReprojection::Stream => {
                    let flat = motion.expect("prepared HDR motion stream").flat;
                    (
                        draws.len() + usize::from(!flat.is_empty()),
                        draw_vertices + flat.len(),
                    )
                }
            };
            let sky = usize::from(lighting.shows_sky());
            let bloom = usize::from(report.bloom_active);
            report.draw_calls = report.draw_calls - bloom + sky + motion_draws;
            report.vertices = report.vertices.map(|vertices| {
                let material_vertices = if frame.visibility.is_none() {
                    draw_vertices
                } else {
                    0
                };
                vertices - 3 * bloom + material_vertices + 3 * sky + motion_vertices
            });
            report.bloom_active = false;
            report.grade_active = false;
        } else if frame.visibility.is_some() {
            if draws.is_empty() && !frame.draws.is_empty() {
                report.draw_calls = 0;
            }
            report.draw_calls += 1;
            report.vertices = report.vertices.map(|vertices| vertices + 3);
        } else {
            let (calls, vertices) = if frame.is_textured() {
                (draws.len(), draw_vertices)
            } else {
                (
                    usize::from(!frame.vertices.is_empty()),
                    frame.vertices.len(),
                )
            };
            report.draw_calls = calls + 1;
            report.vertices = Some(vertices + 3);
        }
        report
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    label: &str,
    (vertex, fragment): (&str, &str),
    buffers: &[wgpu::VertexBufferLayout<'_>],
    format: wgpu::TextureFormat,
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: Default::default(),
        depth_stencil,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn vector_usage() -> wgpu::TextureUsages {
    if cfg!(test) {
        COLOR_USAGE | wgpu::TextureUsages::COPY_SRC
    } else {
        COLOR_USAGE
    }
}
