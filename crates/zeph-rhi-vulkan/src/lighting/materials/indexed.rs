use std::ffi::CStr;

use crate::{
    lighting::{DrawStreams, Lighting, Radiance},
    oit::ACCUMULATION_FORMATS,
    visibility::{IndexedGeometry, material_attributes, material_bindings},
};
use zeph_rhi::IndexedBlendRun;

use super::*;

const FACE_STAGE: vk::ShaderStageFlags = vk::ShaderStageFlags::VERTEX;

macro_rules! indexed_entry {
    ($entry:literal) => {
        (
            CStr::from_bytes_with_nul(concat!($entry, "\0").as_bytes())
                .expect("invalid indexed shader entry name"),
            include_bytes!(concat!(
                env!("OUT_DIR"),
                "/indexed_lighting_",
                $entry,
                ".spv"
            ))
            .as_slice(),
        )
    };
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum IndexedShade {
    Material,
    Solid,
    Weighted,
}

impl Materials {
    pub(in crate::lighting) fn prepare_indexed(
        &mut self,
        frame: Frame<'_>,
        layouts: (&Bindings, Option<vk::DescriptorSetLayout>),
        slots: &TextureSlots<Texture>,
        textures: &mut TextureBindings,
        anti_aliasing: AntiAliasing,
        blend: Option<Blend>,
    ) -> Result<()> {
        let (lighting, radiance) = layouts;
        self.prepare_sets(frame.draws, slots, textures, anti_aliasing)?;
        let frame = frame.lighting.expect("indexed HDR frame was validated");
        let passes = [
            Some((GeometryPass::Shadow, AntiAliasing::Off)),
            frame
                .uses_cascaded_shadows()
                .then_some((GeometryPass::ShadowFar, AntiAliasing::Off)),
            frame
                .uses_local_shadows()
                .then_some((GeometryPass::LocalShadow, AntiAliasing::Off)),
            frame
                .uses_ao()
                .then_some((GeometryPass::Surface, AntiAliasing::Off)),
            Some((GeometryPass::shade(frame.uses_ao()), anti_aliasing)),
        ];
        for (alpha, solid) in [
            (AlphaMode::Opaque, false),
            (AlphaMode::Opaque, true),
            (AlphaMode::Mask, false),
            (AlphaMode::Coverage, false),
        ] {
            if self
                .draws
                .iter()
                .any(|draw| draw.alpha == alpha && draw.solid == solid)
            {
                for (pass, mode) in passes.into_iter().flatten() {
                    let alpha = alpha.for_samples(samples(mode).as_raw());
                    let shade = indexed_shade(pass, solid);
                    self.prepare_indexed_pipeline(
                        (lighting, radiance.filter(|_| pass.is_shade())),
                        pass,
                        alpha,
                        mode,
                        Blend::from_alpha(alpha),
                        shade,
                    )?;
                }
            }
        }
        if let Some(blend) = blend {
            self.prepare_indexed_pipeline(
                (lighting, None),
                GeometryPass::shade(frame.uses_ao()),
                AlphaMode::Blend,
                anti_aliasing,
                blend,
                blend_shade(blend == Blend::Additive),
            )?;
        }
        Ok(())
    }

    fn prepare_indexed_pipeline(
        &mut self,
        layouts: (&Bindings, Option<vk::DescriptorSetLayout>),
        pass: GeometryPass,
        alpha: AlphaMode,
        anti_aliasing: AntiAliasing,
        blend: Blend,
        shade: IndexedShade,
    ) -> Result<()> {
        let (lighting, radiance) = layouts;
        let Entry::Vacant(entry) =
            self.indexed_pipelines
                .entry((pass, alpha, shade, radiance.is_some()))
        else {
            return Ok(());
        };
        ensure!(
            blend != Blend::SourceOver || self.gpu.supports_attachment_blend(HDR_FORMAT),
            "Vulkan HDR attachment format does not support indexed blending"
        );
        let bindings = material_bindings();
        let attributes = material_attributes();
        let shadow_fragment = if alpha.is_masked() {
            indexed_entry!("fs_hdr_indexed_shadow_mask")
        } else {
            indexed_entry!("fs_hdr_shadow")
        };
        let material_vertex = match (alpha, radiance.is_some()) {
            (AlphaMode::Opaque, true) => indexed_entry!("vs_hdr_indexed_radiance"),
            (AlphaMode::Mask | AlphaMode::Coverage, true) => {
                indexed_entry!("vs_hdr_indexed_radiance_mask")
            }
            (AlphaMode::Opaque, false) => indexed_entry!("vs_hdr_indexed_material"),
            (AlphaMode::Mask | AlphaMode::Coverage, false) => indexed_entry!("vs_hdr_indexed_mask"),
            (AlphaMode::Blend, _) => indexed_entry!("vs_hdr_indexed_blend"),
        };
        let ((vertex, vertex_shader), (fragment, fragment_shader)) = match pass {
            GeometryPass::Shadow => (indexed_entry!("vs_hdr_indexed_shadow"), shadow_fragment),
            GeometryPass::ShadowFar => {
                (indexed_entry!("vs_hdr_indexed_shadow_far"), shadow_fragment)
            }
            GeometryPass::LocalShadow => (
                indexed_entry!("vs_hdr_indexed_local_shadow"),
                shadow_fragment,
            ),
            GeometryPass::Surface => (material_vertex, indexed_entry!("fs_hdr_surface")),
            GeometryPass::Shade if shade == IndexedShade::Weighted => {
                (material_vertex, indexed_entry!("fs_hdr_indexed_weighted"))
            }
            GeometryPass::ShadeAo if shade == IndexedShade::Weighted => (
                material_vertex,
                indexed_entry!("fs_hdr_indexed_weighted_ao"),
            ),
            GeometryPass::Shade if shade == IndexedShade::Solid => {
                (material_vertex, indexed_entry!("fs_hdr_indexed_solid"))
            }
            GeometryPass::ShadeAo if shade == IndexedShade::Solid => {
                (material_vertex, indexed_entry!("fs_hdr_indexed_solid_ao"))
            }
            GeometryPass::Shade if alpha == AlphaMode::Coverage => {
                (material_vertex, indexed_entry!("fs_hdr_coverage"))
            }
            GeometryPass::ShadeAo if alpha == AlphaMode::Coverage => {
                (material_vertex, indexed_entry!("fs_hdr_coverage_ao"))
            }
            GeometryPass::Shade => (material_vertex, indexed_entry!("fs_hdr_material")),
            GeometryPass::ShadeAo => (material_vertex, indexed_entry!("fs_hdr_material_ao")),
        };
        let face = (pass == GeometryPass::LocalShadow).then(|| {
            vk::PushConstantRange::default()
                .stage_flags(FACE_STAGE)
                .size(size_of::<u32>() as u32)
        });
        let colors: &[vk::Format] = if shade == IndexedShade::Weighted {
            &ACCUMULATION_FORMATS[..]
        } else if pass.is_shadow() {
            &[]
        } else {
            &[HDR_FORMAT]
        };
        let pipeline = Pipeline::with_fragment_shader(
            self.gpu.clone(),
            &[
                radiance.unwrap_or(lighting.uniform_layout),
                lighting.shade_layout,
                lighting.sampled_layout,
                self.layout,
            ],
            Graphics {
                shader: vertex_shader,
                vertex,
                fragment: Some(fragment),
                input: vk::PipelineVertexInputStateCreateInfo::default()
                    .vertex_binding_descriptions(&bindings)
                    .vertex_attribute_descriptions(&attributes),
                colors,
                depth: true,
                blend,
                anti_aliasing,
            },
            fragment_shader,
            face.as_slice(),
        )
        .with_context(|| format!("create Vulkan indexed HDR pipeline for {pass:?} ({shade:?})"))?;
        entry.insert(pipeline);
        Ok(())
    }

    fn record_indexed(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        sets: &[vk::DescriptorSet],
        geometry: IndexedGeometry<'_>,
        tile: u32,
        radiance: Option<vk::DescriptorSet>,
    ) {
        let device = &self.gpu.device;
        let bind_point = vk::PipelineBindPoint::GRAPHICS;
        let bound = radiance.map(|set| {
            let mut bound = [vk::DescriptorSet::null(); 3];
            bound[..sets.len()].copy_from_slice(sets);
            bound[0] = set;
            bound
        });
        let sets = bound.as_ref().map_or(sets, |bound| &bound[..sets.len()]);
        geometry.bind(device, cmd);
        let mut active = vk::Pipeline::null();
        let mut material = None;
        for (index, draw) in self
            .draws
            .iter()
            .enumerate()
            .filter(|(_, draw)| draw.alpha != AlphaMode::Blend)
        {
            if !geometry.has_instances(index) {
                continue;
            }
            let alpha = if pass.is_shade() {
                draw.alpha
            } else {
                draw.alpha.for_samples(1)
            };
            let shade = indexed_shade(pass, draw.solid);
            let pipeline = &self.indexed_pipelines[&(pass, alpha, shade, radiance.is_some())];
            unsafe {
                if active != pipeline.handle {
                    device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
                    device.cmd_bind_descriptor_sets(cmd, bind_point, pipeline.layout, 0, sets, &[]);
                    if pass == GeometryPass::LocalShadow {
                        device.cmd_push_constants(
                            cmd,
                            pipeline.layout,
                            FACE_STAGE,
                            0,
                            bytemuck::bytes_of(&tile),
                        );
                    }
                    active = pipeline.handle;
                    material = None;
                }
            }
            if shade != IndexedShade::Solid && material != Some(draw.set) {
                self.bind_indexed_material(cmd, pipeline, draw);
                material = Some(draw.set);
            }
            geometry.draw(device, cmd, index, draw.first_vertex, draw.vertex_count);
        }
    }

    fn record_indexed_blend(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        sets: &[vk::DescriptorSet],
        geometry: IndexedGeometry<'_>,
        runs: &[IndexedBlendRun],
        weighted: bool,
    ) {
        let device = &self.gpu.device;
        let bind_point = vk::PipelineBindPoint::GRAPHICS;
        let pipeline =
            &self.indexed_pipelines[&(pass, AlphaMode::Blend, blend_shade(weighted), false)];
        geometry.bind(device, cmd);
        unsafe {
            device.cmd_bind_pipeline(cmd, bind_point, pipeline.handle);
            device.cmd_bind_descriptor_sets(cmd, bind_point, pipeline.layout, 0, sets, &[]);
        }
        let mut active = None;
        for run in runs {
            let draw = &self.draws[run.draw_index];
            if active != Some(draw.set) {
                self.bind_indexed_material(cmd, pipeline, draw);
                active = Some(draw.set);
            }
            geometry.draw_instances(
                device,
                cmd,
                draw.first_vertex,
                draw.vertex_count,
                run.first_instance,
                run.instance_count,
            );
        }
    }

    fn bind_indexed_material(
        &self,
        cmd: vk::CommandBuffer,
        pipeline: &Pipeline,
        draw: &PreparedDraw,
    ) {
        unsafe {
            self.gpu.device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                pipeline.layout,
                MATERIAL_SET,
                &[draw.set],
                &[],
            );
        }
    }
}

