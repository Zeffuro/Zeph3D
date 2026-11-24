use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{AlphaMode, AntiAliasing, Draw, DrawTexture, Frame, LightingPlan, TextureSlots};

use crate::{
    context::Gpu,
    multisample::HDR_FORMAT,
    oit::OitTargets,
    pipeline::{Blend, Graphics, Pipeline, mesh_attributes, mesh_bindings},
    texture::{Texture, TextureBindings},
    visibility::IndexedVisibility,
};

use super::{GeometryPass, Lighting, Materials};

#[derive(Default)]
pub(crate) struct DrawKinds {
    pub materials: bool,
    pub filtered_overlays: bool,
    world_guides: bool,
    particles: bool,
    sprites: [bool; 2],
    solid_overlay: bool,
    glyph_overlay: bool,
    image_overlay: bool,
}

impl DrawKinds {
    pub fn uses_vertices(&self) -> bool {
        self.materials
            || self.world_guides
            || self.particles
            || self.sprites[0]
            || self.sprites[1]
            || self.solid_overlay
            || self.glyph_overlay
            || self.image_overlay
    }
}

pub(crate) struct DrawStreams<'a> {
    pub plan: &'static LightingPlan,
    pub kinds: DrawKinds,
    pub vertices: vk::Buffer,
    pub material_streams: Option<[vk::Buffer; 3]>,
    pub textures: &'a TextureSlots<Texture>,
    pub filtered_overlays: &'a [[vk::DescriptorSet; 3]],
    pub indexed: Option<&'a IndexedVisibility>,
    pub oit: Option<&'a OitTargets>,
}

