use std::{
    ffi::OsStr,
    fs::File,
    io::{BufReader, Read},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, ContentHash, MAX_FILE_BYTES};

use super::jobs::JobProgress;

const PATH_PREFIX: &str = "source/path/";
const INPUT_PREFIX: &str = "source/input/";
const MAX_BUFFERS: usize = 1023;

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

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum GltfInput {
    Buffer(usize),
    Image(usize),
}

impl GltfInput {
    pub fn from_suffix(value: &str) -> Option<Self> {
        let (kind, index) = value.split_once('-')?;
        if index.len() > 1 && index.starts_with('0') {
            return None;
        }
        let index = index.parse().ok()?;
        match kind {
            "buffer" => Some(Self::Buffer(index)),
            "image" => Some(Self::Image(index)),
            _ => None,
        }
    }
}

pub(super) fn gltf_paths(path: &Path, document: &[u8]) -> Result<Vec<(GltfInput, PathBuf)>> {
    let gltf =
        gltf::Gltf::from_slice_without_validation(document).context("parse glTF dependencies")?;
    let directory = path.parent().context("missing glTF source directory")?;
    let mut paths = Vec::new();
    for (index, buffer) in gltf.as_json().buffers.iter().enumerate() {
        ensure!(index < MAX_BUFFERS, "too many glTF buffers");
        if let Some(uri) = buffer
            .uri
            .as_deref()
            .filter(|uri| !uri.starts_with("data:"))
        {
            paths.push((GltfInput::Buffer(index), directory.join(relative_uri(uri)?)));
        }
    }
    for (index, image) in gltf.as_json().images.iter().enumerate() {
        if let Some(path) = image
            .uri
            .as_deref()
            .filter(|uri| !uri.starts_with("data:"))
            .and_then(|uri| relative_uri(uri).ok())
        {
            paths.push((GltfInput::Image(index), directory.join(path)));
        }
    }
    Ok(paths)
}

fn relative_uri(uri: &str) -> Result<PathBuf> {
    let uri = percent_encoding::percent_decode_str(uri)
        .decode_utf8()
        .context("non-UTF-8 glTF URI")?;
    let relative = Path::new(uri.as_ref());
    let mut normalized = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => (),
            _ => anyhow::bail!("glTF URI must be a relative file inside the source directory"),
        }
    }
    ensure!(
        uri.len() <= 1024
            && !uri.contains(['\\', ':', '#', '?', '\0'])
            && !normalized.as_os_str().is_empty(),
        "glTF URI must be a relative file inside the source directory"
    );
    Ok(normalized)
}

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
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
