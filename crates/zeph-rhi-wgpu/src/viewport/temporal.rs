use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use zeph_rhi::{
    AlphaMode, Draw, Extent, Frame, IndexedTransparency, MotionVertex, TEMPORAL_SAMPLES,
    TemporalIndexedHistory, TemporalStage, Vertex, graph::CompiledGraph, ldr_motion_plan,
    temporal_plan_with_visibility,
};

use crate::{
    attachments::{self, DEPTH_FORMAT},
    gpu_errors,
    render::{RenderDevice, VERTEX_ATTRIBUTES, vertex_layout},
    visibility::{IndexedCamera, IndexedTemporalPass},
};

use super::COLOR_USAGE;

mod hdr;
mod hdr_frame;
mod history;
mod integration;
mod layers;
mod motion_display;
mod sprite;
mod surfaces;
mod terrain;
#[cfg(test)]
pub(super) mod tests;

use hdr::HdrResolve;
pub(super) use history::HdrReprojection;
use history::{Geometry, IndexedPose, Sample};
pub(crate) use integration::{PreparedTemporal, TemporalRequest};
use layers::{DecalPass, HudPass, indexed_opaque};

pub(crate) struct EncodedTemporal {
    pub(crate) samples: u8,
    pub(crate) graph: Option<&'static CompiledGraph>,
}
use motion_display::MotionDisplay;
use surfaces::SurfacePass;
pub(super) use surfaces::supported as materials_supported;
use terrain::TerrainPass;

const LINEAR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const JITTER: [[f32; 2]; TEMPORAL_SAMPLES as usize] = [
    [0.0, 0.0],
    [-7.0 / 16.0, 1.0 / 16.0],
    [5.0 / 16.0, 3.0 / 16.0],
    [-5.0 / 16.0, -5.0 / 16.0],
    [3.0 / 16.0, 7.0 / 16.0],
    [0.0, -6.0 / 16.0],
    [-3.0 / 16.0, 5.0 / 16.0],
    [7.0 / 16.0, -5.0 / 16.0],
];

const MOTION_LAYOUT: wgpu::VertexBufferLayout<'_> = wgpu::VertexBufferLayout {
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

pub(super) fn supported(adapter: &wgpu::Adapter, device: &wgpu::Device) -> bool {
    let limits = device.limits();
    limits.max_color_attachments >= 2
        && limits.max_color_attachment_bytes_per_sample
            >= 2 * LINEAR_FORMAT.target_pixel_byte_cost().unwrap()
        && limits.max_bindings_per_bind_group >= 5
        && limits.max_sampled_textures_per_shader_stage >= 3
        && limits.max_inter_stage_shader_variables >= 5
        && limits.max_vertex_buffers >= 2
        && limits.max_vertex_attributes >= 7
        && [LINEAR_FORMAT, DEPTH_FORMAT].into_iter().all(|format| {
            attachments::supports_format(adapter, device, format, |features| {
                features.allowed_usages.contains(COLOR_USAGE)
            })
        })
}

pub(super) struct Input<'a> {
    pub frame: Frame<'a>,
    pub vertices: &'a [MotionVertex],
    pub continuous: bool,
    pub indexed_blend: Option<IndexedTransparency>,
    pub visualize_motion: bool,
}

pub(super) struct HdrInput<'a> {
    pub frame: Frame<'a>,
    pub motion: Option<zeph_rhi::HdrMotion<'a>>,
    pub clip: Mat4,
    pub continuous: bool,
    pub reprojection: HdrReprojection,
    pub visualize_motion: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Settings {
    jitter: [f32; 4],
    extent: [f32; 2],
    history_enabled: u32,
    stationary: u32,
    sample_limit: u32,
    padding: [u32; 3],
}

