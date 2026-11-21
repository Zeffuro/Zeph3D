use anyhow::{Context, Result, ensure};
use zeph_rhi::{
    Extent, SAMPLER_BINDING, TEXTURE_BINDING, TextureFormat, TextureHandle, TextureSlots,
    TextureUpload,
};

use crate::gpu_errors;

const USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_DST);

pub(super) struct Textures {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    bindings: TextureSlots<wgpu::BindGroup>,
}

impl Textures {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Showcase texture bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: TEXTURE_BINDING,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: SAMPLER_BINDING,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Showcase texture sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        Self {
            layout,
            sampler,
            bindings: TextureSlots::default(),
        }
    }

    pub(super) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    pub(super) fn get(&self, handle: TextureHandle) -> Result<&wgpu::BindGroup> {
        self.bindings
            .get(handle)
            .context("invalid wgpu texture handle")
    }

    pub(super) fn unload(&mut self, handle: TextureHandle) -> Result<()> {
        self.bindings
            .remove(handle)
            .map(drop)
            .context("invalid wgpu texture handle")
    }

    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        upload: TextureUpload<'_>,
    ) -> Result<TextureHandle> {
        upload.validate()?;
        let limit = device.limits().max_texture_dimension_2d;
        let Extent { width, height } = upload.extent;
        ensure!(
            width <= limit && height <= limit,
            "wgpu texture extent {width}x{height} exceeds the device limit of {limit}"
        );

        let binding = gpu_errors(device, "uploading wgpu texture", || {
            let binding = self.create_binding(device, queue, upload);
            queue.submit([]);
            binding
        })?;
        Ok(self.bindings.insert(binding))
    }

    fn create_binding(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        upload: TextureUpload<'_>,
    ) -> wgpu::BindGroup {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Showcase sampled texture"),
            size: extent_2d(upload.extent),
            mip_level_count: upload.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: native_format(upload.format),
            usage: USAGE,
            view_formats: &[],
        });
        for (level, data) in upload.mips.iter().enumerate() {
            let (size, layout) = mip_copy(upload.mip_extent(level), upload.format);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                layout,
                size,
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Showcase sampled texture bindings"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: TEXTURE_BINDING,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: SAMPLER_BINDING,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

pub(super) fn supported(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    format: TextureFormat,
) -> bool {
    let format = native_format(format);
    if !device.features().contains(format.required_features()) {
        return false;
    }
    let features = adapter.get_texture_format_features(format);
    features.allowed_usages.contains(USAGE)
        && features
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE)
}

fn native_format(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Bc7Srgb => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        TextureFormat::Bc7Unorm => wgpu::TextureFormat::Bc7RgbaUnorm,
    }
}

fn extent_2d(extent: Extent) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: extent.width,
        height: extent.height,
        depth_or_array_layers: 1,
    }
}

fn mip_copy(
    extent: Extent,
    format: TextureFormat,
) -> (wgpu::Extent3d, wgpu::TexelCopyBufferLayout) {
    let size = extent_2d(extent).physical_size(native_format(format));
    let block = format.block_extent();
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(size.width / block * format.block_size()),
        rows_per_image: Some(size.height / block),
    };
    (size, layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_mips_copy_whole_blocks_with_tight_pitch() {
        for (logical, padded, row_bytes, block_rows) in [
            ((12, 4), (12, 4), 48, 1),
            ((6, 2), (8, 4), 32, 1),
            ((3, 1), (4, 4), 16, 1),
            ((1, 1), (4, 4), 16, 1),
        ] {
            let extent = Extent {
                width: logical.0,
                height: logical.1,
            };
            let (size, layout) = mip_copy(extent, TextureFormat::Bc7Srgb);
            assert_eq!(
                size,
                extent_2d(Extent {
                    width: padded.0,
                    height: padded.1
                })
            );
            assert_eq!(layout.bytes_per_row, Some(row_bytes));
            assert_eq!(layout.rows_per_image, Some(block_rows));
        }
    }

    #[test]
    fn rgba_mips_preserve_unaligned_logical_dimensions() {
        let extent = Extent {
            width: 3,
            height: 7,
        };
        let (size, layout) = mip_copy(extent, TextureFormat::Rgba8Unorm);
        assert_eq!(size, extent_2d(extent));
        assert_eq!(layout.bytes_per_row, Some(12));
        assert_eq!(layout.rows_per_image, Some(7));
    }
}
