mod upload_plan;

use anyhow::{Result, ensure};

pub use upload_plan::{TextureUploadPlan, TextureUploadStage, texture_upload_plan};

use crate::{
    Extent,
    slots::{SlotKey, Slots},
};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TextureAddressMode {
    #[default]
    ClampToEdge,
    Repeat,
    MirrorRepeat,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TextureFilter {
    #[default]
    Nearest,
    Linear,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum TextureMipFilter {
    None,
    #[default]
    Nearest,
    Linear,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TextureSampler {
    pub address_u: TextureAddressMode,
    pub address_v: TextureAddressMode,
    pub mag_filter: TextureFilter,
    pub min_filter: TextureFilter,
    pub mip_filter: TextureMipFilter,
    pub anisotropy: u16,
}

impl Default for TextureSampler {
    fn default() -> Self {
        Self {
            address_u: TextureAddressMode::default(),
            address_v: TextureAddressMode::default(),
            mag_filter: TextureFilter::default(),
            min_filter: TextureFilter::default(),
            mip_filter: TextureMipFilter::default(),
            anisotropy: 1,
        }
    }
}

impl TextureSampler {
    pub fn trilinear() -> Self {
        Self {
            mag_filter: TextureFilter::Linear,
            min_filter: TextureFilter::Linear,
            mip_filter: TextureMipFilter::Linear,
            ..Self::default()
        }
    }

    pub fn with_anisotropy(mut self, requested: u16) -> Self {
        self.anisotropy = if self.mag_filter == TextureFilter::Linear
            && self.min_filter == TextureFilter::Linear
            && self.mip_filter == TextureMipFilter::Linear
        {
            requested.clamp(1, 16)
        } else {
            1
        };
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureFormat {
    Rgba8Srgb,
    Rgba8Unorm,
    Rgba16Float,
    Bc1Srgb,
    Bc4Unorm,
    Bc5Unorm,
    Bc7Srgb,
    Bc7Unorm,
}

impl TextureFormat {
    pub const fn block_extent(self) -> u32 {
        match self {
            Self::Rgba8Srgb | Self::Rgba8Unorm | Self::Rgba16Float => 1,
            Self::Bc1Srgb | Self::Bc4Unorm | Self::Bc5Unorm | Self::Bc7Srgb | Self::Bc7Unorm => 4,
        }
    }

    pub const fn block_size(self) -> u32 {
        match self {
            Self::Rgba8Srgb | Self::Rgba8Unorm => 4,
            Self::Rgba16Float | Self::Bc1Srgb | Self::Bc4Unorm => 8,
            Self::Bc5Unorm | Self::Bc7Srgb | Self::Bc7Unorm => 16,
        }
    }
}

#[derive(Clone, Copy)]
pub struct TextureUpload<'a> {
    pub extent: Extent,
    pub format: TextureFormat,
    pub mips: &'a [Vec<u8>],
}

pub struct OwnedTextureUpload {
    pub extent: Extent,
    pub format: TextureFormat,
    pub mips: Vec<Vec<u8>>,
}

impl OwnedTextureUpload {
    pub fn as_upload(&self) -> TextureUpload<'_> {
        TextureUpload {
            extent: self.extent,
            format: self.format,
            mips: &self.mips,
        }
    }
}

impl TextureUpload<'_> {
    pub fn mip_extent(&self, level: usize) -> Extent {
        let level = level.min(31) as u32;
        Extent {
            width: (self.extent.width >> level).max(1),
            height: (self.extent.height >> level).max(1),
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.extent.has_area(),
            "texture dimensions must be positive"
        );
        let max_levels = u32::BITS - self.extent.width.max(self.extent.height).leading_zeros();
        ensure!(
            !self.mips.is_empty() && self.mips.len() <= max_levels as usize,
            "invalid texture mip count"
        );
        let block = self.format.block_extent();
        ensure!(
            self.extent.width.is_multiple_of(block) && self.extent.height.is_multiple_of(block),
            "compressed texture base dimensions must be block-aligned"
        );
        for (index, mip) in self.mips.iter().enumerate() {
            let size = self.mip_extent(index);
            let width = u64::from(size.width.div_ceil(block));
            let height = u64::from(size.height.div_ceil(block));
            let expected = width
                .checked_mul(height)
                .and_then(|area| area.checked_mul(u64::from(self.format.block_size())));
            ensure!(
                expected == Some(mip.len() as u64),
                "invalid byte size for texture mip {index}"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TextureHandle(SlotKey);

pub struct TextureSlots<T>(Slots<T>);

impl<T> Default for TextureSlots<T> {
    fn default() -> Self {
        Self(Slots::default())
    }
}

impl<T> TextureSlots<T> {
    pub fn insert(&mut self, value: T) -> TextureHandle {
        TextureHandle(self.0.insert(value))
    }

    pub fn get(&self, handle: TextureHandle) -> Option<&T> {
        self.0.get(handle.0)
    }

    pub fn remove(&mut self, handle: TextureHandle) -> Option<T> {
        self.0.remove(handle.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_slots_reject_stale_and_foreign_handles() {
        let mut a = TextureSlots::default();
        let mut b = TextureSlots::default();
        let old = a.insert(10);
        let foreign = b.insert(20);
        assert_eq!(a.remove(old), Some(10));
        let current = a.insert(30);
        assert_eq!(a.get(old), None);
        assert_eq!(a.remove(foreign), None);
        assert_eq!(a.get(current), Some(&30));
    }

    #[test]
    fn block_mips_include_tail_levels_and_reject_wrong_pitch() {
        let mips = [vec![0; 64], vec![0; 16], vec![0; 16], vec![0; 16]];
        let upload = TextureUpload {
            extent: Extent {
                width: 8,
                height: 8,
            },
            format: TextureFormat::Bc7Srgb,
            mips: &mips,
        };
        assert!(upload.validate().is_ok());
        assert_eq!(
            upload.mip_extent(3),
            Extent {
                width: 1,
                height: 1
            }
        );
        let mips = [vec![0; 32]];
        assert!(
            TextureUpload {
                mips: &mips,
                ..upload
            }
            .validate()
            .is_err()
        );
    }
}
