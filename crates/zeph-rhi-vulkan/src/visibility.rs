mod draw;
mod upload;

use std::{mem::offset_of, rc::Rc};

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    AlphaMode, AntiAliasing, BufferUpdate, Frame, FullShadowBuffer, INDEXED_SHADOW_TILES,
    IndexedBlend, IndexedBlendRun, IndexedFrameInputs, IndexedShadowCasters, IndexedShadowInputs,
    IndexedTransparency, LightingFrame, LocalShadowUpdate, MAX_LOCAL_SHADOW_FACES,
    MAX_RESIDENT_VISIBILITY_INSTANCES, ResidentVisibilityInstances, VisibilityFrame,
    VisibilityGroupRanges, VisibilityInputs, VisibilityInstance, VisibilityLodBins,
    VisibilityLodRanges, VisibilityLodView, VisibilityMaterialVertex, VisibilityMesh,
    VisibilityView,
};

use crate::{
    buffer::{HostBuffer, MappedHostBuffer},
    context::Gpu,
    oit::ACCUMULATION_FORMATS,
    pipeline::{Blend, Graphics, Pipeline},
};

pub(crate) use draw::IndexedDraw;
use upload::MeshBuffer;

const VIEW_STAGE: vk::ShaderStageFlags = vk::ShaderStageFlags::VERTEX;
type MaterialView = [[f32; 4]; 5];

pub(crate) fn pipeline(
    gpu: Rc<Gpu>,
    color: vk::Format,
    anti_aliasing: AntiAliasing,
) -> Result<Pipeline> {
    let bindings = bindings::<[f32; 4]>();
    let attribute =
        vk::VertexInputAttributeDescription::default().format(vk::Format::R32G32B32A32_SFLOAT);
    let [center, tint] = instance_attributes(1);
    let attributes = [attribute, center, tint];
    Pipeline::with_push_constants(
        gpu,
        &[],
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/visibility.spv")),
            vertex: c"vs_main",
            fragment: Some(c"fs_main"),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings)
                .vertex_attribute_descriptions(&attributes),
            colors: &[color],
            depth: true,
            blend: Blend::Replace,
            anti_aliasing,
        },
        &[vk::PushConstantRange::default()
            .stage_flags(VIEW_STAGE)
            .size(size_of::<[[f32; 4]; 4]>() as u32)],
    )
}

pub(crate) fn material_pipeline(
    gpu: Rc<Gpu>,
    color: vk::Format,
    anti_aliasing: AntiAliasing,
    layouts: &[vk::DescriptorSetLayout],
    alpha: AlphaMode,
    weighted: bool,
) -> Result<Pipeline> {
    let bindings = material_bindings();
    let attributes = material_attributes();
    let (fragment, blend) = match alpha {
        AlphaMode::Opaque => (c"fs_indexed_material", Blend::Replace),
        AlphaMode::Mask => (c"fs_indexed_mask", Blend::Replace),
        AlphaMode::Coverage => (c"fs_indexed_coverage", Blend::Coverage),
        AlphaMode::Blend if weighted => (c"fs_indexed_weighted", Blend::Additive),
        AlphaMode::Blend => (c"fs_indexed_blend", Blend::SourceOver),
    };
    let output = [color];
    Pipeline::with_push_constants(
        gpu,
        layouts,
        Graphics {
            shader: include_bytes!(concat!(env!("OUT_DIR"), "/visibility_material.spv")),
            vertex: c"vs_indexed_material",
            fragment: Some(fragment),
            input: vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings)
                .vertex_attribute_descriptions(&attributes),
            colors: if weighted {
                &ACCUMULATION_FORMATS
            } else {
                &output
            },
            depth: true,
            blend,
            anti_aliasing,
        },
        &[vk::PushConstantRange::default()
            .stage_flags(VIEW_STAGE)
            .size(size_of::<MaterialView>() as u32)],
    )
}

pub(crate) fn material_bindings() -> [vk::VertexInputBindingDescription; 2] {
    bindings::<VisibilityMaterialVertex>()
}

