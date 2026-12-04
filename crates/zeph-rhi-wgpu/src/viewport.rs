use anyhow::{Result, ensure};
use zeph_rhi::{
    AlphaMode, AntiAliasing, Extent, Frame, FrameOutput, HdrMotion, IndexedTransparency,
    MotionVertex, TextureFormat, TextureHandle, TextureUpload, temporal_passes,
};

use crate::{
    ascii::AsciiPass,
    gpu_errors,
    render::{FrameTarget, RenderDevice},
};

#[cfg(test)]
mod ascii_tests;
mod diagnostics;
mod motion;
pub(super) mod premultiply;
mod prepared;
pub(super) mod temporal;
#[cfg(test)]
mod visibility_tests;

use diagnostics::GpuDiagnostics;
pub use diagnostics::{ViewportGpuSample, ViewportSubmission};
pub use prepared::PreparedWgpuViewport;

const DISPLAY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const RENDER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const COLOR_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

pub struct WgpuViewport {
    render: RenderDevice,
    targets: Targets,
    extent: Extent,
    premultiply: Option<wgpu::RenderPipeline>,
    diagnostics: GpuDiagnostics,
    motion_supported: bool,
    motion: Option<motion::MotionDebug>,
    temporal: Option<Box<temporal::Temporal>>,
    ascii: Option<AsciiPass>,
}

pub struct TemporalSubmission {
    pub samples: u8,
    pub diagnostics: Option<ViewportSubmission>,
}

impl WgpuViewport {
    /// The device and its queue must come from the supplied adapter.
    pub fn new(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        extent: Extent,
    ) -> Result<Self> {
        Self::new_with_anti_aliasing(adapter, device, queue, extent, AntiAliasing::Off)
    }

    /// The device and its queue must come from the supplied adapter.
    pub fn new_with_anti_aliasing(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        extent: Extent,
        requested: AntiAliasing,
    ) -> Result<Self> {
        ensure!(
            adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::VIEW_FORMATS)
                && adapter
                    .get_texture_format_features(DISPLAY_FORMAT)
                    .allowed_usages
                    .contains(COLOR_USAGE)
                && adapter
                    .get_texture_format_features(RENDER_FORMAT)
                    .allowed_usages
                    .contains(wgpu::TextureUsages::RENDER_ATTACHMENT),
            "wgpu viewport requires a sampleable RGBA8 target with an sRGB render view"
        );
        let render =
            RenderDevice::with_shared_device(adapter, device, queue, RENDER_FORMAT, requested)?;
        let targets = Targets::new(&render, extent)?;
        Ok(Self {
            render,
            targets,
            extent,
            premultiply: None,
            diagnostics: GpuDiagnostics::default(),
            motion_supported: motion::supported(adapter, device),
            motion: None,
            temporal: None,
            ascii: None,
        })
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn set_ascii(&mut self, enabled: bool) -> Result<()> {
        self.set_ascii_source(enabled.then_some(zeph_rhi::ascii::Source::Color))
    }

    pub fn set_ascii_source(&mut self, source: Option<zeph_rhi::ascii::Source>) -> Result<()> {
        if source != self.ascii.as_ref().map(AsciiPass::source) {
            self.ascii = source
                .map(|source| AsciiPass::new(&self.render, source))
                .transpose()?;
            self.clear_motion();
            self.clear_temporal();
        }
        Ok(())
    }

    /// Returns whether the display view changed and needs to be rebound for sampling.
    pub fn resize(&mut self, extent: Extent) -> Result<bool> {
        if extent == self.extent {
            return Ok(false);
        }
        self.targets = Targets::new(&self.render, extent)?;
        self.extent = extent;
        self.cancel_diagnostics();
        self.clear_motion();
        self.clear_temporal();
        Ok(true)
    }

    /// Replaces the display with motion vectors and advances this view's depth history.
    /// Pass `continuous = false` after a camera cut or scene change.
    pub fn draw_motion_debug(
        &mut self,
        vertices: &[MotionVertex],
        continuous: bool,
    ) -> Result<bool> {
        Ok(self
            .draw_motion_debug_with_diagnostics(vertices, continuous, None)?
            .is_some())
    }

