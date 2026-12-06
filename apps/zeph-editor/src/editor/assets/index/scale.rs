use zeph_asset::content_hash;

use super::{
    AssetId, BrowserKind, ContentHash, Dependency, DependencyKind, Index, IndexedFile, JobProgress,
    MAX_FILES, MAX_INDEX_BYTES, Path, PathBuf, Result, Stamp, classify, ensure, plain_id,
    retained_estimate, searchable, source,
};

pub(super) fn fixture(count: usize) -> Result<Index> {
    ensure!(
        matches!(count, 10_000 | MAX_FILES),
        "Unsupported asset count"
    );
    let mut index = Index::default();
    index.files.reserve_exact(count);
    for group in 0..count / 10 {
        let name = format!("g{group:05}");
        let mesh = if group % 10 == 0 {
            format!("inspection-marker-{group:05}")
        } else {
            name.clone()
        };
        let document = plain(format!("source/m/{mesh}.gltf").into())?;
        let image = plain(format!("source/t/{name}.ktx2").into())?;
        let texture = cooked(
            AssetId::parse(format!("texture/{name}"))?,
            BrowserKind::Texture,
            vec![source_dependency(&image)?],
        );
        let mut texture_dep = Dependency {
            id: texture.id.clone().expect("cooked texture ID"),
            kind: DependencyKind::Asset,
            hash: texture.hash.expect("cooked texture hash"),
        };
        if group % 25 == 1 {
            texture_dep.hash = [0; 32];
        }
        let mesh = cooked(
            AssetId::parse(format!("mesh/{mesh}"))?,
            BrowserKind::Mesh,
            vec![source_dependency(&document)?, texture_dep],
        );
        index.files.extend(
            [
                mesh,
                document,
                texture,
                image,
                plain(format!("source/a/{name}.json").into())?,
                plain(format!("source/m/{name}.bin").into())?,
                plain(format!("assets/audio/{name}.wav").into())?,
                plain(format!("assets/script/{name}.luau").into())?,
                plain(format!("assets/plugin/{name}.wasm").into())?,
                plain(format!("assets/ui/{name}.json").into())?,
            ]
            .into_iter()
            .map(std::sync::Arc::new),
        );
    }
    index.retained_bytes_estimate = index.files.iter().map(|file| retained_estimate(file)).sum();
    ensure!(
        index.retained_bytes_estimate <= MAX_INDEX_BYTES,
        "Asset fixture exceeds the index memory limit"
    );
    index.finalize(&JobProgress::default())?;
    Ok(index)
}

fn plain(path: PathBuf) -> Result<IndexedFile> {
    let is_source = path.starts_with("source");
    let kind = classify(&path, &source::extension(&path), is_source).expect("fixture file type");
    let hash = (is_source || kind == BrowserKind::RuntimeUi)
        .then(|| content_hash(path.to_str().expect("UTF-8 fixture path").as_bytes()));
    let id = (!is_source).then(|| plain_id(&path, kind)).transpose()?;
    Ok(record(path, id, kind, hash, Vec::new()))
}

fn cooked(id: AssetId, kind: BrowserKind, dependencies: Vec<Dependency>) -> IndexedFile {
    let path = Path::new("assets").join(id.relative_path());
    let hash = content_hash(id.as_str().as_bytes());
    record(path, Some(id), kind, Some(hash), dependencies)
}

fn record(
    path: PathBuf,
    id: Option<AssetId>,
    kind: BrowserKind,
    hash: Option<ContentHash>,
    dependencies: Vec<Dependency>,
) -> IndexedFile {
    let source = path.starts_with("source");
    let searchable = searchable(&path, id.as_ref());
    IndexedFile {
        path,
        id,
        kind,
        source,
        hash,
        dependencies,
        font_metadata: None,
        error: None,
        decal_texture_srgb: (kind == BrowserKind::Texture).then_some(true),
        searchable,
        stamp: Stamp {
            length: 0,
            modified: None,
            #[cfg(unix)]
            change_time: (0, 0, 0),
            #[cfg(windows)]
            creation_time: 0,
        },
        gltf_paths: Vec::new(),
    }
}

fn source_dependency(file: &IndexedFile) -> Result<Dependency> {
    Ok(Dependency {
        id: source::path_id(&file.path)?,
        kind: DependencyKind::Source,
        hash: file.hash.expect("source hash"),
    })
}