pub(crate) fn material_attributes() -> [vk::VertexInputAttributeDescription; 11] {
    let attribute =
        vk::VertexInputAttributeDescription::default().format(vk::Format::R32G32B32A32_SFLOAT);
    let [center, tint] = instance_attributes(9);
    [
        attribute
            .format(vk::Format::R32G32B32_SFLOAT)
            .offset(offset_of!(VisibilityMaterialVertex, position) as u32),
        attribute
            .location(1)
            .offset(offset_of!(VisibilityMaterialVertex, color) as u32),
        attribute
            .location(2)
            .format(vk::Format::R32G32_SFLOAT)
            .offset(offset_of!(VisibilityMaterialVertex, uv) as u32),
        attribute
            .location(3)
            .offset(offset_of!(VisibilityMaterialVertex, normal_roughness) as u32),
        attribute
            .location(4)
            .offset(offset_of!(VisibilityMaterialVertex, tangent) as u32),
        attribute
            .location(5)
            .offset(offset_of!(VisibilityMaterialVertex, emissive_occlusion) as u32),
        attribute
            .location(6)
            .offset(offset_of!(VisibilityMaterialVertex, surface) as u32),
        attribute
            .location(7)
            .offset(offset_of!(VisibilityMaterialVertex, metal_normal_uv) as u32),
        attribute
            .location(8)
            .offset(offset_of!(VisibilityMaterialVertex, occlusion_emissive_uv) as u32),
        center,
        tint,
    ]
}

fn bindings<V>() -> [vk::VertexInputBindingDescription; 2] {
    [
        vk::VertexInputBindingDescription::default()
            .stride(size_of::<V>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX),
        vk::VertexInputBindingDescription::default()
            .binding(1)
            .stride(size_of::<VisibilityInstance>() as u32)
            .input_rate(vk::VertexInputRate::INSTANCE),
    ]
}

fn instance_attributes(location: u32) -> [vk::VertexInputAttributeDescription; 2] {
    let instance = vk::VertexInputAttributeDescription::default()
        .binding(1)
        .format(vk::Format::R32G32B32A32_SFLOAT);
    [
        instance
            .location(location)
            .offset(offset_of!(VisibilityInstance, center_half_size) as u32),
        instance
            .location(location + 1)
            .offset(offset_of!(VisibilityInstance, color) as u32),
    ]
}

#[derive(Default)]
pub(crate) struct IndexedVisibility {
    compact: Vec<VisibilityInstance>,
    lod_slots: Vec<u32>,
    lod_bins: VisibilityLodBins,
    tiers: Option<VisibilityLodRanges>,
    groups: Option<VisibilityGroupRanges>,
    lod_view: Option<VisibilityLodView>,
    instances: Option<MappedHostBuffer>,
    mesh: Option<MeshBuffer>,
    prepared: Option<(ResidentVisibilityInstances, VisibilityView)>,
    has_solid: bool,
    blend: IndexedBlend,
    blend_instances: Option<(u64, HostBuffer)>,
    shadow_casters: IndexedShadowCasters,
    shadow_tiles: [Option<(u64, HostBuffer)>; INDEXED_SHADOW_TILES],
    static_shadow_tiles: [Option<HostBuffer>; MAX_LOCAL_SHADOW_FACES],
    shadow_resident: Option<(ResidentVisibilityInstances, HostBuffer)>,
}

impl IndexedVisibility {
    pub fn release_static_shadow_tiles(&mut self) {
        self.static_shadow_tiles = Default::default();
    }

    pub fn record_mesh_upload(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        if let Some(mesh) = &self.mesh {
            mesh.record_upload(device, cmd);
        }
    }

    pub fn take_mesh_staging(&mut self) -> Option<HostBuffer> {
        self.mesh.as_mut()?.staging.take()
    }

