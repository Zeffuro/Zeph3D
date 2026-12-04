use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{AntiAliasing, Extent, LightingFrame, LightingPlan, bloom_extent};

use crate::{
    context::{DEPTH_FORMAT, Gpu},
    image::{AliasImage, Image},
    multisample::{self, HDR_FORMAT},
    pipeline::Pipeline,
    presentation::subresource,
};

use super::{Bindings, Target, fullscreen_pipeline};

const COLOR_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw(),
);
const DEPTH_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AliasState {
    Untried,
    Unsupported,
    Shared,
}

impl Target {
    pub(super) fn prepare_effects(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &Bindings,
        frame: LightingFrame<'_>,
        plan: &LightingPlan,
        screen_edges: bool,
    ) -> Result<()> {
        let ao = frame.uses_ao();
        let bloom = frame.uses_bloom();
        let surface = ao || screen_edges;
        if !surface {
            self.release_edge_only_surface();
        }
        self.prepare_depth_msaa(gpu, ao, surface, plan)?;
        if ao && bloom {
            match (plan.can_alias_ao_bloom(), self.ao_bloom) {
                (true, AliasState::Untried) => {
                    let images = Image::alias_pair(
                        gpu,
                        [self.extent, bloom_size(self.extent)].map(|extent| AliasImage {
                            extent,
                            format: HDR_FORMAT,
                            usage: COLOR_USAGE,
                            range: subresource(vk::ImageAspectFlags::COLOR),
                            samples: vk::SampleCountFlags::TYPE_1,
                        }),
                    )
                    .context("share Vulkan AO and bloom attachment allocation")?;
                    if let Some([position, glow]) = images {
                        self.replace_pair(gpu, bindings, (Some(position), Some(glow)))?;
                        self.ao_bloom = AliasState::Shared;
                    } else {
                        self.ao_bloom = AliasState::Unsupported;
                    }
                }
                (false, AliasState::Shared) => {
                    self.replace_pair(gpu, bindings, (None, None))?;
                    self.ao_bloom = AliasState::Untried;
                }
                _ => {}
            }
        }
        if bloom && self.bloom.is_none() {
            let bloom = BloomTarget::new(gpu.clone(), self, bindings, None)?;
            bindings.set_bloom(bloom.image.view);
            self.bloom = Some(bloom);
        }
        if surface && self.ao_position.is_none() {
            let position = self.create_ao_position(gpu)?;
            bindings.set_surface(position.view);
            self.ao_position = Some(position);
        }
        self.surface_cached_for_ao |= ao;
        Ok(())
    }

    fn release_edge_only_surface(&mut self) {
        if !self.surface_cached_for_ao {
            self.ao_position = None;
            self.ao_depth = None;
        }
    }

    fn prepare_depth_msaa(
        &mut self,
        gpu: &Rc<Gpu>,
        ao: bool,
        surface: bool,
        plan: &LightingPlan,
    ) -> Result<()> {
        let msaa = plan.resolves_msaa();
        if ao && msaa {
            match (plan.can_alias_ao_depth_msaa(), self.ao_depth_msaa) {
                (true, AliasState::Untried) => {
                    let images = Image::alias_pair(
                        gpu,
                        [
                            AliasImage {
                                extent: self.extent,
                                format: DEPTH_FORMAT,
                                usage: DEPTH_USAGE,
                                range: subresource(vk::ImageAspectFlags::DEPTH),
                                samples: vk::SampleCountFlags::TYPE_1,
                            },
                            AliasImage {
                                extent: self.extent,
                                format: HDR_FORMAT,
                                usage: vk::ImageUsageFlags::COLOR_ATTACHMENT,
                                range: subresource(vk::ImageAspectFlags::COLOR),
                                samples: vk::SampleCountFlags::TYPE_4,
                            },
                        ],
                    )
                    .context("share Vulkan AO depth and multisampled HDR allocation")?;
                    if let Some([depth, color]) = images {
                        self.ao_depth = Some(depth);
                        self.multisampled_hdr = Some(color);
                        self.ao_depth_msaa = AliasState::Shared;
                    } else {
                        self.ao_depth_msaa = AliasState::Unsupported;
                    }
                }
                (false, AliasState::Shared) => {
                    self.ao_depth = None;
                    self.multisampled_hdr = None;
                    self.ao_depth_msaa = AliasState::Untried;
                }
                _ => {}
            }
        }
        if surface && self.ao_depth.is_none() {
            self.ao_depth = Some(
                Image::new(
                    gpu.clone(),
                    self.extent,
                    DEPTH_FORMAT,
                    DEPTH_USAGE,
                    subresource(vk::ImageAspectFlags::DEPTH),
                )
                .context("create Vulkan surface depth attachment")?,
            );
        }
        if msaa && self.multisampled_hdr.is_none() {
            self.multisampled_hdr = multisample::color_image(
                gpu.clone(),
                self.extent,
                HDR_FORMAT,
                AntiAliasing::Msaa4x,
            )?;
        }
        Ok(())
    }

