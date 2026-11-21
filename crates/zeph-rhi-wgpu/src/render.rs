use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, bail, ensure};
use zeph_rhi::{
    AntiAliasing, Extent, Frame, MAX_VERTICES, OffscreenStage, Options, SHADER, TEXTURE_SET,
    TEXTURE_SHADER, TextureFormat, TextureHandle, TextureUpload, Vertex, offscreen_steps,
};

use crate::{
    attachments::{self, DEPTH_FORMAT},
    gpu_errors,
    lighting::Lighting,
    texture::{self, Textures},
    timing::Timing,
    visibility::{self, Visibility},
};

pub(super) struct RenderDevice {
    pub(super) adapter: wgpu::Adapter,
    pub(super) adapter_name: String,
    pub(super) driver_info: Option<String>,
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) timing: Option<Timing>,
    device_lost: Option<Arc<OnceLock<String>>>,
    pipelines: Pipelines,
    color_format: wgpu::TextureFormat,
    requested_aa: AntiAliasing,
    pub(super) anti_aliasing: AntiAliasing,
    multisampled_color: Option<(Extent, wgpu::TextureView)>,
    lighting: Option<Lighting>,
    visibility: Option<Visibility>,
    visibility_supported: bool,
    textures: Textures,
    vertices: wgpu::Buffer,
}

