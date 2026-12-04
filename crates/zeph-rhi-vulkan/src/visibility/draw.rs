use anyhow::Result;
use ash::vk;
use zeph_rhi::{AlphaMode, Draw, IndexedBlendRun, TEXTURE_SET, VisibilityView};

use crate::{pipeline::BasicPipelines, texture::TextureBindings};

use super::{IndexedGeometry, IndexedVisibility, MaterialView, Pipeline, VIEW_STAGE};

impl IndexedVisibility {
    pub fn draw<'a>(
        &'a self,
        view: &'a VisibilityView,
        draws: &'a [Draw],
        pipelines: &'a BasicPipelines,
        textures: &TextureBindings,
        weighted: bool,
    ) -> Result<Option<IndexedDraw<'a>>> {
        let geometry = self.geometry();
        let blended = self.blend_geometry();
        if geometry.is_none() && blended.is_none() {
            return Ok(None);
        }
        let style = if draws.is_empty() {
            IndexedStyle::Plain(pipelines.visibility()?)
        } else {
            let prepare = |alpha| {
                geometry
                    .as_ref()
                    .filter(|_| draws.iter().any(|draw| draw.alpha == alpha))
                    .map(|geometry| {
                        pipelines.visibility_material(alpha, textures, false, geometry.has_bases())
                    })
                    .transpose()
            };
            let blend = if let Some((geometry, runs)) = blended {
                Some(BlendDraw {
                    pipeline: pipelines.visibility_material(
                        AlphaMode::Blend,
                        textures,
                        weighted,
                        geometry.has_bases(),
                    )?,
                    geometry,
                    runs,
                })
            } else {
                None
            };
            IndexedStyle::Material {
                draws,
                opaque: prepare(AlphaMode::Opaque)?,
                mask: prepare(AlphaMode::Mask)?,
                coverage: prepare(AlphaMode::Coverage)?,
                blend,
            }
        };
        Ok(Some(IndexedDraw {
            view,
            style,
            geometry,
        }))
    }
}

enum IndexedStyle<'a> {
    Plain(&'a Pipeline),
    Material {
        draws: &'a [Draw],
        opaque: Option<&'a Pipeline>,
        mask: Option<&'a Pipeline>,
        coverage: Option<&'a Pipeline>,
        blend: Option<BlendDraw<'a>>,
    },
}

struct BlendDraw<'a> {
    pipeline: &'a Pipeline,
    geometry: IndexedGeometry<'a>,
    runs: &'a [IndexedBlendRun],
}

pub(crate) struct IndexedDraw<'a> {
    view: &'a VisibilityView,
    style: IndexedStyle<'a>,
    geometry: Option<IndexedGeometry<'a>>,
}

impl IndexedDraw<'_> {
    pub fn record_solid(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        descriptors: &[[vk::DescriptorSet; 3]],
    ) {
        match &self.style {
            IndexedStyle::Plain(pipeline) => {
                let geometry = self.geometry.as_ref().expect("plain indexed geometry");
                geometry.bind(device, cmd);
                bind_view(device, cmd, pipeline, self.view.clip_from_world());
                geometry.draw(device, cmd, 0, 0, geometry.mesh.source.index_count() as u32);
            }
            IndexedStyle::Material {
                draws,
                opaque,
                mask,
                coverage,
                ..
            } => {
                let view = self.material_view();
                if let Some(geometry) = &self.geometry {
                    geometry.bind(device, cmd);
                    let mut active = vk::Pipeline::null();
                    for (index, draw) in draws.iter().enumerate() {
                        let pipeline = match draw.alpha {
                            AlphaMode::Opaque => opaque,
                            AlphaMode::Mask => mask,
                            AlphaMode::Coverage => coverage,
                            AlphaMode::Blend => continue,
                        }
                        .expect("indexed material pipeline was prepared");
                        if active != pipeline.handle {
                            bind_view(device, cmd, pipeline, &view);
                            active = pipeline.handle;
                        }
                        bind_material(device, cmd, pipeline, &descriptors[index]);
                        geometry.draw(device, cmd, index, draw.first_vertex, draw.vertex_count);
                    }
                }
            }
        }
    }

    pub fn record_blend(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        descriptors: &[[vk::DescriptorSet; 3]],
    ) {
        let IndexedStyle::Material {
            draws,
            blend: Some(blend),
            ..
        } = &self.style
        else {
            return;
        };
        blend.geometry.bind(device, cmd);
        bind_view(device, cmd, blend.pipeline, &self.material_view());
        let mut active = None;
        for run in blend.runs {
            let draw = &draws[run.draw_index];
            if active != Some(run.draw_index) {
                bind_material(device, cmd, blend.pipeline, &descriptors[run.draw_index]);
                active = Some(run.draw_index);
            }
            blend.geometry.draw_instances(
                device,
                cmd,
                draw.first_vertex,
                draw.vertex_count,
                run.first_instance,
                run.instance_count,
            );
        }
    }

    fn material_view(&self) -> MaterialView {
        let [x, y, z, translation] = *self.view.clip_from_world();
        [x, y, z, translation, *self.view.eye()]
    }
}

fn bind_view<T: bytemuck::Pod>(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    pipeline: &Pipeline,
    view: &T,
) {
    unsafe {
        device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
        device.cmd_push_constants(
            cmd,
            pipeline.layout,
            VIEW_STAGE,
            0,
            bytemuck::bytes_of(view),
        );
    }
}

fn bind_material(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    pipeline: &Pipeline,
    sets: &[vk::DescriptorSet; 3],
) {
    unsafe {
        device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            pipeline.layout,
            TEXTURE_SET,
            sets,
            &[],
        );
    }
}