    fn replace_pair(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &Bindings,
        (position, glow): (Option<Image>, Option<Image>),
    ) -> Result<()> {
        let position = position.map_or_else(|| self.create_ao_position(gpu), Ok)?;
        let bloom = BloomTarget::new(gpu.clone(), self, bindings, glow)?;
        bindings.set_surface(position.view);
        bindings.set_bloom(bloom.image.view);
        self.ao_position = Some(position);
        self.bloom = Some(bloom);
        Ok(())
    }

    fn create_ao_position(&self, gpu: &Rc<Gpu>) -> Result<Image> {
        Image::new(
            gpu.clone(),
            self.extent,
            HDR_FORMAT,
            COLOR_USAGE,
            subresource(vk::ImageAspectFlags::COLOR),
        )
        .context("create Vulkan surface position attachment")
    }
}

impl super::Lighting {
    pub(crate) fn release_edge_only_surface(&mut self) {
        if let Some(target) = &mut self.target {
            target.release_edge_only_surface();
        }
    }
}

#[cfg(test)]
impl super::Lighting {
    pub(crate) fn has_surface_targets(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(|target| target.ao_position.is_some() && target.ao_depth.is_some())
    }

    pub(crate) fn ao_bloom_saved_bytes(&self) -> u64 {
        let Some(target) = self
            .target
            .as_ref()
            .filter(|target| target.ao_bloom == AliasState::Shared)
        else {
            return 0;
        };
        let ao = target.ao_position.as_ref().unwrap();
        let bloom = &target.bloom.as_ref().unwrap().image;
        self.alias_saved_bytes(ao, bloom)
    }

    pub(crate) fn ao_depth_msaa_saved_bytes(&self) -> u64 {
        let Some(target) = self
            .target
            .as_ref()
            .filter(|target| target.ao_depth_msaa == AliasState::Shared)
        else {
            return 0;
        };
        self.alias_saved_bytes(
            target.ao_depth.as_ref().unwrap(),
            target.multisampled_hdr.as_ref().unwrap(),
        )
    }

    fn alias_saved_bytes(&self, first: &Image, second: &Image) -> u64 {
        assert!(first.shares_allocation(second));
        assert_ne!(first.handle, second.handle);
        let sizes = [first, second].map(
            |image| unsafe { self.gpu.device.get_image_memory_requirements(image.handle) }.size,
        );
        sizes[0].min(sizes[1])
    }
}

pub(super) fn synchronize_alias(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    src_stage: vk::PipelineStageFlags2,
) {
    use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};
    // Image barriers do not cover accesses through the other alias.
    let barriers = [vk::MemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(Access::MEMORY_WRITE)
        .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
        .dst_access_mask(Access::MEMORY_READ | Access::MEMORY_WRITE)];
    let dependency = vk::DependencyInfo::default().memory_barriers(&barriers);
    unsafe { device.cmd_pipeline_barrier2(cmd, &dependency) };
}

pub(super) struct BloomTarget {
    pub extent: vk::Extent2D,
    pub image: Image,
    pub filter: Pipeline,
    pub resolve: Pipeline,
}

impl BloomTarget {
    fn new(
        gpu: Rc<Gpu>,
        target: &Target,
        bindings: &Bindings,
        image: Option<Image>,
    ) -> Result<Self> {
        let extent = bloom_size(target.extent);
        let image = image.map_or_else(
            || {
                Image::new(
                    gpu.clone(),
                    extent,
                    HDR_FORMAT,
                    COLOR_USAGE,
                    subresource(vk::ImageAspectFlags::COLOR),
                )
                .context("create Vulkan bloom target")
            },
            Ok,
        )?;
        let layouts = [
            bindings.uniform_layout,
            bindings.resolve_layout,
            bindings.sampled_layout,
        ];
        let filter = fullscreen_pipeline(gpu.clone(), &layouts[..2], HDR_FORMAT, c"fs_bloom")
            .context("create Vulkan bloom filter pipeline")?;
        let resolve = fullscreen_pipeline(gpu, &layouts, target.format.format, c"fs_resolve_bloom")
            .context("create Vulkan bloom resolve pipeline")?;
        Ok(Self {
            extent,
            image,
            filter,
            resolve,
        })
    }
}

fn bloom_size(extent: vk::Extent2D) -> vk::Extent2D {
    let size = bloom_extent(Extent {
        width: extent.width,
        height: extent.height,
    });
    vk::Extent2D {
        width: size.width,
        height: size.height,
    }
}
