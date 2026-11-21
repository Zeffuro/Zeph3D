use anyhow::{Result, ensure};
use zeph_rhi::{AntiAliasing, Extent, Frame, TextureFormat, TextureHandle, TextureUpload};

use crate::{gpu_errors, render::RenderDevice};

mod premultiply;

const DISPLAY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const RENDER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const COLOR_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

pub struct WgpuViewport {
    render: RenderDevice,
    targets: Targets,
    extent: Extent,
    premultiply: Option<wgpu::RenderPipeline>,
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
        })
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    /// Returns whether the display view changed and needs to be rebound for sampling.
    pub fn resize(&mut self, extent: Extent) -> Result<bool> {
        if extent == self.extent {
            return Ok(false);
        }
        self.targets = Targets::new(&self.render, extent)?;
        self.extent = extent;
        Ok(true)
    }

    /// Sample the display view in a later submission on the same queue.
    pub fn draw(&mut self, frame: Frame<'_>) -> Result<()> {
        zeph_profile::scope!("wgpu viewport encode and submit");
        if frame.visibility.is_some() && !self.render.supports_visibility() {
            return frame.with_cpu_visibility(|frame| self.draw(frame));
        }
        self.render.prepare_offscreen(self.extent, frame)?;
        let device = &self.render.device;
        let premultiply = if premultiply::required(frame) {
            if self.premultiply.is_none() {
                self.premultiply = Some(premultiply::pipeline(device)?);
            }
            let pipeline = self.premultiply.as_ref().unwrap();
            if self.targets.straight.is_none() {
                self.targets.straight =
                    Some(premultiply::Input::new(device, self.extent, pipeline)?);
            }
            Some((pipeline, self.targets.straight.as_ref().unwrap()))
        } else {
            None
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Viewport commands"),
        });
        let output =
            premultiply.map_or(&self.targets.color.render, |(_, input)| &input.color.render);
        self.render
            .encode_offscreen(&mut encoder, output, &self.targets.depth, frame)?;
        if let Some((pipeline, input)) = premultiply {
            input.encode(&mut encoder, &self.targets.color.display, pipeline);
        }
        self.render.queue.submit([encoder.finish()]);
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

    pub fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.render.supports_texture_format(format)
    }

    pub fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        self.render.upload_texture(upload)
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
            usage: COLOR_USAGE,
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
        time::Duration,
    };

    use anyhow::Context;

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
        println!("{}", device.adapter_info().name);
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
        viewport.draw(Frame {
            clear: [0.25, 0.4, 0.6, 0.5],
            vertices: &[],
            draws: &[],
            lighting: None,
            visibility: None,
        })?;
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
}
