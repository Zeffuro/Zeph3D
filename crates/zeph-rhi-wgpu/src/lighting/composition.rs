use anyhow::Result;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, HDR_OVERLAY_SHADER, HDR_WORLD_GUIDE_SHADER,
    HDR_WORLD_SPRITE_SHADER, HdrWorldSpriteMode, TextureHandle,
};

use super::{
    HDR_FORMAT,
    pipeline::{geometry_pipeline, geometry_pipeline_targets, pipeline},
};
use crate::{
    gpu_errors,
    render::{VERTEX_ATTRIBUTES, vertex_layout},
    texture::Textures,
};

pub(super) fn create_world_guide(
    device: &wgpu::Device,
    samples: u32,
) -> Result<wgpu::RenderPipeline> {
    gpu_errors(device, "creating wgpu HDR world guide pipeline", || {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("HDR world guide shader"),
            source: wgpu::ShaderSource::Wgsl(HDR_WORLD_GUIDE_SHADER.into()),
        });
        pipeline(
            device,
            &shader,
            &[],
            ("vs_main", &[vertex_layout(&VERTEX_ATTRIBUTES[..2])]),
            Some(("fs_main", HDR_FORMAT)),
            true,
            samples,
        )
    })
}

pub(super) fn create_particle(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    scene_layout: &wgpu::BindGroupLayout,
    samples: u32,
) -> Result<wgpu::RenderPipeline> {
    gpu_errors(device, "creating wgpu HDR particle pipeline", || {
        geometry_pipeline(
            device,
            shader,
            &[Some(scene_layout)],
            ("vs_hdr_particle", &[vertex_layout(&VERTEX_ATTRIBUTES[..4])]),
            Some(("fs_hdr_particle", Some(HDR_FORMAT))),
            Some(AlphaMode::Blend),
            samples,
        )
    })
}

#[derive(Default)]
pub(super) struct WorldSprites {
    pipelines: [Option<wgpu::RenderPipeline>; HdrWorldSpriteMode::ALL.len()],
}

impl WorldSprites {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        draws: &[Draw],
        samples: u32,
    ) -> Result<()> {
        for mode in HdrWorldSpriteMode::ALL {
            let slot = &mut self.pipelines[mode as usize];
            if slot.is_none()
                && draws
                    .iter()
                    .any(|draw| draw.hdr_world_sprite_mode() == Some(mode))
            {
                let (fragment, alpha) = match mode {
                    HdrWorldSpriteMode::Opaque => ("fs_main", AlphaMode::Opaque),
                    HdrWorldSpriteMode::Blend => ("fs_main", AlphaMode::Blend),
                    HdrWorldSpriteMode::Cutout => ("fs_cutout", AlphaMode::Opaque),
                };
                *slot = Some(gpu_errors(
                    device,
                    "creating wgpu HDR world sprite pipeline",
                    || {
                        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("HDR world sprite shader"),
                            source: wgpu::ShaderSource::Wgsl(HDR_WORLD_SPRITE_SHADER.into()),
                        });
                        geometry_pipeline(
                            device,
                            &shader,
                            &[None, None, None, Some(layout)],
                            ("vs_main", &[vertex_layout(&VERTEX_ATTRIBUTES)]),
                            Some((fragment, Some(HDR_FORMAT))),
                            Some(alpha),
                            samples,
                        )
                    },
                )?);
            }
        }
        Ok(())
    }

    pub(super) fn pipeline(&self, mode: HdrWorldSpriteMode) -> &wgpu::RenderPipeline {
        self.pipelines[mode as usize]
            .as_ref()
            .expect("prepared wgpu HDR world sprite pipeline")
    }

    pub(super) fn bind(
        pass: &mut wgpu::RenderPass<'_>,
        textures: &Textures,
        draw: &Draw,
        texture: TextureHandle,
    ) {
        pass.set_bind_group(
            3,
            textures
                .get_sampled(texture, draw.sprite_sampler())
                .expect("validated world sprite texture"),
            &[],
        );
    }

    pub(super) fn draw_cutouts(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        vertices: &wgpu::Buffer,
        textures: &Textures,
        draws: &[Draw],
    ) {
        let mut cutouts = draws
            .iter()
            .filter(|draw| draw.hdr_world_sprite_mode() == Some(HdrWorldSpriteMode::Cutout))
            .peekable();
        if cutouts.peek().is_none() {
            return;
        }
        pass.set_pipeline(self.pipeline(HdrWorldSpriteMode::Cutout));
        pass.set_vertex_buffer(0, vertices.slice(..));
        for draw in cutouts {
            Self::bind(pass, textures, draw, draw.hdr_world_sprite().unwrap());
            pass.draw(
                draw.first_vertex..draw.first_vertex + draw.vertex_count,
                0..1,
            );
        }
    }
}

