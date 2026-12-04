use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, DrawTexture, Frame, HdrWorldSpriteMode, LightingPlan,
    TextureHandle, TextureSlots,
};

use crate::{
    ascii::AsciiOutput,
    context::Gpu,
    draw_descriptors::DrawDescriptors,
    multisample::HDR_FORMAT,
    oit::OitTargets,
    pipeline::{Blend, Graphics, Pipeline, mesh_attributes, mesh_bindings},
    screen_overlay::AsciiOverlay,
    texture::{Texture, TextureBindings},
    visibility::IndexedVisibility,
};

use super::{GeometryPass, Lighting, Materials, Radiance};

#[derive(Default)]
pub(crate) struct DrawKinds {
    pub materials: bool,
    pub custom_sprite_sampling: bool,
    world_guides: bool,
    particles: bool,
    sprites: [bool; HdrWorldSpriteMode::ALL.len()],
    overlays: bool,
}

impl DrawKinds {
    pub fn uses_vertices(&self) -> bool {
        self.materials
            || self.world_guides
            || self.particles
            || self.sprites.contains(&true)
            || self.overlays
    }
}

pub(crate) struct DrawStreams<'a> {
    pub plan: &'static LightingPlan,
    pub kinds: DrawKinds,
    pub vertices: vk::Buffer,
    pub material_streams: Option<[vk::Buffer; 3]>,
    pub terrain: Option<vk::DescriptorSet>,
    pub textures: &'a TextureSlots<Texture>,
    pub draw_descriptors: &'a DrawDescriptors,
    pub ascii_overlay: Option<&'a AsciiOverlay>,
    pub indexed: Option<&'a IndexedVisibility>,
    pub oit: Option<&'a OitTargets>,
}

impl DrawStreams<'_> {
    fn sprite_descriptor(&self, draw: &Draw, handle: TextureHandle) -> vk::DescriptorSet {
        self.draw_descriptors
            .custom_sprite_set(draw)
            .unwrap_or_else(|| {
                self.textures
                    .get(handle)
                    .expect("validated sprite texture")
                    .descriptor()
            })
    }
}

impl Lighting {
    pub fn prepare_draws(
        &mut self,
        frame: Frame<'_>,
        slots: &TextureSlots<Texture>,
        textures: &mut TextureBindings,
        indexed_blend: Option<Blend>,
        ascii: bool,
    ) -> Result<DrawKinds> {
        let indexed = frame.visibility.is_some();
        let lighting = frame.lighting.expect("lighting frame was selected");
        let mut kinds = DrawKinds::default();
        for draw in frame.hdr_composition_draws() {
            if draw.is_hdr_world_guide() {
                kinds.world_guides |= lighting.shows_world_guides();
            } else if draw.is_particle() {
                kinds.particles |= lighting.shows_particles();
            } else if let Some(mode) = draw.hdr_world_sprite_mode() {
                if lighting.shows_world_guides() {
                    kinds.sprites[mode as usize] = true;
                    kinds.custom_sprite_sampling |= draw.custom_sprite_sampling().is_some();
                }
            } else if !draw.is_hdr_overlay() {
                kinds.materials = true;
            } else if lighting.shows_overlay() {
                kinds.custom_sprite_sampling |= draw.custom_sprite_sampling().is_some();
                kinds.overlays = true;
            }
        }
        if indexed || kinds.materials {
            if self.materials.is_none() {
                self.materials = Some(Materials::new(self.gpu.clone())?);
            }
            let materials = self
                .materials
                .as_mut()
                .expect("HDR material resources were allocated");
            if indexed {
                let radiance = self
                    .radiance
                    .as_ref()
                    .filter(|_| frame.uses_3d_radiance())
                    .and_then(Radiance::indexed_bindings)
                    .map(|(layout, _)| layout);
                materials.prepare_indexed(
                    frame,
                    (&self.bindings, radiance),
                    slots,
                    textures,
                    self.anti_aliasing,
                    indexed_blend,
                )?;
            } else {
                materials.prepare(frame, &self.bindings, slots, textures, self.anti_aliasing)?;
            }
        }
        if kinds.world_guides && self.world_guide_pipeline.is_none() {
            self.world_guide_pipeline = Some(
                world_guide_pipeline(self.gpu.clone(), self.anti_aliasing)
                    .context("create Vulkan HDR world guide pipeline")?,
            );
        }
        if kinds.particles && self.particle_pipeline.is_none() {
            ensure!(
                self.gpu.supports_attachment_blend(HDR_FORMAT),
                "Vulkan HDR attachment format does not support particle blending"
            );
            self.particle_pipeline = Some(
                particle_pipeline(
                    self.gpu.clone(),
                    self.bindings.uniform_layout,
                    self.anti_aliasing,
                )
                .context("create Vulkan HDR particle pipeline")?,
            );
        }
        let layouts = [self.bindings.uniform_layout, textures.layout];
        for mode in HdrWorldSpriteMode::ALL {
            let index = mode as usize;
            if kinds.sprites[index] && self.sprite_pipelines[index].is_none() {
                ensure!(
                    mode != HdrWorldSpriteMode::Blend
                        || self.gpu.supports_attachment_blend(HDR_FORMAT),
                    "Vulkan HDR attachment format does not support sprite blending"
                );
                let [uniform, texture] = layouts;
                let sprite_layouts = [uniform, uniform, uniform, texture];
                self.sprite_pipelines[index] = Some(
                    sprite_pipeline(self.gpu.clone(), &sprite_layouts, mode, self.anti_aliasing)
                        .context("create Vulkan HDR world sprite pipeline")?,
                );
            }
        }
        if kinds.overlays && !ascii {
            let target = self.target.as_mut().expect("lighting target was prepared");
            let overlays = frame
                .hdr_composition_draws()
                .iter()
                .copied()
                .filter(Draw::is_hdr_overlay);
            target
                .overlays
                .prepare(&self.gpu, target.format.format, layouts, overlays)?;
        }
        Ok(kinds)
    }

