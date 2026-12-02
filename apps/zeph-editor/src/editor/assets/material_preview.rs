pub(super) mod geometry;
mod source;
mod view;
pub(super) use source::MapSources;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
};

use anyhow::{Result, bail, ensure};
use eframe::egui::{self, ColorImage};
use zeph_asset::{
    Asset, AssetId, AssetKind, ContentHash, ImportedMaterial, Mesh, MeshMaterials, SkinAsset,
    read_file,
};

use super::{
    AssetBrowser, BrowserKind,
    jobs::{Job, JobKind, JobProgress, JobResult, check_regular, project_root},
    thumbnail,
};

const EMBEDDED_PREVIEW_PIXELS: u64 = 16 * 1024 * 1024;
const EMBEDDED_PREVIEWS: usize = 24;

#[derive(Default)]
pub(super) struct Preview {
    pub tab_open: bool,
    pub needs_thumbnail: bool,
    pub awaiting_index: bool,
    pending: Option<(Key, u64, Job)>,
    loaded: Option<(Key, Result<MeshPreview>)>,
    failure_generation: u64,
}

#[derive(PartialEq, Eq)]
struct Key {
    path: PathBuf,
    hash: ContentHash,
    preview_hash: ContentHash,
}

struct Picture {
    image: ColorImage,
    texture: Option<egui::TextureHandle>,
}

pub(super) struct MeshPreview {
    geometry: Option<Picture>,
    sections: usize,
    materials: Vec<Material>,
    default_sections: usize,
    embedded: BTreeMap<AssetId, Option<Picture>>,
    selected_slot: usize,
}

struct Material {
    definition: ImportedMaterial,
    sections: usize,
}

impl Picture {
    fn new(image: ColorImage) -> Self {
        Self {
            image,
            texture: None,
        }
    }

    fn source(&mut self, ui: &egui::Ui, label: &str) -> (egui::TextureId, egui::Vec2) {
        let texture = self.texture.get_or_insert_with(|| {
            ui.ctx()
                .load_texture(label, self.image.clone(), egui::TextureOptions::LINEAR)
        });
        (texture.id(), texture.size_vec2())
    }
}

impl Preview {
    pub fn invalidate(&mut self) {
        self.pending = None;
        self.loaded = None;
        self.needs_thumbnail = false;
        self.awaiting_index = true;
    }

    pub fn poll(&mut self) -> bool {
        let Some((_, _, job)) = &self.pending else {
            return false;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Model preview worker stopped")),
        };
        let (key, generation, _) = self.pending.take().expect("running mesh preview");
        self.failure_generation = generation;
        self.loaded = Some((
            key,
            result.map(|result| match result {
                JobResult::MeshPreview(preview) => preview,
                _ => unreachable!("mesh preview owns its jobs"),
            }),
        ));
        true
    }

    fn get(
        &mut self,
        root: &Path,
        key: Key,
        generation: u64,
        map_sources: MapSources,
    ) -> Option<&mut Result<MeshPreview>> {
        let cached = self.loaded.as_ref().is_some_and(|(current, result)| {
            *current == key && (result.is_ok() || self.failure_generation == generation)
        });
        if cached {
            return self.loaded.as_mut().map(|(_, preview)| preview);
        }
        if self.pending.is_none() {
            let root = root.to_owned();
            let path = key.path.clone();
            let hash = key.hash;
            if let Ok(job) = Job::start(JobKind::MeshPreview, move |progress| {
                load(&root, &path, hash, &map_sources, progress).map(JobResult::MeshPreview)
            }) {
                self.pending = Some((key, generation, job));
            }
        }
        None
    }
}

impl AssetBrowser {
    pub(super) fn mesh_preview_available(&self, number: usize) -> bool {
        let file = &self.index.files[number];
        matches!(file.kind, BrowserKind::Mesh | BrowserKind::Animation)
            && !file.source
            && file.hash.is_some()
            && file.error.is_none()
            && self.index.identity_error(number).is_none()
    }
}