impl Settings {
    fn new(extent: Extent, [x, y]: [f32; 2], previous: Option<&Sample>, stationary: bool) -> Self {
        let [previous_x, previous_y] = previous.map_or([0.0; 2], |sample| sample.jitter);
        Self {
            jitter: [x, y, previous_x, previous_y],
            extent: [extent.width as f32, extent.height as f32],
            history_enabled: u32::from(previous.is_some()),
            stationary: u32::from(stationary),
            sample_limit: u32::from(TEMPORAL_SAMPLES),
            padding: [0; 3],
        }
    }
}

#[derive(Clone, Copy)]
enum Raster {
    Stream {
        textured: bool,
        count: u32,
        offset: u64,
    },
    Indexed {
        stream_offset: u64,
    },
}

struct History {
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    raster_input: wgpu::BindGroup,
    resolve_input: wgpu::BindGroup,
    present_input: wgpu::BindGroup,
}

pub(crate) struct Temporal {
    raster: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    present: wgpu::RenderPipeline,
    raster_color: wgpu::TextureView,
    motion: wgpu::TextureView,
    history: [History; 2],
    settings: wgpu::Buffer,
    vertices: Option<wgpu::Buffer>,
    surfaces: Option<SurfacePass>,
    sprites: Option<sprite::SpritePass>,
    terrain: Option<TerrainPass>,
    decals: Option<DecalPass>,
    hud: Option<HudPass>,
    indexed: Option<Box<IndexedTemporalPass>>,
    hdr: Option<Box<HdrResolve>>,
    motion_display: Option<MotionDisplay>,
    prior_instance_poses: Vec<[f32; 4]>,
    world_layers: Vec<Vertex>,
    extent: Extent,
    write: usize,
    committed: Option<Sample>,
    pending: Option<Sample>,
    #[cfg(test)]
    timing: Option<crate::timing::Timing>,
}

