use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use eframe::{egui, egui_wgpu, wgpu};
use zeph_render::{Project, SceneRenderer};
use zeph_rhi::{Draw, Extent, Frame, Vertex};
use zeph_rhi_wgpu::{WgpuOffscreen, WgpuViewport};

struct NativeGpu {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl NativeGpu {
    fn new(validation: bool) -> Result<Self> {
        Self::with_features(validation, wgpu::Features::empty())
    }

    fn with_features(validation: bool, extra: wgpu::Features) -> Result<Self> {
        let platform = if cfg!(target_os = "windows") {
            wgpu::Backends::DX12
        } else if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::VULKAN
        };
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = platform.with_env();
        descriptor
            .flags
            .set(wgpu::InstanceFlags::VALIDATION, validation);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: adapter.features()
                    & (wgpu::Features::TEXTURE_COMPRESSION_BC | extra),
                required_limits:
                    wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
                ..Default::default()
            }))?;
        let info = adapter.get_info();
        println!(
            "Viewport test adapter {} ({:?}, {} {})",
            info.name, info.backend, info.driver, info.driver_info
        );
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }

    fn viewport(&self, extent: Extent) -> Result<WgpuViewport> {
        WgpuViewport::new(&self.adapter, &self.device, &self.queue, extent)
    }

    fn wait(&self, submission: wgpu::SubmissionIndex) -> Result<()> {
        self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(5)),
        })?;
        Ok(())
    }
}

pub(crate) fn benchmark_render_state() -> Result<egui_wgpu::RenderState> {
    let gpu = NativeGpu::with_features(
        false,
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
    )?;
    let target_format = wgpu::TextureFormat::Rgba8Unorm;
    let renderer = egui_wgpu::Renderer::new(&gpu.device, target_format, Default::default());
    Ok(egui_wgpu::RenderState {
        adapter: gpu.adapter,
        available_adapters: Vec::new(),
        device: gpu.device,
        queue: gpu.queue,
        target_format,
        renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig::LOW_LATENCY,
    })
}

struct Compositor<'a> {
    gpu: &'a NativeGpu,
    extent: Extent,
    renderer: egui_wgpu::Renderer,
    output: wgpu::Texture,
    view: wgpu::TextureView,
}

impl<'a> Compositor<'a> {
    fn new(gpu: &'a NativeGpu, extent: Extent) -> Self {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let output = compositor_target(&gpu.device, extent);
        Self {
            gpu,
            extent,
            view: output.create_view(&Default::default()),
            output,
            renderer: egui_wgpu::Renderer::new(
                &gpu.device,
                format,
                egui_wgpu::RendererOptions {
                    dithering: false,
                    ..Default::default()
                },
            ),
        }
    }

    fn register(&mut self, viewport: &WgpuViewport) -> egui::TextureId {
        self.renderer.register_native_texture(
            &self.gpu.device,
            viewport.display_view(),
            wgpu::FilterMode::Linear,
        )
    }

    fn resize(&mut self, viewport: &WgpuViewport, texture: egui::TextureId) {
        self.extent = viewport.extent();
        self.output = compositor_target(&self.gpu.device, self.extent);
        self.view = self.output.create_view(&Default::default());
        self.renderer.update_egui_texture_from_wgpu_texture(
            &self.gpu.device,
            viewport.display_view(),
            wgpu::FilterMode::Linear,
            texture,
        );
    }

    fn upload(&mut self, pixels: &[u8]) -> egui::TextureId {
        let id = egui::TextureId::Managed(0);
        let size = [self.extent.width as usize, self.extent.height as usize];
        let image = egui::ColorImage::from_rgba_unmultiplied(size, pixels);
        let delta = egui::epaint::ImageDelta::full(image, egui::TextureOptions::LINEAR);
        self.renderer
            .update_texture(&self.gpu.device, &self.gpu.queue, id, &delta);
        id
    }

