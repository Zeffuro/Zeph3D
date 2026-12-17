use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{
    AntiAliasing, Extent, Frame, FrameOutput, LIGHTING_PASSES, Options, PresentedLightingTimings,
    TemporalInput, TextureFormat, TextureHandle, TextureUpload, ascii,
};

use crate::{
    ascii::AsciiPass,
    gpu_errors, new_instance,
    render::{FrameTarget, RenderDevice},
    request_adapter,
    temporal_target::TemporalTarget,
    texture_upload::TextureUploads,
};

mod texture_upload;

pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const COLOR_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::COPY_SRC);

pub struct WgpuOffscreen {
    texture_uploads: TextureUploads,
    pub(super) render: RenderDevice,
    output: wgpu::Texture,
    view: wgpu::TextureView,
    raster: RasterTarget,
    staging: wgpu::Buffer,
    size: wgpu::Extent3d,
    row_bytes: u32,
    row_pitch: u32,
    last_lighting_timings: Option<[f64; LIGHTING_PASSES]>,
    last_temporal_lighting: Option<PresentedLightingTimings>,
    last_visibility_timings: Option<[f64; 2]>,
    renderer_prepare_time: Option<Duration>,
    encode_submit_time: Option<Duration>,
    timestamp_completion_time: Option<Duration>,
    temporal: TemporalTarget,
    ray_shadows_active: bool,
}

enum RasterTarget {
    Scene(wgpu::TextureView),
    Ascii(Box<AsciiPass>),
}

impl WgpuOffscreen {
    pub const MAX_DIMENSION: u32 = 4096;

    pub fn new(extent: Extent, validation: bool) -> Result<Self> {
        Self::new_with_options(
            extent,
            Options {
                validation,
                ..Default::default()
            },
        )
    }

    pub fn new_with_options(extent: Extent, options: Options) -> Result<Self> {
        Self::open(extent, options, None, false)
    }

    pub fn new_with_ascii_depth(extent: Extent, options: Options) -> Result<Self> {
        Self::new_with_ascii_source(extent, options, ascii::Source::Depth)
    }

    pub fn new_with_ascii_source(
        extent: Extent,
        options: Options,
        source: ascii::Source,
    ) -> Result<Self> {
        ensure!(
            options.anti_aliasing != AntiAliasing::Taa && !options.gpu_timing,
            "ASCII readback uses spatial anti-aliasing without per-pass GPU timings"
        );
        Self::open(extent, options, Some(source), false)
    }

    pub fn new_with_ray_shadows(extent: Extent, options: Options) -> Result<Self> {
        ensure!(
            options.anti_aliasing == AntiAliasing::Taa,
            "ray shadows require Temporal AA"
        );
        Self::open(extent, options, None, true)
    }

    pub fn ray_shadows_active(&self) -> bool {
        self.ray_shadows_active
    }

    fn open(
        extent: Extent,
        options: Options,
        ascii: Option<ascii::Source>,
        ray_shadows: bool,
    ) -> Result<Self> {
        let Extent { width, height } = extent;
        ensure!(
            extent.has_area(),
            "wgpu offscreen extent must have nonzero area"
        );
        ensure!(
            width <= Self::MAX_DIMENSION && height <= Self::MAX_DIMENSION,
            "wgpu offscreen extent {width}x{height} exceeds the limit of {}",
            Self::MAX_DIMENSION
        );
        let instance = new_instance(
            wgpu::InstanceDescriptor::new_without_display_handle(),
            options.validation,
        )?;
        let adapter =
            request_adapter(&instance, None).context("requesting a headless wgpu adapter")?;
        ensure!(
            adapter
                .get_texture_format_features(FORMAT)
                .allowed_usages
                .contains(COLOR_USAGE),
            "wgpu headless adapter must support a copyable sRGB RGBA8 render target"
        );
        let render = if ray_shadows {
            RenderDevice::new_with_ray_shadows(adapter, FORMAT, options)?
        } else {
            RenderDevice::new(adapter, FORMAT, options, false)?
        };
        if let Some(source) = ascii {
            let ascii = AsciiPass::new(&render, source)?;
            Self::with_target(extent, render, RasterTarget::Ascii(Box::new(ascii)))
        } else {
            Self::from_render(extent, render)
        }
    }