    pub(super) fn record_world_guides(
        &self,
        cmd: vk::CommandBuffer,
        draws: &[Draw],
        streams: &DrawStreams<'_>,
    ) {
        if !streams.kinds.world_guides {
            return;
        }
        let pipeline = self
            .world_guide_pipeline
            .as_ref()
            .expect("HDR world guide pipeline was prepared");
        let device = &self.gpu.device;
        unsafe {
            device.cmd_bind_vertex_buffers(cmd, 0, &[streams.vertices], &[0]);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
            for draw in draws.iter().filter(|draw| draw.is_hdr_world_guide()) {
                device.cmd_draw(cmd, draw.vertex_count, 1, draw.first_vertex, 0);
            }
        }
    }

    pub(super) fn record_blended(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        draws: &[Draw],
        sets: &[vk::DescriptorSet],
        streams: &DrawStreams<'_>,
    ) {
        if let Some(indexed) = streams.indexed {
            self.record_indexed_blend(cmd, pass, sets, indexed, false);
            return;
        }
        let materials = streams.material_streams.map(|buffers| {
            (
                self.materials
                    .as_ref()
                    .expect("HDR material resources were prepared"),
                buffers,
            )
        });
        let blend_sprite = HdrWorldSpriteMode::Blend as usize;
        if !streams.kinds.particles && !streams.kinds.sprites[blend_sprite] {
            if let Some((materials, buffers)) = materials {
                materials.record_batch(cmd, pass, sets, (buffers, None), true, 0);
            }
            return;
        }
        let mut material_draws = materials
            .map_or(&[][..], |(materials, _)| materials.blended())
            .iter();
        let mut active_pipeline = vk::Pipeline::null();
        let mut material_layout = vk::PipelineLayout::null();
        for draw in draws
            .iter()
            .filter(|draw| draw.alpha == AlphaMode::Blend && !draw.is_hdr_overlay())
        {
            let billboard = if draw.is_particle() {
                streams.kinds.particles.then(|| {
                    self.particle_pipeline
                        .as_ref()
                        .expect("prepared particle pipeline")
                })
            } else if draw.hdr_world_sprite().is_some() {
                streams.kinds.sprites[blend_sprite].then(|| {
                    self.sprite_pipelines[blend_sprite]
                        .as_ref()
                        .expect("prepared world sprite pipeline")
                })
            } else {
                let (materials, buffers) = materials.expect("HDR material resources were prepared");
                if material_layout == vk::PipelineLayout::null() {
                    material_layout = materials.bind(cmd, pass, sets, buffers, AlphaMode::Blend);
                    active_pipeline = vk::Pipeline::null();
                }
                let draw = material_draws
                    .next()
                    .expect("HDR blend descriptor was prepared");
                materials.record_draw(cmd, material_layout, draw, 0);
                continue;
            };
            if let Some(pipeline) = billboard {
                self.record_billboard(cmd, pipeline, draw, streams, &mut active_pipeline);
                material_layout = vk::PipelineLayout::null();
            }
        }
    }

    pub(super) fn record_opaque_sprites(
        &self,
        cmd: vk::CommandBuffer,
        draws: &[Draw],
        streams: &DrawStreams<'_>,
    ) {
        if !streams.kinds.sprites[HdrWorldSpriteMode::Opaque as usize]
            && !streams.kinds.sprites[HdrWorldSpriteMode::Cutout as usize]
        {
            return;
        }
        let mut active = vk::Pipeline::null();
        for draw in draws.iter().filter(|draw| draw.alpha == AlphaMode::Opaque) {
            if let Some(mode) = draw.hdr_world_sprite_mode() {
                let pipeline = self.sprite_pipelines[mode as usize]
                    .as_ref()
                    .expect("prepared world sprite pipeline");
                self.record_billboard(cmd, pipeline, draw, streams, &mut active);
            }
        }
    }

