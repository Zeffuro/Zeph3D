use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::TextureFormat;

use crate::{buffer::HostBuffer, context::Gpu, texture::Texture};

const SIZE: usize = size_of::<[u32; 4]>();
const SKIP_BACKFACE_AO: usize = 1 << 6;

pub(super) struct ChannelUniforms {
    buffer: HostBuffer,
    stride: usize,
    reference: bool,
}

impl ChannelUniforms {
    pub fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let alignment = gpu.physical_limits().min_uniform_buffer_offset_alignment as usize;
        let stride = SIZE.next_multiple_of(alignment);
        // All descriptor sets share immutable, aligned entries for the seven flag bits.
        let mut bytes = vec![0; stride * (SKIP_BACKFACE_AO << 1)];
        for (flags, entry) in bytes.chunks_exact_mut(stride).enumerate() {
            entry[..4].copy_from_slice(&(flags as u32).to_ne_bytes());
        }
        let buffer = HostBuffer::new(
            gpu,
            bytes.len(),
            vk::BufferUsageFlags::UNIFORM_BUFFER,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )
        .context("allocate Vulkan HDR material channel flags")?;
        buffer.write(&[&bytes])?;
        Ok(Self {
            buffer,
            stride,
            reference: std::env::var_os("ZEPH_REFERENCE_SHADING").is_some(),
        })
    }

    pub fn descriptor(&self, maps: [&Texture; 5]) -> vk::DescriptorBufferInfo {
        let flags = channel_flags(maps[2].format, maps.map(|map| map.white), self.reference);
        vk::DescriptorBufferInfo::default()
            .buffer(self.buffer.handle())
            .offset((flags * self.stride) as u64)
            .range(SIZE as u64)
    }
}

fn channel_flags(normal: TextureFormat, white: [bool; 5], reference: bool) -> usize {
    let mut flags = usize::from(normal == TextureFormat::Bc5Unorm);
    if !reference {
        flags |= SKIP_BACKFACE_AO;
        for (index, is_white) in white.into_iter().enumerate() {
            if is_white {
                flags |= 2 << index;
            }
        }
    }
    flags
}

#[test]
fn hdr_normal_reconstruction_tracks_real_format_even_in_reference_shading() {
    use TextureFormat::{Bc5Unorm, Bc7Unorm, Rgba8Unorm};

    let white = [false, true, false, true, true];
    assert_eq!(channel_flags(Bc5Unorm, white, true), 1);
    assert_eq!(channel_flags(Bc5Unorm, white, false), 64 | 32 | 16 | 4 | 1);
    assert_eq!(channel_flags(Bc7Unorm, white, true), 0);
    assert_eq!(channel_flags(Rgba8Unorm, [true; 5], false), 126);
}
