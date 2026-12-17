use std::{
    collections::{HashMap, hash_map::Entry},
    rc::Rc,
};

use anyhow::{Context, Result, ensure};
use ash::vk;
use zeph_rhi::{
    SAMPLER_BINDING, TEXTURE_BINDING, TextureAddressMode, TextureFilter, TextureFormat,
    TextureHandle, TextureMipFilter, TextureSampler, TextureSlots,
};

use crate::{context::Gpu, draw_descriptors};

mod upload;

use upload::PendingUpload;
pub(crate) use upload::{StagingBuffer, record_image_upload};

const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::TRANSFER_DST.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw(),
);

fn image_format(format: TextureFormat) -> vk::Format {
    match format {
        TextureFormat::Rgba8Srgb => vk::Format::R8G8B8A8_SRGB,
        TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        TextureFormat::Bc1Srgb => vk::Format::BC1_RGBA_SRGB_BLOCK,
        TextureFormat::Bc4Unorm => vk::Format::BC4_UNORM_BLOCK,
        TextureFormat::Bc5Unorm => vk::Format::BC5_UNORM_BLOCK,
        TextureFormat::Bc7Srgb => vk::Format::BC7_SRGB_BLOCK,
        TextureFormat::Bc7Unorm => vk::Format::BC7_UNORM_BLOCK,
    }
}

fn format_properties(gpu: &Gpu, format: TextureFormat) -> Result<vk::ImageFormatProperties> {
    ensure!(
        format.block_extent() == 1 || gpu.texture_compression_bc,
        "Vulkan adapter does not support BC texture compression"
    );
    let vk_format = image_format(format);
    ensure!(
        format != TextureFormat::Rgba16Float
            || gpu
                .optimal_format_features(vk_format)
                .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR),
        "Vulkan adapter does not support linearly filtered RGBA16 float textures"
    );
    gpu.image_format_properties(vk_format, USAGE)
        .with_context(|| format!("query Vulkan texture format {format:?}"))
}

pub(crate) struct TextureBindings {
    pub layout: vk::DescriptorSetLayout,
    pub detail_layout: vk::DescriptorSetLayout,
    samplers: HashMap<TextureSampler, vk::Sampler>,
    pending_upload: Option<PendingUpload>,
    queued_upload: Option<PendingUpload>,
    gpu: Rc<Gpu>,
}

impl TextureBindings {
    pub fn new(gpu: Rc<Gpu>) -> Result<Self> {
        let mut result = Self {
            layout: vk::DescriptorSetLayout::null(),
            detail_layout: vk::DescriptorSetLayout::null(),
            samplers: HashMap::new(),
            pending_upload: None,
            queued_upload: None,
            gpu,
        };
        let device = &result.gpu.device;
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(TEXTURE_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        result.layout = unsafe { device.create_descriptor_set_layout(&info, None) }
            .context("create Vulkan texture layout")?;
        result.detail_layout = draw_descriptors::create_detail_layout(&result.gpu)?;
        result.sampler(TextureSampler::default())?;
        Ok(result)
    }

    pub fn effective_sampler(&self, settings: TextureSampler) -> TextureSampler {
        settings.with_anisotropy(settings.anisotropy.min(self.gpu.max_sampler_anisotropy))
    }

    pub fn sampler(&mut self, settings: TextureSampler) -> Result<vk::Sampler> {
        let settings = self.effective_sampler(settings);
        Ok(match self.samplers.entry(settings) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let info = sampler_info(settings);
                let sampler = unsafe { self.gpu.device.create_sampler(&info, None) }
                    .context("create Vulkan texture sampler")?;
                *entry.insert(sampler)
            }
        })
    }

    pub fn supports_format(&self, format: TextureFormat) -> bool {
        format_properties(&self.gpu, format).is_ok()
    }
}

impl Drop for TextureBindings {
    fn drop(&mut self) {
        let _ = self.retire_pending();
        for upload in [self.pending_upload.take(), self.queued_upload.take()]
            .into_iter()
            .flatten()
        {
            // Vulkan may still access the transfer's objects and device.
            std::mem::forget(upload);
        }
        unsafe {
            for sampler in self.samplers.values() {
                self.gpu.device.destroy_sampler(*sampler, None);
            }
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.layout, None);
            self.gpu
                .device
                .destroy_descriptor_set_layout(self.detail_layout, None);
        }
    }
}

