use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{
    Extent, MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform, TextureHandle,
    TextureSlots,
};

use super::resources::{descriptor, sampled};
use crate::{buffer::HostBuffer, context::Gpu, texture::Texture};

pub(super) struct MaterialDecals {
    gpu: Rc<Gpu>,
    inputs: HostBuffer,
    padding: Box<[u8]>,
    sampler: vk::Sampler,
    fallback: vk::ImageView,
    atlases: Option<[TextureHandle; 2]>,
}

impl MaterialDecals {
    pub fn new(gpu: Rc<Gpu>, fallback: vk::ImageView) -> Result<Self> {
        let projectors = size_of::<MaterialDecalUniform>();
        let tiles = size_of::<MaterialDecalTiles>();
        let alignment = gpu.physical_limits().min_uniform_buffer_offset_alignment as usize;
        let tile_offset = projectors.next_multiple_of(alignment);
        let inputs = HostBuffer::new(
            gpu.clone(),
            tile_offset + tiles,
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )
        .context("allocate Vulkan projected material inputs")?;
        inputs
            .write(&[&vec![0; tile_offset + tiles]])
            .context("initialize Vulkan projected material inputs")?;
        let info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::LINEAR)
            .min_filter(vk::Filter::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let sampler = unsafe { gpu.device.create_sampler(&info, None) }
            .context("create Vulkan projected material sampler")?;
        Ok(Self {
            gpu,
            inputs,
            padding: vec![0; tile_offset - projectors].into_boxed_slice(),
            sampler,
            fallback,
            atlases: None,
        })
    }

    pub fn bind(&self, set: vk::DescriptorSet) {
        use vk::DescriptorType as Type;
        let sampler = [vk::DescriptorImageInfo::default().sampler(self.sampler)];
        let buffer = vk::DescriptorBufferInfo::default().buffer(self.inputs.handle());
        let projectors = [buffer.range(size_of::<MaterialDecalUniform>() as u64)];
        let tiles = [buffer
            .offset((size_of::<MaterialDecalUniform>() + self.padding.len()) as u64)
            .range(size_of::<MaterialDecalTiles>() as u64)];
        let writes = [
            descriptor(set, 8, Type::SAMPLER).image_info(&sampler),
            descriptor(set, 9, Type::UNIFORM_BUFFER).buffer_info(&projectors),
            descriptor(set, 10, Type::UNIFORM_BUFFER).buffer_info(&tiles),
        ];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
        self.bind_atlases(set, [self.fallback; 2]);
    }

    pub fn prepare(
        &mut self,
        set: vk::DescriptorSet,
        extent: vk::Extent2D,
        frame: Option<MaterialDecalFrame<'_>>,
        textures: &TextureSlots<Texture>,
    ) -> Result<()> {
        let Some(frame) = frame else {
            return self.reset(set);
        };
        let atlases = [frame.color_atlas, frame.data_atlas];
        let views = if self.atlases == Some(atlases) {
            None
        } else {
            let view = |handle| {
                textures
                    .get(handle)
                    .map(|texture| texture.view)
                    .context("invalid Vulkan projected material atlas handle")
            };
            Some([view(atlases[0])?, view(atlases[1])?])
        };
        let projectors = bytemuck::bytes_of(frame.projectors);
        let render_extent = Extent {
            width: extent.width,
            height: extent.height,
        };
        if frame.grid_extent == render_extent {
            self.inputs
                .write(&[projectors, &self.padding, bytemuck::bytes_of(frame.tiles)])
        } else {
            let header = [frame.projectors.count_and_grid[0], 0, 0, 0];
            self.inputs.write(&[
                bytemuck::bytes_of(&header),
                &projectors[size_of_val(&header)..],
            ])
        }
        .context("upload Vulkan projected material inputs")?;
        if let Some(views) = views {
            self.bind_atlases(set, views);
            self.atlases = Some(atlases);
        }
        Ok(())
    }

    pub fn retire_texture(&mut self, set: vk::DescriptorSet, texture: TextureHandle) -> Result<()> {
        if self
            .atlases
            .is_some_and(|atlases| atlases.contains(&texture))
        {
            self.reset(set)?;
        }
        Ok(())
    }

    fn reset(&mut self, set: vk::DescriptorSet) -> Result<()> {
        if self.atlases.is_some() {
            self.inputs
                .write(&[&[0; 16]])
                .context("reset Vulkan projected material inputs")?;
            self.bind_atlases(set, [self.fallback; 2]);
            self.atlases = None;
        }
        Ok(())
    }

    fn bind_atlases(&self, set: vk::DescriptorSet, [color, data]: [vk::ImageView; 2]) {
        let color = [sampled(color)];
        let data = [sampled(data)];
        let writes = [
            descriptor(set, 6, vk::DescriptorType::SAMPLED_IMAGE).image_info(&color),
            descriptor(set, 7, vk::DescriptorType::SAMPLED_IMAGE).image_info(&data),
        ];
        unsafe { self.gpu.device.update_descriptor_sets(&writes, &[]) };
    }
}

impl Drop for MaterialDecals {
    fn drop(&mut self) {
        unsafe { self.gpu.device.destroy_sampler(self.sampler, None) };
    }
}