    pub fn clear_motion(&mut self) {
        self.motion = None;
    }

    /// Displays unjittered LDR motion. Indexed frames use an empty motion stream.
    /// The returned flag reports actual history continuity.
    pub fn draw_ldr_motion_debug(
        &mut self,
        frame: Frame<'_>,
        vertices: &[MotionVertex],
        continuous: bool,
    ) -> Result<Option<bool>> {
        Ok(self
            .draw_ldr_motion_debug_with_diagnostics(frame, vertices, continuous, None)?
            .map(|report| report.samples > 1))
    }

    /// Displays unjittered HDR motion. The returned flag reports actual history continuity.
    pub fn draw_hdr_motion_debug(
        &mut self,
        frame: Frame<'_>,
        motion: Option<HdrMotion<'_>>,
        continuous: bool,
    ) -> Result<Option<bool>> {
        Ok(self
            .draw_hdr_motion_debug_with_diagnostics(frame, motion, continuous, None)?
            .map(|report| report.samples > 1))
    }

    /// Reprojects the last temporal frame. Indexed and HDR frames use an empty motion stream.
    pub fn draw_temporal(
        &mut self,
        frame: Frame<'_>,
        vertices: &[MotionVertex],
        continuous: bool,
        sample: Option<u64>,
    ) -> Result<Option<TemporalSubmission>> {
        self.draw_temporal_frame(frame, vertices, None, continuous, sample, false)
    }

    /// Supplies source-matched vertices for HDR geometry. Indexed frames accept flat motion.
    pub fn draw_temporal_hdr_motion(
        &mut self,
        frame: Frame<'_>,
        motion: HdrMotion<'_>,
        continuous: bool,
        sample: Option<u64>,
    ) -> Result<Option<TemporalSubmission>> {
        ensure!(
            frame.lighting.is_some(),
            "HDR motion requires lighting geometry"
        );
        self.draw_temporal_frame(frame, &[], Some(motion), continuous, sample, false)
    }

