use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, Texture};
use zeph_rhi::{Extent, MAX_DECAL_MIP_RECTS, TextureFormat, TextureUpload};

const ATLAS_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_SIDE: u32 = zeph_asset::MAX_TEXTURE_DIMENSION;

pub(in crate::presenter) struct AtlasPlan {
    pub sources: Vec<(AssetId, Texture)>,
    pub maps: Vec<[u32; 4]>,
    pub rects: Vec<[u32; 4]>,
    first_levels: Vec<u32>,
    extents: [Extent; 2],
    pub mip_limit: u32,
}

impl AtlasPlan {
    pub fn new(sources: Vec<(AssetId, Texture)>) -> Result<Self> {
        let largest = sources
            .iter()
            .map(|(_, texture)| {
                texture
                    .dimensions()
                    .into_iter()
                    .max()
                    .expect("texture dimensions")
            })
            .max()
            .unwrap_or(1);
        let mut mip_limit = largest.next_power_of_two();
        loop {
            if let Some((maps, rects, first_levels, extents)) = plan(&sources, mip_limit) {
                return Ok(Self {
                    sources,
                    maps,
                    rects,
                    first_levels,
                    extents,
                    mip_limit,
                });
            }
            ensure!(
                mip_limit > 1,
                "projected material textures exceed the atlas budget and lack smaller mip levels"
            );
            mip_limit /= 2;
        }
    }

    pub fn assemble(&self) -> Result<AtlasPixels> {
        let mut buffers = self
            .extents
            .map(|extent| vec![0; (area(extent) * 4) as usize]);
        for (index, (id, texture)) in self.sources.iter().enumerate() {
            let group = usize::from(!texture.srgb());
            let [first, count, _, _] = self.maps[index];
            let decoded = texture
                .transcode_from(self.first_levels[index], false)
                .with_context(|| format!("decode projected material map {id}"))?;
            ensure!(
                decoded.mips.len() == count as usize,
                "material atlas mip layout changed"
            );
            let stride = self.extents[group].width as usize * 4;
            for (mip, rect) in decoded
                .mips
                .iter()
                .zip(&self.rects[first as usize..(first + count) as usize])
            {
                let [x, y, width, height] = rect.map(|value| value as usize);
                let row_bytes = width * 4;
                ensure!(
                    mip.len() == row_bytes * height,
                    "invalid projected material mip length"
                );
                for (row, src) in mip.chunks_exact(row_bytes).enumerate() {
                    let start = (y + row) * stride + x * 4;
                    buffers[group][start..start + row_bytes].copy_from_slice(src);
                }
            }
        }
        Ok(AtlasPixels {
            extents: self.extents,
            mips: buffers.map(|image| [image]),
        })
    }
}

pub(in crate::presenter) struct AtlasPixels {
    extents: [Extent; 2],
    mips: [[Vec<u8>; 1]; 2],
}

impl AtlasPixels {
    pub fn uploads(&self) -> [TextureUpload<'_>; 2] {
        [TextureFormat::Rgba8Srgb, TextureFormat::Rgba8Unorm].map(|format| {
            let group = usize::from(format == TextureFormat::Rgba8Unorm);
            TextureUpload {
                extent: self.extents[group],
                format,
                mips: &self.mips[group],
            }
        })
    }
}

type PlanLayout = (Vec<[u32; 4]>, Vec<[u32; 4]>, Vec<u32>, [Extent; 2]);

