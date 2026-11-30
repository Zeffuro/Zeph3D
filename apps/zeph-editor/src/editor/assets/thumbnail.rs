use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use eframe::egui::{self, ColorImage};
use zeph_asset::{
    Asset, ContentHash, Texture, embedded_texture_id, is_shared_gltf_texture_id, read_file,
};

use super::{
    AssetBrowser, BrowserKind, THUMBNAILS,
    jobs::{Job, JobKind, JobProgress, JobResult, check_regular, project_root},
};

const SIDE: u32 = 96;

pub(super) struct Thumbnail {
    pub path: PathBuf,
    pub hash: ContentHash,
    pub image: ColorImage,
    pub srgb: bool,
}

pub(super) fn load(
    root: &Path,
    path: PathBuf,
    hash: ContentHash,
    progress: &JobProgress,
) -> Result<Thumbnail> {
    let absolute = project_root(root)?.join(&path);
    check_regular(&absolute)?;
    let bytes = read_file(&absolute)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(asset.hash == hash, "Texture changed. Refresh the browser.");
    let texture = Texture::decode(&asset)?;
    ensure!(
        !is_shared_gltf_texture_id(&asset.id) || embedded_texture_id(texture.ktx2()) == asset.id,
        "Shared texture has the wrong content ID"
    );
    let image = sample(&texture, progress)?;
    Ok(Thumbnail {
        path,
        hash,
        image,
        srgb: texture.srgb(),
    })
}

pub(super) fn sample(texture: &Texture, progress: &JobProgress) -> Result<ColorImage> {
    progress.check()?;
    let pixels = texture.transcode(false)?;
    progress.check()?;
    let [width, height] = texture.dimensions();
    let side = width.max(height);
    let level = (0..pixels.mips.len())
        .take_while(|level| (side >> level) >= SIDE)
        .last()
        .unwrap_or(0);
    let source_width = (width >> level).max(1) as usize;
    let source_height = (height >> level).max(1) as usize;
    let width = ((width * SIDE / side).max(1).min(width)) as usize;
    let height = ((height * SIDE / side).max(1).min(height)) as usize;
    let mip = pixels.mips.get(level).context("Texture has no mip data")?;
    let mut image = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let offset =
                ((y * source_height / height) * source_width + x * source_width / width) * 4;
            image.extend_from_slice(&mip[offset..offset + 4]);
        }
    }
    Ok(ColorImage::from_rgba_unmultiplied([width, height], &image))
}

pub(super) struct ThumbnailEntry {
    pub(super) thumbnail: Thumbnail,
    pub(super) texture: Option<egui::TextureHandle>,
}

pub(super) fn thumbnail_texture(
    ui: &egui::Ui,
    thumbnails: &mut VecDeque<ThumbnailEntry>,
    path: &Path,
    hash: ContentHash,
) -> Option<(egui::TextureId, egui::Vec2)> {
    let entry = thumbnails
        .iter_mut()
        .find(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)?;
    let texture = entry.texture.get_or_insert_with(|| {
        ui.ctx().load_texture(
            path.display().to_string(),
            entry.thumbnail.image.clone(),
            egui::TextureOptions::LINEAR,
        )
    });
    Some((texture.id(), texture.size_vec2()))
}

impl AssetBrowser {
    pub(super) fn thumbnail_key(&self) -> Option<(&Path, ContentHash)> {
        self.row_thumbnail_key(self.selected_index()?)
    }

    pub(super) fn row_thumbnail_key(&self, row: usize) -> Option<(&Path, ContentHash)> {
        let file = &self.index.files[row];
        if file.source
            || file.kind != BrowserKind::Texture
            || file.error.is_some()
            || self.index.identity_error(row).is_some()
        {
            return None;
        }
        Some((&file.path, file.hash?))
    }

    pub(super) fn cache_thumbnail(&mut self, thumbnail: Thumbnail) {
        if self.thumbnails.iter().any(|entry| {
            entry.thumbnail.path == thumbnail.path && entry.thumbnail.hash == thumbnail.hash
        }) {
            return;
        }
        if self.thumbnails.len() == THUMBNAILS {
            self.thumbnails.pop_front();
        }
        self.thumbnails.push_back(ThumbnailEntry {
            thumbnail,
            texture: None,
        });
    }

    pub(super) fn queue_selected_thumbnail(&mut self) {
        if self.job.is_some() {
            return;
        }
        let Some((path, hash)) = self.thumbnail_key() else {
            return;
        };
        if let Some(slot) = self
            .thumbnails
            .iter()
            .position(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)
        {
            let cached = self.thumbnails.remove(slot).expect("existing thumbnail");
            self.thumbnails.push_back(cached);
            return;
        }
        if self
            .attempted_thumbnail
            .as_ref()
            .is_some_and(|(previous, expected)| previous == path && *expected == hash)
        {
            return;
        }
        let path = path.to_owned();
        self.attempted_thumbnail = Some((path.clone(), hash));
        let root = self.root.clone();
        match Job::start(JobKind::Thumbnail, move |progress| {
            Ok(JobResult::Thumbnail(load(&root, path, hash, progress)?))
        }) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.failure(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use zeph_asset::{AssetId, encode};

    use super::*;

    #[test]
    fn shared_thumbnail_rejects_a_forged_content_id() {
        let original =
            include_bytes!("../../../../../projects/showcase/assets/texture/checker.zasset");
        let texture = Asset::decode(original).unwrap();
        let wrong = AssetId::parse(format!("texture/gltf/{}", "0".repeat(64))).unwrap();
        let encoded = encode(
            &wrong,
            texture.kind,
            texture.schema_version,
            &[],
            texture.payload,
        )
        .unwrap();
        let hash = Asset::decode(&encoded).unwrap().hash;
        let directory = tempfile::tempdir().unwrap();
        let path = PathBuf::from("wrong.zasset");
        fs::write(directory.path().join(&path), encoded).unwrap();
        let error = load(directory.path(), path, hash, &JobProgress::default())
            .err()
            .expect("shared texture with a forged content ID");
        assert!(error.to_string().contains("wrong content ID"));
    }
}