    pub fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        frame: Frame<'_>,
        transparency: IndexedTransparency,
        shadow_receiver: bool,
        local_update: LocalShadowUpdate,
    ) -> Result<IndexedFrameInputs> {
        let batch = frame
            .visibility
            .context("missing Vulkan visibility batch")?;
        let mesh = batch.mesh().context("missing indexed visibility mesh")?;
        self.blend.prepare_for(frame, transparency)?;
        let blend = self.prepare_blend(gpu, mesh)?;
        self.has_solid = frame.draws.is_empty()
            || frame
                .draws
                .iter()
                .any(|draw| draw.alpha != AlphaMode::Blend);
        let camera_uploaded = self.has_solid && self.prepare_camera(gpu, &batch, mesh)?;
        let shadows = if let Some(lighting) = frame.lighting.as_ref().filter(|_| self.has_solid) {
            self.prepare_shadows(gpu, &batch, mesh, lighting, shadow_receiver, local_update)?
        } else {
            IndexedShadowInputs::default()
        };
        let camera = if !self.has_solid || self.compact.is_empty() {
            VisibilityInputs::None
        } else {
            VisibilityInputs::Direct {
                instances: if camera_uploaded {
                    BufferUpdate::Upload
                } else {
                    BufferUpdate::Resident
                },
                camera: BufferUpdate::None,
            }
        };
        Ok(IndexedFrameInputs {
            camera,
            blend,
            shadows,
            blend_camera_uploaded: false,
            weighted: false,
            ray_shadows: false,
        })
    }

    fn prepare_camera(
        &mut self,
        gpu: &Rc<Gpu>,
        batch: &VisibilityFrame<'_>,
        mesh: &VisibilityMesh,
    ) -> Result<bool> {
        let resident = batch
            .resident_instances()
            .context("missing indexed visibility instances")?;
        let clip = batch.view.clip_from_world();
        let same_mesh = self
            .mesh
            .as_ref()
            .is_some_and(|cached| cached.source.same_allocation(mesh));
        if self.prepared.as_ref().is_some_and(|(current, view)| {
            current.same_allocation(resident)
                && view.clip_from_world() == clip
                && (!resident.has_camera_distances() || view.eye() == batch.view.eye())
        }) && self.lod_view == batch.lod_view()
            && (self.compact.is_empty() || same_mesh)
        {
            return Ok(false);
        }
        self.prepared = None;
        self.compact.clear();
        self.lod_view = batch.lod_view();
        self.tiers = None;
        self.groups = None;
        let instances = batch.instances();
        let visible_ids = self.blend.visible_ids();
        self.compact
            .try_reserve(visible_ids.map_or(instances.len(), <[u32]>::len))
            .context("allocate Vulkan visible instances")?;
        if self.lod_view.is_some() {
            self.tiers = Some(self.lod_bins.partition(
                *batch,
                visible_ids,
                &mut self.compact,
                &mut self.lod_slots,
            ));
        } else if !resident.group_ends().is_empty() {
            let ids = if let Some(ids) = visible_ids {
                ids
            } else {
                batch.select_camera(&mut self.lod_slots);
                &self.lod_slots
            };
            self.groups = resident.group_ranges(Some(ids));
            self.compact
                .extend(ids.iter().map(|&id| instances[id as usize]));
        } else if let Some(ids) = visible_ids {
            self.compact
                .extend(ids.iter().map(|&id| instances[id as usize]));
        } else {
            self.compact.extend(
                instances
                    .iter()
                    .copied()
                    .filter(|instance| batch.view.contains(instance)),
            );
        }
        if self.compact.is_empty() {
            self.prepared = Some((resident.clone(), batch.view));
            return Ok(false);
        }

        if !same_mesh {
            self.mesh = Some(MeshBuffer::new(gpu.clone(), mesh)?);
        }
        if self.instances.is_none() {
            let buffer = HostBuffer::new(
                gpu.clone(),
                MAX_RESIDENT_VISIBILITY_INSTANCES * size_of::<VisibilityInstance>(),
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            self.instances = Some(MappedHostBuffer::new(buffer)?);
        }
        self.instances
            .as_mut()
            .expect("visibility instance buffer was allocated")
            .write(bytemuck::cast_slice(&self.compact))?;
        self.prepared = Some((resident.clone(), batch.view));
        Ok(true)
    }

    fn prepare_blend(&mut self, gpu: &Rc<Gpu>, mesh: &VisibilityMesh) -> Result<BufferUpdate> {
        if self.blend.runs().is_empty() {
            return Ok(BufferUpdate::None);
        }
        if !self
            .mesh
            .as_ref()
            .is_some_and(|cached| cached.source.same_allocation(mesh))
        {
            self.mesh = Some(MeshBuffer::new(gpu.clone(), mesh)?);
        }
        let revision = self.blend.revision();
        if self
            .blend_instances
            .as_ref()
            .is_some_and(|(current, _)| *current == revision)
        {
            return Ok(BufferUpdate::Resident);
        }
        let bytes = bytemuck::cast_slice(self.blend.instances());
        let buffer = match self.blend_instances.take() {
            Some((_, buffer)) if buffer.allocation().size >= bytes.len() => buffer,
            _ => HostBuffer::new(
                gpu.clone(),
                bytes
                    .len()
                    .checked_next_power_of_two()
                    .context("indexed blend instance buffer size overflow")?,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?,
        };
        buffer.write(&[bytes])?;
        self.blend_instances = Some((revision, buffer));
        Ok(BufferUpdate::Upload)
    }

    fn prepare_shadows(
        &mut self,
        gpu: &Rc<Gpu>,
        batch: &VisibilityFrame<'_>,
        mesh: &VisibilityMesh,
        lighting: &LightingFrame<'_>,
        shadow_receiver: bool,
        local_update: LocalShadowUpdate,
    ) -> Result<IndexedShadowInputs> {
        let resident = batch
            .resident_instances()
            .context("missing indexed shadow instances")?;
        self.shadow_casters.prepare_with_local_update(
            resident,
            lighting,
            shadow_receiver.then_some(batch.view),
            local_update,
        );
        let mut inputs = IndexedShadowInputs::default();
        let mut has_casters = false;
        for (index, upload) in self.shadow_tiles.iter_mut().enumerate() {
            if index >= 2 && local_update == LocalShadowUpdate::Reuse {
                continue;
            }
            let Some(tile) = self.shadow_casters.tile(index) else {
                continue;
            };
            if tile.instances.is_empty() {
                continue;
            }
            has_casters = true;
            if tile.all_resident {
                inputs.record_full(index);
                continue;
            }
            if upload
                .as_ref()
                .is_some_and(|(revision, _)| *revision == tile.revision)
            {
                inputs.record_compact(index, false);
                continue;
            }
            let buffer = write_shadow_instances(
                gpu,
                upload.take().map(|(_, buffer)| buffer),
                tile.instances,
            )?;
            *upload = Some((tile.revision, buffer));
            inputs.record_compact(index, true);
        }
        if local_update == LocalShadowUpdate::Seed {
            for (face, upload) in self.static_shadow_tiles.iter_mut().enumerate() {
                let Some(tile) = self
                    .shadow_casters
                    .static_local_tile(face)
                    .filter(|tile| !tile.instances.is_empty())
                else {
                    continue;
                };
                *upload = Some(write_shadow_instances(gpu, upload.take(), tile.instances)?);
                inputs.record_compact(2 + face, true);
                has_casters = true;
            }
        }
        if !has_casters {
            return Ok(inputs);
        }
        if !self
            .mesh
            .as_ref()
            .is_some_and(|cached| cached.source.same_allocation(mesh))
        {
            self.mesh = Some(MeshBuffer::new(gpu.clone(), mesh)?);
        }
        if !inputs.uses_full() {
            return Ok(inputs);
        }
        inputs.full = if self
            .shadow_resident
            .as_ref()
            .is_some_and(|(cached, _)| cached.same_allocation(resident))
        {
            FullShadowBuffer::Resident
        } else {
            let bytes = bytemuck::cast_slice(resident.as_slice());
            let buffer = HostBuffer::new(
                gpu.clone(),
                bytes.len(),
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )?;
            buffer.write(&[bytes])?;
            self.shadow_resident = Some((resident.clone(), buffer));
            FullShadowBuffer::Upload
        };
        Ok(inputs)
    }

    pub fn shadow_geometry(&self, index: usize) -> Option<IndexedGeometry<'_>> {
        if !self.has_solid {
            return None;
        }
        let tile = self.shadow_casters.tile(index)?;
        if tile.instances.is_empty() {
            return None;
        }
        let buffer = if tile.all_resident {
            &self
                .shadow_resident
                .as_ref()
                .expect("resident casters were uploaded")
                .1
        } else {
            &self.shadow_tiles[index]
                .as_ref()
                .expect("tile casters were uploaded")
                .1
        };
        Some(IndexedGeometry {
            mesh: self.mesh.as_ref().expect("visibility mesh was uploaded"),
            instances: buffer.handle(),
            count: tile.instances.len() as u32,
            tiers: None,
            groups: tile.group_ranges,
        })
    }

    pub fn static_shadow_geometry(&self, face: usize) -> Option<IndexedGeometry<'_>> {
        let tile = self
            .shadow_casters
            .static_local_tile(face)
            .filter(|tile| self.has_solid && !tile.instances.is_empty())?;
        Some(IndexedGeometry {
            mesh: self.mesh.as_ref().expect("visibility mesh was uploaded"),
            instances: self.static_shadow_tiles[face]
                .as_ref()
                .expect("static casters were uploaded")
                .handle(),
            count: tile.instances.len() as u32,
            tiers: None,
            groups: tile.group_ranges,
        })
    }

    pub fn geometry(&self) -> Option<IndexedGeometry<'_>> {
        if !self.has_solid || self.compact.is_empty() {
            return None;
        }
        Some(IndexedGeometry {
            mesh: self.mesh.as_ref().expect("visibility mesh was uploaded"),
            instances: self.instances.as_ref()?.handle(),
            count: self.compact.len() as u32,
            tiers: self.tiers.as_ref(),
            groups: self.groups.as_ref(),
        })
    }

    pub fn blend_geometry(&self) -> Option<(IndexedGeometry<'_>, &[IndexedBlendRun])> {
        let runs = self.blend.runs();
        if runs.is_empty() {
            return None;
        }
        let geometry = IndexedGeometry {
            mesh: self.mesh.as_ref().expect("visibility mesh was uploaded"),
            instances: self.blend_instances.as_ref()?.1.handle(),
            count: self.blend.instances().len() as u32,
            tiers: None,
            groups: None,
        };
        Some((geometry, runs))
    }
}

