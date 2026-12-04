use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    AssetId, Dependency, DependencyKind, MAX_FILE_BYTES, MeshMaterial, Reader, Texture,
    container::{read_id, write_id},
};

const MAX_MATERIALS: usize = 128;
const MAX_TEXTURES: usize = MAX_MATERIALS * 5;
const MAX_METADATA: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedAlphaMode {
    Opaque,
    Mask,
    Blend,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedWrap {
    ClampToEdge,
    Repeat,
    MirrorRepeat,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedMagFilter {
    Nearest,
    Linear,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedMinFilter {
    Nearest,
    Linear,
    NearestMipmapNearest,
    LinearMipmapNearest,
    NearestMipmapLinear,
    LinearMipmapLinear,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedSampler {
    pub wrap_u: ImportedWrap,
    pub wrap_v: ImportedWrap,
    pub mag_filter: ImportedMagFilter,
    pub min_filter: ImportedMinFilter,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedMaterial {
    pub name: Option<String>,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub base_color_texture: Option<AssetId>,
    pub metallic_roughness_texture: Option<AssetId>,
    pub normal_texture: Option<AssetId>,
    pub normal_scale: f32,
    pub occlusion_texture: Option<AssetId>,
    pub occlusion_strength: f32,
    pub emissive: [f32; 3],
    pub emissive_texture: Option<AssetId>,
    pub alpha_mode: ImportedAlphaMode,
    pub alpha_cutoff: f32,
    #[serde(default, skip_serializing_if = "samplers_empty")]
    pub samplers: [Option<ImportedSampler>; 5],
}

fn samplers_empty(samplers: &[Option<ImportedSampler>; 5]) -> bool {
    samplers.iter().all(Option::is_none)
}

impl ImportedMaterial {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.name.as_ref().is_none_or(|name| name.len() <= 256),
            "imported material name exceeds 256 bytes"
        );
        ensure!(
            self.base_color
                .iter()
                .all(|value| (0.0..=1.0).contains(value)),
            "imported material color outside 0..=1"
        );
        ensure!(
            self.emissive
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "imported emissive factor must be finite and nonnegative"
        );
        ensure!(
            self.normal_scale.is_finite(),
            "imported normal scale must be finite"
        );
        ensure!(
            (0.0..=1.0).contains(&self.occlusion_strength),
            "imported occlusion strength outside 0..=1"
        );
        ensure!(
            self.alpha_cutoff.is_finite() && self.alpha_cutoff >= 0.0,
            "imported alpha cutoff must be finite and nonnegative"
        );
        ensure!(
            self.texture_roles()
                .into_iter()
                .zip(self.samplers)
                .all(|((_, texture, _), sampler)| sampler.is_none() || texture.is_some()),
            "imported mesh sampler needs a texture"
        );
        MeshMaterial {
            metallic: self.metallic,
            roughness: self.roughness,
        }
        .validate()
    }

    pub fn texture_roles(&self) -> [(&'static str, Option<&AssetId>, bool); 5] {
        [
            ("base color", self.base_color_texture.as_ref(), true),
            (
                "metallic/roughness",
                self.metallic_roughness_texture.as_ref(),
                false,
            ),
            ("normal", self.normal_texture.as_ref(), false),
            ("occlusion", self.occlusion_texture.as_ref(), false),
            ("emissive", self.emissive_texture.as_ref(), true),
        ]
    }
}

#[derive(Debug, PartialEq)]
pub struct MeshMaterials {
    pub primitive_materials: Vec<Option<u16>>,
    pub materials: Vec<ImportedMaterial>,
    pub textures: BTreeMap<AssetId, Texture>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MaterialTable<P, M> {
    primitive_materials: P,
    materials: M,
}

pub fn embedded_texture_id(ktx2: &[u8]) -> AssetId {
    AssetId::parse(format!("texture/gltf/{}", blake3::hash(ktx2).to_hex()))
        .expect("generated texture IDs are valid")
}

impl MeshMaterials {
    pub(super) fn has_samplers(&self) -> bool {
        self.materials
            .iter()
            .any(|material| !samplers_empty(&material.samplers))
    }

    pub(crate) fn validate(&self, primitives: usize, geometry_bytes: usize) -> Result<()> {
        self.validate_dependencies(primitives, geometry_bytes, &[])?;
        Ok(())
    }

    pub(super) fn validate_dependencies(
        &self,
        primitives: usize,
        geometry_bytes: usize,
        dependencies: &[Dependency],
    ) -> Result<Vec<Dependency>> {
        ensure!(
            self.primitive_materials.len() == primitives
                && (1..=MAX_MATERIALS).contains(&self.materials.len()),
            "invalid imported mesh material table"
        );
        ensure!(
            self.textures.len() <= MAX_TEXTURES,
            "too many embedded mesh textures"
        );
        let slots: HashSet<_> = self.primitive_materials.iter().flatten().copied().collect();
        ensure!(
            slots.len() == self.materials.len()
                && slots
                    .iter()
                    .all(|index| usize::from(*index) < self.materials.len()),
            "imported mesh material slots must refer to the material table and use every entry"
        );
        let declared: BTreeMap<_, _> = dependencies
            .iter()
            .filter(|dependency| dependency.kind == DependencyKind::Asset)
            .map(|dependency| (&dependency.id, dependency))
            .collect();
        let mut used = HashSet::new();
        let mut shared = BTreeMap::new();
        for material in &self.materials {
            material.validate()?;
            for (role, id, srgb) in material.texture_roles() {
                if let Some(id) = id {
                    if let Some(texture) = self.textures.get(id) {
                        ensure!(
                            texture.srgb() == srgb,
                            "imported {role} texture {id} has the wrong transfer function"
                        );
                        used.insert(id);
                    } else {
                        let dependency = declared
                            .get(id)
                            .filter(|_| is_shared_gltf_texture_id(id))
                            .with_context(|| format!("imported {role} texture {id} is missing"))?;
                        shared.insert(id, (*dependency).clone());
                    }
                }
            }
        }
        ensure!(
            used.len() == self.textures.len(),
            "unreferenced embedded mesh texture"
        );
        let table = self.metadata()?;
        ensure!(
            table.len() <= MAX_METADATA,
            "imported mesh material metadata exceeds the size limit"
        );
        let mut bytes = geometry_bytes + 6 + table.len();
        ensure!(
            bytes <= MAX_FILE_BYTES,
            "imported mesh material table exceeds the cooked asset size limit"
        );
        for (id, texture) in &self.textures {
            bytes += 6 + id.as_str().len() + texture.ktx2().len();
            ensure!(
                bytes <= MAX_FILE_BYTES,
                "embedded mesh textures exceed the cooked asset size limit"
            );
            ensure!(
                *id == embedded_texture_id(texture.ktx2()),
                "embedded texture {id} has the wrong content ID"
            );
        }
        Ok(shared.into_values().collect())
    }

    fn metadata(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&MaterialTable {
            primitive_materials: &self.primitive_materials,
            materials: &self.materials,
        })?)
    }

    pub(super) fn encoded_bytes(&self) -> Result<usize> {
        Ok(6 + self.metadata()?.len()
            + self
                .textures
                .iter()
                .map(|(id, texture)| 6 + id.as_str().len() + texture.ktx2().len())
                .sum::<usize>())
    }

    pub(crate) fn write(&self, bytes: &mut Vec<u8>) {
        let table = self
            .metadata()
            .expect("imported material table was validated");
        bytes.extend((table.len() as u32).to_le_bytes());
        bytes.extend(table);
        bytes.extend((self.textures.len() as u16).to_le_bytes());
        for (id, texture) in &self.textures {
            write_id(bytes, id);
            bytes.extend((texture.ktx2().len() as u32).to_le_bytes());
            bytes.extend(texture.ktx2());
        }
    }

    pub(crate) fn read(data: &mut Reader<'_>) -> Result<Self> {
        let length = data.u32()? as usize;
        ensure!(
            length <= MAX_METADATA,
            "imported mesh material metadata exceeds the size limit"
        );
        let table: MaterialTable<Vec<Option<u16>>, Vec<ImportedMaterial>> =
            serde_json::from_slice(data.take(length)?)
                .context("read imported mesh material table")?;
        let count = usize::from(data.u16()?);
        ensure!(count <= MAX_TEXTURES, "too many embedded mesh textures");
        let mut textures = BTreeMap::new();
        for _ in 0..count {
            let id = read_id(data)?;
            let length = data.u32()? as usize;
            let texture = Texture::from_ktx2(data.take(length)?.to_vec())
                .with_context(|| format!("read embedded texture {id}"))?;
            ensure!(
                textures.insert(id, texture).is_none(),
                "duplicate embedded texture ID"
            );
        }
        Ok(Self {
            primitive_materials: table.primitive_materials,
            materials: table.materials,
            textures,
        })
    }
}

pub fn is_shared_gltf_texture_id(id: &AssetId) -> bool {
    id.as_str()
        .strip_prefix("texture/gltf/")
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}