fn indexed_shade(pass: GeometryPass, solid: bool) -> IndexedShade {
    if solid && pass.is_shade() {
        IndexedShade::Solid
    } else {
        IndexedShade::Material
    }
}

fn blend_shade(weighted: bool) -> IndexedShade {
    if weighted {
        IndexedShade::Weighted
    } else {
        IndexedShade::Material
    }
}

impl Lighting {
    pub(in crate::lighting) fn record_static_shadow_tile(
        &self,
        cmd: vk::CommandBuffer,
        streams: &DrawStreams<'_>,
        face: u32,
    ) {
        if let Some(geometry) = streams
            .indexed
            .and_then(|batch| batch.static_shadow_geometry(face as usize))
        {
            self.materials
                .as_ref()
                .expect("indexed HDR material resources were prepared")
                .record_indexed(
                    cmd,
                    GeometryPass::LocalShadow,
                    &[self.bindings.uniform],
                    geometry,
                    face,
                    None,
                );
        }
    }

    pub(in crate::lighting) fn record_indexed(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        sets: &[vk::DescriptorSet],
        streams: &DrawStreams<'_>,
        tile: u32,
    ) {
        if let Some(geometry) = streams.indexed.and_then(|batch| match pass {
            GeometryPass::Shadow => batch.shadow_geometry(0),
            GeometryPass::ShadowFar => batch.shadow_geometry(1),
            GeometryPass::LocalShadow => batch.shadow_geometry(2 + tile as usize),
            GeometryPass::Shade | GeometryPass::Surface | GeometryPass::ShadeAo => batch.geometry(),
        }) {
            let radiance = self
                .radiance
                .as_ref()
                .filter(|_| pass.is_shade() && streams.plan.uses_radiance_3d())
                .and_then(Radiance::indexed_bindings)
                .map(|(_, set)| set);
            self.materials
                .as_ref()
                .expect("indexed HDR material resources were prepared")
                .record_indexed(cmd, pass, sets, geometry, tile, radiance);
        }
    }

    pub(in crate::lighting) fn record_indexed_blend(
        &self,
        cmd: vk::CommandBuffer,
        pass: GeometryPass,
        sets: &[vk::DescriptorSet],
        batch: &crate::visibility::IndexedVisibility,
        weighted: bool,
    ) {
        if let Some((geometry, runs)) = batch.blend_geometry() {
            self.materials
                .as_ref()
                .expect("indexed HDR material resources were prepared")
                .record_indexed_blend(cmd, pass, sets, geometry, runs, weighted);
        }
    }
}
