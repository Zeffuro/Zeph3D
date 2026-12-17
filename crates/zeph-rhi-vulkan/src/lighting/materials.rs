mod channels;
mod indexed;

use std::{
    collections::{HashMap, hash_map::Entry},
    rc::Rc,
};

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, Frame, LightingMaterialBindings, TextureHandle, TextureSlots,
};

use crate::{
    context::Gpu,
    draw_descriptors::{CachedSet, RETAINED_SETS, create_sampled_layout, create_sampled_set},
    multisample::{HDR_FORMAT, samples},
    pipeline::{Blend, Graphics, Pipeline, mesh_attributes, mesh_bindings},
    texture::{Texture, TextureBindings},
};

use super::{Bindings, GeometryPass};
use channels::ChannelUniforms;

const MATERIAL_SET: u32 = 3;
const IMAGE_BINDINGS: [u32; 5] = [0, 2, 4, 6, 8];
const SAMPLER_BINDINGS: [u32; 5] = [1, 3, 5, 7, 9];
const CHANNEL_BINDING: u32 = 10;

pub(super) struct Materials {
    pipelines: HashMap<(GeometryPass, AlphaMode, bool), Pipeline>,
    indexed_pipelines: HashMap<indexed::IndexedPipelineKey, Pipeline>,
    cached: HashMap<LightingMaterialBindings, CachedSet>,
    channels: ChannelUniforms,
    draws: Vec<PreparedDraw>,
    opaque_count: usize,
    frame: u64,
    layout: vk::DescriptorSetLayout,
    gpu: Rc<Gpu>,
}

pub(super) struct PreparedDraw {
    first_vertex: u32,
    vertex_count: u32,
    set: vk::DescriptorSet,
    alpha: AlphaMode,
    solid: bool,
}

#[derive(Clone, Copy)]
pub(super) struct RadianceStream {
    pub buffer: vk::Buffer,
    pub offset: u64,
    pub vertex_count: u32,
}

