use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{
    AssetId, CompactTextureFormat, CookedAssetDir, EnvironmentMap, ImportedAlphaMode,
    ImportedMagFilter, ImportedMaterial, ImportedMinFilter, ImportedSampler, ImportedWrap, Mesh,
    MeshMaterial, MeshMaterials, Texture,
};
use zeph_rhi::{
    AlphaMode, DrawTexture, Extent, OwnedTextureUpload, TextureAddressMode, TextureFilter,
    TextureFormat, TextureHandle, TextureMipFilter, TextureSampler, TextureUpload,
};

use crate::{EntityVisual, Geometry, PrefabLibrary, Project, entity_scene::validate_entity_id};

mod compact;
mod shared_mesh_textures;
mod texture_batch;
#[cfg(test)]
mod texture_tests;
pub(super) use shared_mesh_textures::PendingMeshTextures;
pub use texture_batch::PreparedTextureBatch;

pub type MaterialLibrary = BTreeMap<String, AuthoredMaterial>;
pub const MATERIAL_ANISOTROPY_LEVELS: [u16; 5] = [1, 2, 4, 8, 16];

#[derive(Clone, PartialEq)]
pub(crate) struct SurfaceMaterial {
    pub definition: AuthoredMaterial,
    pub authored_id: Option<Arc<str>>,
    samplers: [TextureSampler; 5],
}

impl SurfaceMaterial {
    pub(crate) fn radiance_samplers(&self) -> [TextureSampler; 2] {
        [self.samplers[0], self.samplers[4]]
    }

    pub(crate) fn uses_mipmaps(&self, role: usize) -> bool {
        self.samplers[role].mip_filter != TextureMipFilter::None
    }

    pub(crate) fn mip_anisotropy(&self, role: usize, requested: u16) -> u16 {
        self.samplers[role].with_anisotropy(requested).anisotropy
    }

    pub fn authored(definition: AuthoredMaterial, id: Option<&str>) -> Self {
        let samplers = definition.texture_roles().map(|(_, asset, _)| {
            if definition.trilinear && asset.is_some() {
                TextureSampler::trilinear()
            } else {
                TextureSampler::default()
            }
        });
        Self {
            definition,
            authored_id: id.map(Arc::from),
            samplers,
        }
    }

    pub fn imported(material: &ImportedMaterial) -> Self {
        Self {
            definition: AuthoredMaterial::from(material),
            authored_id: None,
            samplers: material
                .samplers
                .map(|sampler| sampler.map_or_else(TextureSampler::default, sampler_state)),
        }
    }

    pub fn constant(factors: MeshMaterial) -> Self {
        Self::authored(
            AuthoredMaterial {
                version: 1,
                base_color: white(),
                metallic: factors.metallic,
                roughness: factors.roughness,
                trilinear: false,
                base_color_texture: None,
                metallic_roughness_texture: None,
                normal_texture: None,
                normal_scale: 1.0,
                occlusion_texture: None,
                occlusion_strength: 1.0,
                emissive: [0.0; 3],
                emissive_texture: None,
                alpha_mode: AlphaMode::Opaque,
                opacity: 1.0,
                alpha_cutoff: default_cutoff(),
            },
            None,
        )
    }
}

pub(crate) fn imported_blend_draws(materials: &zeph_asset::MeshMaterials) -> usize {
    materials
        .primitive_materials
        .iter()
        .flatten()
        .filter(|&&slot| {
            materials.materials[usize::from(slot)].alpha_mode
                == zeph_asset::ImportedAlphaMode::Blend
        })
        .count()
}