pub(crate) struct IndexedGeometry<'a> {
    mesh: &'a MeshBuffer,
    instances: vk::Buffer,
    count: u32,
    tiers: Option<&'a VisibilityLodRanges>,
    groups: Option<&'a VisibilityGroupRanges>,
}

fn write_shadow_instances(
    gpu: &Rc<Gpu>,
    cached: Option<HostBuffer>,
    instances: &[VisibilityInstance],
) -> Result<HostBuffer> {
    let bytes = bytemuck::cast_slice(instances);
    let buffer = match cached {
        Some(buffer) if buffer.allocation().size >= bytes.len() => buffer,
        _ => HostBuffer::new(
            gpu.clone(),
            bytes.len().next_power_of_two(),
            vk::BufferUsageFlags::VERTEX_BUFFER,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?,
    };
    buffer.write(&[bytes])?;
    Ok(buffer)
}

impl IndexedGeometry<'_> {
    pub fn has_instances(&self, draw: usize) -> bool {
        self.groups
            .is_none_or(|groups| !groups.range(self.mesh.source.draw_group(draw)).is_empty())
    }

    #[cfg(test)]
    pub fn instance_binding(&self) -> (vk::Buffer, u32) {
        (self.instances, self.count)
    }

    pub fn bind(&self, device: &ash::Device, cmd: vk::CommandBuffer) {
        let mesh = self.mesh.buffer.handle;
        let vertex_bytes = self.mesh.layout.vertex_bytes() as u64;
        let instance_bytes = u64::from(self.count) * size_of::<VisibilityInstance>() as u64;
        unsafe {
            device.cmd_bind_vertex_buffers2(
                cmd,
                0,
                &[mesh, self.instances],
                &[0, 0],
                Some(&[vertex_bytes, instance_bytes]),
                None,
            );
            let index_type = if self.mesh.source.wide_indices().is_some() {
                vk::IndexType::UINT32
            } else {
                vk::IndexType::UINT16
            };
            device.cmd_bind_index_buffer(cmd, mesh, vertex_bytes, index_type);
        }
    }

    pub fn draw(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        draw: usize,
        first: u32,
        count: u32,
    ) {
        if let Some(tiers) = self.tiers {
            let group = self.mesh.source.draw_group(draw);
            for (tier, instances) in tiers.iter_for_group(group) {
                let indices = self
                    .mesh
                    .source
                    .lod_index_range(tier, draw, first..first + count);
                self.draw_instances(
                    device,
                    cmd,
                    indices.start,
                    indices.len() as u32,
                    instances.start,
                    instances.len() as u32,
                );
            }
        } else if let Some(groups) = self.groups {
            let range = groups.range(self.mesh.source.draw_group(draw));
            if !range.is_empty() {
                self.draw_instances(device, cmd, first, count, range.start, range.len() as u32);
            }
        } else {
            self.draw_instances(device, cmd, first, count, 0, self.count);
        }
    }

    pub fn draw_instances(
        &self,
        device: &ash::Device,
        cmd: vk::CommandBuffer,
        first: u32,
        count: u32,
        first_instance: u32,
        instances: u32,
    ) {
        unsafe { device.cmd_draw_indexed(cmd, count, instances, first, 0, first_instance) };
    }
}
