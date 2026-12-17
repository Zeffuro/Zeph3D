use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{
    AssetId, ContentHash, CookedAssetDir, Dependency, DependencyKind, is_shared_gltf_texture_id,
};

use crate::{gltf_image::ImageInput, mesh_texture::Codec};

const MAX_MEMO_BYTES: u64 = 1024;

pub struct SharedTextures {
    pub directory: CookedAssetDir,
    cache: Option<PathBuf>,
}

pub struct ImageMemo<'a> {
    shared: &'a CookedAssetDir,
    cache: &'a Path,
    source: ContentHash,
    codec: Codec,
}

#[derive(Serialize, Deserialize)]
struct MemoRecord {
    source: ContentHash,
    srgb: bool,
    id: AssetId,
    hash: ContentHash,
}

impl SharedTextures {
    pub fn open(directory: &Path, cache: Option<&Path>) -> Result<Self> {
        let directory = CookedAssetDir::open(directory)?;
        let cache = cache
            .map(|path| {
                let cache = CookedAssetDir::open(path)?;
                let path = cache.directory();
                ensure!(path.is_dir(), "shared texture cache must already exist");
                ensure!(
                    !path.starts_with(directory.directory())
                        && !directory.directory().starts_with(path),
                    "shared texture cache must be separate from the cooked asset tree"
                );
                Ok(path.to_owned())
            })
            .transpose()?;
        Ok(Self { directory, cache })
    }

    pub fn memo(&self, image: &ImageInput<'_>, codec: Codec) -> Option<ImageMemo<'_>> {
        let cache = self.cache.as_deref()?;
        Some(ImageMemo {
            shared: &self.directory,
            cache,
            source: image.fingerprint(),
            codec,
        })
    }
}

impl ImageMemo<'_> {
    pub fn lookup(&self, srgb: bool, dimensions: (u32, u32)) -> Result<Option<Dependency>> {
        let path = self.path(srgb);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
        };
        ensure!(
            metadata.is_file(),
            "invalid texture cache file {}",
            path.display()
        );
        let mut bytes = Vec::new();
        File::open(&path)?
            .take(MAX_MEMO_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_MEMO_BYTES,
            "texture cache record exceeds the size limit"
        );
        let entry: MemoRecord =
            serde_json::from_slice(&bytes).context("read texture cache record")?;
        ensure!(
            entry.source == self.source
                && entry.srgb == srgb
                && is_shared_gltf_texture_id(&entry.id),
            "texture cache record does not match its source and transfer key"
        );
        let dependency = Dependency {
            kind: DependencyKind::Asset,
            id: entry.id,
            hash: entry.hash,
        };
        let texture = self.shared.load_shared_texture(&dependency)?;
        ensure!(
            texture.encoding() == self.codec.into(),
            "cached texture has the wrong encoding"
        );
        ensure!(
            texture.srgb() == srgb && texture.dimensions() == [dimensions.0, dimensions.1],
            "cached texture {} does not match the source dimensions or transfer mode",
            dependency.id
        );
        Ok(Some(dependency))
    }

    pub fn record(&self, srgb: bool, dependency: &Dependency) -> Result<()> {
        let entry = MemoRecord {
            source: self.source,
            srgb,
            id: dependency.id.clone(),
            hash: dependency.hash,
        };
        let path = self.path(srgb);
        let mut file = tempfile::NamedTempFile::new_in(self.cache)?;
        file.write_all(&serde_json::to_vec(&entry)?)?;
        file.persist(path).context("install texture cache record")?;
        Ok(())
    }

    fn path(&self, srgb: bool) -> PathBuf {
        let mut name = String::from(match self.codec {
            Codec::Rgba8 => "1-",
            Codec::Uastc => "1-uastc-q2-",
            Codec::Etc1s => "1-etc1s-q255-c2-",
        });
        for byte in self.source {
            write!(&mut name, "{byte:02x}").expect("format content hash");
        }
        name.push_str(if srgb { "-srgb.json" } else { "-linear.json" });
        self.cache.join(name)
    }
}