fn plan(sources: &[(AssetId, Texture)], limit: u32) -> Option<PlanLayout> {
    let mut mips = [Vec::new(), Vec::new()];
    let mut maps = Vec::with_capacity(sources.len());
    let mut first_levels = Vec::with_capacity(sources.len());
    let mut total = 0u32;
    for (_, texture) in sources {
        let [width, height] = texture.dimensions();
        let last = texture.mip_count() - 1;
        let first = (0..=last)
            .find(|&mip| (width.max(height) >> mip).max(1) <= limit)
            .unwrap_or(last);
        let count = texture.mip_count() - first;
        maps.push([
            total,
            count,
            (width >> first).max(1),
            (height >> first).max(1),
        ]);
        first_levels.push(first);
        for mip in first..=last {
            mips[usize::from(!texture.srgb())].push((
                total as usize,
                (width >> mip).max(1),
                (height >> mip).max(1),
            ));
            total += 1;
        }
    }
    if total as usize > MAX_DECAL_MIP_RECTS {
        return None;
    }
    let mut rects = vec![[0; 4]; total as usize];
    let mut extents = [Extent {
        width: 1,
        height: 1,
    }; 2];
    for (group, entries) in mips.iter_mut().enumerate() {
        if !entries.is_empty() {
            entries.sort_unstable_by_key(|&(index, width, height)| {
                (std::cmp::Reverse(height), std::cmp::Reverse(width), index)
            });
            let (extent, positions) = best_shelf(entries)?;
            extents[group] = extent;
            for (&(index, width, height), [x, y]) in entries.iter().zip(positions) {
                rects[index] = [x, y, width, height];
            }
        }
    }
    (extents.into_iter().map(area).sum::<u64>() * 4 <= ATLAS_LIMIT).then_some((
        maps,
        rects,
        first_levels,
        extents,
    ))
}

fn best_shelf(mips: &[(usize, u32, u32)]) -> Option<(Extent, Vec<[u32; 2]>)> {
    let widest = mips
        .iter()
        .map(|&(_, width, _)| width)
        .max()?
        .next_power_of_two();
    (widest.ilog2()..=MAX_SIDE.ilog2())
        .filter_map(|exponent| shelf(mips, 1 << exponent))
        .min_by_key(|(extent, _)| (area(*extent), extent.width.max(extent.height), extent.width))
}

fn shelf(mips: &[(usize, u32, u32)], width: u32) -> Option<(Extent, Vec<[u32; 2]>)> {
    let mut positions = Vec::with_capacity(mips.len());
    let (mut x, mut y, mut row_height) = (0, 0, 0);
    for &(_, mip_width, mip_height) in mips {
        if x + mip_width > width {
            y += row_height;
            x = 0;
            row_height = 0;
        }
        row_height = row_height.max(mip_height);
        if y + row_height > MAX_SIDE {
            return None;
        }
        positions.push([x, y]);
        x += mip_width;
    }
    Some((
        Extent {
            width,
            height: (y + row_height).next_power_of_two(),
        },
        positions,
    ))
}

fn area(extent: Extent) -> u64 {
    u64::from(extent.width) * u64::from(extent.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_asset::Asset;

    #[test]
    fn material_decal_atlas_uploads_color_and_data_separately() -> Result<()> {
        let assets = [
            Asset::decode(include_bytes!(
                "../../../../../projects/showcase/assets/texture/landing-stencil.zasset"
            ))?,
            Asset::decode(include_bytes!(
                "../../../../../projects/showcase/assets/texture/swatch-normal.zasset"
            ))?,
        ];
        let sources = assets
            .iter()
            .map(|asset| Ok((asset.id.clone(), Texture::decode(asset)?)))
            .collect::<Result<Vec<_>>>()?;
        let plan = AtlasPlan::new(sources)?;
        let pixels = plan.assemble()?;
        let uploads = pixels.uploads();
        assert_eq!(
            uploads.map(|upload| upload.format),
            [TextureFormat::Rgba8Srgb, TextureFormat::Rgba8Unorm]
        );
        for (index, (_, texture)) in plan.sources.iter().enumerate() {
            let texels = texture.transcode(false)?;
            let [first, count, _, _] = plan.maps[index];
            assert_eq!(count as usize, texels.mips.len());
            for (mip, rect) in texels
                .mips
                .iter()
                .zip(&plan.rects[first as usize..(first + count) as usize])
            {
                let [x, y, w, h] = rect.map(|value| value as usize);
                let stride = uploads[index].extent.width as usize * 4;
                let atlas = &uploads[index].mips[0];
                for row in 0..h {
                    let start = (y + row) * stride + x * 4;
                    assert_eq!(
                        &atlas[start..start + w * 4],
                        &mip[row * w * 4..(row + 1) * w * 4]
                    );
                }
            }
        }
        assert!(best_shelf(&[(0, 4096, 4096), (1, 2048, 2048)]).is_none());
        Ok(())
    }
}
