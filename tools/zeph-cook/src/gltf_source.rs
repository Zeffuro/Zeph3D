use std::{
    fmt::Write,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use gltf::buffer::Source;
use zeph_asset::{AssetId, Dependency, DependencyKind, MAX_FILE_BYTES, content_hash, read_file};

pub struct SourceDocument {
    pub model: gltf::Gltf,
    pub buffers: Vec<Vec<u8>>,
    pub dependencies: Vec<Dependency>,
    pub external: ExternalSources,
}

pub struct ExternalSources {
    root: PathBuf,
    prefix: String,
}

pub fn load(path: &Path, id: &AssetId) -> Result<SourceDocument> {
    let path = path
        .canonicalize()
        .with_context(|| format!("find {}", path.display()))?;
    let root = path.parent().context("glTF source directory is missing")?;
    let source = read_file(&path)?;
    let mut model = gltf::Gltf::from_slice_without_validation(&source).context("parse glTF")?;
    crate::preflight::validate(model.as_json())?;
    let mut source_name = String::from("source/");
    for byte in content_hash(id.as_str().as_bytes()) {
        write!(&mut source_name, "{byte:02x}")?;
    }
    let mut dependencies = vec![Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse(format!("{source_name}/document"))?,
        hash: content_hash(&source),
    }];
    let external = ExternalSources {
        root: root.to_owned(),
        prefix: source_name,
    };
    let buffers = load_buffers(&mut model, &external, &mut dependencies)?;
    Ok(SourceDocument {
        model,
        buffers,
        dependencies,
        external,
    })
}

fn load_buffers(
    model: &mut gltf::Gltf,
    external: &ExternalSources,
    dependencies: &mut Vec<Dependency>,
) -> Result<Vec<Vec<u8>>> {
    let mut blob = model.blob.take();
    let mut all_bytes = 0;
    let mut buffers = Vec::new();
    for buffer in model.buffers() {
        ensure!(buffer.index() < 1023, "too many glTF buffers");
        let mut data = match buffer.source() {
            Source::Bin => blob.take().context("glTF declares a missing GLB buffer")?,
            Source::Uri(uri) if uri.starts_with("data:") => {
                let (header, bytes) = uri
                    .split_once(',')
                    .context("invalid glTF buffer data URI")?;
                ensure!(
                    header.ends_with(";base64"),
                    "glTF data buffers must be base64-encoded"
                );
                STANDARD
                    .decode(bytes)
                    .context("decode embedded glTF buffer")?
            }
            Source::Uri(uri) => {
                let (data, dependency) = external.read(uri, "buffer", buffer.index())?;
                dependencies.push(dependency);
                data
            }
        };
        ensure!(
            data.len() >= buffer.length(),
            "glTF buffer {} is shorter than declared",
            buffer.index()
        );
        all_bytes += data.len();
        ensure!(
            all_bytes <= MAX_FILE_BYTES,
            "total glTF buffer size exceeds the limit"
        );
        data.truncate(buffer.length());
        buffers.push(data);
    }
    Ok(buffers)
}

impl ExternalSources {
    pub fn read(&self, uri: &str, kind: &str, index: usize) -> Result<(Vec<u8>, Dependency)> {
        let name = percent_encoding::percent_decode_str(uri)
            .decode_utf8()
            .with_context(|| format!("non-UTF-8 glTF {kind} URI"))?;
        let relative = Path::new(name.as_ref());
        ensure!(
            uri.match_indices('%').all(|(index, _)| {
                uri.as_bytes()
                    .get(index + 1..index + 3)
                    .is_some_and(|escape| escape.iter().all(u8::is_ascii_hexdigit))
            }) && !name.contains(['\\', ':', '#', '?', '\0'])
                && relative
                    .components()
                    .all(|part| { matches!(part, Component::Normal(_) | Component::CurDir) }),
            "glTF {kind} URI must be a relative file inside the source directory"
        );
        let path = self
            .root
            .join(relative)
            .canonicalize()
            .with_context(|| format!("locate glTF {kind} {index}"))?;
        ensure!(
            path.starts_with(&self.root),
            "glTF {kind} resolves outside the source directory"
        );
        ensure!(path.is_file(), "glTF {kind} {index} is not a regular file");
        let data = read_file(&path)?;
        let dependency = Dependency {
            kind: DependencyKind::Source,
            id: AssetId::parse(format!("{}/{kind}-{index}", self.prefix))?,
            hash: content_hash(&data),
        };
        Ok((data, dependency))
    }
}