    pub(super) fn record_blend_sprites(
        &self,
        cmd: vk::CommandBuffer,
        draws: &[Draw],
        streams: &DrawStreams<'_>,
    ) {
        let mode = HdrWorldSpriteMode::Blend;
        if !streams.kinds.sprites[mode as usize] {
            return;
        }
        let pipeline = self.sprite_pipelines[mode as usize]
            .as_ref()
            .expect("prepared world sprite pipeline");
        let mut active = vk::Pipeline::null();
        for draw in draws
            .iter()
            .filter(|draw| draw.hdr_world_sprite_mode() == Some(mode))
        {
            self.record_billboard(cmd, pipeline, draw, streams, &mut active);
        }
    }

    fn record_billboard(
        &self,
        cmd: vk::CommandBuffer,
        pipeline: &Pipeline,
        draw: &Draw,
        streams: &DrawStreams<'_>,
        active: &mut vk::Pipeline,
    ) {
        let device = &self.gpu.device;
        let point = vk::PipelineBindPoint::GRAPHICS;
        unsafe {
            if *active != pipeline.handle {
                device.cmd_bind_vertex_buffers(cmd, 0, &[streams.vertices], &[0]);
                device.cmd_bind_pipeline(cmd, point, pipeline.handle);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    point,
                    pipeline.layout,
                    0,
                    &[self.bindings.uniform],
                    &[],
                );
                *active = pipeline.handle;
            }
            if let Some(handle) = draw.hdr_world_sprite() {
                device.cmd_bind_descriptor_sets(
                    cmd,
                    point,
                    pipeline.layout,
                    3,
                    &[streams.sprite_descriptor(draw, handle)],
                    &[],
                );
            }
            device.cmd_draw(cmd, draw.vertex_count, 1, draw.first_vertex, 0);
        }
    }

    pub(super) fn record_overlays(
        &self,
        cmd: vk::CommandBuffer,
        draws: &[Draw],
        streams: &DrawStreams<'_>,
        ascii: Option<AsciiOutput<'_>>,
    ) {
        if !streams.kinds.overlays {
            return;
        }
        let draws = draws
            .iter()
            .copied()
            .filter(Draw::is_hdr_overlay)
            .map(|draw| {
                let texture = match draw.raster_texture() {
                    Some(DrawTexture::Sprite(handle)) => {
                        Some(streams.sprite_descriptor(&draw, handle))
                    }
                    _ => None,
                };
                (draw, texture)
            });
        if let Some(output) = ascii {
            streams
                .ascii_overlay
                .expect("prepared ASCII overlays")
                .record(output, cmd, streams.vertices, draws);
        } else {
            let target = self.target.as_ref().expect("lighting target was prepared");
            target.overlays.record(
                &self.gpu.device,
                cmd,
                streams.vertices,
                self.bindings.uniform,
                draws,
            );
        }
    }
}

fn world_guide_pipeline(gpu: Rc<Gpu>, anti_aliasing: AntiAliasing) -> Result<Pipeline> {
    let bindings = mesh_bindings();
    let attributes = mesh_attributes();
    Pipeline::new(
        gpu,
        &[],
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/hdr_world_guide.spv")),
            vertex: c"vs_main",
            fragment: Some(c"fs_main"),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..1])
                .vertex_attribute_descriptions(&attributes[..2]),
            colors: &[HDR_FORMAT],
            depth: true,
            blend: Blend::Replace,
            anti_aliasing,
        },
    )
}

fn particle_pipeline(
    gpu: Rc<Gpu>,
    uniform_layout: vk::DescriptorSetLayout,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    let bindings = mesh_bindings();
    let attributes = mesh_attributes();
    Pipeline::new(
        gpu,
        &[uniform_layout],
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/lighting.spv")),
            vertex: c"vs_hdr_particle",
            fragment: Some(c"fs_hdr_particle"),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..1])
                .vertex_attribute_descriptions(&attributes[..4]),
            colors: &[HDR_FORMAT],
            depth: true,
            blend: Blend::SourceOver,
            anti_aliasing,
        },
    )
}

fn sprite_pipeline(
    gpu: Rc<Gpu>,
    layouts: &[vk::DescriptorSetLayout],
    mode: HdrWorldSpriteMode,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    let bindings = mesh_bindings();
    let attributes = mesh_attributes();
    let (fragment, blend) = match mode {
        HdrWorldSpriteMode::Opaque => (c"fs_main", Blend::Replace),
        HdrWorldSpriteMode::Blend => (c"fs_main", Blend::SourceOver),
        HdrWorldSpriteMode::Cutout => (c"fs_cutout", Blend::Replace),
    };
    Pipeline::new(
        gpu,
        layouts,
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/hdr_world_sprite.spv")),
            vertex: c"vs_main",
            fragment: Some(fragment),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..1])
                .vertex_attribute_descriptions(&attributes[..5]),
            colors: &[HDR_FORMAT],
            depth: true,
            blend,
            anti_aliasing,
        },
    )
}
