use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{AntiAliasing, Extent, Frame, Options, TextureFormat, TextureHandle, TextureUpload};

use crate::{
    gpu_errors, new_instance, render::RenderDevice, request_adapter, timing::LIGHTING_PASSES,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const COLOR_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::COPY_SRC);

pub struct WgpuOffscreen {
    pub(super) render: RenderDevice,
    output: wgpu::Texture,
    view: wgpu::TextureView,
    depth: wgpu::TextureView,
    staging: wgpu::Buffer,
    size: wgpu::Extent3d,
    row_bytes: u32,
    row_pitch: u32,
    last_lighting_timings: Option<[f64; LIGHTING_PASSES]>,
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
        let render = RenderDevice::new(adapter, FORMAT, options)?;
        render.check_extent(extent, "offscreen")?;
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
        let (output, view, depth, staging) =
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
                let depth = render.create_depth(extent);
                let staging = render.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Offscreen readback"),
                    size: staging_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (output, view, depth, staging)
            })?;
        Ok(Self {
            render,
            output,
            view,
            depth,
            staging,
            size,
            row_bytes,
            row_pitch,
            last_lighting_timings: None,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.render.adapter_name
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.render.anti_aliasing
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

    pub fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.render.unload_texture(texture)
    }

    /// Shadow, shade, and tone-map times in nanoseconds.
    pub fn last_lighting_timings(&self) -> Option<[f64; LIGHTING_PASSES]> {
        self.last_lighting_timings
    }

    /// Returns tightly packed sRGB RGBA8 pixels in row order from the top left.
    pub fn draw_rgba8(&mut self, frame: Frame<'_>) -> Result<Vec<u8>> {
        if frame.visibility.is_some() && !self.render.supports_visibility() {
            return frame.with_cpu_visibility(|frame| self.draw_rgba8(frame));
        }
        self.last_lighting_timings = None;
        let submission = self.submit_frame(frame, true)?;
        let pixels = self.read_pixels(submission.clone())?;
        if let Some(timing) = self
            .render
            .timing
            .as_ref()
            .filter(|_| frame.lighting.is_some())
        {
            self.last_lighting_timings = Some(timing.read(&self.render.device, submission)?);
        }
        Ok(pixels)
    }

    pub fn timed_frame(&mut self, frame: Frame<'_>) -> Result<f64> {
        if frame.visibility.is_some() && !self.render.supports_visibility() {
            return frame.with_cpu_visibility(|frame| self.timed_frame(frame));
        }
        self.last_lighting_timings = None;
        ensure!(
            self.render.timing.is_some(),
            "offscreen frame timing requires GPU timestamps"
        );
        let submission = self.submit_frame(frame, false)?;
        let timing = self.render.timing.as_ref().unwrap();
        let device = &self.render.device;
        if frame.lighting.is_some() {
            let passes = timing.read::<LIGHTING_PASSES>(device, submission)?;
            self.last_lighting_timings = Some(passes);
            Ok(passes.into_iter().sum())
        } else if frame.visibility.is_some() {
            let [compute, draw] = timing.read::<2>(device, submission)?;
            Ok(compute + draw)
        } else {
            let [draw] = timing.read::<1>(device, submission)?;
            Ok(draw)
        }
    }

    fn submit_frame(&mut self, frame: Frame<'_>, pixels: bool) -> Result<wgpu::SubmissionIndex> {
        zeph_profile::scope!("wgpu offscreen encode and submit");
        self.render.prepare_offscreen(
            Extent {
                width: self.size.width,
                height: self.size.height,
            },
            frame,
        )?;
        gpu_errors(
            &self.render.device,
            "submitting wgpu offscreen draw",
            || {
                let mut encoder = self
                    .render
                    .device
                    .create_command_encoder(&Default::default());
                self.render
                    .encode_offscreen(&mut encoder, &self.view, &self.depth, frame)?;
                if let Some(timing) = &self.render.timing {
                    if frame.lighting.is_some() {
                        timing.resolve::<LIGHTING_PASSES>(&mut encoder);
                    } else if !pixels {
                        if frame.visibility.is_some() {
                            timing.resolve::<2>(&mut encoder);
                        } else {
                            timing.resolve::<1>(&mut encoder);
                        }
                    }
                }
                if pixels {
                    self.copy_to_staging(&mut encoder);
                }
                Ok::<_, anyhow::Error>(self.render.queue.submit([encoder.finish()]))
            },
        )?
    }

    fn copy_to_staging(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.row_pitch),
                    rows_per_image: None,
                },
            },
            self.size,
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
    use zeph_rhi::{Draw, LightingFrame, LightingUniforms, LightingVertex, Vertex};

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
        let bindings = [None, Some(texture), None, None];
        let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
            first_vertex: (index * 6) as u32,
            vertex_count: 6,
            texture: bindings[index],
        });
        let frame = Frame {
            clear: [0.0, 0.0, 0.25, 0.5],
            vertices: &vertices,
            draws: &draws,
            lighting: None,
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

        let pixels = target.draw_rgba8(Frame {
            clear: [1.0, 0.0, 1.0, 1.0],
            vertices: &[],
            draws: &[],
            lighting: None,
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
        };
        uniforms.light_matrix[2][0] = 1.0;
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            draws: &[],
            lighting: None,
            visibility: None,
        };
        let lit_frame = |uniforms| Frame {
            lighting: Some(LightingFrame {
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
        uniforms.light_matrix[2][0] = -1.0;
        uniforms.sun[0] = 0.6;
        let reverse = render(&mut target, uniforms)?;
        let probes = [
            pixel(&forward, 29, 32),
            pixel(&forward, 67, 32),
            pixel(&reverse, 29, 32),
            pixel(&reverse, 67, 32),
        ];
        assert!(probes[0][0] > probes[1][0], "{probes:?}");
        assert!(probes[3][0] > probes[2][0], "{probes:?}");
        assert_eq!(probes[0], probes[3]);
        assert_eq!(probes[1], probes[2]);

        uniforms.settings[0] = 0.0;
        let bright = render(&mut target, uniforms)?;
        let exposed = pixel(&bright, 67, 32);
        assert!(exposed[0] > probes[3][0]);
        uniforms.settings[2] = 3.0;
        let clipped = render(&mut target, uniforms)?;
        assert_ne!(pixel(&clipped, 67, 32), exposed);
        uniforms.settings[2] = 4.0;
        let environment_a = render(&mut target, uniforms)?;
        uniforms.settings[1] = 1.0;
        let environment_b = render(&mut target, uniforms)?;
        assert_ne!(pixel(&environment_a, 67, 32), pixel(&environment_b, 67, 32));

        let pole_quad = quad(0.9, 0.8, 0.35, [0.0, 1.0, 0.0]).map(|mut vertex| {
            vertex.albedo_metallic = [1.0; 4];
            vertex.roughness = 1.0;
            vertex
        });
        let pole = target.draw_rgba8(Frame {
            lighting: Some(LightingFrame {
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
