mod geometry;
mod view;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
};

use anyhow::{Result, ensure};
use eframe::egui::{self, ColorImage};
use zeph_asset::{Asset, AssetId, ContentHash, ImportedMaterial, Mesh, MeshMaterials, read_file};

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
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Mesh preview worker stopped")),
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

    fn get(&mut self, root: &Path, key: Key, generation: u64) -> Option<&mut Result<MeshPreview>> {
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
                load(&root, &path, hash, progress).map(JobResult::MeshPreview)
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
        file.kind == BrowserKind::Mesh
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
    progress: &JobProgress,
) -> Result<MeshPreview> {
    let absolute = project_root(root)?.join(path);
    check_regular(&absolute)?;
    let bytes = read_file(&absolute)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(asset.hash == hash, "Mesh changed. Refresh the browser.");
    progress.check()?;
    let mesh = Mesh::decode(&asset)?;
    drop(bytes);
    let sections = mesh.primitives().len();
    let (materials, default_sections) = mesh
        .imported_materials()
        .map_or_else(|| (Vec::new(), sections), summarize);
    let geometry = geometry::draw(&mesh, progress)?.map(Picture::new);
    let mut embedded = BTreeMap::new();
    let mut remaining_pixels = EMBEDDED_PREVIEW_PIXELS;
    let mut previews = 0;
    if let Some(materials) = mesh.imported_materials() {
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
        geometry,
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
