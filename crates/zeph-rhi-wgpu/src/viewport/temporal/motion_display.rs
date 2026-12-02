use anyhow::Result;

use super::{Temporal, bind, fullscreen, pipeline, target, texture};
use crate::{gpu_errors, viewport::DISPLAY_FORMAT};

pub(super) struct MotionDisplay {
    pipeline: wgpu::RenderPipeline,
    inputs: [wgpu::BindGroup; 2],
}

impl Temporal {
    pub(in crate::viewport) fn prepare_motion_display(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<()> {
        if self.motion_display.is_none() {
            self.motion_display = Some(MotionDisplay::new(
                device,
                &self.motion,
                self.history.each_ref().map(|slot| &slot.depth),
            )?);
        }
        Ok(())
    }
}

impl MotionDisplay {
    fn new(
        device: &wgpu::Device,
        vectors: &wgpu::TextureView,
        depth: [&wgpu::TextureView; 2],
    ) -> Result<Self> {
        gpu_errors(device, "creating temporal motion visualization", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport motion display shader"),
                source: wgpu::ShaderSource::Wgsl(
                    include_str!("../../../shaders/viewport/motion_display.wgsl").into(),
                ),
            });
            let pipeline = pipeline(
                device,
                &shader,
                ("Temporal motion visualization", None),
                ("vs_display", "fs_temporal_motion_display"),
                &[],
                &[target(DISPLAY_FORMAT)],
                None,
            );
            let inputs = depth.map(|depth| {
                bind(
                    device,
                    &pipeline,
                    "Temporal motion visualization inputs",
                    &[texture(0, vectors), texture(3, depth)],
                )
            });
            Self { pipeline, inputs }
        })
    }

    pub(super) fn present(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        write: usize,
    ) {
        fullscreen(
            encoder,
            "Temporal motion visualization",
            (&self.pipeline, &self.inputs[write]),
            output,
            None,
        );
    }
}