fn load(
    root: &Path,
    path: &Path,
    hash: ContentHash,
    map_sources: &MapSources,
    progress: &JobProgress,
) -> Result<MeshPreview> {
    let root = project_root(root)?;
    let absolute = root.join(path);
    check_regular(&absolute)?;
    let bytes = read_file(&absolute)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(asset.hash == hash, "Model changed. Refresh the browser.");
    progress.check()?;
    let external = |id: &AssetId| map_sources.texture(&root, id);
    match asset.kind {
        AssetKind::Mesh => {
            let mesh = Mesh::decode(&asset)?;
            drop(bytes);
            preview(
                geometry::draw(&mesh, progress, external)?,
                mesh.primitives().len(),
                mesh.imported_materials(),
                progress,
            )
        }
        AssetKind::Animation => {
            let skin = SkinAsset::decode(&asset)?;
            drop(bytes);
            let surfaces = skin.surfaces();
            preview(
                geometry::draw_skin(&skin, progress, external)?,
                surfaces.map_or(1, |surfaces| surfaces.primitives.len()),
                surfaces.and_then(|surfaces| surfaces.materials.as_ref()),
                progress,
            )
        }
        _ => bail!("Asset has no model preview"),
    }
}

fn preview(
    geometry: Option<ColorImage>,
    sections: usize,
    table: Option<&MeshMaterials>,
    progress: &JobProgress,
) -> Result<MeshPreview> {
    let (materials, default_sections) = table.map_or_else(|| (Vec::new(), sections), summarize);
    let mut embedded = BTreeMap::new();
    let mut remaining_pixels = EMBEDDED_PREVIEW_PIXELS;
    let mut previews = 0;
    if let Some(materials) = table {
        for (id, texture) in &materials.textures {
            progress.check()?;
            let [width, height] = texture.dimensions();
            let pixels = u64::from(width) * u64::from(height);
            let picture = if previews < EMBEDDED_PREVIEWS && remaining_pixels >= pixels {
                remaining_pixels -= pixels;
                previews += 1;
                thumbnail::sample(texture, progress).ok().map(Picture::new)
            } else {
                None
            };
            embedded.insert(id.clone(), picture);
        }
    }
    progress.check()?;
    Ok(MeshPreview {
        geometry: geometry.map(Picture::new),
        sections,
        materials,
        default_sections,
        embedded,
        selected_slot: 0,
    })
}

fn summarize(table: &MeshMaterials) -> (Vec<Material>, usize) {
    let mut materials: Vec<_> = table
        .materials
        .iter()
        .cloned()
        .map(|definition| Material {
            definition,
            sections: 0,
        })
        .collect();
    let mut default_sections = 0;
    for slot in &table.primitive_materials {
        if let Some(slot) = slot {
            materials[usize::from(*slot)].sections += 1;
        } else {
            default_sections += 1;
        }
    }
    (materials, default_sections)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an externally cooked Kenney Male C asset"]
    fn model_preview_loads_kenney_material_and_embedded_map() -> Result<()> {
        let path = PathBuf::from(
            std::env::var_os("ZEPH_MODEL_PREVIEW_TEST_ASSET").expect("cooked Kenney Male C path"),
        );
        let bytes = read_file(&path)?;
        let asset = Asset::decode(&bytes)?;
        let progress = JobProgress::default();
        let preview = load(
            path.parent().unwrap(),
            Path::new(path.file_name().unwrap()),
            asset.hash,
            &MapSources::default(),
            &progress,
        )?;
        assert_eq!(preview.sections, 2);
        assert_eq!(
            preview.materials[0].definition.name.as_deref(),
            Some("colormap")
        );
        assert_eq!(preview.materials[0].sections, 2);
        let id = preview.materials[0]
            .definition
            .base_color_texture
            .as_ref()
            .unwrap();
        let map = preview.embedded[id].as_ref().unwrap();
        let geometry = preview.geometry.unwrap();
        for (role, image) in [
            ("geometry", geometry.image),
            ("embedded map", map.image.clone()),
        ] {
            let chromatic = image
                .pixels
                .iter()
                .filter(|pixel| {
                    let [r, g, b, a] = pixel.to_array();
                    a == 255 && r.max(g).max(b) - r.min(g).min(b) >= 30
                })
                .count();
            println!(
                "{role}: {:?} · {chromatic} chromatic opaque pixels",
                image.size
            );
            assert!(
                chromatic > 800,
                "expected visible material colors in {role}"
            );
        }
        Ok(())
    }
}
