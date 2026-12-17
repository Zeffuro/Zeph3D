mod animation;
mod container;
mod environment;
mod font;
pub mod gltf_source;
mod location;
mod mesh;
mod runtime_location;
mod script;
mod texture;
mod wave;

use std::{
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub use animation::{
    AnimationClip, JointKeyframe, JointTransform, RetargetClipRecipe, RetargetFootContact,
    RetargetGroundContact, RetargetJointMapping, RetargetProfile, RetargetTranslation,
    SkeletonJoint, SkinAsset, SkinPose, SkinPrimitive, SkinSurfaces, SkinTangentFrame, SkinVertex,
};
pub use container::{Asset, AssetKind, Dependency, DependencyKind, encode};
pub use environment::{EnvironmentMap, MAX_ENVIRONMENT_WIDTH};
pub use font::{FontAsset, FontMetadata};
pub use location::CookedAssetDir;
pub use mesh::{
    Bounds, ImportedAlphaMode, ImportedMagFilter, ImportedMaterial, ImportedMinFilter,
    ImportedSampler, ImportedWrap, MAX_MESH_LODS, Mesh, MeshLod, MeshMaterial, MeshMaterials,
    MeshPrimitive, MeshSidedness, MeshUvSets, MeshVertex, embedded_texture_id,
    is_shared_gltf_texture_id,
};
pub use runtime_location::{
    RUNTIME_LOCATIONS_FILE, RuntimeAssetDir, runtime_relative_path, validate_runtime_path,
};
pub use script::{MAX_SCRIPT_SOURCE_BYTES, MAX_WASM_PLUGIN_BYTES, load_script, load_wasm_plugin};
pub use texture::{
    CompactTextureFormat, Encoding as TextureEncoding, MAX_TEXTURE_DIMENSION, Texture,
    TexturePixels,
};
pub use wave::{load_audio_path, open_cue_wave, open_wave, read_cue_wave};

pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
pub type ContentHash = [u8; 32];

pub fn content_hash(data: &[u8]) -> ContentHash {
    *blake3::hash(data).as_bytes()
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AssetId(String);

impl AssetId {
    pub fn parse(id: impl Into<String>) -> Result<Self> {
        Self::try_from(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn relative_path(&self) -> PathBuf {
        PathBuf::from(&self.0).with_extension("zasset")
    }

    pub fn audio_relative_path(&self) -> Result<PathBuf> {
        ensure!(
            self.0.starts_with("audio/"),
            "audio asset ID {self} must start with audio/"
        );
        Ok(PathBuf::from(&self.0).with_extension("wav"))
    }

    pub fn script_relative_path(&self) -> Result<PathBuf> {
        ensure!(
            self.0.starts_with("script/"),
            "script asset ID {self} must start with script/"
        );
        Ok(PathBuf::from(&self.0).with_extension("luau"))
    }

    pub fn plugin_relative_path(&self) -> Result<PathBuf> {
        ensure!(
            self.0.starts_with("plugin/"),
            "Wasm plugin asset ID {self} must start with plugin/"
        );
        Ok(PathBuf::from(&self.0).with_extension("wasm"))
    }
}

impl TryFrom<String> for AssetId {
    type Error = anyhow::Error;

    fn try_from(id: String) -> Result<Self> {
        ensure!(
            id.len() <= 255 && id.split('/').all(valid_component),
            "invalid asset ID {id:?}"
        );
        Ok(Self(id))
    }
}

impl From<AssetId> for String {
    fn from(id: AssetId) -> Self {
        id.0
    }
}

impl fmt::Display for AssetId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}

fn valid_component(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 248
        && part
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
        && !matches!(part, "con" | "prn" | "aux" | "nul")
        && !matches!(
            part.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}

pub fn read_file(path: &Path) -> Result<Vec<u8>> {
    read_bounded_file(path, MAX_FILE_BYTES)
}

fn read_bounded_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file(),
        "{} is not a regular file",
        path.display()
    );
    let size = usize::try_from(metadata.len()).context("file size overflow")?;
    ensure!(
        size <= limit,
        "{} exceeds the asset size limit",
        path.display()
    );
    let mut bytes = Vec::with_capacity(size);
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "{} exceeds the asset size limit",
        path.display()
    );
    Ok(bytes)
}

pub fn load_mesh(directory: &Path, id: &AssetId) -> Result<Mesh> {
    CookedAssetDir::open(directory)?.load_mesh(id)
}

pub fn load_texture(directory: &Path, id: &AssetId) -> Result<Texture> {
    CookedAssetDir::open(directory)?.load_texture(id)
}

pub fn load_skin(directory: &Path, id: &AssetId) -> Result<SkinAsset> {
    CookedAssetDir::open(directory)?.load_skin(id)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (bytes, remainder) = self.0.split_at_checked(count).context("truncated asset")?;
        self.0 = remainder;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self
            .take(N)?
            .try_into()
            .expect("slice has the requested length"))
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = f32::from_le_bytes(self.array()?);
        }
        Ok(values)
    }
}
