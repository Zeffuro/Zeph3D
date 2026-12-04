use std::sync::Arc;

use anyhow::Result;
use zeph_rhi::{AlphaMode, Draw, DrawTexture, Frame, TEXTURE_SHADER, TextureHandle};

use crate::{
    gpu_errors,
    render::{RenderDevice, VERTEX_ATTRIBUTES, vertex_layout},
};

use super::{
    LINEAR_FORMAT, MOTION_LAYOUT, Temporal, pipeline, raster_depth_state, surfaces::Inputs, target,
    vertex_range,
};

fn texture(draw: &Draw) -> Option<TextureHandle> {
    match (draw.texture, draw.alpha) {
        (
            Some(DrawTexture::Sprite(handle) | DrawTexture::AtlasSprite(handle)),
            AlphaMode::Opaque,
        ) => Some(handle),
        _ => None,
    }
}

pub(super) fn is_cutout(draw: &Draw) -> bool {
    texture(draw).is_some()
}

pub(super) struct SpritePass {
    pipeline: wgpu::RenderPipeline,
    history: Inputs<2>,
}

impl Temporal {
    pub(super) fn sprite_draws(&self, frame: Frame<'_>) -> Option<Arc<[Draw]>> {
        let mut draws = frame
            .stream_draws()
            .iter()
            .filter(|draw| is_cutout(draw))
            .peekable();
        draws.peek()?;
        if let Some(previous) = self
            .committed
            .as_ref()
            .and_then(|sample| sample.sprites.as_ref())
            && draws.clone().eq(previous.iter())
        {
            return Some(previous.clone());
        }
        Some(draws.copied().collect())
    }

    pub(super) fn prepare_sprites(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
    ) -> Result<()> {
        let mut draws = frame
            .stream_draws()
            .iter()
            .filter_map(|draw| texture(draw).map(|texture| (draw, texture)))
            .peekable();
        if draws.peek().is_none() {
            return Ok(());
        }
        let device = &render.device;
        if self.sprites.is_none() {
            self.sprites = Some(gpu_errors(
                device,
                "creating Standard temporal Sprite pipeline",
                || {
                    let history = Inputs::<2>::new(
                        device,
                        &self.settings,
                        [&self.history[0].depth, &self.history[1].depth],
                    );
                    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("Standard temporal Sprite layout"),
                        bind_group_layouts: &[
                            Some(render.textures.layout()),
                            Some(&history.layout),
                        ],
                        immediate_size: 0,
                    });
                    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("Standard temporal Sprite shader"),
                        source: wgpu::ShaderSource::Wgsl(
                            [
                                TEXTURE_SHADER,
                                concat!(
                                    include_str!("../../../shaders/viewport/reprojection.wgsl"),
                                    include_str!(
                                        "../../../shaders/viewport/temporal/settings.wgsl"
                                    ),
                                    include_str!("../../../shaders/viewport/temporal/motion.wgsl"),
                                    include_str!("../../../shaders/viewport/temporal/sprite.wgsl"),
                                ),
                            ]
                            .join("\n")
                            .into(),
                        ),
                    });
                    let pipeline = pipeline(
                        device,
                        &shader,
                        ("Standard temporal Sprites", Some(&layout)),
                        ("vs_temporal_sprite", "fs_temporal_sprite"),
                        &[vertex_layout(&VERTEX_ATTRIBUTES), MOTION_LAYOUT],
                        &[target(LINEAR_FORMAT), target(LINEAR_FORMAT)],
                        Some(raster_depth_state()),
                    );
                    SpritePass { pipeline, history }
                },
            )?);
        }
        for (draw, handle) in draws {
            render
                .textures
                .prepare(device, handle, draw.sprite_sampler())?;
        }
        Ok(())
    }
}

impl SpritePass {
    pub(super) fn draw(
        &self,
        render: &RenderDevice,
        pass: &mut wgpu::RenderPass<'_>,
        draw: &Draw,
        previous: usize,
    ) {
        let handle = texture(draw).expect("temporal cutout Sprite");
        let group = render
            .textures
            .get_sampled(handle, draw.sprite_sampler())
            .expect("prepared Sprite sampler");
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.set_bind_group(1, &self.history.groups[previous], &[]);
        pass.draw(vertex_range(draw), 0..1);
    }
}