impl RenderDevice {
    pub(super) fn new(
        adapter: wgpu::Adapter,
        color_format: wgpu::TextureFormat,
        options: Options,
    ) -> Result<Self> {
        let info = adapter.get_info();
        let adapter_name = format!("{} ({})", info.name, info.backend.to_str());
        let available_features = adapter.features();
        let mut required_features = available_features & wgpu::Features::TEXTURE_COMPRESSION_BC;
        if options.gpu_timing {
            let feature = wgpu::Features::TIMESTAMP_QUERY;
            ensure!(
                available_features.contains(feature),
                "GPU timing requested, but {adapter_name} does not support wgpu timestamp queries"
            );
            required_features |= feature;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Zeph3D wgpu device"),
            required_features,
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .with_context(|| format!("requesting wgpu device for {adapter_name}"))?;

        let device_lost = Arc::new(OnceLock::new());
        let lost = device_lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            let _ = lost.set(format!("{reason:?}: {message}"));
        });
        Self::from_device(
            adapter,
            device,
            queue,
            color_format,
            options.gpu_timing,
            options.anti_aliasing,
            Some(device_lost),
        )
    }

    pub(super) fn with_shared_device(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        requested_aa: AntiAliasing,
    ) -> Result<Self> {
        Self::from_device(
            adapter.clone(),
            device.clone(),
            queue.clone(),
            color_format,
            false,
            requested_aa,
            None,
        )
    }

    fn from_device(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        color_format: wgpu::TextureFormat,
        gpu_timing: bool,
        requested_aa: AntiAliasing,
        device_lost: Option<Arc<OnceLock<String>>>,
    ) -> Result<Self> {
        let info = adapter.get_info();
        let adapter_name = format!("{} ({})", info.name, info.backend.to_str());
        let driver = format!("{} {}", info.driver, info.driver_info);
        let driver = driver.trim();
        let driver_info = (!driver.is_empty()).then(|| driver.to_owned());
        let anti_aliasing = attachments::negotiate(requested_aa, &adapter, &device, color_format);
        let samples = attachments::sample_count(anti_aliasing);
        let (textures, pipelines, vertices, timing) =
            gpu_errors(&device, "creating wgpu render resources", || {
                let textures = Textures::new(&device);
                let pipelines = Pipelines::new(&device, color_format, textures.layout(), samples);
                let vertices = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Showcase vertices"),
                    size: (MAX_VERTICES * size_of::<Vertex>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let timing = gpu_timing.then(|| Timing::new(&device, &queue)).transpose();
                (textures, pipelines, vertices, timing)
            })?;

        let visibility_supported = visibility::supported(&adapter, &device);
        Ok(Self {
            adapter,
            adapter_name,
            driver_info,
            device,
            queue,
            timing: timing?,
            device_lost,
            pipelines,
            color_format,
            requested_aa,
            anti_aliasing,
            multisampled_color: None,
            lighting: None,
            visibility: None,
            visibility_supported,
            textures,
            vertices,
        })
    }

    pub(super) fn check_extent(&self, extent: Extent, target: &str) -> Result<()> {
        let Extent { width, height } = extent;
        let limit = self.device.limits().max_texture_dimension_2d;
        ensure!(
            width <= limit && height <= limit,
            "wgpu {target} extent {width}x{height} exceeds the device limit of {limit}"
        );
        Ok(())
    }

    pub(super) fn create_depth(&self, extent: Extent) -> wgpu::TextureView {
        attachments::attachment(
            &self.device,
            "Showcase depth",
            extent,
            DEPTH_FORMAT,
            attachments::sample_count(self.anti_aliasing),
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
    }

    pub(super) fn rebuild_pipelines(&mut self, format: wgpu::TextureFormat) -> Result<()> {
        let anti_aliasing =
            attachments::negotiate(self.requested_aa, &self.adapter, &self.device, format);
        self.pipelines = gpu_errors(&self.device, "rebuilding wgpu render pipelines", || {
            Pipelines::new(
                &self.device,
                format,
                self.textures.layout(),
                attachments::sample_count(anti_aliasing),
            )
        })?;
        self.color_format = format;
        self.anti_aliasing = anti_aliasing;
        self.multisampled_color = None;
        self.lighting = None;
        self.visibility = None;
        Ok(())
    }

    fn prepare_lighting(&mut self, extent: Extent) -> Result<()> {
        let samples = attachments::sample_count(self.anti_aliasing);
        if let Some(lighting) = &mut self.lighting {
            lighting.resize(&self.device, extent, samples)?;
        } else {
            self.lighting = Some(Lighting::new(
                &self.device,
                &self.queue,
                extent,
                self.color_format,
                samples,
            )?);
        }
        Ok(())
    }

    pub(super) fn encode_lighting(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
        offscreen: bool,
    ) -> Result<()> {
        let lighting = self
            .lighting
            .as_ref()
            .context("missing wgpu lighting resources")?;
        let mut scene = frame.lighting.context("missing wgpu lighting frame")?;
        scene.uniforms.settings[3] = f32::from(u8::from(matches!(
            self.color_format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
        )));
        lighting.write(&self.queue, scene);
        lighting.encode(
            encoder,
            output,
            depth,
            frame,
            self.timing.as_ref(),
            offscreen,
        )
    }

    pub(super) fn check_device(&self) -> Result<()> {
        if let Some(reason) = self.device_lost.as_deref().and_then(OnceLock::get) {
            bail!("wgpu device lost: {reason}");
        }
        Ok(())
    }

    pub(super) fn supports_texture_format(&self, format: TextureFormat) -> bool {
        texture::supported(&self.adapter, &self.device, format)
    }

    pub(super) fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        zeph_profile::scope!("wgpu texture upload");
        self.check_device()?;
        ensure!(
            self.supports_texture_format(upload.format),
            "wgpu adapter {} cannot sample {:?} textures",
            self.adapter_name,
            upload.format
        );
        self.textures.upload(&self.device, &self.queue, upload)
    }

    pub(super) fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        self.textures.unload(texture)
    }

    pub(super) fn validate_frame(&self, frame: Frame<'_>) -> Result<()> {
        frame.validate()?;
        self.check_device()?;
        for texture in frame.draws.iter().filter_map(|draw| draw.texture) {
            self.textures.get(texture)?;
        }
        Ok(())
    }

    pub(super) fn prepare_offscreen(&mut self, extent: Extent, frame: Frame<'_>) -> Result<()> {
        self.validate_frame(frame)?;
        self.prepare_passes(extent, frame)
    }

    pub(super) fn prepare_passes(&mut self, extent: Extent, frame: Frame<'_>) -> Result<()> {
        if frame.lighting.is_some() {
            return self.prepare_lighting(extent);
        }
        if self.anti_aliasing == AntiAliasing::Msaa4x
            && self
                .multisampled_color
                .as_ref()
                .is_none_or(|(size, _)| *size != extent)
        {
            let view = gpu_errors(&self.device, "creating wgpu multisampled color", || {
                attachments::attachment(
                    &self.device,
                    "Showcase multisampled color",
                    extent,
                    self.color_format,
                    attachments::sample_count(self.anti_aliasing),
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                )
            })?;
            self.multisampled_color = Some((extent, view));
        }
        self.prepare_visibility(frame)
    }

    pub(super) fn encode_offscreen(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
    ) -> Result<()> {
        if frame.lighting.is_some() {
            return self.encode_lighting(encoder, output, depth, frame, true);
        }
        self.write_vertices(frame);
        for (stage, _) in offscreen_steps(frame.is_textured(), frame.visibility.is_some()) {
            match stage {
                OffscreenStage::Cull => self.encode_visibility(encoder, frame),
                OffscreenStage::Draw => self.encode_pass(encoder, output, depth, frame),
                OffscreenStage::Readback => break,
            }
        }
        Ok(())
    }

    pub(super) fn write_vertices(&self, frame: Frame<'_>) {
        if !frame.vertices.is_empty() {
            self.queue
                .write_buffer(&self.vertices, 0, bytemuck::cast_slice(frame.vertices));
        }
    }

    pub(super) fn supports_visibility(&self) -> bool {
        self.visibility_supported
    }

    fn prepare_visibility(&mut self, frame: Frame<'_>) -> Result<()> {
        if let Some(batch) = frame.visibility {
            let capacity = batch.instances.len().max(1);
            if self
                .visibility
                .as_ref()
                .is_none_or(|pass| pass.culler.capacity() < capacity)
            {
                self.visibility = Some(gpu_errors(
                    &self.device,
                    "creating wgpu visibility resources",
                    || {
                        Visibility::new(
                            &self.device,
                            self.color_format,
                            capacity,
                            attachments::sample_count(self.anti_aliasing),
                        )
                    },
                )??);
            }
            self.visibility
                .as_ref()
                .unwrap()
                .culler
                .write(&self.queue, batch);
        }
        Ok(())
    }

    pub(super) fn encode_visibility(&self, encoder: &mut wgpu::CommandEncoder, frame: Frame<'_>) {
        zeph_profile::scope!("wgpu encode visibility compute");
        let batch = frame
            .visibility
            .expect("visibility stage must have instances");
        self.visibility
            .as_ref()
            .expect("prepared wgpu visibility pass")
            .culler
            .encode(encoder, batch.instances.len(), self.timing.as_ref());
    }

    pub(super) fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: Frame<'_>,
    ) {
        zeph_profile::scope!("wgpu encode draw pass");
        let visibility = frame.visibility.map(|_| {
            self.visibility
                .as_ref()
                .expect("prepared wgpu visibility pass")
        });
        let [r, g, b, a] = frame.clear.map(f64::from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Showcase pass"),
            color_attachments: &[Some(attachments::color_attachment(
                output,
                self.multisampled_color.as_ref().map(|(_, view)| view),
                wgpu::Color { r, g, b, a },
            ))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: self
                .timing
                .as_ref()
                .map(|timing| timing.pass_writes(u32::from(visibility.is_some()))),
            ..Default::default()
        });
        if let Some(visibility) = visibility {
            visibility.draw(&mut pass);
            return;
        }
        if !frame.draws.is_empty() {
            pass.set_vertex_buffer(0, self.vertices.slice(..));
        }
        for draw in frame.draws {
            if let Some(texture) = draw.texture {
                let texture = self
                    .textures
                    .get(texture)
                    .expect("draw texture handle was validated");
                pass.set_pipeline(&self.pipelines.textured);
                pass.set_bind_group(TEXTURE_SET, texture, &[]);
            } else {
                pass.set_pipeline(&self.pipelines.colored);
            }
            pass.draw(
                draw.first_vertex..draw.first_vertex + draw.vertex_count,
                0..1,
            );
        }
    }
}

pub(super) struct Pipelines {
    colored: wgpu::RenderPipeline,
    pub(super) textured: wgpu::RenderPipeline,
}

impl Pipelines {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x2, 3 => Float32x4, 4 => Float32x4
        ];
        let color_attributes = [attributes[0], attributes[1], attributes[3], attributes[4]];
        let mut bind_group_layouts = [None; TEXTURE_SET as usize + 1];
        bind_group_layouts[TEXTURE_SET as usize] = Some(texture_layout);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Showcase textured pipeline layout"),
            bind_group_layouts: &bind_group_layouts,
            immediate_size: 0,
        });
        Self {
            colored: create_pipeline(device, format, SHADER, None, &color_attributes, samples),
            textured: create_pipeline(
                device,
                format,
                TEXTURE_SHADER,
                Some(&layout),
                &attributes[..3],
                samples,
            ),
        }
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    source: &str,
    layout: Option<&wgpu::PipelineLayout>,
    attributes: &[wgpu::VertexAttribute],
    samples: u32,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Showcase shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Showcase pipeline"),
        layout,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            }],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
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
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