fn sampler_state(source: ImportedSampler) -> TextureSampler {
    use TextureFilter::{Linear, Nearest};

    fn address(wrap: ImportedWrap) -> TextureAddressMode {
        match wrap {
            ImportedWrap::ClampToEdge => TextureAddressMode::ClampToEdge,
            ImportedWrap::Repeat => TextureAddressMode::Repeat,
            ImportedWrap::MirrorRepeat => TextureAddressMode::MirrorRepeat,
        }
    }
    let (min_filter, mip_filter) = match source.min_filter {
        ImportedMinFilter::Nearest => (Nearest, TextureMipFilter::None),
        ImportedMinFilter::Linear => (Linear, TextureMipFilter::None),
        ImportedMinFilter::NearestMipmapNearest => (Nearest, TextureMipFilter::Nearest),
        ImportedMinFilter::LinearMipmapNearest => (Linear, TextureMipFilter::Nearest),
        ImportedMinFilter::NearestMipmapLinear => (Nearest, TextureMipFilter::Linear),
        ImportedMinFilter::LinearMipmapLinear => (Linear, TextureMipFilter::Linear),
    };
    TextureSampler {
        address_u: address(source.wrap_u),
        address_v: address(source.wrap_v),
        mag_filter: match source.mag_filter {
            ImportedMagFilter::Nearest => Nearest,
            ImportedMagFilter::Linear => Linear,
        },
        min_filter,
        mip_filter,
        ..TextureSampler::default()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoredMaterial {
    pub version: u32,
    #[serde(default = "white")]
    pub base_color: [f32; 3],
    #[serde(default = "one")]
    pub metallic: f32,
    #[serde(default = "one")]
    pub roughness: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trilinear: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_color_texture: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_roughness_texture: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_texture: Option<AssetId>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub normal_scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_texture: Option<AssetId>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub occlusion_strength: f32,
    #[serde(default, skip_serializing_if = "is_black")]
    pub emissive: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_texture: Option<AssetId>,
    #[serde(default, with = "AlphaModeDef", skip_serializing_if = "is_opaque")]
    pub alpha_mode: AlphaMode,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub opacity: f32,
    #[serde(default = "default_cutoff", skip_serializing_if = "is_default_cutoff")]
    pub alpha_cutoff: f32,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "AlphaMode", rename_all = "snake_case")]
enum AlphaModeDef {
    Opaque,
    Mask,
    Coverage,
    Blend,
}

fn one() -> f32 {
    1.0
}
fn white() -> [f32; 3] {
    [1.0; 3]
}
fn is_one(value: &f32) -> bool {
    *value == 1.0
}
fn is_black(value: &[f32; 3]) -> bool {
    *value == [0.0; 3]
}
fn is_opaque(mode: &AlphaMode) -> bool {
    *mode == AlphaMode::Opaque
}
fn default_cutoff() -> f32 {
    0.5
}
fn is_default_cutoff(value: &f32) -> bool {
    *value == default_cutoff()
}

impl AuthoredMaterial {
    pub fn texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.texture_roles().into_iter().filter_map(|(_, id, _)| id)
    }

    pub(crate) fn texture_roles(&self) -> [(&'static str, Option<&AssetId>, bool); 5] {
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

    pub(crate) fn uses_material_pipeline(&self) -> bool {
        self.base_color_texture.is_some()
            || self.metallic_roughness_texture.is_some()
            || self.has_details()
            || self.alpha_mode != AlphaMode::Opaque
    }

    pub(crate) fn has_details(&self) -> bool {
        self.normal_texture.is_some()
            || self.occlusion_texture.is_some()
            || self.emissive_texture.is_some()
            || !is_black(&self.emissive)
    }

    pub(crate) fn uses_normal_map(&self) -> bool {
        self.normal_texture.is_some() && self.normal_scale != 0.0
    }

    pub(crate) fn needs_detail_vertices(&self) -> bool {
        self.has_details() || self.alpha_mode.is_masked()
    }

    pub(crate) fn needs_white(&self) -> bool {
        if self.has_details() {
            self.texture_roles().iter().any(|(_, id, _)| id.is_none())
        } else {
            self.uses_material_pipeline()
                && (self.base_color_texture.is_none() || self.metallic_roughness_texture.is_none())
        }
    }

    pub(crate) fn needs_complete_white(&self) -> bool {
        self.texture_roles().iter().any(|(_, id, _)| id.is_none())
    }

    pub(crate) fn factors(&self) -> MeshMaterial {
        MeshMaterial {
            metallic: self.metallic,
            roughness: self.roughness,
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1,
            "unsupported authored material version {}",
            self.version
        );
        crate::validate_color(self.base_color)?;
        crate::validate_color(self.emissive).context("invalid emissive factor")?;
        ensure!(self.normal_scale.is_finite(), "normal scale must be finite");
        ensure!((0.0..=1.0).contains(&self.opacity), "opacity outside 0..=1");
        ensure!(
            self.alpha_cutoff.is_finite() && self.alpha_cutoff >= 0.0,
            "alpha cutoff must be finite and nonnegative"
        );
        ensure!(
            (0.0..=1.0).contains(&self.occlusion_strength),
            "occlusion strength outside 0..=1"
        );
        self.factors().validate()
    }
}

impl From<&ImportedMaterial> for AuthoredMaterial {
    fn from(material: &ImportedMaterial) -> Self {
        let [red, green, blue, opacity] = material.base_color;
        Self {
            version: 1,
            base_color: [red, green, blue],
            metallic: material.metallic,
            roughness: material.roughness,
            trilinear: false,
            base_color_texture: material.base_color_texture.clone(),
            metallic_roughness_texture: material.metallic_roughness_texture.clone(),
            normal_texture: material.normal_texture.clone(),
            normal_scale: material.normal_scale,
            occlusion_texture: material.occlusion_texture.clone(),
            occlusion_strength: material.occlusion_strength,
            emissive: material.emissive,
            emissive_texture: material.emissive_texture.clone(),
            alpha_mode: match material.alpha_mode {
                ImportedAlphaMode::Opaque => AlphaMode::Opaque,
                ImportedAlphaMode::Mask => AlphaMode::Mask,
                ImportedAlphaMode::Blend => AlphaMode::Blend,
            },
            opacity,
            alpha_cutoff: material.alpha_cutoff,
        }
    }
}

pub(crate) fn validate_library(library: &MaterialLibrary) -> Result<()> {
    ensure!(
        library.len() <= 128,
        "material library is limited to 128 definitions"
    );
    for (id, material) in library {
        validate_entity_id(id)?;
        material
            .validate()
            .with_context(|| format!("material {id:?}"))?;
    }
    Ok(())
}

impl Project {
    pub fn texture_assets(&self) -> impl Iterator<Item = (&AssetId, &Texture)> {
        self.textures.iter()
    }

    pub fn texture_dimensions(&self, id: &AssetId) -> Option<[u32; 2]> {
        self.textures.get(id).map(Texture::dimensions)
    }

    pub fn materials(&self) -> &MaterialLibrary {
        &self.materials
    }

    pub(crate) fn validate_prefab_materials(&self, prefabs: &PrefabLibrary) -> Result<()> {
        for (id, prefab) in prefabs {
            for entity in &prefab.entities {
                if let Some(EntityVisual::Mesh {
                    material: Some(material),
                    ..
                }) = &entity.visual
                {
                    ensure!(
                        self.materials.contains_key(material),
                        "unknown material {material:?} in prefab {id:?}"
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn load_cooked_textures(&mut self, root: &CookedAssetDir) -> Result<()> {
        let mut sprite_textures = HashMap::new();
        for scene in &mut self.scenes {
            let Some(id) = scene.texture_id() else {
                continue;
            };
            let texture = load(&mut self.textures, root, id)
                .with_context(|| format!("scene {}", scene.id))?;
            if let Geometry::SpriteTiles(definition) = &scene.geometry {
                definition
                    .validate_texture(texture.dimensions())
                    .with_context(|| format!("scene {}", scene.id))?;
            }
            if let Geometry::Hybrid(hybrid) = &mut scene.geometry {
                let info = match sprite_textures.entry(hybrid.texture.clone()) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(Arc::new(
                        crate::hybrid::SpriteTexture::new(texture)
                            .with_context(|| format!("scene {}", scene.id))?,
                    )),
                };
                for sprite in &hybrid.sprites {
                    info.validate_mode(sprite.alpha_mode)
                        .with_context(|| format!("scene {}", scene.id))?;
                }
                hybrid.pick_texture = Some(Arc::clone(info));
            }
        }
        for ui in self.default_runtime_ui.iter().chain(
            self.scenes
                .iter()
                .filter_map(|scene| scene.runtime_ui.as_ref()),
        ) {
            let id = ui.font();
            let texture = load(&mut self.textures, root, id)
                .with_context(|| format!("load runtime UI font {id}"))?;
            crate::runtime_ui::validate_font(id, texture.dimensions(), ui.shaped_font())?;
        }
        for (material_id, material) in &self.materials {
            for (role, id, srgb) in material.texture_roles() {
                if let Some(id) = id {
                    let texture = load(&mut self.textures, root, id)
                        .with_context(|| format!("material {material_id:?} {role} texture {id}"))?;
                    let space = if srgb { "sRGB" } else { "linear" };
                    ensure!(
                        texture.srgb() == srgb,
                        "material {material_id:?} {role} texture {id} must be {space}"
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn validate_embedded_textures(
        &self,
        asset: &AssetId,
        materials: Option<&MeshMaterials>,
    ) -> Result<()> {
        if let Some(materials) = materials {
            for (id, texture) in &materials.textures {
                ensure!(
                    self.textures.get(id).is_none_or(|loaded| loaded == texture),
                    "asset {asset} embeds texture {id} with different content from the loaded texture"
                );
            }
        }
        Ok(())
    }

    pub(super) fn register_mesh_textures(&mut self, mesh: &Mesh) {
        self.register_embedded_textures(mesh.imported_materials());
    }

    pub(super) fn register_embedded_textures(&mut self, materials: Option<&MeshMaterials>) {
        if let Some(materials) = materials {
            for (id, texture) in &materials.textures {
                self.textures
                    .entry(id.clone())
                    .or_insert_with(|| texture.clone());
            }
        }
    }
}

fn load<'a>(
    cache: &'a mut HashMap<AssetId, Texture>,
    root: &CookedAssetDir,
    id: &AssetId,
) -> Result<&'a Texture> {
    Ok(match cache.entry(id.clone()) {
        Entry::Occupied(slot) => slot.into_mut(),
        Entry::Vacant(slot) => slot.insert(root.load_texture(id)?),
    })
}

#[derive(Clone, Copy)]
pub enum TextureSource<'a> {
    Cooked(&'a AssetId, &'a Texture),
    Environment(&'a EnvironmentMap),
    Generated(TextureUpload<'a>),
    White,
}

impl TextureSource<'_> {
    pub fn environment_upload(map: &EnvironmentMap) -> TextureUpload<'_> {
        let [width, height] = map.dimensions();
        TextureUpload {
            extent: Extent { width, height },
            format: TextureFormat::Rgba16Float,
            mips: map.mips(),
        }
    }

    pub fn white_upload() -> TextureUpload<'static> {
        static MIPS: OnceLock<[Vec<u8>; 1]> = OnceLock::new();
        TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: MIPS.get_or_init(|| [vec![255; 4]]),
        }
    }
}

pub struct PreparedTexture(OwnedTextureUpload);

impl PreparedTexture {
    pub fn new(
        texture: &Texture,
        force_rgba8: bool,
        supports: impl FnOnce(TextureFormat) -> bool,
    ) -> Result<Self> {
        Self::from_mip(texture, 0, force_rgba8, supports)
    }

    pub fn from_mip(
        texture: &Texture,
        first_level: u32,
        force_rgba8: bool,
        supports: impl FnOnce(TextureFormat) -> bool,
    ) -> Result<Self> {
        zeph_profile::scope!("Prepare cooked texture");
        let prefer_bc7 = !force_rgba8 && supports(Self::format(true, texture.srgb()));
        let pixels = texture.transcode_from(first_level, prefer_bc7)?;
        Ok(Self(OwnedTextureUpload {
            extent: Extent {
                width: pixels.width,
                height: pixels.height,
            },
            format: Self::format(pixels.bc7, pixels.srgb),
            mips: pixels.mips,
        }))
    }

    /// Predicts the upload format and payload using the cooked texture metadata.
    pub fn mip_layout(
        texture: &Texture,
        first_level: u32,
        force_rgba8: bool,
        supports: impl FnOnce(TextureFormat) -> bool,
    ) -> Option<(TextureFormat, u64)> {
        let srgb = texture.srgb();
        let prefer_bc7 = !force_rgba8 && supports(Self::format(true, srgb));
        let (bc7, bytes) = texture.mip_payload_layout(first_level, prefer_bc7)?;
        Some((Self::format(bc7, srgb), bytes))
    }

    /// Only request compact formats for opaque color, red-only occlusion or XY normals.
    pub fn compact_mip_layout(
        texture: &Texture,
        first_level: u32,
        preferred: TextureFormat,
        supports: impl Fn(TextureFormat) -> bool,
    ) -> Option<(TextureFormat, u64)> {
        if let Some(target) = Self::compact_target(preferred)
            && let Some(bytes) = texture.compact_mip_bytes(first_level, target)
            && supports(preferred)
        {
            return Some((preferred, bytes));
        }
        Self::mip_layout(texture, first_level, false, supports)
    }

    pub fn compact_from_mip(
        texture: &Texture,
        first_level: u32,
        preferred: TextureFormat,
        supports: impl Fn(TextureFormat) -> bool,
    ) -> Result<Self> {
        let (format, _) = Self::compact_mip_layout(texture, first_level, preferred, supports)
            .with_context(|| format!("texture mip {first_level} is out of range"))?;
        let Some(target) = Self::compact_target(format) else {
            return Self::from_mip(texture, first_level, false, |bc7| bc7 == format);
        };
        zeph_profile::scope!("Prepare compact texture");
        let [width, height] = texture.dimensions().map(|n| (n >> first_level).max(1));
        Ok(Self(OwnedTextureUpload {
            extent: Extent { width, height },
            format,
            mips: texture.compact_mips(first_level, target)?,
        }))
    }

    fn compact_target(format: TextureFormat) -> Option<CompactTextureFormat> {
        match format {
            TextureFormat::Bc1Srgb => Some(CompactTextureFormat::Bc1Srgb),
            TextureFormat::Bc4Unorm => Some(CompactTextureFormat::Bc4Unorm),
            TextureFormat::Bc5Unorm => Some(CompactTextureFormat::Bc5Unorm),
            _ => None,
        }
    }

    fn format(bc7: bool, srgb: bool) -> TextureFormat {
        match (bc7, srgb) {
            (true, true) => TextureFormat::Bc7Srgb,
            (true, false) => TextureFormat::Bc7Unorm,
            (false, true) => TextureFormat::Rgba8Srgb,
            (false, false) => TextureFormat::Rgba8Unorm,
        }
    }

    pub fn upload(&self) -> TextureUpload<'_> {
        self.0.as_upload()
    }

    pub fn into_upload(self) -> OwnedTextureUpload {
        self.0
    }
}

#[derive(Default)]
pub struct SceneTextureCache {
    handles: HashMap<AssetId, TextureHandle>,
    white: Option<TextureHandle>,
    material_decals: Option<ResidentDecalAtlases>,
    retired_material_atlases: Vec<TextureHandle>,
}

struct ResidentDecalAtlases {
    sources: Vec<(AssetId, Texture)>,
    handles: [TextureHandle; 2],
}

impl SceneTextureCache {
    pub(crate) fn material_atlases(
        &self,
        sources: &[(AssetId, Texture)],
    ) -> Option<[TextureHandle; 2]> {
        let atlas = self.material_decals.as_ref()?;
        (atlas.sources.len() == sources.len()
            && atlas
                .sources
                .iter()
                .zip(sources)
                .all(|((left_id, left), (right_id, right))| {
                    left_id == right_id && std::ptr::eq(left.ktx2(), right.ktx2())
                }))
        .then_some(atlas.handles)
    }

    pub(crate) fn set_material_atlases(
        &mut self,
        sources: &[(AssetId, Texture)],
        handles: Option<[TextureHandle; 2]>,
    ) {
        if let Some(atlas) = self.material_decals.take() {
            self.retired_material_atlases.extend(atlas.handles);
        }
        self.material_decals = handles.map(|handles| ResidentDecalAtlases {
            sources: sources.to_vec(),
            handles,
        });
    }

    pub fn drain_retired_material_atlases(&mut self) -> impl Iterator<Item = TextureHandle> + '_ {
        self.retired_material_atlases.drain(..)
    }

    pub fn replace_resident(
        &mut self,
        id: &AssetId,
        replace: impl FnOnce(TextureHandle) -> Result<TextureHandle>,
    ) -> Result<()> {
        let handle = self
            .handles
            .get_mut(id)
            .with_context(|| format!("scene texture {id} was not uploaded"))?;
        *handle = replace(*handle)?;
        Ok(())
    }

    pub fn drain(&mut self) -> impl Iterator<Item = TextureHandle> + '_ {
        self.handles
            .drain()
            .map(|(_, handle)| handle)
            .chain(self.white.take())
            .chain(
                self.material_decals
                    .take()
                    .into_iter()
                    .flat_map(|atlas| atlas.handles),
            )
            .chain(self.retired_material_atlases.drain(..))
    }

    pub fn prepare_project(
        &mut self,
        project: &Project,
        upload: impl FnMut(TextureSource<'_>) -> Result<TextureHandle>,
    ) -> Result<()> {
        let (assets, white) = project_texture_requests(project);
        self.prepare(project, assets, white, upload)
    }

    pub fn prepare<'a>(
        &mut self,
        project: &Project,
        assets: impl IntoIterator<Item = &'a AssetId>,
        white: bool,
        mut upload: impl FnMut(TextureSource<'_>) -> Result<TextureHandle>,
    ) -> Result<()> {
        for id in assets {
            if !self.handles.contains_key(id) {
                let source = texture_source(project, id)?;
                let handle = upload(source).with_context(|| format!("upload texture {id}"))?;
                self.handles.insert(id.clone(), handle);
            }
        }
        if white && self.white.is_none() {
            self.white =
                Some(upload(TextureSource::White).context("upload white material fallback")?);
        }
        Ok(())
    }
}

fn texture_source<'a>(project: &'a Project, id: &'a AssetId) -> Result<TextureSource<'a>> {
    if let Some(map) = project.environments.get(id) {
        return Ok(TextureSource::Environment(map));
    }
    if let Some(font) = project.ui_typefaces.get(id) {
        return Ok(TextureSource::Cooked(id, &font.atlas));
    }
    let texture = project
        .textures
        .get(id)
        .with_context(|| format!("missing cooked texture {id}"))?;
    Ok(TextureSource::Cooked(id, texture))
}

fn project_texture_requests(project: &Project) -> (impl Iterator<Item = &AssetId>, bool) {
    let assets = project
        .textures
        .keys()
        .chain(project.ui_typefaces.keys())
        .chain(
            project
                .scenes
                .iter()
                .filter_map(crate::Scene::environment_asset),
        );
    let white = project.terrain_texture_ids().next().is_some()
        || project
            .materials
            .values()
            .any(AuthoredMaterial::needs_white)
        || project
            .meshes
            .iter()
            .filter_map(Mesh::imported_materials)
            .chain(
                project
                    .entity_skins
                    .values()
                    .filter_map(|skin| crate::skinned::skin_materials(skin)),
            )
            .flat_map(|data| &data.materials)
            .any(|material| AuthoredMaterial::from(material).needs_white())
        || project.scenes.iter().any(|scene| scene.hdr().is_some())
        || project.scenes.iter().any(|scene| match &scene.geometry {
            Geometry::MeshVisibility(grid) => grid.cooked_materials,
            Geometry::Skinned(scene) => scene
                .loaded
                .as_deref()
                .and_then(crate::skinned::skin_materials)
                .is_some_and(|materials| {
                    materials
                        .materials
                        .iter()
                        .any(|material| AuthoredMaterial::from(material).needs_white())
                }),
            Geometry::HdrLighting(scene) => {
                project.mesh_ids.get(&scene.asset).is_some_and(|&index| {
                    let mesh = &project.meshes[index as usize];
                    mesh.has_sidedness()
                        || mesh.imported_materials().is_some_and(|data| {
                            data.materials.iter().any(|material| {
                                let material = AuthoredMaterial::from(material);
                                material.uses_material_pipeline() && material.needs_complete_white()
                            })
                        })
                })
            }
            _ => false,
        });
    (assets, white)
}

impl SceneTextureCache {
    pub fn resident_count(&self) -> usize {
        self.handles.len()
            + usize::from(self.white.is_some())
            + 2 * usize::from(self.material_decals.is_some())
    }

    pub(crate) fn resolve(&self, id: Option<&AssetId>) -> Result<TextureHandle> {
        if let Some(id) = id {
            self.handles
                .get(id)
                .copied()
                .with_context(|| format!("scene texture {id} was not uploaded"))
        } else {
            self.white
                .context("white material fallback was not uploaded")
        }
    }

    pub(crate) fn material(
        &self,
        surface: &SurfaceMaterial,
        separate_uvs: bool,
        complete: bool,
        anisotropy: u16,
    ) -> Result<DrawTexture> {
        let material = &surface.definition;
        let base_color = self.resolve(material.base_color_texture.as_ref())?;
        let metallic_roughness = self.resolve(material.metallic_roughness_texture.as_ref())?;
        let samplers = if anisotropy == 1 {
            surface.samplers
        } else {
            surface
                .samplers
                .map(|sampler| sampler.with_anisotropy(anisotropy))
        };
        if complete || material.has_details() {
            Ok(DrawTexture::DetailedMaterial {
                base_color,
                metallic_roughness,
                normal: self.resolve(material.normal_texture.as_ref())?,
                occlusion: self.resolve(material.occlusion_texture.as_ref())?,
                emissive: self.resolve(material.emissive_texture.as_ref())?,
                samplers,
                separate_uvs,
            })
        } else {
            Ok(DrawTexture::Material {
                base_color,
                metallic_roughness,
                samplers: [samplers[0], samplers[1]],
                separate_uvs,
            })
        }
    }
}