    fn draw(
        &mut self,
        texture: egui::TextureId,
        copy: Option<(&wgpu::Buffer, u32)>,
    ) -> wgpu::SubmissionIndex {
        let extent = self.extent;
        let rect = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(extent.width as f32, extent.height as f32),
        );
        let mut mesh = egui::Mesh::with_texture(texture);
        mesh.add_rect_with_uv(
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        let jobs = [egui::ClippedPrimitive {
            clip_rect: rect,
            primitive: egui::epaint::Primitive::Mesh(mesh),
        }];
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [extent.width, extent.height],
            pixels_per_point: 1.0,
        };
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let callbacks = self.renderer.update_buffers(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &jobs,
            &screen,
        );
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &screen);
        }
        if let Some((buffer, row_pitch)) = copy {
            encoder.copy_texture_to_buffer(
                self.output.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_pitch),
                        rows_per_image: None,
                    },
                },
                texture_size(extent),
            );
        }
        self.gpu
            .queue
            .submit(callbacks.into_iter().chain([encoder.finish()]))
    }

    fn read_pixels(&mut self, texture: egui::TextureId) -> Result<Vec<u8>> {
        let row = self.extent.width * 4;
        let pitch = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Test compositor pixels"),
            size: u64::from(pitch) * u64::from(self.extent.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let submission = self.draw(texture, Some((&buffer, pitch)));
        let slice = buffer.slice(..);
        let (send, receive) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        self.gpu.wait(submission)?;
        receive
            .try_recv()
            .context("missing compositor map callback")??;
        let pixels = slice
            .get_mapped_range()
            .chunks_exact(pitch as usize)
            .flat_map(|bytes| bytes[..row as usize].iter().copied())
            .collect();
        buffer.unmap();
        Ok(pixels)
    }
}

fn compositor_target(device: &wgpu::Device, extent: Extent) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Test egui surface"),
        size: texture_size(extent),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn texture_size(extent: Extent) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: extent.width,
        height: extent.height,
        depth_or_array_layers: 1,
    }
}

fn showcase() -> Result<Project> {
    Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))
}

