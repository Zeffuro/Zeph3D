use std::collections::{BTreeMap, btree_map::Entry};

use anyhow::{Context, Result, ensure};

use crate::{
    TextureAddressMode, TextureFilter, TextureSampler, radiance_geometry::RadianceTriangle,
};

use super::geometry::authored_ids;

pub const MAX_TRANSPORT_TEXTURES: usize = 256;
pub const MAX_TRANSPORT_TEXELS: usize = 8 * 1024 * 1024;
pub const MAX_TRANSPORT_TEXTURE_DIMENSION: u32 = 4_096;
const MAX_UV: f32 = 16_777_216.0;
const SIDECAR_WORDS: u32 = 20;
const IMAGE_WORDS: u32 = 4;
const FLAT_SIDECAR: [u32; SIDECAR_WORDS as usize] = {
    let mut words = [0; SIDECAR_WORDS as usize];
    words[14] = 1.0_f32.to_bits();
    words[15] = 1.0_f32.to_bits();
    words[16] = 1.0_f32.to_bits();
    words[17] = (-1.0_f32).to_bits();
    words
};

#[derive(Clone, Copy, Debug)]
pub struct MaterialTriangle {
    pub triangle: RadianceTriangle,
    pub emissive_uvs: [[f32; 2]; 3],
    pub alpha_cutoff: f32,
    pub mask: Option<TextureSample>,
    pub emissive: Option<TextureSample>,
}

#[derive(Clone, Copy, Debug)]
pub struct TextureSample {
    /// Index in the transport texture slice.
    pub texture: usize,
    pub sampler: TextureSampler,
}

#[derive(Clone, Copy, Debug)]
pub struct TransportTexture<'a> {
    pub width: u32,
    pub height: u32,
    pub srgb: bool,
    /// Tightly packed base-level RGBA8 texels.
    pub rgba8: &'a [u8],
}

struct Image<'a> {
    texture: TransportTexture<'a>,
    offset: u32,
}

pub(super) struct Packet<'a> {
    flat_count: usize,
    materials: &'a [MaterialTriangle],
    images: BTreeMap<usize, Image<'a>>,
    word_count: u32,
}

impl MaterialTriangle {
    fn mask(&self) -> Option<TextureSample> {
        self.triangle
            .alpha
            .is_masked()
            .then_some(self.mask)
            .flatten()
    }
}

impl<'a> Packet<'a> {
    pub(super) fn new(
        geometry: &mut [u32],
        flat_count: usize,
        materials: &'a [MaterialTriangle],
        textures: &[TransportTexture<'a>],
    ) -> Result<Option<Self>> {
        let material_records = || {
            authored_ids(geometry).filter_map(|id| {
                id.checked_sub(flat_count)
                    .map(|index| (id, &materials[index]))
            })
        };
        if !material_records()
            .any(|(_, material)| material.triangle.alpha.is_masked() || material.emissive.is_some())
        {
            return Ok(None);
        }

        let mut images = BTreeMap::new();
        let mut texels = 0;
        for (id, material) in material_records() {
            ensure!(
                !material.triangle.alpha.is_masked()
                    || (material.alpha_cutoff.is_finite() && material.alpha_cutoff >= 0.0),
                "radiance triangle {id} has an invalid alpha cutoff"
            );
            ensure!(
                material.triangle.vertices.iter().all(|vertex| {
                    (0.0..=1.0).contains(&vertex.color[3])
                        && vertex.uv.into_iter().all(|value| value.abs() <= MAX_UV)
                }) && material
                    .emissive_uvs
                    .iter()
                    .flatten()
                    .all(|value| value.abs() <= MAX_UV),
                "radiance triangle {id} has invalid texture coordinates or vertex alpha"
            );

            for sample in [material.mask(), material.emissive].into_iter().flatten() {
                let Entry::Vacant(entry) = images.entry(sample.texture) else {
                    continue;
                };
                let texture = *textures.get(sample.texture).with_context(|| {
                    format!("radiance triangle {id} references a missing texture")
                })?;
                ensure!(
                    [texture.width, texture.height]
                        .into_iter()
                        .all(|axis| (1..=MAX_TRANSPORT_TEXTURE_DIMENSION).contains(&axis)),
                    "radiance texture dimensions exceed the transport range"
                );
                let count = (texture.width * texture.height) as usize;
                texels += count;
                ensure!(
                    texels <= MAX_TRANSPORT_TEXELS,
                    "3D radiance texel budget exceeded"
                );
                ensure!(
                    texture.rgba8.len() == count * 4,
                    "invalid radiance RGBA8 texture length"
                );
                entry.insert(Image { texture, offset: 0 });
            }
        }

        geometry[6] = geometry[5];
        let mut end = geometry[6] + geometry[1] * SIDECAR_WORDS;
        for image in images.values_mut() {
            image.offset = end;
            end += IMAGE_WORDS + (image.texture.rgba8.len() / 4) as u32;
        }
        Ok(Some(Self {
            flat_count,
            materials,
            images,
            word_count: end - geometry[6],
        }))
    }

    pub(super) fn word_count(&self) -> u32 {
        self.word_count
    }

    pub(super) fn append(&self, scene: &mut Vec<u32>, geometry: &[u32]) {
        for id in authored_ids(geometry) {
            let Some(index) = id.checked_sub(self.flat_count) else {
                scene.extend(FLAT_SIDECAR);
                continue;
            };
            let material = &self.materials[index];
            let mask = material.mask();
            let cutoff = if material.triangle.alpha.is_masked() {
                material.alpha_cutoff
            } else {
                -1.0
            };
            scene.extend(
                [mask, material.emissive]
                    .map(|sample| sample.map_or(0, |sample| self.images[&sample.texture].offset)),
            );
            scene.extend(
                material
                    .triangle
                    .vertices
                    .iter()
                    .flat_map(|vertex| vertex.uv.map(f32::to_bits)),
            );
            scene.extend(
                material
                    .emissive_uvs
                    .iter()
                    .flatten()
                    .map(|value| value.to_bits()),
            );
            scene.extend(
                material
                    .triangle
                    .vertices
                    .iter()
                    .map(|vertex| vertex.color[3].to_bits()),
            );
            scene.extend([
                cutoff.to_bits(),
                sampler_flags(mask),
                sampler_flags(material.emissive),
            ]);
        }

        for image in self.images.values() {
            let texture = &image.texture;
            scene.extend([
                texture.width,
                texture.height,
                u32::from(texture.srgb),
                image.offset + IMAGE_WORDS,
            ]);
            scene.extend(
                texture
                    .rgba8
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(u32::from_le_bytes),
            );
        }
    }
}

fn sampler_flags(sample: Option<TextureSample>) -> u32 {
    let Some(TextureSample { sampler, .. }) = sample else {
        return 0;
    };
    let address = |mode| match mode {
        TextureAddressMode::ClampToEdge => 0,
        TextureAddressMode::Repeat => 1,
        TextureAddressMode::MirrorRepeat => 2,
    };
    address(sampler.address_u)
        | (address(sampler.address_v) << 2)
        | (u32::from(sampler.mag_filter == TextureFilter::Linear) << 4)
}
