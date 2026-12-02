use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    rc::Rc,
};

use anyhow::Result;
use ash::vk;
use zeph_rhi::{
    AntiAliasing, Frame,
    project_surface::{Parameters, SurfaceDraw, SurfaceKind},
};

use crate::{
    context::Gpu,
    pipeline::{Blend, Graphics, Pipeline, mesh_attributes, mesh_bindings},
};

type Key = (u64, SurfaceKind, vk::Format, u8);

#[derive(Default)]
pub(super) struct Pipelines(HashMap<Key, Pipeline>);

impl Pipelines {
    pub(super) fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        format: vk::Format,
        aa: AntiAliasing,
        texture_layout: vk::DescriptorSetLayout,
        frame: Frame<'_>,
    ) -> Result<()> {
        let prune = self.0.len() >= 64;
        let mut active = HashSet::new();
        for (kind, surface) in frame.project_surface_draws() {
            let key = (surface.program.revision(), kind, format, aa as u8);
            if prune {
                active.insert(key);
            }
            if let Entry::Vacant(slot) = self.0.entry(key) {
                zeph_profile::scope!("Vulkan project surface pipeline compile");
                let layouts = [texture_layout];
                let fragment = match kind {
                    SurfaceKind::Mesh => c"zeph_fs_mesh",
                    SurfaceKind::TexturedMesh => c"zeph_fs_textured_mesh",
                    SurfaceKind::Sprite => c"zeph_fs_sampled",
                };
                let vertex_bindings = mesh_bindings();
                let vertex_attributes = mesh_attributes();
                let graphics = Graphics {
                    shader: surface.program.spirv(),
                    vertex: c"zeph_vs",
                    fragment: Some(fragment),
                    input: vk::PipelineVertexInputStateCreateInfo::default()
                        .vertex_binding_descriptions(&vertex_bindings[..1])
                        .vertex_attribute_descriptions(&vertex_attributes[..4]),
                    colors: &[format],
                    depth: true,
                    blend: Blend::Replace,
                    anti_aliasing: aa,
                };
                let range = vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)
                    .size(size_of::<Parameters>() as u32);
                slot.insert(Pipeline::with_push_constants(
                    gpu.clone(),
                    &layouts[..usize::from(kind.samples_texture())],
                    graphics,
                    &[range],
                )?);
            }
        }
        if prune {
            self.0.retain(|key, _| active.contains(key));
        }
        Ok(())
    }

    pub(super) unsafe fn bind(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        (format, aa): (vk::Format, AntiAliasing),
        surface: SurfaceDraw<'_>,
        kind: SurfaceKind,
        texture: Option<vk::DescriptorSet>,
    ) {
        let pipeline = &self.0[&(surface.program.revision(), kind, format, aa as u8)];
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.handle);
            if let Some(set) = texture {
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::GRAPHICS,
                    pipeline.layout,
                    0,
                    &[set],
                    &[],
                );
            }
            device.cmd_push_constants(
                cmd,
                pipeline.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                bytemuck::bytes_of(&surface.parameters),
            );
        }
    }
}
