use std::{fmt::Write, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use zeph_asset::{
    AnimationClip, AssetId, AssetKind, Dependency, DependencyKind, MeshMaterial, SkeletonJoint,
    SkinAsset, SkinVertex, content_hash, encode, read_file,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    version: u16,
    joints: Vec<SkeletonJoint>,
    clips: Vec<AnimationClip>,
    vertices: Vec<SkinVertex>,
    indices: Vec<u32>,
    #[serde(default)]
    material: MeshMaterial,
}

pub fn cook(path: &Path, id: &AssetId) -> Result<Vec<u8>> {
    let extension = path.extension();
    if extension
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gltf") || ext.eq_ignore_ascii_case("glb"))
    {
        return crate::gltf_skin::cook(path, id);
    }
    ensure!(
        extension.is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
        "animation source must end in .json, .gltf or .glb"
    );
    let bytes = read_file(path)?;
    let source = serde_json::from_slice::<Source>(&bytes)
        .with_context(|| format!("parse animation {}", path.display()))?;
    ensure!(
        source.version == 1,
        "unsupported animation source version {}",
        source.version
    );
    let skin = SkinAsset::new(
        source.joints,
        source.clips,
        source.vertices,
        source.indices,
        source.material,
    )?;
    let mut origin = String::from("source/");
    for byte in content_hash(id.as_str().as_bytes()) {
        write!(&mut origin, "{byte:02x}")?;
    }
    let dependency = Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse(origin)?,
        hash: content_hash(&bytes),
    };
    encode(
        id,
        AssetKind::Animation,
        SkinAsset::SCHEMA_VERSION,
        &[dependency],
        &skin.encode_payload(),
    )
}