    fn draw_temporal_frame(
        &mut self,
        frame: Frame<'_>,
        vertices: &[MotionVertex],
        hdr_motion: Option<HdrMotion<'_>>,
        continuous: bool,
        sample: Option<u64>,
        visualize_motion: bool,
    ) -> Result<Option<TemporalSubmission>> {
        if self.ascii.is_some() {
            return Ok(None);
        }
        let render = &mut self.render;
        let request = temporal::TemporalRequest {
            frame,
            vertices,
            hdr_motion,
            continuous,
            visualize_motion,
        };
        let Some(prepared) =
            temporal::PreparedTemporal::prepare(render, &mut self.temporal, self.extent, request)?
        else {
            return Ok(None);
        };
        let temporal = self.temporal.as_mut().unwrap();
        let mut encoder = render
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Viewport temporal commands"),
            });
        let indirect = sample.and_then(|_| render.visibility_indirect_arguments(frame));
        let readback = sample.and_then(|id| {
            self.diagnostics
                .start(
                    &render.device,
                    &render.queue,
                    &mut encoder,
                    indirect.is_some(),
                )
                .map(|slot| (id, slot))
        });
        let output = if visualize_motion {
            &self.targets.color.display
        } else {
            &self.targets.color.render
        };
        let mut shade_submission = None;
        let encoded = prepared.encode(
            temporal,
            render,
            &mut encoder,
            output,
            sample.map(|_| &mut shade_submission),
        )?;
        let gpu_visibility_sampled = readback.is_some() && indirect.is_some();
        let gpu_sampled = readback
            .as_ref()
            .is_some_and(|(_, slot)| slot.has_timestamps());
        if let Some((id, slot)) = readback {
            slot.finish(&mut encoder, id, indirect);
        }
        {
            zeph_profile::scope!("wgpu viewport queue submit");
            render.submit_target(encoder, frame, true)?;
        }
        temporal.commit();
        if let Some(motion) = &mut self.motion {
            motion.invalidate();
        }
        let hdr = frame.lighting.is_some();
        let indexed = frame.visibility.is_some();
        let gpu_visibility = render.uses_visibility_compute(frame);
        let (hdr_motion, reprojection, transparency, indexed_blend, indexed_motion) = (
            prepared.hdr_motion,
            prepared.reprojection,
            prepared.transparency,
            prepared.indexed_blend,
            prepared.indexed_motion,
        );
        Ok(Some(TemporalSubmission {
            samples: encoded.samples,
            diagnostics: sample.map(|_| {
                if visualize_motion {
                    return ViewportSubmission::record_scene_motion(
                        render,
                        frame,
                        (reprojection, hdr_motion),
                        encoded.graph,
                        (gpu_sampled, gpu_visibility_sampled),
                    );
                }
                let mut base = ViewportSubmission::record(
                    frame,
                    frame.visibility.map(|batch| batch.instance_count()),
                    render.direct_visibility_index_count(frame),
                    hdr.then(|| render.indexed_shadow_work(frame)).flatten(),
                    transparency.and_then(|mode| render.indexed_blend_work_for_mode(frame, mode)),
                    AntiAliasing::Off,
                    (false, gpu_sampled, false),
                );
                base.indexed_visibility = render.indexed_visibility(frame, shade_submission);
                base.graph = encoded.graph;
                base.gpu_visibility_sampled = gpu_visibility_sampled;
                if hdr {
                    let (motion_draws, motion_vertices) = if reprojection.writes_shade_motion() {
                        (0, 0)
                    } else {
                        hdr_motion.map_or((1, 3), |motion| {
                            frame
                                .draws
                                .iter()
                                .filter(|draw| {
                                    draw.alpha != AlphaMode::Blend
                                        && draw.lighting_material_bindings().is_some()
                                })
                                .fold(
                                    (usize::from(!motion.flat.is_empty()), motion.flat.len()),
                                    |(draws, vertices), draw| {
                                        (draws + 1, vertices + draw.vertex_count as usize)
                                    },
                                )
                        })
                    };
                    return ViewportSubmission {
                        passes: diagnostics::temporal_hdr_passes(
                            frame,
                            gpu_visibility,
                            reprojection,
                            encoded.graph,
                        ),
                        draw_calls: base.draw_calls + 2 + motion_draws,
                        vertices: base.vertices.map(|count| count + 6 + motion_vertices),
                        ..base
                    };
                }
                if indexed {
                    return ViewportSubmission {
                        passes: diagnostics::temporal_indexed_passes(
                            frame,
                            indexed_blend,
                            gpu_visibility,
                            indexed_motion,
                        ),
                        draw_calls: base.draw_calls + 2,
                        vertices: base.vertices.map(|count| count + 6),
                        ..base
                    };
                }
                let blended = frame
                    .draws
                    .iter()
                    .any(|draw| draw.alpha == AlphaMode::Blend);
                ViewportSubmission {
                    passes: temporal_passes(blended.then_some(IndexedTransparency::Sorted), false),
                    draw_calls: if frame.is_textured() {
                        frame.draws.len() + 2
                    } else {
                        3
                    },
                    vertices: Some(vertices.len() + 6),
                    ..base
                }
            }),
        }))
    }

    pub fn clear_temporal(&mut self) {
        self.temporal = None;
    }

    /// Sample the display view in a later submission on the same queue.
    pub fn draw(&mut self, frame: Frame<'_>) -> Result<()> {
        self.submit::<false>(frame, 0, None, |_| ())
    }

    /// Submit the viewport and attempt to sample its GPU timing and indirect instance count.
    pub fn draw_with_diagnostics(
        &mut self,
        frame: Frame<'_>,
        sample_id: u64,
    ) -> Result<ViewportSubmission> {
        let visibility_candidates = frame.visibility.map(|batch| batch.instance_count());
        let mut report = ViewportSubmission::default();
        self.submit::<true>(frame, sample_id, visibility_candidates, |submission| {
            report = submission;
        })?;
        Ok(report)
    }

    /// Poll the GPU interval around viewport commands, in nanoseconds, without waiting.
    pub fn poll_diagnostics(&mut self) -> Result<Option<(u64, f64)>> {
        Ok(self
            .poll_gpu_diagnostics()?
            .and_then(|sample| sample.elapsed_ns.map(|elapsed| (sample.id, elapsed))))
    }

    /// Poll the completed GPU metrics for a single submission without waiting.
    pub fn poll_gpu_diagnostics(&mut self) -> Result<Option<ViewportGpuSample>> {
        self.diagnostics.poll(&self.render.device)
    }

    /// Cancelled sampling work can still need to release its readback slot.
    pub fn diagnostics_pending(&self) -> bool {
        self.diagnostics.is_pending()
    }

    pub fn gpu_diagnostics_supported(&self) -> bool {
        self.diagnostics.supported(&self.render.device)
    }

    pub fn cancel_diagnostics(&mut self) {
        self.diagnostics.cancel();
    }

    fn submit<const DIAGNOSTICS: bool>(
        &mut self,
        frame: Frame<'_>,
        sample_id: u64,
        visibility_candidates: Option<usize>,
        report: impl FnOnce(ViewportSubmission),
    ) -> Result<()> {
        zeph_profile::scope!("wgpu viewport encode and submit");
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| {
                self.submit::<DIAGNOSTICS>(frame, sample_id, visibility_candidates, report)
            });
        }
        if let Some(ascii) = &mut self.ascii {
            ascii.prepare(&mut self.render, self.extent, frame, FrameOutput::Color)?;
        } else {
            self.render
                .prepare_offscreen(self.extent, frame, FrameOutput::Color)?;
        }
        let device = &self.render.device;
        let premultiply = if self.ascii.is_none() && premultiply::required(frame) {
            if self.premultiply.is_none() {
                self.premultiply = Some(premultiply::pipeline(device)?);
            }
            let pipeline = self.premultiply.as_ref().unwrap();
            if self.targets.straight.is_none() {
                self.targets.straight =
                    Some(premultiply::Input::new(device, self.extent, pipeline)?);
            }
            Some(premultiply::Pass {
                pipeline,
                input: self.targets.straight.as_ref().unwrap(),
                output: &self.targets.color.display,
            })
        } else {
            None
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Viewport commands"),
        });
        let indirect = if DIAGNOSTICS {
            self.render.visibility_indirect_arguments(frame)
        } else {
            None
        };
        let readback = if DIAGNOSTICS {
            self.diagnostics
                .start(device, &self.render.queue, &mut encoder, indirect.is_some())
        } else {
            None
        };
        let output = &self.targets.color.render;
        let mut shade_submission = None;
        let shade_capture = DIAGNOSTICS.then_some(&mut shade_submission);
        let graph = if let Some(ascii) = &self.ascii {
            ascii.encode(
                &self.render,
                &mut encoder,
                output,
                frame,
                FrameOutput::Color,
                shade_capture,
            )?
        } else {
            self.render.encode_target(
                &mut encoder,
                FrameTarget::new(output, &self.targets.depth, FrameOutput::Color),
                frame,
                premultiply.as_ref(),
                shade_capture,
            )?
        };
        let gpu_visibility_sampled = readback.is_some() && indirect.is_some();
        let gpu_sampled = readback.as_ref().is_some_and(|slot| slot.has_timestamps());
        if let Some(slot) = readback {
            slot.finish(&mut encoder, sample_id, indirect);
        }
        {
            zeph_profile::scope!("wgpu viewport queue submit");
            self.render.submit_target(encoder, frame, false)?;
        }
        if let Some(motion) = &mut self.motion {
            motion.invalidate();
        }
        if let Some(temporal) = &mut self.temporal {
            temporal.invalidate();
        }
        if DIAGNOSTICS {
            zeph_profile::scope!("wgpu viewport submission diagnostics");
            let screen_edges = self.ascii.is_none()
                && frame
                    .lighting
                    .is_some_and(|lighting| lighting.uses_screen_edges());
            let mut submission = ViewportSubmission::record(
                frame,
                visibility_candidates,
                self.render.direct_visibility_index_count(frame),
                self.render.indexed_shadow_work(frame),
                self.render.indexed_blend_work(frame),
                self.render.anti_aliasing,
                (premultiply.is_some(), gpu_sampled, screen_edges),
            );
            submission.indexed_visibility = self.render.indexed_visibility(frame, shade_submission);
            submission.graph = graph;
            submission.gpu_visibility_sampled = gpu_visibility_sampled;
            if self.ascii.is_some() {
                submission.ascii_glyphs = true;
                submission.draw_calls += 1;
                submission.vertices = submission.vertices.map(|vertices| vertices + 3);
            }
            report(submission);
        }
        Ok(())
    }

    pub fn display_view(&self) -> &wgpu::TextureView {
        &self.targets.color.display
    }

    pub fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.render.anti_aliasing
    }

    pub fn max_sampler_anisotropy(&self) -> u16 {
        self.render.max_sampler_anisotropy()
    }

    pub fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.render.supports_texture_format(format)
    }

    pub fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        self.render.upload_texture(upload)
    }

    pub fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        self.render.upload_textures(uploads)
    }

    pub fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.render.unload_texture(texture)
    }
}