impl Materials {
    pub fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let channels = ChannelUniforms::new(gpu.clone())?;
        let layout = create_sampled_layout(
            &gpu,
            IMAGE_BINDINGS,
            SAMPLER_BINDINGS,
            Some(CHANNEL_BINDING),
        )
        .context("create Vulkan HDR material descriptor layout")?;
        Ok(Self {
            pipelines: HashMap::new(),
            indexed_pipelines: HashMap::new(),
            cached: HashMap::new(),
            channels,
            draws: Vec::new(),
            opaque_count: 0,
            frame: 0,
            layout,
            gpu,
        })
    }

    pub fn prepare(
        &mut self,
        frame: Frame<'_>,
        lighting: &Bindings,
        slots: &TextureSlots<Texture>,
        textures: &mut TextureBindings,
        anti_aliasing: AntiAliasing,
    ) -> Result<()> {
        self.prepare_sets(frame.draws, slots, textures, anti_aliasing)?;
        let uniforms = frame.lighting.expect("HDR material frame was validated");
        let shade = GeometryPass::shade(uniforms.uses_ao());
        if self.opaque_count != 0 {
            let solid = AlphaMode::Opaque;
            self.prepare_pipeline(
                lighting,
                GeometryPass::Shadow,
                solid,
                AntiAliasing::Off,
                false,
            )?;
            if uniforms.uses_cascaded_shadows() {
                self.prepare_pipeline(
                    lighting,
                    GeometryPass::ShadowFar,
                    solid,
                    AntiAliasing::Off,
                    false,
                )?;
            }
            if uniforms.uses_local_shadows() {
                self.prepare_pipeline(
                    lighting,
                    GeometryPass::LocalShadow,
                    solid,
                    AntiAliasing::Off,
                    false,
                )?;
            }
            if uniforms.uses_ao() || uniforms.uses_screen_edges() {
                self.prepare_pipeline(
                    lighting,
                    GeometryPass::Surface,
                    solid,
                    AntiAliasing::Off,
                    false,
                )?;
            }
            let radiance_count = uniforms
                .radiance_3d
                .filter(|_| frame.uses_3d_radiance())
                .map_or(0, |plan| plan.material_vertex_count());
            for alpha in [solid, AlphaMode::Coverage] {
                let mut variants = [false; 2];
                for draw in &self.draws[..self.opaque_count] {
                    if draw.shade_alpha() == alpha {
                        variants[usize::from(draw.end() <= radiance_count)] = true;
                    }
                }
                for (radiance, needed) in variants.into_iter().enumerate() {
                    if needed {
                        self.prepare_pipeline(
                            lighting,
                            shade,
                            alpha,
                            anti_aliasing,
                            radiance == 1,
                        )?;
                    }
                }
            }
        }
        if self.opaque_count != self.draws.len() {
            self.prepare_pipeline(lighting, shade, AlphaMode::Blend, anti_aliasing, false)?;
        }
        Ok(())
    }

    fn prepare_sets(
        &mut self,
        draws: &[Draw],
        slots: &TextureSlots<Texture>,
        textures: &mut TextureBindings,
        anti_aliasing: AntiAliasing,
    ) -> Result<()> {
        self.frame = self.frame.wrapping_add(1);
        self.draws.clear();
        self.opaque_count = 0;
        let samples = samples(anti_aliasing).as_raw();
        for &draw in draws {
            let Some((handles, settings)) = draw.lighting_material_bindings() else {
                continue;
            };
            let key = (
                handles,
                settings.map(|sampler| textures.effective_sampler(sampler)),
            );
            self.opaque_count += usize::from(draw.alpha != AlphaMode::Blend);
            let cached = match self.cached.entry(key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let (handles, settings) = key;
                    let maps = handles.map(|handle| {
                        slots
                            .get(handle)
                            .expect("draw texture handle was validated")
                    });
                    let mut samplers = [vk::Sampler::null(); 5];
                    for (sampler, settings) in samplers.iter_mut().zip(settings) {
                        *sampler = textures.sampler(settings)?;
                    }
                    let set = create_sampled_set(
                        self.gpu.clone(),
                        self.layout,
                        maps.map(|map| map.view),
                        samplers,
                        IMAGE_BINDINGS,
                        SAMPLER_BINDINGS,
                        Some((CHANNEL_BINDING, self.channels.descriptor(maps))),
                    )?;
                    entry.insert(CachedSet {
                        set,
                        frame: self.frame,
                    })
                }
            };
            cached.frame = self.frame;
            self.draws.push(PreparedDraw {
                first_vertex: draw.first_vertex,
                vertex_count: draw.vertex_count,
                set: cached.set.handle,
                alpha: draw.alpha.for_samples(samples),
                solid: draw.is_solid_hdr_material(),
            });
        }
        if self.cached.len() > RETAINED_SETS {
            self.cached.retain(|_, set| set.frame == self.frame);
        }
        Ok(())
    }

    fn prepare_pipeline(
        &mut self,
        lighting: &Bindings,
        pass: GeometryPass,
        alpha: AlphaMode,
        anti_aliasing: AntiAliasing,
        radiance: bool,
    ) -> Result<()> {
        let Entry::Vacant(entry) = self.pipelines.entry((pass, alpha, radiance)) else {
            return Ok(());
        };
        let blend = alpha == AlphaMode::Blend;
        ensure!(
            !blend || self.gpu.supports_attachment_blend(HDR_FORMAT),
            "Vulkan HDR attachment format does not support blending"
        );
        let mut bindings = mesh_bindings().to_vec();
        let mut attributes = mesh_attributes().to_vec();
        let shadow_attributes = [
            attributes[0],
            attributes[1],
            attributes[2],
            attributes[4],
            attributes[8],
        ];
        let (vertex, fragment, color) = match pass {
            GeometryPass::Shadow => (c"vs_hdr_shadow", c"fs_hdr_shadow", None),
            GeometryPass::ShadowFar => (c"vs_hdr_shadow_far", c"fs_hdr_shadow", None),
            GeometryPass::LocalShadow => (c"vs_hdr_local_shadow", c"fs_hdr_shadow", None),
            GeometryPass::Shade if alpha == AlphaMode::Coverage => {
                (c"vs_hdr_material", c"fs_hdr_coverage", Some(HDR_FORMAT))
            }
            GeometryPass::ShadeAo if alpha == AlphaMode::Coverage => {
                (c"vs_hdr_material", c"fs_hdr_coverage_ao", Some(HDR_FORMAT))
            }
            GeometryPass::Shade => (c"vs_hdr_material", c"fs_hdr_material", Some(HDR_FORMAT)),
            GeometryPass::Surface => (c"vs_hdr_material", c"fs_hdr_surface", Some(HDR_FORMAT)),
            GeometryPass::ShadeAo => (c"vs_hdr_material", c"fs_hdr_material_ao", Some(HDR_FORMAT)),
        };
        if radiance {
            bindings.push(
                vk::VertexInputBindingDescription::default()
                    .binding(3)
                    .stride(2 * super::radiance_3d::VERTEX_STRIDE)
                    .input_rate(vk::VertexInputRate::VERTEX),
            );
            for (location, offset) in [(13, 0), (14, super::radiance_3d::VERTEX_STRIDE)] {
                attributes.push(
                    vk::VertexInputAttributeDescription::default()
                        .binding(3)
                        .location(location)
                        .offset(offset)
                        .format(vk::Format::R32G32B32_SFLOAT),
                );
            }
        }
        let input = if color.is_some() {
            vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings)
                .vertex_attribute_descriptions(&attributes)
        } else {
            vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings[..2])
                .vertex_attribute_descriptions(&shadow_attributes)
        };
        let pipeline = Pipeline::new(
            self.gpu.clone(),
            &[
                lighting.uniform_layout,
                lighting.shade_layout,
                lighting.sampled_layout,
                self.layout,
            ],
            Graphics {
                shader: include_bytes!(concat!(env!("OUT_DIR"), "/lighting.spv")),
                vertex: if radiance {
                    c"vs_hdr_material_radiance"
                } else {
                    vertex
                },
                fragment: Some(fragment),
                input,
                colors: color.as_slice(),
                depth: true,
                blend: Blend::from_alpha(alpha),
                anti_aliasing,
            },
        )
        .with_context(|| format!("create Vulkan HDR material pipeline for {pass:?}"))?;
        entry.insert(pipeline);
        Ok(())
    }

    pub fn blended(&self) -> &[PreparedDraw] {
        &self.draws[self.opaque_count..]
    }

    pub fn record_batch(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        sets: &[vk::DescriptorSet],
        streams: ([vk::Buffer; 3], Option<RadianceStream>),
        blend: bool,
        first_instance: u32,
    ) {
        let (buffers, radiance) = streams;
        let draws = if blend {
            self.blended()
        } else {
            &self.draws[..self.opaque_count]
        };
        let mut active = None;
        let mut layout = vk::PipelineLayout::null();
        for draw in draws {
            let alpha = match draw.alpha {
                AlphaMode::Blend => AlphaMode::Blend,
                AlphaMode::Coverage if pass.is_shade() => AlphaMode::Coverage,
                _ => AlphaMode::Opaque,
            };
            let stream = radiance.filter(|stream| draw.end() <= stream.vertex_count);
            let key = (pass, alpha, stream.is_some());
            if active != Some(key) {
                layout = self.bind_pipeline(cmd, sets, buffers, &self.pipelines[&key]);
                if let Some(stream) = stream {
                    unsafe {
                        self.gpu.device.cmd_bind_vertex_buffers(
                            cmd,
                            3,
                            &[stream.buffer],
                            &[stream.offset],
                        );
                    }
                }
                active = Some(key);
            }
            self.record_draw(cmd, layout, draw, first_instance);
        }
    }

    pub fn bind(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        sets: &[vk::DescriptorSet],
        buffers: [vk::Buffer; 3],
        alpha: AlphaMode,
    ) -> vk::PipelineLayout {
        self.bind_pipeline(cmd, sets, buffers, &self.pipelines[&(pass, alpha, false)])
    }

    fn bind_pipeline(
        &self,
        cmd: vk::CommandBuffer,
        sets: &[vk::DescriptorSet],
        buffers: [vk::Buffer; 3],
        pipeline: &Pipeline,
    ) -> vk::PipelineLayout {
        let device = &self.gpu.device;
        let bind_point = vk::PipelineBindPoint::GRAPHICS;
        unsafe {
            device.cmd_bind_vertex_buffers(cmd, 0, &buffers, &[0; 3]);
            device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
            device.cmd_bind_descriptor_sets(cmd, bind_point, pipeline.layout, 0, sets, &[]);
        }
        pipeline.layout
    }

    pub fn record_draw(
        &self,
        cmd: vk::CommandBuffer,
        layout: vk::PipelineLayout,
        draw: &PreparedDraw,
        first_instance: u32,
    ) {
        let device = &self.gpu.device;
        unsafe {
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                layout,
                MATERIAL_SET,
                &[draw.set],
                &[],
            );
            device.cmd_draw(cmd, draw.vertex_count, 1, draw.first_vertex, first_instance);
        }
    }

    pub fn remove(&mut self, texture: TextureHandle) {
        self.cached
            .retain(|(handles, _), _| !handles.contains(&texture));
        self.draws.clear();
        self.opaque_count = 0;
    }

    #[cfg(test)]
    pub fn cached_sets(&self) -> usize {
        self.cached.len()
    }
}

impl PreparedDraw {
    fn end(&self) -> u32 {
        self.first_vertex + self.vertex_count
    }

    fn shade_alpha(&self) -> AlphaMode {
        if self.alpha == AlphaMode::Coverage {
            AlphaMode::Coverage
        } else {
            AlphaMode::Opaque
        }
    }
}

impl Drop for Materials {
    fn drop(&mut self) {
        self.cached.clear();
        self.pipelines.clear();
        self.indexed_pipelines.clear();
        unsafe {
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None)
        };
    }
}