impl Temporal {
    fn new(
        device: &wgpu::Device,
        extent: Extent,
        depth_copy: bool,
        output_format: wgpu::TextureFormat,
    ) -> Result<Self> {
        gpu_errors(device, "creating viewport temporal resources", || {
            let raster_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport temporal raster shader"),
                source: wgpu::ShaderSource::Wgsl(
                    format!(
                        "{}\n{}",
                        zeph_rhi::SHADER,
                        concat!(
                            include_str!("../../shaders/viewport/reprojection.wgsl"),
                            include_str!("../../shaders/viewport/temporal/settings.wgsl"),
                            include_str!("../../shaders/viewport/temporal/motion.wgsl"),
                            include_str!("../../shaders/viewport/temporal/raster.wgsl"),
                        ),
                    )
                    .into(),
                ),
            });
            let resolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport temporal resolve and present shader"),
                source: wgpu::ShaderSource::Wgsl(
                    concat!(
                        include_str!("../../shaders/viewport/temporal/settings.wgsl"),
                        include_str!("../../shaders/viewport/temporal/resolve.wgsl"),
                    )
                    .into(),
                ),
            });

            let [position, color, _, normal, view] = VERTEX_ATTRIBUTES;
            let raster = pipeline(
                device,
                &raster_shader,
                ("Viewport temporal raster", None),
                ("vs_temporal", "fs_temporal"),
                &[
                    vertex_layout(&[position, color, normal, view]),
                    MOTION_LAYOUT,
                ],
                &[target(LINEAR_FORMAT), target(LINEAR_FORMAT)],
                Some(raster_depth_state()),
            );
            let resolve = pipeline(
                device,
                &resolve_shader,
                ("Viewport temporal resolve", None),
                ("vs_fullscreen", "fs_resolve"),
                &[],
                &[target(LINEAR_FORMAT)],
                None,
            );
            let present = pipeline(
                device,
                &resolve_shader,
                ("Viewport temporal present", None),
                ("vs_fullscreen", "fs_present"),
                &[],
                &[target(output_format)],
                None,
            );

            let raster_color = attachments::attachment(
                device,
                "Viewport jittered color",
                extent,
                LINEAR_FORMAT,
                1,
                COLOR_USAGE,
            );
            let motion = attachments::attachment(
                device,
                "Viewport temporal motion",
                extent,
                LINEAR_FORMAT,
                1,
                COLOR_USAGE,
            );
            let settings = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Viewport temporal settings"),
                size: size_of::<Settings>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let history = std::array::from_fn(|_| {
                let usage = COLOR_USAGE;
                #[cfg(test)]
                let usage = usage | wgpu::TextureUsages::COPY_SRC;
                let color = attachments::attachment(
                    device,
                    "Viewport temporal color history",
                    extent,
                    LINEAR_FORMAT,
                    1,
                    usage,
                );
                let depth = attachments::attachment(
                    device,
                    "Viewport temporal depth history",
                    extent,
                    DEPTH_FORMAT,
                    1,
                    if depth_copy {
                        COLOR_USAGE | wgpu::TextureUsages::COPY_SRC
                    } else {
                        COLOR_USAGE
                    },
                );
                let raster_input = bind(
                    device,
                    &raster,
                    "Viewport temporal raster input",
                    &[texture(2, &depth), uniform(3, &settings)],
                );
                let resolve_input = bind(
                    device,
                    &resolve,
                    "Viewport temporal resolve input",
                    &[
                        texture(0, &raster_color),
                        texture(1, &motion),
                        texture(2, &color),
                        uniform(3, &settings),
                    ],
                );
                let present_input = bind(
                    device,
                    &present,
                    "Viewport temporal present input",
                    &[texture(4, &color)],
                );
                History {
                    color,
                    depth,
                    raster_input,
                    resolve_input,
                    present_input,
                }
            });
            Self {
                raster,
                resolve,
                present,
                raster_color,
                motion,
                history,
                settings,
                vertices: None,
                surfaces: None,
                sprites: None,
                terrain: None,
                decals: None,
                hud: None,
                indexed: None,
                hdr: None,
                motion_display: None,
                prior_instance_poses: Vec::new(),
                world_layers: Vec::new(),
                extent,
                write: 0,
                committed: None,
                pending: None,
                #[cfg(test)]
                timing: None,
            }
        })
    }

    pub(super) fn prepare_materials(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
        visualize_motion: bool,
    ) -> Result<()> {
        render.prepare_material_buffers(frame)?;
        if self.surfaces.is_none() {
            self.surfaces = Some(SurfacePass::new(
                &render.device,
                &self.settings,
                &self.history,
            )?);
        }
        self.surfaces
            .as_mut()
            .unwrap()
            .prepare(render, &self.settings, frame, visualize_motion)
    }

    pub(super) fn prepare_indexed(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
        visualize_motion: bool,
        prior_bases: usize,
    ) -> Result<Option<IndexedTransparency>> {
        self.indexed.get_or_insert_with(Default::default).prepare(
            render,
            frame,
            &self.settings,
            [&self.history[0].depth, &self.history[1].depth],
            visualize_motion,
            prior_bases,
        )
    }

    pub(super) fn prior_indexed_basis_count(&self, visualize_motion: bool) -> usize {
        self.committed
            .as_ref()
            .filter(|sample| sample.visualize_motion == visualize_motion)
            .map_or(0, Sample::indexed_basis_count)
    }

    pub(super) fn indexed_motion_active(&self) -> bool {
        self.indexed.as_ref().is_some_and(|pass| pass.moving())
    }

    pub(super) fn encode(
        &mut self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        input: Input<'_>,
    ) -> Result<EncodedTemporal> {
        self.pending = None;
        let Input {
            frame,
            vertices,
            continuous,
            indexed_blend,
            visualize_motion,
        } = input;
        ensure!(
            (frame.vertices.len() == vertices.len()
                || frame.visibility.is_some()
                    && vertices.is_empty()
                    && !frame.stream_draws().iter().any(indexed_opaque))
                && vertices.len().is_multiple_of(3),
            "temporal vertex streams must have matching complete triangles"
        );
        let blend = if visualize_motion {
            None
        } else if frame.visibility.is_some() {
            indexed_blend
        } else {
            frame
                .draws
                .iter()
                .any(|draw| draw.alpha == AlphaMode::Blend)
                .then_some(IndexedTransparency::Sorted)
        };
        let moving_indexed = frame.visibility.is_some() && self.indexed_motion_active();
        let raster_draws = || {
            frame
                .draws
                .iter()
                .filter(|draw| draw.alpha != AlphaMode::Blend)
        };
        let color_bytes = bytemuck::cast_slice(frame.vertices);
        let motion_bytes = bytemuck::cast_slice(vertices);
        self.prepare_vertex_buffer(
            &render.device,
            (color_bytes.len() + motion_bytes.len()) as u64,
        )?;
        let (geometry, raster) = if let Some(batch) = frame.visibility {
            let previous = self.committed.as_ref().and_then(Sample::indexed_pose);
            (
                Geometry::Indexed(IndexedPose::new(batch, frame.draws, previous)),
                Raster::Indexed {
                    stream_offset: color_bytes.len() as u64,
                },
            )
        } else {
            let count = u32::try_from(vertices.len())?;
            let textured = frame.is_textured();
            let raster_count = if blend.is_some() {
                raster_draws().map(|draw| draw.vertex_count).sum()
            } else {
                count
            };
            (
                Geometry::Stream(raster_count),
                Raster::Stream {
                    textured,
                    count,
                    offset: color_bytes.len() as u64,
                },
            )
        };
        let terrain = self.terrain_appearance(frame);
        let sprites = frame.visibility.and_then(|_| self.sprite_draws(frame));
        let previous = self.committed.as_ref().filter(|sample| {
            continuous
                && sample.terrain == terrain
                && sample.sprites == sprites
                && sample.visualize_motion == visualize_motion
                && match (&geometry, &sample.geometry) {
                    (Geometry::Stream(_), Geometry::Stream(_)) => true,
                    (Geometry::Indexed(now), Geometry::Indexed(old)) => {
                        now.same_geometry(old)
                            && now.lod_view() == old.lod_view()
                            && (!now.has_camera_distances() || now.eye == old.eye)
                            || moving_indexed && now.moving_slots_from(old).is_some()
                    }
                    _ => false,
                }
        });
        let phase = if visualize_motion {
            0
        } else {
            next_phase(previous)
        };
        let samples = next_samples(previous);
        self.prior_instance_poses.clear();
        let mut camera = None;
        let mut indexed_history = TemporalIndexedHistory::None;
        let stationary = if let (Some(batch), Geometry::Indexed(now)) =
            (frame.visibility, &geometry)
        {
            let current = *batch.view.clip_from_world();
            let prior = previous.and_then(Sample::indexed_pose);
            if !matches!(render.indexed_geometry(frame).camera, IndexedCamera::Empty) {
                camera = Some((
                    current,
                    prior.map_or(current, |pose| pose.clip),
                    *batch.view.eye(),
                ));
                indexed_history = if moving_indexed {
                    if let Some((old, previous)) = prior
                        .and_then(|old| now.moving_slots_from(old).map(|previous| (old, previous)))
                    {
                        render.pack_previous_indexed_poses(
                            frame,
                            previous,
                            &old.eye,
                            old.lod_view(),
                            visualize_motion,
                            &mut self.prior_instance_poses,
                        );
                    }
                    if self.prior_instance_poses.is_empty() {
                        TemporalIndexedHistory::ResidentPoses
                    } else {
                        TemporalIndexedHistory::UploadPoses
                    }
                } else {
                    TemporalIndexedHistory::Camera
                };
            }
            prior.is_some_and(|pose| {
                pose.clip == current && &pose.eye == batch.view.eye() && now.same_geometry(pose)
            }) && frame
                .stream_draws()
                .iter()
                .filter(|draw| indexed_opaque(draw))
                .flat_map(vertex_range)
                .all(|i| {
                    let (motion, vertex) = (vertices[i as usize], frame.vertices[i as usize]);
                    motion.history_valid != 0 && vertex.clip_position == motion.previous_clip
                })
        } else {
            previous.is_some_and(|sample| {
                matches!((&sample.geometry, &geometry), (Geometry::Stream(a), Geometry::Stream(b)) if a == b)
            }) && raster_draws().flat_map(vertex_range).all(|i| {
                let (motion, vertex) = (vertices[i as usize], frame.vertices[i as usize]);
                motion.history_valid != 0 && vertex.clip_position == motion.previous_clip
            })
        };
        let settings = Settings::new(
            self.extent,
            JITTER[phase],
            previous,
            stationary && !visualize_motion,
        );
        let current = &self.history[self.write];
        let previous = &self.history[self.write ^ 1];
        let [r, g, b, a] = frame.clear.map(|value| f64::from(value.clamp(0.0, 1.0)));
        let clear = wgpu::Color { r, g, b, a };
        let weighted = blend == Some(IndexedTransparency::Weighted);
        let present_target = if weighted {
            render
                .temporal_weighted_opaque()
                .expect("prepared weighted opaque target")
        } else {
            output
        };
        let visibility = render.visibility_inputs(frame);
        let plan = if visualize_motion {
            ldr_motion_plan(frame, indexed_history, visibility)
        } else {
            temporal_plan_with_visibility(blend, frame, indexed_history, visibility)
        };
        for (stage, _) in plan.steps() {
            match stage {
                TemporalStage::Upload => {
                    render.write_terrain(frame);
                    render
                        .queue
                        .write_buffer(&self.settings, 0, bytemuck::bytes_of(&settings));
                    if let Some((current, previous, eye)) = camera {
                        let indexed = self.indexed.as_ref().unwrap();
                        indexed.write_camera(&render.queue, current, previous, eye);
                        if indexed_history == TemporalIndexedHistory::UploadPoses {
                            indexed.write_poses(&render.queue, &self.prior_instance_poses);
                        }
                    }
                    if blend.is_some() && frame.visibility.is_some() {
                        render.write_temporal_indexed_blend_view(
                            frame,
                            jitter_ndc(phase, self.extent),
                        )?;
                    }
                    if plan.streams().contains(zeph_rhi::VertexStream::Vertices) {
                        let motion = if plan.streams().contains(zeph_rhi::VertexStream::Motion) {
                            motion_bytes
                        } else {
                            &[]
                        };
                        self.write_vertices(&render.queue, color_bytes, motion)?;
                    }
                    render.write_material_vertices(frame, plan.streams());
                }
                TemporalStage::Cull => render.encode_visibility(encoder, frame),
                TemporalStage::Raster => self.encode_raster(render, encoder, frame, clear, &raster),
                TemporalStage::Resolve => fullscreen(
                    encoder,
                    "Viewport temporal resolve",
                    (&self.resolve, &previous.resolve_input),
                    &current.color,
                    self.timestamps(1),
                ),
                TemporalStage::MotionDisplay => self
                    .motion_display
                    .as_ref()
                    .expect("prepared motion visualization")
                    .present(encoder, output, self.write),
                TemporalStage::Present => fullscreen(
                    encoder,
                    "Viewport temporal present",
                    (&self.present, &current.present_input),
                    present_target,
                    self.timestamps(2),
                ),
                TemporalStage::Blend => self.encode_blend(
                    render,
                    encoder,
                    present_target,
                    frame,
                    (&raster, indexed_blend == Some(IndexedTransparency::Sorted)),
                ),
                TemporalStage::WeightedAccumulation => {
                    render.encode_weighted_accumulation(encoder, &current.depth, frame, true)
                }
                TemporalStage::WeightedResolve => render
                    .weighted_targets()
                    .expect("prepared weighted targets")
                    .resolve(encoder, output, None),
                TemporalStage::Overlay => self.encode_overlay(render, encoder, output, frame),
            }
        }
        self.pending = Some(Sample {
            phase,
            jitter: JITTER[phase],
            samples,
            visualize_motion,
            geometry,
            terrain,
            sprites,
        });
        Ok(EncodedTemporal {
            samples,
            graph: Some(plan.graph()),
        })
    }

    pub(crate) fn commit(&mut self) {
        if let Some(sample) = self.pending.take() {
            self.committed = Some(sample);
            self.write ^= 1;
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.committed = None;
        self.pending = None;
    }

    fn encode_raster(
        &self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        frame: Frame<'_>,
        clear: wgpu::Color,
        raster: &Raster,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport temporal raster"),
            color_attachments: &[
                Some(attachments::color_attachment(
                    &self.raster_color,
                    None,
                    clear,
                )),
                Some(attachments::color_attachment(
                    &self.motion,
                    None,
                    wgpu::Color::TRANSPARENT,
                )),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.history[self.write].depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: self.timestamps(0),
            ..Default::default()
        });
        if let Raster::Indexed { stream_offset } = *raster {
            if frame.stream_draws().iter().any(indexed_opaque) {
                self.bind_vertices(&mut pass, stream_offset);
                let first = self.draw_terrain(render, &mut pass, frame);
                for draw in frame
                    .stream_draws()
                    .iter()
                    .filter(|draw| indexed_opaque(draw))
                {
                    if sprite::is_cutout(draw) {
                        self.sprites
                            .as_ref()
                            .expect("prepared temporal Sprites")
                            .draw(render, &mut pass, draw, self.write ^ 1);
                    } else {
                        let range = vertex_range(draw);
                        self.draw_colored(&mut pass, range.start.max(first)..range.end);
                    }
                }
            }
            self.indexed
                .as_ref()
                .unwrap()
                .draw(render, &mut pass, frame, self.write ^ 1);
        } else if let Raster::Stream {
            textured,
            count,
            offset,
        } = *raster
            && count > 0
        {
            self.bind_vertices(&mut pass, offset);
            let first = self.draw_terrain(render, &mut pass, frame);
            if textured {
                let surfaces = self.surfaces.as_ref().unwrap();
                for draw in frame
                    .draws
                    .iter()
                    .filter(|draw| draw.alpha != AlphaMode::Blend)
                {
                    if draw.texture.is_some() {
                        surfaces.draw(render, &mut pass, draw, self.write ^ 1);
                    } else {
                        let range = vertex_range(draw);
                        self.draw_colored(&mut pass, range.start.max(first)..range.end);
                    }
                }
            } else {
                self.draw_colored(&mut pass, first..count);
            }
        }
    }

    fn draw_terrain(
        &self,
        render: &RenderDevice,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
    ) -> u32 {
        frame.terrain.map_or(0, |paint| {
            self.terrain
                .as_ref()
                .expect("prepared Standard temporal terrain pipeline")
                .draw(render, pass, self.write ^ 1, paint.vertices);
            paint.vertices
        })
    }

    fn draw_colored(&self, pass: &mut wgpu::RenderPass<'_>, vertices: std::ops::Range<u32>) {
        if vertices.is_empty() {
            return;
        }
        pass.set_pipeline(&self.raster);
        pass.set_bind_group(0, &self.history[self.write ^ 1].raster_input, &[]);
        pass.draw(vertices, 0..1);
    }

    fn bind_vertices(&self, pass: &mut wgpu::RenderPass<'_>, offset: u64) {
        let buffer = self.vertices.as_ref().unwrap();
        pass.set_vertex_buffer(0, buffer.slice(..offset));
        pass.set_vertex_buffer(1, buffer.slice(offset..));
    }

    fn encode_blend(
        &self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        frame: Frame<'_>,
        (raster, sorted_indexed): (&Raster, bool),
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport temporal transparency"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.history[self.write].depth,
                depth_ops: None,
                stencil_ops: None,
            }),
            ..Default::default()
        });
        match *raster {
            Raster::Indexed { .. } => {
                if let Some(decals) = &self.decals
                    && let Some(vertices) = &self.vertices
                {
                    decals.draw(
                        render,
                        &mut pass,
                        vertices,
                        frame
                            .stream_draws()
                            .iter()
                            .copied()
                            .filter(|draw| draw.is_standard_world_blend()),
                    );
                }
                if sorted_indexed {
                    render.draw_temporal_indexed_blend(&mut pass, frame);
                }
            }
            Raster::Stream { offset, .. } => {
                self.bind_vertices(&mut pass, offset);
                let surfaces = self.surfaces.as_ref().unwrap();
                for draw in frame
                    .draws
                    .iter()
                    .filter(|draw| draw.alpha == AlphaMode::Blend)
                {
                    surfaces.draw(render, &mut pass, draw, self.write ^ 1);
                }
            }
        }
    }

    fn prepare_vertex_buffer(&mut self, device: &wgpu::Device, size: u64) -> Result<()> {
        if size == 0 {
            return Ok(());
        }
        let limit = device.limits().max_buffer_size;
        ensure!(
            size <= limit,
            "viewport temporal vertices exceed GPU buffer limit"
        );
        if self
            .vertices
            .as_ref()
            .is_none_or(|buffer| buffer.size() < size)
        {
            self.vertices = Some(gpu_errors(
                device,
                "allocating viewport temporal vertices",
                || {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("Viewport temporal vertices"),
                        size: size.next_power_of_two().min(limit),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                },
            )?);
        }
        Ok(())
    }

    fn write_vertices(&self, queue: &wgpu::Queue, color: &[u8], motion: &[u8]) -> Result<()> {
        let buffer = self
            .vertices
            .as_ref()
            .expect("prepared temporal vertex buffer");
        let size = wgpu::BufferSize::new((color.len() + motion.len()) as u64)
            .expect("nonempty temporal vertex upload");
        let mut staging = queue
            .write_buffer_with(buffer, 0, size)
            .context("stage temporal vertex streams")?;
        staging.slice(..color.len()).copy_from_slice(color);
        staging.slice(color.len()..).copy_from_slice(motion);
        Ok(())
    }

    fn timestamps(&self, _index: u32) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        #[cfg(test)]
        if let Some(timing) = &self.timing {
            return Some(timing.pass_writes(_index));
        }
        None
    }
}

