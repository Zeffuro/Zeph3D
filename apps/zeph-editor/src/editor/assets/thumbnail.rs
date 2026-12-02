use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use eframe::egui::{self, ColorImage};
use zeph_asset::{
    Asset, AssetId, AssetKind, ContentHash, Mesh, SkinAsset, Texture, embedded_texture_id,
    is_shared_gltf_texture_id, read_file,
};

use super::{
    AssetBrowser, BrowserKind, THUMBNAILS,
    grid::type_icon,
    jobs::{Job, JobKind, JobProgress, JobResult, check_regular, project_root},
    material_preview::{MapSources, geometry},
};

const SIDE: u32 = 96;
const ATLAS_SIDE: u32 = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ThumbnailSize {
    Standard,
    Atlas,
}

pub(super) struct Thumbnail {
    pub path: PathBuf,
    pub hash: ContentHash,
    pub image: ColorImage,
    pub srgb: bool,
    pub size: ThumbnailSize,
}

pub(super) struct Request {
    pub path: PathBuf,
    pub preview_hash: ContentHash,
    hash: ContentHash,
    size: ThumbnailSize,
    maps: MapSources,
}

pub(super) fn load(root: &Path, request: Request, progress: &JobProgress) -> Result<Thumbnail> {
    progress.check()?;
    let Request {
        path,
        preview_hash,
        hash,
        size,
        maps,
    } = request;
    let root = project_root(root)?;
    let absolute = root.join(&path);
    check_regular(&absolute)?;
    let bytes = read_file(&absolute)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(asset.hash == hash, "Asset changed. Refresh the browser.");
    progress.check()?;
    let external = |id: &AssetId| maps.texture(&root, id);
    let (image, srgb) = match asset.kind {
        AssetKind::Texture => {
            let texture = Texture::decode(&asset)?;
            ensure!(
                !is_shared_gltf_texture_id(&asset.id)
                    || embedded_texture_id(texture.ktx2()) == asset.id,
                "Shared texture has the wrong content ID"
            );
            let side = match size {
                ThumbnailSize::Standard => SIDE,
                ThumbnailSize::Atlas => ATLAS_SIDE,
            };
            (sample_at(&texture, side, progress)?, texture.srgb())
        }
        AssetKind::Mesh => (
            geometry::draw(&Mesh::decode(&asset)?, progress, external)?
                .context("Mesh preview unavailable")?,
            false,
        ),
        AssetKind::Animation => (
            geometry::draw_skin(&SkinAsset::decode(&asset)?, progress, external)?
                .context("Animation preview unavailable")?,
            false,
        ),
        _ => anyhow::bail!("Asset preview unavailable"),
    };
    Ok(Thumbnail {
        path,
        hash: preview_hash,
        image,
        srgb,
        size,
    })
}

pub(super) fn sample(texture: &Texture, progress: &JobProgress) -> Result<ColorImage> {
    sample_at(texture, SIDE, progress)
}

