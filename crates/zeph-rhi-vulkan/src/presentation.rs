use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{AntiAliasing, Extent};

use crate::{
    ascii::{AsciiOutput, AsciiPass, CELL_FORMAT, cell_extent},
    context::{Gpu, submission_retired},
    multisample::{self, RasterTargets},
    pipeline::BasicPipelines,
    target::{Destination, DrawTarget},
    texture::TextureBindings,
    wsi::WsiSubmission,
};

pub(crate) struct SwapImage {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub rendered: vk::Semaphore,
    pub fence: vk::Fence,
    pub submission: WsiSubmission,
}

impl SwapImage {
    pub fn prepare_present(&mut self, gpu: &Gpu) -> Result<()> {
        // The acquisition fence confirms the previous present on this image.
        if !gpu.present_fences {
            self.submission = WsiSubmission::Idle;
        } else if self.submission != WsiSubmission::Idle {
            self.submission.retire(gpu, self.fence)?;
            unsafe { gpu.device.reset_fences(&[self.fence]) }?;
        }
        Ok(())
    }
}

pub(crate) struct Presentation {
    pub handle: vk::SwapchainKHR,
    pub extent: vk::Extent2D,
    pub format: vk::SurfaceFormatKHR,
    pub images: Vec<SwapImage>,
    pub anti_aliasing: AntiAliasing,
    raster: RasterTargets,
    ascii: Option<AsciiPass>,
    pub pipelines: BasicPipelines,
    gpu: Rc<Gpu>,
}

impl Presentation {
    pub fn target(&self, image: &SwapImage) -> DrawTarget<'_> {
        DrawTarget {
            extent: self.scene_extent(),
            format: self.scene_format(),
            color: self
                .ascii
                .as_ref()
                .map_or(image.image, |pass| pass.cells.handle),
            color_view: self
                .ascii
                .as_ref()
                .map_or(image.view, |pass| pass.cells.view),
            raster: &self.raster,
            pipelines: &self.pipelines,
            destination: Destination::Present(image.rendered),
            overlay: None,
            ascii: self.ascii.as_ref().map(|pass| AsciiOutput {
                image: image.image,
                view: image.view,
                extent: self.extent,
                format: self.format,
                pass,
            }),
        }
    }

    pub fn scene_extent(&self) -> vk::Extent2D {
        self.ascii
            .as_ref()
            .map_or(self.extent, |pass| cell_extent(self.extent, pass.source))
    }

    pub fn scene_format(&self) -> vk::SurfaceFormatKHR {
        if self.ascii.is_some() {
            CELL_FORMAT
        } else {
            self.format
        }
    }

    pub fn negotiate_anti_aliasing(
        gpu: &Gpu,
        extent: Extent,
        requested: AntiAliasing,
        ascii: Option<zeph_rhi::ascii::Source>,
    ) -> Result<AntiAliasing> {
        if requested == AntiAliasing::Off {
            return Ok(AntiAliasing::Off);
        }
        let extent = surface_extent(&gpu.surface_capabilities()?, extent);
        if extent.width == 0 || extent.height == 0 {
            return Ok(AntiAliasing::Off);
        }
        let format = select_format(&gpu.surface_formats()?).context("no Vulkan surface formats")?;
        let (extent, format) = scene_target(extent, format, ascii);
        multisample::negotiate_with_depth_sampling(
            gpu,
            format.format,
            extent,
            requested,
            ascii == Some(zeph_rhi::ascii::Source::Depth),
        )
    }

    pub fn new(
        gpu: Rc<Gpu>,
        extent: Extent,
        old: vk::SwapchainKHR,
        bindings: &TextureBindings,
        requested: AntiAliasing,
        ascii: Option<zeph_rhi::ascii::Source>,
        present_mode: vk::PresentModeKHR,
    ) -> Result<Option<Self>> {
        let caps = gpu.surface_capabilities()?;
        let extent = surface_extent(&caps, extent);
        if extent.width == 0 || extent.height == 0 {
            return Ok(None);
        }
        let format = select_format(&gpu.surface_formats()?).context("no Vulkan surface formats")?;
        let (scene_extent, scene_format) = scene_target(extent, format, ascii);
        let sampled_depth = ascii == Some(zeph_rhi::ascii::Source::Depth);
        let anti_aliasing = multisample::negotiate_with_depth_sampling(
            &gpu,
            scene_format.format,
            scene_extent,
            requested,
            sampled_depth,
        )?;
        let mut count = caps.min_image_count.saturating_add(1);
        if caps.max_image_count != 0 {
            count = count.min(caps.max_image_count);
        }
        let alpha = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::INHERIT,
        ]
        .into_iter()
        .find(|&alpha| caps.supported_composite_alpha.contains(alpha))
        .context("no Vulkan surface alpha modes")?;
        let pipelines =
            BasicPipelines::new(gpu.clone(), scene_format.format, bindings, anti_aliasing)?;
        let raster = RasterTargets::with_depth_sampling(
            gpu.clone(),
            scene_extent,
            scene_format.format,
            anti_aliasing,
            sampled_depth,
        )?;
        let ascii = ascii
            .map(|source| {
                AsciiPass::new(
                    gpu.clone(),
                    scene_extent,
                    format.format,
                    source,
                    sampled_depth.then_some((raster.depth.view, anti_aliasing)),
                )
            })
            .transpose()?;
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(gpu.surface_handle())
            .min_image_count(count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(present_mode)
            .clipped(true)
            .old_swapchain(old);
        let handle = unsafe { gpu.swapchain().create_swapchain(&info, None) }
            .context("create Vulkan swapchain")?;
        let mut result = Self {
            handle,
            extent,
            format,
            images: Vec::new(),
            anti_aliasing,
            raster,
            ascii,
            pipelines,
            gpu,
        };
        result.make_attachments(format.format)?;
        Ok(Some(result))
    }

    fn make_attachments(&mut self, color_format: vk::Format) -> Result<()> {
        let device = &self.gpu.device;
        let images = unsafe { self.gpu.swapchain().get_swapchain_images(self.handle) }?;
        for image in images {
            self.images.push(SwapImage {
                image,
                view: vk::ImageView::null(),
                rendered: vk::Semaphore::null(),
                fence: vk::Fence::null(),
                submission: WsiSubmission::Idle,
            });
            let swap_image = self.images.last_mut().unwrap();
            swap_image.view = image_view(device, image, color_format, vk::ImageAspectFlags::COLOR)?;
            swap_image.rendered =
                unsafe { device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }?;
            if self.gpu.present_fences {
                swap_image.fence =
                    unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) }?;
            }
        }

        Ok(())
    }
    pub fn retire_pending(&mut self) -> ash::prelude::VkResult<()> {
        if !self.gpu.present_fences {
            return self.retire_without_present_fences();
        }
        let mut first_error = Ok(());
        for image in &mut self.images {
            match image.submission.retire(&self.gpu, image.fence) {
                Err(vk::Result::ERROR_DEVICE_LOST) => {
                    for image in &mut self.images {
                        image.submission = WsiSubmission::Idle;
                    }
                    return Err(vk::Result::ERROR_DEVICE_LOST);
                }
                Err(error) if first_error.is_ok() => first_error = Err(error),
                _ => {}
            }
        }
        first_error
    }

    fn retire_without_present_fences(&mut self) -> ash::prelude::VkResult<()> {
        if self
            .images
            .iter()
            .all(|image| image.submission == WsiSubmission::Idle)
        {
            return Ok(());
        }
        // Base swapchain presents carry an implicit fence for vkQueueWaitIdle.
        let result = unsafe { self.gpu.device.queue_wait_idle(self.gpu.queue) };
        if submission_retired(result) {
            for image in &mut self.images {
                image.submission = WsiSubmission::Idle;
            }
        }
        result
    }
}

