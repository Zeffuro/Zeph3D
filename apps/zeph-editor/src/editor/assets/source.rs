use std::{
    ffi::OsStr,
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
pub(super) use zeph_asset::gltf_source::GltfInput;
use zeph_asset::gltf_source::{MAX_BUFFERS, relative_uri};
use zeph_asset::{AssetId, ContentHash, MAX_FILE_BYTES};

use super::{BrowserKind, jobs::JobProgress};

const PATH_PREFIX: &str = "source/path/";
const INPUT_PREFIX: &str = "source/input/";

pub(super) fn fingerprint(path: &Path, progress: &JobProgress) -> Result<ContentHash> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "not a regular file");
    ensure!(
        metadata.len() <= MAX_FILE_BYTES as u64,
        "exceeds the asset size limit"
    );
    let mut reader = BufReader::new(file);
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0; 65536];
    let mut total = 0;
    loop {
        progress.check()?;
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(*hasher.finalize().as_bytes());
        }
        total += count;
        ensure!(total <= MAX_FILE_BYTES, "exceeds the asset size limit");
        hasher.update(&buffer[..count]);
    }
}

pub(super) fn gltf_paths(path: &Path, document: &[u8]) -> Result<Vec<(GltfInput, PathBuf)>> {
    let gltf = parse_gltf(document)?;
    gltf_paths_impl(path, gltf.as_json(), false)
}

pub(super) fn intake_gltf(
    path: &Path,
    document: &[u8],
) -> Result<(BrowserKind, Vec<(GltfInput, PathBuf)>)> {
    let gltf = parse_gltf(document)?;
    let root = gltf.as_json();
    ensure!(
        !root.meshes.is_empty() || root.animations.is_empty(),
        "This file contains animation clips without a mesh. Select the character's skinned visual in the Hierarchy and open External animation clips."
    );
    let kind = if root
        .nodes
        .iter()
        .any(|node| node.mesh.is_some() && node.skin.is_some())
    {
        BrowserKind::Animation
    } else {
        BrowserKind::Mesh
    };
    Ok((kind, gltf_paths_impl(path, root, true)?))
}

fn parse_gltf(document: &[u8]) -> Result<gltf::Gltf> {
    gltf::Gltf::from_slice_without_validation(document).context("parse glTF dependencies")
}

fn gltf_paths_impl(
    path: &Path,
    document: &gltf::json::Root,
    require_all_images: bool,
) -> Result<Vec<(GltfInput, PathBuf)>> {
    let directory = path.parent().context("missing glTF source directory")?;
    let mut paths = Vec::new();
    for (index, buffer) in document.buffers.iter().enumerate() {
        ensure!(index < MAX_BUFFERS, "too many glTF buffers");
        if let Some(uri) = buffer
            .uri
            .as_deref()
            .filter(|uri| !uri.starts_with("data:"))
        {
            paths.push((GltfInput::Buffer(index), directory.join(relative_uri(uri)?)));
        }
    }
    for (index, image) in document.images.iter().enumerate() {
        if let Some(uri) = image.uri.as_deref().filter(|uri| !uri.starts_with("data:")) {
            match relative_uri(uri) {
                Ok(path) => paths.push((GltfInput::Image(index), directory.join(path))),
                Err(error) if require_all_images => {
                    return Err(error).with_context(|| format!("glTF image-{index} URI"));
                }
                Err(_) => {}
            }
        }
    }
    Ok(paths)
}

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn suggest_asset_id(path: &Path, kind: BrowserKind) -> Result<AssetId> {
    let (_, namespace) = kind.import_namespace().context("unsupported import type")?;
    AssetId::parse(format!("{namespace}/{}", suggest_import_name(path)?))
}

pub(super) fn suggest_import_name(path: &Path) -> Result<String> {
    let stem = path
        .file_stem()
        .and_then(|part| part.to_str())
        .context("source name must be UTF-8")?;
    let lower = stem.to_ascii_lowercase();
    let mut name = lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    name.truncate(48);
    let name = name.trim_matches(['-', '_']);
    if name.is_empty() || AssetId::parse(name).is_err() {
        let hash = blake3::hash(stem.as_bytes()).to_hex();
        Ok(format!("import-{}", &hash.as_str()[..12]))
    } else {
        Ok(name.to_owned())
    }
}

pub(super) fn is_gltf(path: &Path) -> bool {
    matches!(extension(path).as_str(), "gltf" | "glb")
}

pub(super) fn validate_source_path(path: &Path) -> Result<&str> {
    let value = path.to_str().context("source path must be UTF-8")?;
    ensure!(
        value.starts_with("source/")
            && !value.contains(['\\', ':', '\0'])
            && value
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..")),
        "source must be a project-relative path under source/ using forward slashes"
    );
    Ok(value)
}

pub(super) fn portable_path(path: &Path) -> Result<PathBuf> {
    let path = PathBuf::from(
        path.to_str()
            .context("source path must be UTF-8")?
            .replace(std::path::MAIN_SEPARATOR, "/"),
    );
    validate_source_path(&path)?;
    Ok(path)
}

pub(super) fn path_id(path: &Path) -> Result<AssetId> {
    encode_path(PATH_PREFIX, path)
}

pub(super) fn input_path_id(path: &Path) -> Result<AssetId> {
    encode_path(INPUT_PREFIX, path)
}

fn encode_path(prefix: &str, path: &Path) -> Result<AssetId> {
    use std::fmt::Write as _;

    let path = validate_source_path(path)?;
    let mut encoded = prefix.to_owned();
    for byte in path.bytes() {
        write!(&mut encoded, "{byte:02x}").expect("write to String");
    }
    AssetId::parse(encoded).context("source path is too long to store in the asset")
}

pub(super) fn decode_path(id: &AssetId) -> Option<PathBuf> {
    decode_path_prefix(id, PATH_PREFIX).or_else(|| decode_path_prefix(id, INPUT_PREFIX))
}

pub(super) fn decode_primary_path(id: &AssetId) -> Option<PathBuf> {
    decode_path_prefix(id, PATH_PREFIX)
}

fn decode_path_prefix(id: &AssetId, prefix: &str) -> Option<PathBuf> {
    let bytes = id.as_str().strip_prefix(prefix)?.as_bytes();
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let bytes = pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect::<Option<Vec<_>>>()?;
    let path = PathBuf::from(String::from_utf8(bytes).ok()?);
    validate_source_path(&path).ok()?;
    Some(path)
}

pub(super) fn legacy_id(id: &AssetId, document: bool) -> String {
    let hash = blake3::hash(id.as_str().as_bytes());
    if document {
        format!("source/{hash}/document")
    } else {
        format!("source/{hash}")
    }
}