impl Lighting {
    pub fn prepare_draws(
        &mut self,
        frame: Frame<'_>,
        slots: &TextureSlots<Texture>,
        textures: &mut TextureBindings,
        indexed_blend: Option<Blend>,
    ) -> Result<DrawKinds> {
        if frame.visibility.is_some() {
            if self.materials.is_none() {
                self.materials = Some(Materials::new(self.gpu.clone())?);
            }
            self.materials
                .as_mut()
                .expect("HDR material resources were allocated")
                .prepare_indexed(
                    frame,
                    &self.bindings,
                    slots,
                    textures,
                    self.anti_aliasing,
                    indexed_blend,
                )?;
            return Ok(DrawKinds::default());
        }
        let lighting = frame.lighting.expect("lighting frame was selected");
        let mut kinds = DrawKinds::default();
        for draw in frame.draws {
            if draw.is_hdr_world_guide() {
                kinds.world_guides |= lighting.shows_world_guides();
            } else if draw.is_particle() {
                kinds.particles |= lighting.shows_particles();
            } else if draw.hdr_world_sprite().is_some() {
                kinds.sprites[usize::from(draw.alpha == AlphaMode::Blend)] |=
                    lighting.shows_world_guides();
            } else if !draw.is_hdr_overlay() {
                kinds.materials = true;
            } else if lighting.shows_overlay() {
                kinds.filtered_overlays |= draw.filtered_overlay_texture().is_some();
                match (draw.raster_texture(), draw.alpha) {
                    (None, _) => kinds.solid_overlay = true,
                    (Some(_), AlphaMode::Blend) => kinds.image_overlay = true,
                    (Some(_), _) => kinds.glyph_overlay = true,
                }
            }
        }
        if kinds.materials {
            if self.materials.is_none() {
                self.materials = Some(Materials::new(self.gpu.clone())?);
            }
            self.materials
                .as_mut()
                .expect("HDR material resources were allocated")
                .prepare(frame, &self.bindings, slots, textures, self.anti_aliasing)?;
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
        for (index, blend) in [Blend::Replace, Blend::SourceOver].into_iter().enumerate() {
            if kinds.sprites[index] && self.sprite_pipelines[index].is_none() {
                ensure!(
                    index == 0 || self.gpu.supports_attachment_blend(HDR_FORMAT),
                    "Vulkan HDR attachment format does not support sprite blending"
                );
                let [uniform, texture] = layouts;
                let sprite_layouts = [uniform, uniform, uniform, texture];
                self.sprite_pipelines[index] = Some(
                    sprite_pipeline(self.gpu.clone(), &sprite_layouts, blend, self.anti_aliasing)
                        .context("create Vulkan HDR world sprite pipeline")?,
                );
            }
        }
        let target = self.target.as_mut().expect("lighting target was prepared");
        if kinds.solid_overlay && target.solid_overlay.is_none() {
            target.solid_overlay = Some(
                overlay_pipeline(
                    self.gpu.clone(),
                    &layouts[..1],
                    target.format.format,
                    c"fs_solid",
                    Blend::Replace,
                )
                .context("create Vulkan HDR solid overlay pipeline")?,
            );
        }
        if kinds.glyph_overlay && target.glyph_overlay.is_none() {
            target.glyph_overlay = Some(
                overlay_pipeline(
                    self.gpu.clone(),
                    &layouts,
                    target.format.format,
                    c"fs_glyph",
                    Blend::Replace,
                )
                .context("create Vulkan HDR glyph overlay pipeline")?,
            );
        }
        if kinds.image_overlay && target.image_overlay.is_none() {
            ensure!(
                self.gpu.supports_attachment_blend(target.format.format),
                "Vulkan destination format does not support UI image blending"
            );
            target.image_overlay = Some(
                overlay_pipeline(
                    self.gpu.clone(),
                    &layouts,
                    target.format.format,
                    c"fs_image_blend",
                    Blend::StraightSourceOver,
                )
                .context("create Vulkan HDR image overlay pipeline")?,
            );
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
        if !streams.kinds.particles && !streams.kinds.sprites[1] {
            if let Some((materials, buffers)) = materials {
                materials.record_batch(cmd, pass, sets, buffers, true, 0);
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
                streams.kinds.sprites[1].then(|| {
                    self.sprite_pipelines[1]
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
        if !streams.kinds.sprites[0] {
            return;
        }
        let pipeline = self.sprite_pipelines[0]
            .as_ref()
            .expect("prepared world sprite pipeline");
        let mut active = vk::Pipeline::null();
        for draw in draws
            .iter()
            .filter(|draw| draw.alpha == AlphaMode::Opaque && draw.hdr_world_sprite().is_some())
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
                let texture = streams
                    .textures
                    .get(handle)
                    .expect("validated world sprite texture");
                device.cmd_bind_descriptor_sets(
                    cmd,
                    point,
                    pipeline.layout,
                    3,
                    &[texture.descriptor()],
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
    ) {
        if !streams.kinds.solid_overlay
            && !streams.kinds.glyph_overlay
            && !streams.kinds.image_overlay
        {
            return;
        }
        let target = self.target.as_ref().expect("lighting target was prepared");
        let device = &self.gpu.device;
        let bind_point = vk::PipelineBindPoint::GRAPHICS;
        let mut active_pipeline = vk::Pipeline::null();
        let mut filtered = streams.filtered_overlays.iter();
        unsafe {
            device.cmd_bind_vertex_buffers(cmd, 0, &[streams.vertices], &[0]);
            for draw in draws.iter().filter(|draw| draw.is_hdr_overlay()) {
                let texture = draw.raster_texture();
                let pipeline = match (texture, draw.alpha) {
                    (None, _) => &target.solid_overlay,
                    (Some(_), AlphaMode::Blend) => &target.image_overlay,
                    (Some(_), _) => &target.glyph_overlay,
                }
                .as_ref()
                .expect("HDR overlay pipeline was prepared");
                if active_pipeline != pipeline.handle {
                    device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        bind_point,
                        pipeline.layout,
                        0,
                        &[self.bindings.uniform],
                        &[],
                    );
                    active_pipeline = pipeline.handle;
                }
                if let Some(DrawTexture::Sprite(handle)) = texture {
                    let descriptor = if draw.filtered_overlay_texture().is_some() {
                        filtered.next().expect("prepared filtered overlay")[0]
                    } else {
                        streams
                            .textures
                            .get(handle)
                            .expect("overlay texture handle was validated")
                            .descriptor()
                    };
                    device.cmd_bind_descriptor_sets(
                        cmd,
                        bind_point,
                        pipeline.layout,
                        1,
                        &[descriptor],
                        &[],
                    );
                }
                device.cmd_draw(cmd, draw.vertex_count, 1, draw.first_vertex, 0);
            }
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
    blend: Blend,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    let bindings = mesh_bindings();
    let attributes = mesh_attributes();
    Pipeline::new(
        gpu,
        layouts,
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/hdr_world_sprite.spv")),
            vertex: c"vs_main",
            fragment: Some(c"fs_main"),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..1])
                .vertex_attribute_descriptions(&attributes[..3]),
            colors: &[HDR_FORMAT],
            depth: true,
            blend,
            anti_aliasing,
        },
    )
}

fn overlay_pipeline(
    gpu: Rc<Gpu>,
    layouts: &[vk::DescriptorSetLayout],
    format: vk::Format,
    fragment: &std::ffi::CStr,
    blend: Blend,
) -> Result<Pipeline> {
    let bindings = mesh_bindings();
    let attributes = mesh_attributes();
    Pipeline::new(
        gpu,
        layouts,
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/hdr_overlay.spv")),
            vertex: c"vs_main",
            fragment: Some(fragment),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..1])
                .vertex_attribute_descriptions(&attributes[..3]),
            colors: &[format],
            depth: false,
            blend,
            anti_aliasing: AntiAliasing::Off,
        },
    )
}
