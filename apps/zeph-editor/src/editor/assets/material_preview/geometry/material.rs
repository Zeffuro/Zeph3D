use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use eframe::egui::{
    Color32,
    ecolor::{gamma_u8_from_linear_f32, linear_f32_from_gamma_u8},
};
use zeph_asset::{
    AssetId, ImportedAlphaMode, ImportedMagFilter, ImportedMaterial, ImportedWrap, MeshMaterials,
    MeshVertex, Texture,
};

use super::JobProgress;

const MAX_MAP_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_MAPS: usize = 24;
const MAP_SIDE: u32 = 768;

pub(super) fn maps(
    materials: Option<&MeshMaterials>,
    progress: &JobProgress,
    external: impl Fn(&AssetId) -> Option<Texture>,
) -> Result<BTreeMap<AssetId, Map>> {
    let mut maps = BTreeMap::new();
    let mut remaining = MAX_MAP_PIXELS;
    let Some(materials) = materials else {
        return Ok(maps);
    };
    let ids: BTreeSet<_> = materials
        .materials
        .iter()
        .filter_map(|material| material.base_color_texture.as_ref())
        .collect();
    for id in ids.into_iter().take(MAX_MAPS) {
        progress.check()?;
        let Some(texture) = materials.textures.get(id).cloned().or_else(|| external(id)) else {
            continue;
        };
        if !texture.srgb() {
            continue;
        }
        let [width, height] = texture.dimensions();
        let pixels = u64::from(width) * u64::from(height);
        let Some(next) = remaining.checked_sub(pixels) else {
            continue;
        };
        remaining = next;
        if let Ok(map) = Map::read(&texture) {
            maps.insert(id.clone(), map);
        }
    }
    progress.check()?;
    Ok(maps)
}

pub(super) struct Map {
    data: Vec<u8>,
    size: [u32; 2],
}

impl Map {
    fn read(texture: &Texture) -> Result<Self> {
        let size = texture.dimensions();
        let pixels = texture.transcode(false)?;
        let first = (0..pixels.mips.len())
            .find(|level| size.into_iter().max().unwrap() >> level <= MAP_SIDE)
            .unwrap_or(pixels.mips.len().saturating_sub(1));
        let data = pixels
            .mips
            .into_iter()
            .nth(first)
            .context("Texture has no mip data")?;
        Ok(Self {
            data,
            size: size.map(|axis| (axis >> first).max(1)),
        })
    }

    fn sample(&self, uv: [f64; 2], wraps: [ImportedWrap; 2], linear: bool) -> [f32; 4] {
        let xy = std::array::from_fn::<_, 2, _>(|axis| {
            let size = f64::from(self.size[axis]);
            let normalized = match wraps[axis] {
                ImportedWrap::ClampToEdge => uv[axis].clamp(0.0, 1.0),
                ImportedWrap::Repeat => uv[axis].rem_euclid(1.0),
                ImportedWrap::MirrorRepeat => 1.0 - (uv[axis].rem_euclid(2.0) - 1.0).abs(),
            };
            normalized * size
        });
        if !linear {
            return self.texel(xy.map(|axis| axis.floor() as i32), wraps);
        }
        let samples = xy.map(|axis| axis - 0.5);
        let [x, y] = samples.map(|axis| axis.floor() as i32);
        let [u, v] = samples.map(|axis| (axis - axis.floor()) as f32);
        let [tl, tr, bl, br] =
            [[x, y], [x + 1, y], [x, y + 1], [x + 1, y + 1]].map(|pixel| self.texel(pixel, wraps));
        std::array::from_fn(|channel| {
            (tl[channel] * (1.0 - u) + tr[channel] * u) * (1.0 - v)
                + (bl[channel] * (1.0 - u) + br[channel] * u) * v
        })
    }

    fn texel(&self, xy: [i32; 2], wraps: [ImportedWrap; 2]) -> [f32; 4] {
        let [x, y] = std::array::from_fn(|axis| {
            let limit = self.size[axis] as i32;
            (match wraps[axis] {
                ImportedWrap::Repeat => xy[axis].rem_euclid(limit),
                _ => xy[axis].clamp(0, limit - 1),
            }) as usize
        });
        let offset = (y * self.size[0] as usize + x) * 4;
        std::array::from_fn(|channel| {
            let value = self.data[offset + channel];
            if channel < 3 {
                linear_f32_from_gamma_u8(value)
            } else {
                f32::from(value) / 255.0
            }
        })
    }
}

pub(super) struct Surface<'a> {
    pub corners: [MeshVertex; 3],
    pub material: Option<&'a ImportedMaterial>,
    pub map: Option<&'a Map>,
}

impl Surface<'_> {
    pub(super) fn color(&self, weights: [f64; 3], shade: u8) -> Option<[u8; 4]> {
        if self.material.is_none() && self.corners.iter().all(|corner| corner.color == [1.0; 4]) {
            return Some([shade, shade, shade, 255]);
        }
        let tint = self
            .material
            .map_or([1.0; 4], |material| material.base_color);
        let mut color = std::array::from_fn::<_, 4, _>(|channel| {
            self.corners
                .iter()
                .zip(weights)
                .map(|(vertex, weight)| vertex.color[channel] * weight as f32)
                .sum::<f32>()
                * tint[channel]
        });
        if let Some(map) = self.map {
            let uv = std::array::from_fn(|axis| {
                self.corners
                    .iter()
                    .zip(weights)
                    .map(|(corner, weight)| f64::from(corner.uv[axis]) * weight)
                    .sum::<f64>()
            });
            let sampler = self.material.and_then(|material| material.samplers[0]);
            let wraps = sampler.map_or([ImportedWrap::Repeat; 2], |sampler| {
                [sampler.wrap_u, sampler.wrap_v]
            });
            let linear =
                sampler.is_none_or(|sampler| sampler.mag_filter == ImportedMagFilter::Linear);
            for (color, sampled) in color.iter_mut().zip(map.sample(uv, wraps, linear)) {
                *color *= sampled;
            }
        }
        let alpha = self
            .material
            .map_or(255, |material| match material.alpha_mode {
                ImportedAlphaMode::Blend => (color[3] * 255.0).round() as u8,
                ImportedAlphaMode::Mask if color[3] < material.alpha_cutoff => 0,
                _ => 255,
            });
        if alpha == 0 {
            return None;
        }
        let [r, g, b, _] = color.map(|channel| {
            ((u16::from(gamma_u8_from_linear_f32(channel)) * u16::from(shade) + 127) / 255) as u8
        });
        Some(Color32::from_rgba_unmultiplied(r, g, b, alpha).to_array())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_preview_samples_srgb_with_the_declared_texture_address_mode() {
        let map = Map {
            data: vec![255, 0, 0, 255, 0, 255, 0, 255],
            size: [2, 1],
        };
        assert_eq!(
            map.sample([1.25, 0.0], [ImportedWrap::Repeat; 2], false),
            [1.0, 0.0, 0.0, 1.0]
        );
        assert_eq!(
            map.sample([1.25, 0.0], [ImportedWrap::ClampToEdge; 2], false),
            [0.0, 1.0, 0.0, 1.0]
        );
        assert_eq!(
            map.sample([0.5, 0.0], [ImportedWrap::Repeat; 2], true),
            [0.5, 0.5, 0.0, 1.0]
        );
        assert_eq!(
            map.sample([1.25, 0.0], [ImportedWrap::MirrorRepeat; 2], false),
            [0.0, 1.0, 0.0, 1.0]
        );
    }
}