#[derive(Default)]
pub(super) struct OverlayPipelines {
    shader: Option<wgpu::ShaderModule>,
    solid: Option<wgpu::RenderPipeline>,
    glyph: Option<wgpu::RenderPipeline>,
    image: Option<wgpu::RenderPipeline>,
}

impl OverlayPipelines {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        scene_layout: &wgpu::BindGroupLayout,
        texture_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        draws: &[Draw],
    ) -> Result<()> {
        let solid = self.solid.is_none()
            && draws
                .iter()
                .any(|draw| draw.is_hdr_overlay() && draw.raster_texture().is_none());
        let glyph = self.glyph.is_none()
            && draws.iter().any(|draw| {
                draw.is_hdr_overlay()
                    && draw.alpha == AlphaMode::Opaque
                    && draw.raster_texture().is_some()
            });
        let image = self.image.is_none()
            && draws
                .iter()
                .any(|draw| draw.is_hdr_overlay() && draw.alpha == AlphaMode::Blend);
        if !solid && !glyph && !image {
            return Ok(());
        }
        let (shader, solid, glyph, image) =
            gpu_errors(device, "creating wgpu HDR overlay pipelines", || {
                let shader = self.shader.clone().unwrap_or_else(|| {
                    device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("HDR overlay shader"),
                        source: wgpu::ShaderSource::Wgsl(HDR_OVERLAY_SHADER.into()),
                    })
                });
                let create = |vertex, fragment, layouts: &[_], blend, attributes| {
                    let targets = [Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })];
                    geometry_pipeline_targets(
                        device,
                        &shader,
                        layouts,
                        (vertex, &[vertex_layout(attributes)]),
                        Some((fragment, &targets)),
                        None,
                        1,
                    )
                };
                let layouts = [Some(scene_layout), Some(texture_layout)];
                let solid = solid.then(|| {
                    create(
                        "vs_main",
                        "fs_solid",
                        &layouts[..1],
                        None,
                        &VERTEX_ATTRIBUTES[..3],
                    )
                });
                let glyph = glyph.then(|| {
                    create(
                        "vs_main",
                        "fs_glyph",
                        &layouts,
                        None,
                        &VERTEX_ATTRIBUTES[..3],
                    )
                });
                let image = image.then(|| {
                    create(
                        "vs_blend",
                        "fs_image_blend",
                        &layouts,
                        Some(wgpu::BlendState::ALPHA_BLENDING),
                        &VERTEX_ATTRIBUTES,
                    )
                });
                (shader, solid, glyph, image)
            })?;
        self.shader = Some(shader);
        if solid.is_some() {
            self.solid = solid;
        }
        if glyph.is_some() {
            self.glyph = glyph;
        }
        if image.is_some() {
            self.image = image;
        }
        Ok(())
    }

    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (vertices, textures): (&wgpu::Buffer, &Textures),
        draws: &[Draw],
    ) {
        pass.set_vertex_buffer(0, vertices.slice(..));
        for draw in draws.iter().filter(|draw| draw.is_hdr_overlay()) {
            if let Some(DrawTexture::Sprite(texture)) = draw.raster_texture() {
                let pipeline = if draw.alpha == AlphaMode::Blend {
                    &self.image
                } else {
                    &self.glyph
                };
                pass.set_pipeline(
                    pipeline
                        .as_ref()
                        .expect("prepared wgpu HDR texture overlay pipeline"),
                );
                pass.set_bind_group(
                    1,
                    textures
                        .get_sampled(texture, draw.sprite_sampler())
                        .expect("validated wgpu HDR glyph texture"),
                    &[],
                );
            } else {
                pass.set_pipeline(
                    self.solid
                        .as_ref()
                        .expect("prepared wgpu HDR solid overlay pipeline"),
                );
            }
            pass.draw(
                draw.first_vertex..draw.first_vertex + draw.vertex_count,
                0..1,
            );
        }
    }
}