struct Targets {
    color: ColorViews,
    depth: wgpu::TextureView,
    straight: Option<premultiply::Input>,
}

impl Targets {
    fn new(render: &RenderDevice, extent: Extent) -> Result<Self> {
        ensure!(
            extent.has_area(),
            "wgpu viewport extent must have nonzero area"
        );
        render.check_extent(extent, "viewport")?;
        gpu_errors(&render.device, "creating wgpu viewport targets", || Self {
            color: ColorViews::new(&render.device, extent, "Viewport color"),
            depth: render.create_depth(extent),
            straight: None,
        })
    }
}

struct ColorViews {
    render: wgpu::TextureView,
    display: wgpu::TextureView,
}

impl ColorViews {
    fn new(device: &wgpu::Device, extent: Extent, label: &str) -> Self {
        let usage = COLOR_USAGE;
        #[cfg(test)]
        let usage = usage | wgpu::TextureUsages::COPY_SRC;
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: extent.width,
                height: extent.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DISPLAY_FORMAT,
            usage,
            view_formats: &[RENDER_FORMAT],
        });
        Self {
            render: color.create_view(&wgpu::TextureViewDescriptor {
                format: Some(RENDER_FORMAT),
                usage: Some(wgpu::TextureUsages::RENDER_ATTACHMENT),
                ..Default::default()
            }),
            // egui samples the encoded sRGB bytes in gamma space.
            display: color.create_view(&Default::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, mpsc},
        thread,
        time::{Duration, Instant},
    };

    use anyhow::{Context, bail};
    use zeph_rhi::{VISIBILITY_INDICES, VisibilityFrame, VisibilityInstance, VisibilityView};

    use super::*;

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn shared_viewport_preserves_host_device_callbacks() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let instance =
            crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
        let adapter = crate::request_adapter(&instance, None)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let info = device.adapter_info();
        println!("{} ({})", info.name, info.backend.to_str());
        let (error_tx, errors) = mpsc::channel();
        device.on_uncaptured_error(Arc::new(move |error| {
            let _ = error_tx.send(error);
        }));
        let (lost_tx, lost) = mpsc::channel();
        device.set_device_lost_callback(move |reason, _| {
            let _ = lost_tx.send(reason);
        });
        let mut viewport = WgpuViewport::new(
            &adapter,
            &device,
            &queue,
            Extent {
                width: 7,
                height: 5,
            },
        )?;
        let frame = Frame {
            clear: [0.25, 0.4, 0.6, 0.5],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        viewport.draw(frame)?;
        assert!(!viewport.gpu_diagnostics_supported());
        let report = viewport.draw_with_diagnostics(frame, 1)?;
        assert_eq!(report.passes, &["Draw", "Premultiply alpha"]);
        assert_eq!(report.draw_calls, 1);
        assert_eq!(report.vertices, Some(3));
        assert!(!report.gpu_sampled);
        assert!(!viewport.diagnostics_pending());
        assert!(viewport.poll_diagnostics()?.is_none());
        assert!(matches!(errors.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(viewport);

        let _invalid = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Host validation probe"),
            size: 4,
            usage: wgpu::BufferUsages::empty(),
            mapped_at_creation: false,
        });
        assert!(matches!(
            errors
                .try_recv()
                .context("missing host validation callback")?,
            wgpu::Error::Validation { .. }
        ));
        device.destroy();
        device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        })?;
        assert_eq!(
            lost.try_recv()
                .context("missing host device-lost callback")?,
            wgpu::DeviceLostReason::Destroyed
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires native wgpu viewport timestamps"]
    fn viewport_recovers_and_reuses_one_nonblocking_timestamp_slot() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let instance =
            crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
        let adapter = crate::request_adapter(&instance, None)?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: diagnostics::FEATURES,
                required_limits: wgpu::Limits {
                    max_storage_buffers_per_shader_stage: 2,
                    ..Default::default()
                },
                ..Default::default()
            }))?;
        let info = device.adapter_info();
        println!("{} ({})", info.name, info.backend.to_str());
        let mut viewport = WgpuViewport::new(
            &adapter,
            &device,
            &queue,
            Extent {
                width: 160,
                height: 100,
            },
        )?;
        let instances = [
            VisibilityInstance {
                center_half_size: [0.0, 0.0, 0.5, 0.3],
                color: [1.0; 4],
            },
            VisibilityInstance {
                center_half_size: [4.0, 0.0, 0.5, 0.3],
                color: [1.0; 4],
            },
        ];
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(VisibilityFrame::new(
                VisibilityView::new(std::array::from_fn(|i| {
                    std::array::from_fn(|j| f32::from(u8::from(i == j)))
                }))?,
                &instances,
            )),
        };
        assert!(viewport.gpu_diagnostics_supported());
        viewport.draw(frame)?;
        assert!(matches!(viewport.diagnostics, GpuDiagnostics::Dormant));

        let report = viewport.draw_with_diagnostics(frame, 41)?;
        assert_eq!(report.passes, &["Draw"]);
        assert_eq!(report.draw_calls, 1);
        assert_eq!(report.vertices, Some(VISIBILITY_INDICES.len()));
        assert_eq!(report.visibility_candidates, Some(2));
        assert!(!report.gpu_visibility);
        assert!(report.gpu_sampled);
        assert!(viewport.diagnostics_pending());
        assert!(!viewport.draw_with_diagnostics(frame, 42)?.gpu_sampled);
        poll_until(Duration::from_secs(5), || {
            let Some((id, ns)) = viewport.poll_diagnostics()? else {
                return Ok(false);
            };
            println!("viewport {id}: {ns} ns");
            assert_eq!(id, 41);
            assert!(ns.is_finite() && ns > 0.0);
            Ok(true)
        })?;
        assert!(!viewport.diagnostics_pending());

        assert!(viewport.draw_with_diagnostics(frame, 43)?.gpu_sampled);
        viewport.resize(Extent {
            width: 192,
            height: 108,
        })?;
        assert!(viewport.diagnostics_pending());
        poll_until(Duration::from_secs(5), || {
            assert!(viewport.poll_diagnostics()?.is_none());
            Ok(!viewport.diagnostics_pending())
        })?;
        assert!(viewport.draw_with_diagnostics(frame, 44)?.gpu_sampled);
        poll_until(Duration::from_secs(5), || {
            let Some((id, _)) = viewport.poll_diagnostics()? else {
                return Ok(false);
            };
            assert_eq!(id, 44);
            Ok(true)
        })?;

        assert!(viewport.draw_with_diagnostics(frame, 45)?.gpu_sampled);
        device.destroy();
        poll_until(Duration::from_secs(5), || {
            match viewport.poll_diagnostics() {
                Ok(None) => Ok(false),
                Ok(Some((id, _))) => {
                    bail!("published viewport sample {id} after device destruction")
                }
                Err(error) => {
                    println!("discarded pending timestamp after device destruction: {error:#}");
                    Ok(true)
                }
            }
        })?;
        assert!(!viewport.diagnostics_pending());
        assert!(!viewport.gpu_diagnostics_supported());
        assert!(viewport.poll_diagnostics()?.is_none());
        Ok(())
    }

    pub(super) fn poll_until(
        deadline: Duration,
        mut poll: impl FnMut() -> Result<bool>,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            if poll()? {
                return Ok(());
            }
            ensure!(
                start.elapsed() < deadline,
                "viewport diagnostics poll timed out"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
}
