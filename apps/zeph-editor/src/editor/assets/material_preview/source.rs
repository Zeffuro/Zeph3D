use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use zeph_asset::{
    Asset, AssetId, ContentHash, DependencyKind, Texture, embedded_texture_id,
    is_shared_gltf_texture_id, read_file,
};

use super::{AssetBrowser, BrowserKind, check_regular};
use crate::editor::assets::index::{DependencyState, IndexedFile};

#[derive(Default)]
pub(in crate::editor::assets) struct MapSources(BTreeMap<AssetId, MapSource>);

struct MapSource {
    path: PathBuf,
    hash: ContentHash,
}

impl MapSources {
    pub(in crate::editor::assets) fn texture(&self, root: &Path, id: &AssetId) -> Option<Texture> {
        self.0.get(id)?.read(root, id).ok()
    }
}

impl MapSource {
    fn read(&self, root: &Path, id: &AssetId) -> Result<Texture> {
        let path = root.join(&self.path);
        check_regular(&path)?;
        let bytes = read_file(&path)?;
        let asset = Asset::decode(&bytes)?;
        ensure!(
            asset.id == *id && asset.hash == self.hash,
            "Model texture changed"
        );
        let texture = Texture::decode(&asset)?;
        ensure!(
            !is_shared_gltf_texture_id(id) || embedded_texture_id(texture.ktx2()) == *id,
            "Shared model texture has the wrong content ID"
        );
        Ok(texture)
    }
}

impl AssetBrowser {
    pub(in crate::editor::assets) fn model_preview_hash(
        &self,
        number: usize,
        hash: ContentHash,
    ) -> ContentHash {
        let mut rows = self.model_texture_rows(number).peekable();
        if rows.peek().is_none() {
            return hash;
        }
        let mut digest = blake3::Hasher::new();
        digest.update(&hash);
        for (id, file, hash) in rows {
            digest.update(id.as_str().as_bytes());
            digest.update(&[0]);
            digest.update(file.path.as_os_str().as_encoded_bytes());
            digest.update(&[0]);
            digest.update(&hash);
        }
        *digest.finalize().as_bytes()
    }

    pub(in crate::editor::assets) fn model_map_sources(&self, number: usize) -> MapSources {
        MapSources(
            self.model_texture_rows(number)
                .map(|(id, file, hash)| {
                    (
                        id.clone(),
                        MapSource {
                            path: file.path.clone(),
                            hash,
                        },
                    )
                })
                .collect(),
        )
    }

    fn model_texture_rows(
        &self,
        number: usize,
    ) -> impl Iterator<Item = (&AssetId, &IndexedFile, ContentHash)> {
        let file = &self.index.files[number];
        let dependencies = if matches!(file.kind, BrowserKind::Mesh | BrowserKind::Animation) {
            file.dependencies.as_slice()
        } else {
            &[]
        };
        dependencies.iter().filter_map(move |dependency| {
            if dependency.kind != DependencyKind::Asset
                || !dependency.id.as_str().starts_with("texture/")
            {
                return None;
            }
            let (DependencyState::Current, Some(row)) =
                self.index.cooked_dependency(number, &dependency.id)?
            else {
                return None;
            };
            let target = &self.index.files[row];
            if target.kind != BrowserKind::Texture {
                return None;
            }
            Some((&dependency.id, target.as_ref(), target.hash?))
        })
    }
}