    pub(super) fn from_render(extent: Extent, render: RenderDevice) -> Result<Self> {
        render.check_extent(extent, "offscreen")?;
        let depth = gpu_errors(&render.device, "creating wgpu offscreen depth", || {
            render.create_depth(extent)
        })?;
        Self::with_target(extent, render, RasterTarget::Scene(depth))
    }

    fn with_target(extent: Extent, render: RenderDevice, raster: RasterTarget) -> Result<Self> {
        render.check_extent(extent, "offscreen")?;
        let Extent { width, height } = extent;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let row_bytes = width * 4;
        let row_pitch = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging_size = u64::from(row_pitch) * u64::from(height);
        ensure!(
            staging_size <= render.device.limits().max_buffer_size,
            "wgpu offscreen readback requires {staging_size} bytes and exceeds the device buffer limit"
        );
        let (output, view, staging) =
            gpu_errors(&render.device, "creating wgpu offscreen targets", || {
                let output = render.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Offscreen color"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: COLOR_USAGE,
                    view_formats: &[],
                });
                let view = output.create_view(&Default::default());
                let staging = render.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Offscreen readback"),
                    size: staging_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (output, view, staging)
            })?;
        Ok(Self {
            texture_uploads: TextureUploads::default(),
            render,
            output,
            view,
            raster,
            staging,
            size,
            row_bytes,
            row_pitch,
            last_lighting_timings: None,
            last_temporal_lighting: None,
            last_visibility_timings: None,
            renderer_prepare_time: None,
            encode_submit_time: None,
            timestamp_completion_time: None,
            temporal: TemporalTarget::default(),
            ray_shadows_active: false,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.temporal.anti_aliasing(&self.render)
    }

    pub fn driver_info(&self) -> Option<&str> {
        self.render.driver_info.as_deref()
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

    /// Waits for queued submissions, including the texture uploads returned to the caller.
    pub fn wait_for_uploads(&self) -> Result<()> {
        self.render.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        })?;
        self.render.check_device()
    }

    pub fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.render.unload_texture(texture)
    }

    /// Directional shadow, shade, tone map, bloom, AO and local shadow times in nanoseconds.
    pub fn last_lighting_timings(&self) -> Option<[f64; LIGHTING_PASSES]> {
        self.last_temporal_lighting
            .map(|sample| sample.lighting_pass_ns)
            .or(self.last_lighting_timings)
    }

    pub fn last_temporal_lighting(&self) -> Option<PresentedLightingTimings> {
        self.last_temporal_lighting
    }

    pub fn renderer_prepare_time(&self) -> Option<Duration> {
        self.renderer_prepare_time
    }

    /// Bytes staged by the most recent indexed mesh preparation.
    pub fn indexed_mesh_upload_bytes(&self) -> usize {
        self.render.visibility.mesh_upload_bytes
    }

    pub fn last_visibility_timings(&self) -> Option<[f64; 2]> {
        self.last_visibility_timings
    }

    pub fn diagnose_visibility_uploads(&mut self, force_dense: bool) {
        self.render.visibility.upload_diagnostic = Some(crate::visibility::UploadDiagnostic {
            force_dense,
            sample: None,
        });
    }

    pub fn visibility_upload_sample(&self) -> Option<(Duration, &'static str)> {
        self.render.visibility.upload_diagnostic.as_ref()?.sample
    }

    pub fn frame_completion_timings(&self) -> Option<(Duration, Duration)> {
        self.encode_submit_time.zip(self.timestamp_completion_time)
    }

    /// Returns tightly packed sRGB RGBA8 pixels in row order from the top left.
    pub fn draw_rgba8(&mut self, frame: Frame<'_>) -> Result<Vec<u8>> {
        self.temporal.invalidate();
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| self.draw_rgba8(frame));
        }
        self.last_lighting_timings = None;
        self.last_temporal_lighting = None;
        self.last_visibility_timings = None;
        let submission = self.submit_frame(frame, true, true)?;
        let pixels = self.read_pixels(submission.clone())?;
        if let Some(timing) = &self.render.timing
            && let Some(lighting) = frame.lighting
        {
            let gpu_visibility = self.render.uses_visibility_compute(frame);
            self.last_lighting_timings = Some(
                timing
                    .read_lighting(&self.render.device, submission, lighting, gpu_visibility)?
                    .0,
            );
        }
        Ok(pixels)
    }

    pub fn timed_frame(&mut self, frame: Frame<'_>) -> Result<f64> {
        self.temporal.invalidate();
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| self.timed_frame(frame));
        }
        self.last_lighting_timings = None;
        self.last_temporal_lighting = None;
        self.last_visibility_timings = None;
        ensure!(
            self.render.timing.is_some(),
            "offscreen frame timing requires GPU timestamps"
        );
        let submission = self.submit_frame(frame, false, true)?;
        let timing = self.render.timing.as_ref().unwrap();
        let device = &self.render.device;
        let completion_start = self
            .render
            .visibility
            .upload_diagnostic
            .as_ref()
            .map(|_| Instant::now());
        let duration = if let Some(lighting) = frame.lighting {
            let gpu_visibility = self.render.uses_visibility_compute(frame);
            let (passes, visibility) =
                timing.read_lighting(device, submission, lighting, gpu_visibility)?;
            self.last_lighting_timings = Some(passes);
            passes.into_iter().sum::<f64>() + visibility
        } else if self.render.uses_visibility_compute(frame) {
            let [compute, draw] = timing.read::<2>(device, submission)?;
            self.last_visibility_timings = Some([compute, draw]);
            compute + draw
        } else {
            let [draw] = timing.read::<1>(device, submission)?;
            draw
        };
        self.timestamp_completion_time = completion_start.map(|start| start.elapsed());
        Ok(duration)
    }

    /// Returns pixels when requested and the history length when temporal AA ran.
    pub fn draw_with_temporal(
        &mut self,
        frame: Frame<'_>,
        input: Option<TemporalInput<'_>>,
        continuous: bool,
        read_pixels: bool,
    ) -> Result<(Option<Vec<u8>>, Option<u8>)> {
        let Some((submission, samples)) =
            self.submit_temporal(frame, input, continuous, read_pixels, false)?
        else {
            let pixels = if read_pixels {
                Some(self.draw_rgba8(frame)?)
            } else {
                self.submit_without_readback(frame)?;
                None
            };
            return Ok((pixels, None));
        };
        let pixels = read_pixels
            .then(|| self.read_pixels(submission))
            .transpose();
        if pixels.is_err() {
            self.temporal.invalidate();
        }
        Ok((pixels?, Some(samples)))
    }

    pub fn timed_frame_with_temporal(
        &mut self,
        frame: Frame<'_>,
        input: Option<TemporalInput<'_>>,
        continuous: bool,
    ) -> Result<(f64, Option<u8>)> {
        let Some((submission, samples)) =
            self.submit_temporal(frame, input, continuous, false, true)?
        else {
            return Ok((self.timed_frame(frame)?, None));
        };
        let timing = self.render.timing.as_ref().unwrap();
        let device = &self.render.device;
        let duration = if let Some(lighting) = frame.lighting {
            timing
                .read_lighting_frame(
                    device,
                    submission,
                    lighting,
                    self.render.uses_visibility_compute(frame),
                    true,
                )
                .map(|scopes| {
                    self.last_temporal_lighting = Some(scopes);
                    scopes.viewport_ns.expect("temporal lighting interval")
                })
        } else {
            timing.read::<1>(device, submission).map(|[ns]| ns)
        };
        if duration.is_err() {
            self.temporal.invalidate();
        }
        Ok((duration?, Some(samples)))
    }

    fn submit_temporal(
        &mut self,
        frame: Frame<'_>,
        input: Option<TemporalInput<'_>>,
        continuous: bool,
        pixels: bool,
        timed: bool,
    ) -> Result<Option<(wgpu::SubmissionIndex, u8)>> {
        self.last_lighting_timings = None;
        self.last_temporal_lighting = None;
        self.last_visibility_timings = None;
        self.ray_shadows_active = false;
        let result = (|| {
            ensure!(
                !timed || self.render.timing.is_some(),
                "offscreen frame timing requires GPU timestamps"
            );
            let Some(request) = TemporalTarget::request(&self.render, frame, input, continuous)
            else {
                return Ok(None);
            };
            let extent = Extent {
                width: self.size.width,
                height: self.size.height,
            };
            let prepare_start = timed.then(Instant::now);
            let prepared = self.temporal.prepare(&mut self.render, extent, request)?;
            self.renderer_prepare_time = prepare_start.map(|start| start.elapsed());
            let Some(prepared) = prepared else {
                return Ok(None);
            };
            zeph_profile::scope!("wgpu offscreen temporal encode and submit");
            let (temporal, render) = (&mut self.temporal, &self.render);
            gpu_errors(
                &render.device,
                "submitting wgpu offscreen temporal draw",
                || {
                    let mut encoder = render.device.create_command_encoder(&Default::default());
                    let samples =
                        temporal.encode(prepared, render, &mut encoder, &self.view, timed)?;
                    if pixels {
                        Self::copy_to_staging(
                            &mut encoder,
                            &self.output,
                            &self.staging,
                            self.row_pitch,
                            self.size,
                        );
                    }
                    Ok(Some((render.queue.submit([encoder.finish()]), samples)))
                },
            )?
        })();
        if result.as_ref().is_ok_and(Option::is_some) {
            self.render.commit_frame(frame, true);
            self.temporal.commit();
            self.ray_shadows_active = frame.lighting.is_some() && self.render.ray_shadows_active();
        } else {
            self.temporal.invalidate();
        }
        result
    }

    fn submit_without_readback(&mut self, frame: Frame<'_>) -> Result<()> {
        if self.render.needs_expanded_cube(frame) {
            return frame.with_cpu_visibility(|frame| self.submit_without_readback(frame));
        }
        self.submit_frame(frame, false, false)?;
        Ok(())
    }

    fn submit_frame(
        &mut self,
        frame: Frame<'_>,
        pixels: bool,
        timed: bool,
    ) -> Result<wgpu::SubmissionIndex> {
        self.ray_shadows_active = false;
        zeph_profile::scope!("wgpu offscreen encode and submit");
        let extent = Extent {
            width: self.size.width,
            height: self.size.height,
        };
        let prepare_start = (timed || pixels && self.render.timing.is_some()).then(Instant::now);
        match &mut self.raster {
            RasterTarget::Scene(_) => {
                self.render
                    .prepare_offscreen(extent, frame, FrameOutput::Readback)?
            }
            RasterTarget::Ascii(pass) => {
                pass.prepare(&mut self.render, extent, frame, FrameOutput::Readback)?
            }
        }
        self.renderer_prepare_time = prepare_start.map(|start| start.elapsed());
        let encode_start = (!pixels && timed && self.render.visibility.upload_diagnostic.is_some())
            .then(Instant::now);
        let submission = gpu_errors(
            &self.render.device,
            "submitting wgpu offscreen draw",
            || {
                let mut encoder = self
                    .render
                    .device
                    .create_command_encoder(&Default::default());
                match &self.raster {
                    RasterTarget::Scene(depth) => self.render.encode_target(
                        &mut encoder,
                        FrameTarget::new(&self.view, depth, FrameOutput::Readback),
                        frame,
                        None,
                        None,
                    )?,
                    RasterTarget::Ascii(pass) => pass.encode(
                        &self.render,
                        &mut encoder,
                        &self.view,
                        frame,
                        FrameOutput::Readback,
                        None,
                    )?,
                };
                if let Some(timing) = self.render.timing.as_ref().filter(|_| timed) {
                    if let Some(lighting) = frame.lighting {
                        timing.resolve_lighting(
                            &mut encoder,
                            lighting,
                            self.render.uses_visibility_compute(frame),
                        );
                    } else if !pixels {
                        if self.render.uses_visibility_compute(frame) {
                            timing.resolve::<2>(&mut encoder);
                        } else {
                            timing.resolve::<1>(&mut encoder);
                        }
                    }
                }
                if pixels {
                    Self::copy_to_staging(
                        &mut encoder,
                        &self.output,
                        &self.staging,
                        self.row_pitch,
                        self.size,
                    );
                }
                Ok::<_, anyhow::Error>(self.render.queue.submit([encoder.finish()]))
            },
        )??;
        self.render.commit_frame(frame, false);
        self.encode_submit_time = encode_start.map(|start| start.elapsed());
        Ok(submission)
    }

    fn copy_to_staging(
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::Texture,
        staging: &wgpu::Buffer,
        row_pitch: u32,
        size: wgpu::Extent3d,
    ) {
        encoder.copy_texture_to_buffer(
            output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_pitch),
                    rows_per_image: None,
                },
            },
            size,
        );
    }

    fn read_pixels(&self, submission: wgpu::SubmissionIndex) -> Result<Vec<u8>> {
        zeph_profile::scope!("wgpu color readback");
        let slice = self.staging.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let pixels = (|| {
            self.render
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(5)),
                })
                .context("waiting for wgpu offscreen readback")?;
            receiver
                .try_recv()
                .context("wgpu offscreen readback map callback did not run")?
                .context("mapping wgpu offscreen readback")?;
            let row_bytes = self.row_bytes as usize;
            let mut pixels = Vec::new();
            pixels
                .try_reserve_exact(row_bytes * self.size.height as usize)
                .context("allocating wgpu offscreen pixels")?;
            for row in slice
                .get_mapped_range()
                .chunks_exact(self.row_pitch as usize)
            {
                pixels.extend_from_slice(&row[..row_bytes]);
            }
            Ok(pixels)
        })();
        self.staging.unmap();
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{Draw, DrawTexture, LightingFrame, LightingUniforms, LightingVertex, Vertex};

    #[test]
    fn invalid_offscreen_extent_is_rejected_before_selecting_an_adapter() {
        for (extent, reason) in [
            (
                Extent {
                    width: 0,
                    height: 1,
                },
                "must have nonzero area",
            ),
            (
                Extent {
                    width: 1,
                    height: WgpuOffscreen::MAX_DIMENSION + 1,
                },
                "exceeds the limit",
            ),
        ] {
            let Err(error) = WgpuOffscreen::new(extent, false) else {
                panic!("accepted invalid extent {extent:?}");
            };
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn native_offscreen_reads_ordered_depth_tested_color_and_cutout() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let extent = Extent {
            width: 9,
            height: 5,
        };
        let mut target = WgpuOffscreen::new(extent, true)?;
        println!("{}", target.adapter_name());
        assert!(target.supports_texture_format(TextureFormat::Rgba8Srgb));
        let texture = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 3,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![0, 0, 255, 255, 255, 0, 255, 0, 0, 255, 0, 255]],
        })?;

        fn quad(x: [f32; 2], depth: f32, color: [f32; 4]) -> [Vertex; 6] {
            let vertex = |side: usize, y, v| Vertex {
                clip_position: [x[side], y, depth, 1.0],
                color,
                uv: [side as f32, v],
                ..Vertex::default()
            };
            let top_left = vertex(0, 1.0, 0.0);
            let top_right = vertex(1, 1.0, 0.0);
            let bottom_right = vertex(1, 0.0, 1.0);
            let bottom_left = vertex(0, 0.0, 1.0);
            [
                top_left,
                bottom_left,
                bottom_right,
                top_left,
                bottom_right,
                top_right,
            ]
        }

        let vertices = [
            quad([-1.0, -1.0 / 3.0], 0.7, [1.0, 0.0, 0.0, 1.0]),
            quad([-1.0, 1.0], 0.7, [1.0; 4]),
            quad([-1.0, 1.0], 0.7, [1.0, 1.0, 0.0, 1.0]),
            quad([-1.0, 1.0], 0.4, [0.0, 0.0, 1.0, 1.0]),
        ]
        .concat();
        let bindings = [None, Some(DrawTexture::Sprite(texture)), None, None];
        let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
            first_vertex: (index * 6) as u32,
            vertex_count: 6,
            alpha: zeph_rhi::AlphaMode::Opaque,
            texture: bindings[index],
        });
        let frame = Frame {
            clear: [0.0, 0.0, 0.25, 0.5],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let pixels = target.draw_rgba8(frame)?;
        assert_eq!(pixels.len(), (extent.width * extent.height * 4) as usize);
        let pixel = |x, y| {
            let offset = (y * extent.width + x) as usize * 4;
            <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
        };
        let probes = [pixel(1, 0), pixel(4, 1), pixel(7, 0), pixel(4, 4)];
        assert_eq!(probes[0], [255, 0, 0, 255]);
        assert_eq!(probes[1], [255, 255, 0, 255]);
        assert_eq!(probes[2], [0, 255, 0, 255]);
        assert!(matches!(probes[3], [0, 0, 136..=138, 127..=128]));
        println!("mixed draw and clear probes {probes:?}");

        assert!(
            target
                .draw_rgba8(Frame {
                    draws: &[],
                    ..frame
                })
                .unwrap_err()
                .to_string()
                .contains("draws must cover all vertices")
        );
        target.unload_texture(texture)?;
        assert!(
            target
                .draw_rgba8(frame)
                .unwrap_err()
                .to_string()
                .contains("invalid wgpu texture handle")
        );

        let base_color = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![255; 4]],
        })?;
        let mut material_draws = draws;
        material_draws[1].texture = Some(DrawTexture::Material {
            base_color,
            metallic_roughness: texture,
            samplers: Default::default(),
            separate_uvs: false,
        });
        assert!(
            target
                .draw_rgba8(Frame {
                    draws: &material_draws,
                    ..frame
                })
                .unwrap_err()
                .to_string()
                .contains("invalid wgpu texture handle")
        );
        target.unload_texture(base_color)?;

        let pixels = target.draw_rgba8(Frame {
            clear: [1.0, 0.0, 1.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        })?;
        let (pixels, remainder) = pixels.as_chunks::<4>();
        assert!(remainder.is_empty());
        assert_eq!(pixels.len(), (extent.width * extent.height) as usize);
        assert!(pixels.iter().all(|pixel| *pixel == [255, 0, 255, 255]));
        Ok(())
    }

    #[test]
    #[ignore = "requires a native wgpu adapter with timestamp queries"]
    fn native_offscreen_resolves_hdr_shadow_environment_and_pass_timings() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let extent = Extent {
            width: 96,
            height: 64,
        };
        let mut target = WgpuOffscreen::new_with_options(
            extent,
            Options {
                validation: true,
                gpu_timing: true,
                ..Default::default()
            },
        )?;
        assert!(target.last_lighting_timings().is_none());
        let quad = |x: f32, y: f32, z, normal| {
            [[-x, -y], [x, -y], [x, y], [-x, -y], [x, y], [-x, y]].map(|[x, y]| LightingVertex {
                position: [x, y, z],
                normal,
                albedo_metallic: [0.6, 0.6, 0.6, 0.0],
                roughness: 0.5,
                emission: 0.0,
            })
        };
        let vertices = [
            quad(0.18, 0.18, 0.75, [0.0, 0.6, 0.8]),
            quad(0.95, 0.8, 0.35, [0.0, 0.0, 1.0]),
        ]
        .concat();
        let identity =
            std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
        let mut uniforms = LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            eye: [0.0, 0.0, 1.0, 1.0],
            sun: [-0.6, 0.0, 0.8, 8.0],
            settings: [-1.0, 0.0, 0.0, 0.0],
            local_light_count: [0; 4],
            local_lights: Default::default(),
            fog: Default::default(),
            bloom: [0.0; 4],
            grade: Default::default(),
            ao: Default::default(),
            view_depth: [0.0; 4],
            height_fog: Default::default(),
            shadow_cascades: Default::default(),
            local_shadows: Default::default(),
            sky_matrix: Default::default(),
            environment_irradiance: Default::default(),
            grade_ranges: Default::default(),
            screen_edges: Default::default(),
        };
        uniforms.light_matrix[2][0] = 1.0;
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
            visibility: None,
        };
        let lit_frame = |uniforms| Frame {
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &vertices,
                uniforms,
            }),
            ..frame
        };
        let pixel = |pixels: &[u8], x, y| {
            let offset = ((y * extent.width + x) * 4) as usize;
            <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
        };
        let render = |target: &mut WgpuOffscreen, uniforms| -> Result<_> {
            let pixels = target.draw_rgba8(lit_frame(uniforms))?;
            assert_eq!(pixels.len(), (extent.width * extent.height * 4) as usize);
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 255)
            );
            let times = target.last_lighting_timings().unwrap();
            assert!(times.iter().all(|&ns| ns.is_finite() && ns >= 0.0));
            assert!(times.iter().sum::<f64>() > 0.0);
            Ok(pixels)
        };
        let forward = render(&mut target, uniforms)?;
        let times = target.last_lighting_timings().unwrap();
        let direct_only = |mut light: LightingUniforms| {
            light.environment_irradiance[0][3] = -1.0;
            light
        };
        let left = render(&mut target, direct_only(uniforms))?;
        uniforms.light_matrix[2][0] = -1.0;
        uniforms.sun[0] = 0.6;
        let reverse = render(&mut target, uniforms)?;
        let right = render(&mut target, direct_only(uniforms))?;
        // The studio reflections are directional. Mirror pixel centers with only the sun enabled.
        assert!(pixel(&forward, 29, 32)[0] > pixel(&forward, 67, 32)[0]);
        assert!(pixel(&reverse, 67, 32)[0] > pixel(&reverse, 29, 32)[0]);
        let probes = [
            pixel(&left, 28, 32),
            pixel(&left, 67, 32),
            pixel(&right, 28, 32),
            pixel(&right, 67, 32),
        ];
        assert!(probes[0][0] > probes[1][0], "{probes:?}");
        assert!(probes[3][0] > probes[2][0], "{probes:?}");
        assert_eq!(probes[0], probes[3]);
        assert_eq!(probes[1], probes[2]);

        uniforms.settings[0] = 0.0;
        let bright = render(&mut target, uniforms)?;
        let exposed = pixel(&bright, 67, 32);
        assert!(exposed[0] > pixel(&reverse, 67, 32)[0]);
        uniforms.settings[2] = 3.0;
        let clipped = render(&mut target, uniforms)?;
        assert_ne!(pixel(&clipped, 67, 32), exposed);
        uniforms.settings[2] = 4.0;
        let environment_a = render(&mut target, uniforms)?;
        uniforms.settings[1] = 1.0;
        let environment_b = render(&mut target, uniforms)?;
        assert_ne!(pixel(&environment_a, 67, 32), pixel(&environment_b, 67, 32));
        let mut no_fill = uniforms;
        no_fill.environment_irradiance[0][3] = -1.0;
        let unlit = render(&mut target, no_fill)?;
        assert_eq!(pixel(&unlit, 67, 32), [0, 0, 0, 255]);
        no_fill.settings[2] = 0.0;
        let direct = render(&mut target, no_fill)?;
        assert!(pixel(&direct, 67, 32)[0] > pixel(&direct, 29, 32)[0]);

        let upload = |target: &mut WgpuOffscreen, format, bytes| {
            target.upload_texture(TextureUpload {
                extent: Extent {
                    width: 1,
                    height: 1,
                },
                format,
                mips: &[bytes],
            })
        };
        let half_pixel = |words: [u16; 4]| words.into_iter().flat_map(u16::to_le_bytes).collect();
        let red = upload(
            &mut target,
            TextureFormat::Rgba16Float,
            half_pixel([0x4400, 0, 0, 0x3c00]),
        )?;
        let blue = upload(
            &mut target,
            TextureFormat::Rgba16Float,
            half_pixel([0, 0, 0x4400, 0x3c00]),
        )?;
        let wrong = upload(&mut target, TextureFormat::Rgba8Unorm, vec![255; 4])?;
        let imported = |handle| Frame {
            lighting: Some(LightingFrame {
                environment: Some(handle),
                radiance_3d: None,
                material_decals: None,
                vertices: &vertices,
                uniforms: LightingUniforms {
                    settings: [0.0, 2.0, 0.0, 0.0],
                    ..uniforms
                },
            }),
            ..frame
        };
        let red_frame = target.draw_rgba8(imported(red))?;
        let blue_frame = target.draw_rgba8(imported(blue))?;
        assert!(matches!(pixel(&red_frame, 0, 0), [240..=255, 0, 0, 255]));
        assert!(matches!(pixel(&blue_frame, 0, 0), [0, 0, 240..=255, 255]));
        assert!(target.draw_rgba8(imported(wrong)).is_err());
        target.unload_texture(blue)?;
        assert!(target.draw_rgba8(imported(blue)).is_err());
        assert_eq!(target.draw_rgba8(imported(red))?, red_frame);
        assert_eq!(render(&mut target, uniforms)?, environment_b);

        let rough_metal = quad(0.9, 0.8, 0.35, [0.0, 0.0, 1.0]).map(|mut vertex| {
            vertex.albedo_metallic = [0.5, 0.5, 0.5, 1.0];
            vertex.roughness = 1.0;
            vertex
        });
        let mut filtered = imported(red);
        let mut light = filtered.lighting.unwrap();
        light.vertices = &rough_metal;
        light.uniforms.settings = [0.0, 3.0, 3.0, 0.0];
        light.uniforms.sun[3] = 0.0;
        filtered.lighting = Some(light);
        let filtered_pixels = target.draw_rgba8(filtered)?;
        assert!(matches!(
            pixel(&filtered_pixels, 48, 32),
            [203..=208, 0, 0, 255]
        ));
        light.uniforms.environment_irradiance[0][3] = -0.5;
        filtered.lighting = Some(light);
        let half_reflection = target.draw_rgba8(filtered)?;
        assert!(matches!(
            pixel(&half_reflection, 48, 32),
            [148..=154, 0, 0, 255]
        ));
        light.uniforms.environment_irradiance[0][3] = -1.0;
        filtered.lighting = Some(light);
        let no_reflection = target.draw_rgba8(filtered)?;
        assert_eq!(pixel(&no_reflection, 48, 32), [0, 0, 0, 255]);
        assert_eq!(pixel(&no_reflection, 0, 0), pixel(&filtered_pixels, 0, 0));

        let pole_quad = quad(0.9, 0.8, 0.35, [0.0, 1.0, 0.0]).map(|mut vertex| {
            vertex.albedo_metallic = [1.0; 4];
            vertex.roughness = 1.0;
            vertex
        });
        let pole = target.draw_rgba8(Frame {
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &pole_quad,
                uniforms: LightingUniforms {
                    eye: [0.0, 1.0, 0.0, 1.0],
                    settings: [0.0, 0.0, 4.0, 0.0],
                    ..uniforms
                },
            }),
            ..frame
        })?;
        let last = zeph_rhi::ENVIRONMENT_LEVELS - 1;
        let texels = zeph_rhi::environment_bytes(0, last);
        let center_right = (zeph_rhi::ENVIRONMENT_WIDTH >> last) as usize / 2;
        let expected = std::array::from_fn::<_, 3, _>(|channel| {
            let sum = u16::from(texels[(center_right - 1) * 4 + channel])
                + u16::from(texels[center_right * 4 + channel]);
            let resolve = |texel: u16| {
                let linear = f32::from(texel) * (8.0 * 0.62 / 255.0);
                let mapped =
                    linear * (2.51 * linear + 0.03) / (linear * (2.43 * linear + 0.59) + 0.14);
                (255.0 * (1.055 * mapped.powf(1.0 / 2.4) - 0.055)).round() as u8
            };
            // Samplers can round to the adjacent UNORM value at a half step.
            resolve(sum / 2).saturating_sub(1)..=resolve(sum.div_ceil(2)).saturating_add(1)
        });
        let pole_pixel = pixel(&pole, 48, 32);
        assert!(
            pole_pixel[..3]
                .iter()
                .zip(&expected)
                .all(|(actual, range)| range.contains(actual)),
            "polar sample {pole_pixel:?}, expected {expected:?}"
        );

        uniforms.settings[2] = 2.0;
        let normals = render(&mut target, uniforms)?;
        assert!(matches!(
            pixel(&normals, 48, 32),
            [187..=188, 231..=232, 243..=244, 255]
        ));
        assert!(matches!(
            pixel(&normals, 67, 32),
            [187..=188, 187..=188, 255, 255]
        ));
        let clear = target.draw_rgba8(Frame {
            clear: [0.25, 0.5, 0.75, 1.0],
            ..lit_frame(uniforms)
        })?;
        assert!(matches!(
            pixel(&clear, 0, 0),
            [136..=137, 187..=188, 224..=225, 255]
        ));
        uniforms.settings[2] = 1.0;
        let shadow_depth = render(&mut target, uniforms)?;
        assert!(matches!(
            pixel(&shadow_depth, 24, 32),
            [224..=225, 224..=225, 224..=225, 255]
        ));

        uniforms.settings[0] = f32::NAN;
        assert!(
            target
                .draw_rgba8(lit_frame(uniforms))
                .unwrap_err()
                .to_string()
                .contains("invalid lighting uniforms")
        );
        assert!(target.last_lighting_timings().is_none());
        uniforms.settings[0] = 0.0;
        assert_eq!(render(&mut target, uniforms)?, shadow_depth);

        let mirror = quad(0.9, 0.8, 0.35, [0.0, 0.0, 1.0]).map(|mut vertex| {
            vertex.albedo_metallic = [1.0; 4];
            vertex.roughness = 0.08;
            vertex
        });
        let highlight = target.draw_rgba8(Frame {
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &mirror,
                uniforms: LightingUniforms {
                    light_matrix: identity,
                    sun: [0.0, 0.0, 1.0, 100.0],
                    settings: [-8.0, 0.0, 0.0, 0.0],
                    ..uniforms
                },
            }),
            ..frame
        })?;
        let highlight = pixel(&highlight, 48, 32);
        assert_eq!(highlight, [255, 255, 255, 255]);

        let ordinary = target.draw_rgba8(frame)?;
        assert_eq!(pixel(&ordinary, 48, 32), [0, 0, 0, 255]);
        assert!(target.last_lighting_timings().is_none());
        println!(
            "{} shadow probes {probes:?}, HDR highlight {highlight:?}, pass ns {times:?}",
            target.adapter_name()
        );
        Ok(())
    }
}
