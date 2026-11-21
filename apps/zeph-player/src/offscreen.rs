use anyhow::Result;
use zeph_rhi::{AntiAliasing, Extent, Frame, Options, TextureFormat, TextureHandle, TextureUpload};
use zeph_rhi_wgpu::WgpuOffscreen;

use crate::args::Backend;

pub(super) enum Offscreen {
    Wgpu(Box<WgpuOffscreen>),
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    Vulkan(Box<zeph_rhi_vulkan::VulkanOffscreen>),
}

impl Offscreen {
    pub fn new(backend: Backend, extent: Extent, options: Options) -> Result<Self> {
        let target = match backend {
            Backend::Wgpu => {
                Self::Wgpu(Box::new(WgpuOffscreen::new_with_options(extent, options)?))
            }
            Backend::Vulkan => {
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                {
                    Self::Vulkan(Box::new(
                        zeph_rhi_vulkan::VulkanOffscreen::new_with_options(extent, options)?,
                    ))
                }
                #[cfg(not(any(target_os = "windows", target_os = "linux")))]
                anyhow::bail!(
                    "native Vulkan offscreen rendering is unavailable on this platform. Try --backend wgpu."
                );
            }
        };
        report_anti_aliasing(options.anti_aliasing, target.anti_aliasing());
        Ok(target)
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        match self {
            Self::Wgpu(target) => target.anti_aliasing(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.anti_aliasing(),
        }
    }

    pub fn adapter_name(&self) -> &str {
        match self {
            Self::Wgpu(target) => target.adapter_name(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.adapter_name(),
        }
    }

    pub fn driver_info(&self) -> Option<&str> {
        match self {
            Self::Wgpu(target) => target.driver_info(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.driver_info(),
        }
    }

    pub fn supports_texture_format(&self, format: TextureFormat) -> bool {
        match self {
            Self::Wgpu(target) => target.supports_texture_format(format),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.supports_texture_format(format),
        }
    }

    pub fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle> {
        match self {
            Self::Wgpu(target) => target.upload_texture(upload),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.upload_texture(upload),
        }
    }

    pub fn draw_rgba8(&mut self, frame: Frame<'_>) -> Result<Vec<u8>> {
        match self {
            Self::Wgpu(target) => target.draw_rgba8(frame),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.draw_rgba8(frame),
        }
    }

    pub fn timed_frame(&mut self, frame: Frame<'_>) -> Result<f64> {
        match self {
            Self::Wgpu(target) => target.timed_frame(frame),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.timed_frame(frame),
        }
    }

    pub fn last_lighting_timings(&self) -> Option<[f64; 3]> {
        match self {
            Self::Wgpu(target) => target.last_lighting_timings(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.last_lighting_timings(),
        }
    }
}

pub(super) fn report_anti_aliasing(requested: AntiAliasing, effective: AntiAliasing) {
    if effective != requested {
        eprintln!(
            "Anti-aliasing set to {} because {} is unavailable for this render target",
            effective.as_str(),
            requested.as_str(),
        );
    }
}