fn scene_target(
    extent: vk::Extent2D,
    format: vk::SurfaceFormatKHR,
    ascii: Option<zeph_rhi::ascii::Source>,
) -> (vk::Extent2D, vk::SurfaceFormatKHR) {
    if let Some(source) = ascii {
        (cell_extent(extent, source), CELL_FORMAT)
    } else {
        (extent, format)
    }
}

impl Drop for Presentation {
    fn drop(&mut self) {
        debug_assert!(
            self.images
                .iter()
                .all(|image| image.submission == WsiSubmission::Idle)
        );
        let device = &self.gpu.device;
        unsafe {
            for image in &self.images {
                device.destroy_fence(image.fence, None);
                device.destroy_semaphore(image.rendered, None);
                device.destroy_image_view(image.view, None);
            }
            self.gpu.swapchain().destroy_swapchain(self.handle, None);
        }
    }
}

fn surface_extent(caps: &vk::SurfaceCapabilitiesKHR, extent: Extent) -> vk::Extent2D {
    if caps.current_extent.width != u32::MAX {
        return caps.current_extent;
    }
    vk::Extent2D {
        width: extent
            .width
            .clamp(caps.min_image_extent.width, caps.max_image_extent.width),
        height: extent
            .height
            .clamp(caps.min_image_extent.height, caps.max_image_extent.height),
    }
}

fn select_format(formats: &[vk::SurfaceFormatKHR]) -> Option<vk::SurfaceFormatKHR> {
    let standard = |format| vk::SurfaceFormatKHR {
        format,
        color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR,
    };
    if formats.len() == 1 && formats[0].format == vk::Format::UNDEFINED {
        return Some(vk::SurfaceFormatKHR {
            format: vk::Format::B8G8R8A8_SRGB,
            color_space: formats[0].color_space,
        });
    }
    [vk::Format::B8G8R8A8_SRGB, vk::Format::R8G8B8A8_SRGB]
        .into_iter()
        .map(standard)
        .find(|candidate| formats.contains(candidate))
        .or_else(|| formats.first().copied())
}

pub(crate) fn subresource(aspect: vk::ImageAspectFlags) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(aspect)
        .level_count(1)
        .layer_count(1)
}

fn image_view(
    device: &ash::Device,
    image: vk::Image,
    format: vk::Format,
    aspect: vk::ImageAspectFlags,
) -> Result<vk::ImageView> {
    let info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .subresource_range(subresource(aspect));
    Ok(unsafe { device.create_image_view(&info, None) }?)
}