fn vertex_range(draw: &Draw) -> std::ops::Range<u32> {
    draw.first_vertex..draw.first_vertex + draw.vertex_count
}

fn next_phase(previous: Option<&Sample>) -> usize {
    previous.map_or(0, |sample| (sample.phase + 1) % JITTER.len())
}

fn next_samples(previous: Option<&Sample>) -> u8 {
    previous.map_or(1, |sample| (sample.samples + 1).min(TEMPORAL_SAMPLES))
}

fn jitter_ndc(phase: usize, extent: Extent) -> [f32; 2] {
    offset_ndc(JITTER[phase], extent)
}

fn offset_ndc([x, y]: [f32; 2], extent: Extent) -> [f32; 2] {
    [
        2.0 * x / extent.width as f32,
        -2.0 * y / extent.height as f32,
    ]
}

pub(super) fn depth_copy_supported(render: &RenderDevice) -> bool {
    attachments::supports_format(&render.adapter, &render.device, DEPTH_FORMAT, |features| {
        features
            .allowed_usages
            .contains(wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST)
    })
}

fn target(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

fn raster_depth_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::Greater),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    (label, layout): (&str, Option<&wgpu::PipelineLayout>),
    (vertex, fragment): (&str, &str),
    buffers: &[wgpu::VertexBufferLayout<'_>],
    targets: &[Option<wgpu::ColorTargetState>],
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout,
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
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn texture(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn uniform(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn bind(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    label: &str,
    entries: &[wgpu::BindGroupEntry<'_>],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &pipeline.get_bind_group_layout(0),
        entries,
    })
}

fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    (pipeline, input): (&wgpu::RenderPipeline, &wgpu::BindGroup),
    output: &wgpu::TextureView,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(attachments::color_attachment(
            output,
            None,
            wgpu::Color::BLACK,
        ))],
        timestamp_writes,
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, input, &[]);
    pass.draw(0..3, 0..1);
}