fn sample_at(texture: &Texture, limit: u32, progress: &JobProgress) -> Result<ColorImage> {
    progress.check()?;
    let pixels = texture.transcode(false)?;
    progress.check()?;
    let [width, height] = texture.dimensions();
    let side = width.max(height);
    let level = (0..pixels.mips.len())
        .take_while(|level| (side >> level) >= limit)
        .last()
        .unwrap_or(0);
    let source_width = (width >> level).max(1) as usize;
    let source_height = (height >> level).max(1) as usize;
    let scale =
        |axis| ((u64::from(axis) * u64::from(limit) / u64::from(side)) as u32).clamp(1, axis);
    let width = scale(width) as usize;
    let height = scale(height) as usize;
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

impl ThumbnailEntry {
    pub(super) fn display(&mut self, ui: &egui::Ui) -> (egui::TextureId, egui::Vec2) {
        let texture = self.texture.get_or_insert_with(|| {
            let options = match self.thumbnail.size {
                ThumbnailSize::Standard => egui::TextureOptions::LINEAR,
                ThumbnailSize::Atlas => egui::TextureOptions::NEAREST,
            };
            ui.ctx().load_texture(
                self.thumbnail.path.display().to_string(),
                self.thumbnail.image.clone(),
                options,
            )
        });
        (texture.id(), texture.size_vec2())
    }
}

pub(super) fn thumbnail_texture(
    ui: &egui::Ui,
    thumbnails: &mut VecDeque<ThumbnailEntry>,
    path: &Path,
    hash: ContentHash,
) -> Option<(egui::TextureId, egui::Vec2)> {
    let index = thumbnails
        .iter()
        .position(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)?;
    let entry = thumbnails.remove(index).expect("existing thumbnail");
    thumbnails.push_back(entry);
    Some(
        thumbnails
            .back_mut()
            .expect("existing thumbnail")
            .display(ui),
    )
}

impl AssetBrowser {
    pub fn visual_thumbnail(
        &self,
        ui: &mut egui::Ui,
        asset: Option<&AssetId>,
        kind: Option<BrowserKind>,
    ) -> egui::Response {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 84.0), egui::Sense::hover());
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4, ui.visuals().faint_bg_color);
        let image = asset
            .and_then(|asset| self.index.cooked_row(asset))
            .and_then(|row| {
                let (path, hash) = self.row_thumbnail_key(row)?;
                let image = thumbnail_texture(ui, &mut self.thumbnails.borrow_mut(), path, hash);
                if image.is_none() && self.grid_thumbnail_missing(row) {
                    self.start_grid_thumbnail(row);
                    self.repaint_thumbnails(ui.ctx(), true);
                }
                image
            });
        if let Some((texture, size)) = image {
            let scale = ((rect.width() - 8.0).max(0.0) / size.x).min(76.0 / size.y);
            painter.image(
                texture,
                egui::Rect::from_center_size(rect.center(), size * scale),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else if let Some(kind) = kind {
            type_icon(
                &painter,
                rect.center(),
                kind,
                egui::Stroke::new(1.4, ui.visuals().weak_text_color()),
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop an asset",
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().weak_text_color(),
            );
        }
        response.on_hover_text("Drop a compatible asset here to assign it")
    }

    pub(super) fn thumbnail_key(&self) -> Option<(&Path, ContentHash)> {
        let row = self.selected_index()?;
        (self.index.files[row].kind == BrowserKind::Texture)
            .then(|| self.row_thumbnail_key(row))
            .flatten()
    }

    pub(super) fn row_thumbnail_key(&self, row: usize) -> Option<(&Path, ContentHash)> {
        let file = &self.index.files[row];
        if file.source
            || !matches!(
                file.kind,
                BrowserKind::Texture | BrowserKind::Mesh | BrowserKind::Animation
            )
            || file.error.is_some()
            || self.index.identity_error(row).is_some()
        {
            return None;
        }
        Some((&file.path, self.model_preview_hash(row, file.hash?)))
    }

    pub(super) fn thumbnail_request(&self, row: usize, size: ThumbnailSize) -> Option<Request> {
        let (path, preview_hash) = self.row_thumbnail_key(row)?;
        Some(Request {
            path: path.to_owned(),
            preview_hash,
            hash: self.index.files[row].hash?,
            size,
            maps: self.model_map_sources(row),
        })
    }

    pub(super) fn cache_thumbnail(&mut self, thumbnail: Thumbnail) {
        if thumbnail.size == ThumbnailSize::Atlas {
            *self.atlas_thumbnail.get_mut() = Some(ThumbnailEntry {
                thumbnail,
                texture: None,
            });
            return;
        }
        let thumbnails = self.thumbnails.get_mut();
        if thumbnails.iter().any(|entry| {
            entry.thumbnail.path == thumbnail.path && entry.thumbnail.hash == thumbnail.hash
        }) {
            return;
        }
        if thumbnails.len() == THUMBNAILS {
            thumbnails.pop_front();
        }
        thumbnails.push_back(ThumbnailEntry {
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
        if self.grid_thumbnails.borrow().pending_for(path, hash) {
            return;
        }
        let mut thumbnails = self.thumbnails.borrow_mut();
        if let Some(slot) = thumbnails
            .iter()
            .position(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)
        {
            let cached = thumbnails.remove(slot).expect("existing thumbnail");
            thumbnails.push_back(cached);
            return;
        }
        drop(thumbnails);
        if self
            .attempted_thumbnail
            .as_ref()
            .is_some_and(|(previous, expected)| previous == path && *expected == hash)
        {
            return;
        }
        let Some(request) = self
            .selected_index()
            .and_then(|row| self.thumbnail_request(row, ThumbnailSize::Standard))
        else {
            return;
        };
        self.attempted_thumbnail = Some((request.path.clone(), hash));
        let root = self.root.clone();
        match Job::start(JobKind::Thumbnail, move |progress| {
            Ok(JobResult::Thumbnail(load(&root, request, progress)?))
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
        let error = load(
            directory.path(),
            Request {
                path,
                hash,
                preview_hash: hash,
                size: ThumbnailSize::Standard,
                maps: Default::default(),
            },
            &JobProgress::default(),
        )
        .err()
        .expect("shared texture with a forged content ID");
        assert!(error.to_string().contains("wrong content ID"));
    }
}