fn clear(color: [f32; 4]) -> Frame<'static> {
    Frame {
        material_details: &[],
        material_uvs: &[],
        clear: color,
        vertices: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    }
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn gpu_viewport_composes_the_headless_colors_and_rebinds_after_resize() -> Result<()> {
    let gpu = NativeGpu::new(true)?;
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let mut viewport = gpu.viewport(extent)?;
    let mut compositor = Compositor::new(&gpu, extent);
    let mut headless = WgpuOffscreen::new(extent, true)?;
    let native = compositor.register(&viewport);
    let compare = |viewport: &mut WgpuViewport,
                   compositor: &mut Compositor<'_>,
                   headless: &mut WgpuOffscreen,
                   frame: Frame<'_>,
                   label: &str|
     -> Result<()> {
        viewport.draw(frame)?;
        let reference = headless.draw_rgba8(frame)?;
        let uploaded = compositor.upload(&reference);
        let previous = compositor.read_pixels(uploaded)?;
        let direct = compositor.read_pixels(native)?;
        ensure!(
            direct == previous,
            "{label} pixel mismatch in the editor GPU composition"
        );
        println!("{label}: {} matching RGBA pixels", direct.len() / 4);
        Ok(())
    };
    compare(
        &mut viewport,
        &mut compositor,
        &mut headless,
        clear([0.07, 0.25, 0.31, 1.0]),
        "mid-tone clear",
    )?;
    let vertices = [[-0.8, -0.5], [0.8, -0.5], [0.1, 0.8]].map(|[x, y]| Vertex {
        clip_position: [x, y, 0.5, 1.0],
        color: [0.74, 0.21, 0.53, 0.47],
        ..Default::default()
    });
    let draws = [Draw {
        first_vertex: 0,
        vertex_count: 3,
        texture: None,
        alpha: zeph_rhi::AlphaMode::Opaque,
    }];
    compare(
        &mut viewport,
        &mut compositor,
        &mut headless,
        Frame {
            material_details: &[],
            material_uvs: &[],
            vertices: &vertices,
            draws: &draws,
            ..clear([0.07, 0.25, 0.31, 0.38])
        },
        "fractional-alpha clear and triangle",
    )?;
    let project = showcase()?;
    for label in ["entity-workshop", "hdr-lighting", "visibility-grid"] {
        let index = project.scene_index(Some(label))?;
        let mut scene = SceneRenderer::new(&project, index)?;
        let scene = scene.frame_at_current_pose(&project, extent, Duration::ZERO)?;
        scene.with_frame(None, |frame| {
            compare(&mut viewport, &mut compositor, &mut headless, frame, label)
        })?;
    }

    assert!(!viewport.resize(extent)?);
    assert!(viewport.resize(Extent::default()).is_err());
    assert_eq!(viewport.extent(), extent);
    let resized = Extent {
        width: 127,
        height: 48,
    };
    assert!(viewport.resize(resized)?);
    assert_eq!(viewport.extent(), resized);
    compositor.resize(&viewport, native);
    let frame = clear([0.42, 0.08, 0.65, 1.0]);
    viewport.draw(frame)?;
    let mut headless = WgpuOffscreen::new(resized, true)?;
    let reference = headless.draw_rgba8(frame)?;
    assert_eq!(compositor.read_pixels(native)?, reference);
    println!(
        "resized viewport: {} matching RGBA pixels",
        reference.len() / 4
    );
    let hdr = project.scene_index(Some("hdr-lighting"))?;
    let mut hdr = SceneRenderer::new(&project, hdr)?;
    hdr.frame_at_current_pose(&project, resized, Duration::ZERO)?
        .with_frame(None, |frame| {
            compare(
                &mut viewport,
                &mut compositor,
                &mut headless,
                frame,
                "resized HDR",
            )
        })?;
    Ok(())
}

#[test]
#[ignore = "native GPU presentation comparison for local measurement"]
fn gpu_viewport_composition_benchmark() -> Result<()> {
    let gpu = NativeGpu::new(false)?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut viewport = gpu.viewport(extent)?;
    let mut old = WgpuOffscreen::new(extent, false)?;
    let mut compositor = Compositor::new(&gpu, extent);
    let native = compositor.register(&viewport);
    let project = showcase()?;
    let index = project.scene_index(Some("entity-workshop"))?;
    let mut scene = SceneRenderer::new(&project, index)?;
    let frame = scene.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    frame.with_frame(None, |frame| {
        let mut old_samples = Vec::new();
        let mut gpu_samples = Vec::new();
        let mut measure = |new_path| -> Result<u128> {
            let start = Instant::now();
            let source = if new_path {
                viewport.draw(frame)?;
                native
            } else {
                compositor.upload(&old.draw_rgba8(frame)?)
            };
            gpu.wait(compositor.draw(source, None))?;
            Ok(start.elapsed().as_nanos())
        };
        for sample in 0..330 {
            let (old, direct) = if sample % 2 == 0 {
                (measure(false)?, measure(true)?)
            } else {
                let direct = measure(true)?;
                (measure(false)?, direct)
            };
            if sample >= 30 {
                old_samples.push(old);
                gpu_samples.push(direct);
            }
        }
        println!("readback_upload_ns={old_samples:?}");
        println!("gpu_texture_ns={gpu_samples:?}");
        print_percentiles("Readback and upload", &mut old_samples);
        print_percentiles("GPU texture", &mut gpu_samples);
        Ok(())
    })
}

fn print_percentiles(label: &str, samples: &mut [u128]) {
    samples.sort_unstable();
    let quantile =
        |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1] as f64 / 1e6;
    println!(
        "{label}: {} samples, p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms",
        samples.len(),
        quantile(50),
        quantile(95),
        quantile(99)
    );
}