fn sampler_info(settings: TextureSampler) -> vk::SamplerCreateInfo<'static> {
    let address = |mode| match mode {
        TextureAddressMode::ClampToEdge => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        TextureAddressMode::Repeat => vk::SamplerAddressMode::REPEAT,
        TextureAddressMode::MirrorRepeat => vk::SamplerAddressMode::MIRRORED_REPEAT,
    };
    let filter = |mode| match mode {
        TextureFilter::Nearest => vk::Filter::NEAREST,
        TextureFilter::Linear => vk::Filter::LINEAR,
    };
    let (mip, max_lod) = match settings.mip_filter {
        // A positive clamp preserves minification while nearest mip selection stays at level zero.
        TextureMipFilter::None => (vk::SamplerMipmapMode::NEAREST, 0.25),
        TextureMipFilter::Nearest => (vk::SamplerMipmapMode::NEAREST, vk::LOD_CLAMP_NONE),
        TextureMipFilter::Linear => (vk::SamplerMipmapMode::LINEAR, vk::LOD_CLAMP_NONE),
    };
    vk::SamplerCreateInfo::default()
        .mag_filter(filter(settings.mag_filter))
        .min_filter(filter(settings.min_filter))
        .mipmap_mode(mip)
        .address_mode_u(address(settings.address_u))
        .address_mode_v(address(settings.address_v))
        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .max_lod(max_lod)
        .anisotropy_enable(settings.anisotropy > 1)
        .max_anisotropy(f32::from(settings.anisotropy))
}

pub(crate) struct Texture {
    descriptors: Option<TextureSet>,
    image: vk::Image,
    memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    pub array_view: Option<vk::ImageView>,
    pub format: TextureFormat,
    pub white: bool,
    gpu: Rc<Gpu>,
}

impl Texture {
    pub fn descriptor(&self) -> vk::DescriptorSet {
        self.descriptors
            .as_ref()
            .expect("uploaded texture descriptors were created")
            .handle
    }
}

pub(crate) fn environment_view(
    textures: &TextureSlots<Texture>,
    handle: Option<TextureHandle>,
) -> Result<Option<vk::ImageView>> {
    handle
        .map(|handle| {
            textures
                .get(handle)
                .context("invalid Vulkan environment texture handle")?
                .array_view
                .context("Vulkan environment requires an RGBA16 float texture")
        })
        .transpose()
}

pub(crate) struct TextureSet {
    gpu: Rc<Gpu>,
    pool: vk::DescriptorPool,
    pub handle: vk::DescriptorSet,
}

impl TextureSet {
    pub fn new(gpu: Rc<Gpu>, layout: vk::DescriptorSetLayout, count: u32) -> Result<Self> {
        Self::sampled(gpu, layout, count, false)
    }

    pub fn sampled(
        gpu: Rc<Gpu>,
        layout: vk::DescriptorSetLayout,
        count: u32,
        uniform: bool,
    ) -> Result<Self> {
        let sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(count),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::SAMPLER)
                .descriptor_count(count),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1),
        ];
        Self::with_pool_sizes(gpu, layout, &sizes[..2 + usize::from(uniform)])
    }

    pub(crate) fn with_pool_sizes(
        gpu: Rc<Gpu>,
        layout: vk::DescriptorSetLayout,
        sizes: &[vk::DescriptorPoolSize],
    ) -> Result<Self> {
        let info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(sizes);
        let mut result = Self {
            pool: unsafe { gpu.device.create_descriptor_pool(&info, None) }
                .context("create Vulkan texture descriptor pool")?,
            gpu,
            handle: vk::DescriptorSet::null(),
        };
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(result.pool)
            .set_layouts(&layouts);
        result.handle = unsafe { result.gpu.device.allocate_descriptor_sets(&info) }
            .context("allocate Vulkan texture descriptors")?[0];
        Ok(result)
    }

    pub fn single(
        gpu: Rc<Gpu>,
        layout: vk::DescriptorSetLayout,
        view: vk::ImageView,
        sampler: vk::Sampler,
    ) -> Result<Self> {
        let result = Self::new(gpu, layout, 1)?;
        let view = [vk::DescriptorImageInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let sampler = [vk::DescriptorImageInfo::default().sampler(sampler)];
        let write = vk::WriteDescriptorSet::default().dst_set(result.handle);
        let writes = [
            write
                .dst_binding(TEXTURE_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&view),
            write
                .dst_binding(SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&sampler),
        ];
        unsafe { result.gpu.device.update_descriptor_sets(&writes, &[]) };
        Ok(result)
    }
}

impl Drop for TextureSet {
    fn drop(&mut self) {
        unsafe { self.gpu.device.destroy_descriptor_pool(self.pool, None) };
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        self.descriptors = None;
        let device = &self.gpu.device;
        unsafe {
            if let Some(view) = self.array_view {
                device.destroy_image_view(view, None);
            }
            device.destroy_image_view(self.view, None);
            device.destroy_image(self.image, None);
            device.free_memory(self.memory, None);
        }
    }
}
