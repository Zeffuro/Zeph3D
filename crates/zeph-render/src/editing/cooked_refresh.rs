use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    mem,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{
    AssetId, AssetKind, ContentHash, CookedAssetDir, EnvironmentMap, Mesh, MeshMaterials,
    SkinAsset, Texture, embedded_texture_id, is_shared_gltf_texture_id,
};

use crate::{
    Geometry, Project, Scene,
    hybrid::SpriteTexture,
    material_detail::MeshGeometryCache,
    presenter::MeshLods,
    runtime_ui::typefaces::{LoadedTypeface, read_typeface},
    skinned::skin_materials,
};

use super::{Change, EditSession};

mod validation;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct PreparedCookedRefresh {
    root: PathBuf,
    meshes: BTreeMap<AssetId, MeshSlot>,
    animations: BTreeMap<AssetId, Arc<SkinAsset>>,
    textures: BTreeMap<AssetId, (Texture, Arc<SpriteTexture>)>,
    shared: BTreeMap<AssetId, (ContentHash, Texture)>,
    environments: BTreeMap<AssetId, Arc<EnvironmentMap>>,
    fonts: BTreeMap<AssetId, Arc<LoadedTypeface>>,
}

impl PreparedCookedRefresh {
    pub fn load(asset_root: &Path, assets: impl IntoIterator<Item = AssetId>) -> Result<Self> {
        let directory = CookedAssetDir::open(asset_root)?;
        let mut prepared = Self {
            root: directory.directory().to_owned(),
            meshes: BTreeMap::new(),
            animations: BTreeMap::new(),
            textures: BTreeMap::new(),
            shared: BTreeMap::new(),
            environments: BTreeMap::new(),
            fonts: BTreeMap::new(),
        };
        for id in assets.into_iter().collect::<BTreeSet<_>>() {
            prepared.load_one(&directory, id)?;
        }
        Ok(prepared)
    }

    fn load_one(&mut self, directory: &CookedAssetDir, id: AssetId) -> Result<()> {
        match directory.kind(&id)? {
            AssetKind::Mesh => {
                let mesh = directory.load_mesh(&id)?;
                for dependency in mesh.shared_texture_dependencies() {
                    let (hash, _) = match self.shared.entry(dependency.id.clone()) {
                        std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                        std::collections::btree_map::Entry::Vacant(slot) => slot
                            .insert((dependency.hash, directory.load_shared_texture(dependency)?)),
                    };
                    ensure!(
                        *hash == dependency.hash,
                        "mesh {id} shared texture {} has a stale dependency hash",
                        dependency.id
                    );
                }
                if let Some(materials) = mesh.imported_materials() {
                    for material in &materials.materials {
                        for (role, texture, srgb) in material.texture_roles() {
                            if let Some(texture) = texture
                                && let Some((_, pixels)) = self.shared.get(texture)
                            {
                                ensure!(
                                    pixels.srgb() == srgb,
                                    "mesh {id} {role} texture {texture} has the wrong transfer function"
                                );
                            }
                        }
                    }
                }
                self.meshes.insert(id, MeshSlot::new(mesh));
            }
            AssetKind::Animation => {
                self.animations
                    .insert(id.clone(), directory.load_skin(&id)?.into());
            }
            AssetKind::Texture => {
                let texture = directory.load_texture(&id)?;
                let sprite = SpriteTexture::new(&texture)
                    .with_context(|| format!("prepare picking data for texture {id}"))?;
                self.textures.insert(id, (texture, Arc::new(sprite)));
            }
            AssetKind::Environment => {
                self.environments
                    .insert(id.clone(), directory.load_environment(&id)?.into());
            }
            AssetKind::Font => {
                self.fonts
                    .insert(id.clone(), read_typeface(directory, &id, None)?);
            }
        }
        Ok(())
    }

    fn retain_resident(&mut self, session: &EditSession) -> Result<()> {
        let project = &session.project;
        for id in self
            .meshes
            .keys()
            .chain(self.animations.keys())
            .chain(self.environments.keys())
            .chain(self.fonts.keys())
        {
            ensure!(
                !project.textures.contains_key(id),
                "asset {id} is not a texture"
            );
        }
        self.meshes.retain(|id, slot| {
            project
                .mesh_ids
                .get(id)
                .is_some_and(|&index| project.meshes[index as usize] != slot.base.0)
        });
        self.animations.retain(|id, skin| {
            project.animation_asset(id).is_some_and(|loaded| loaded != skin.as_ref())
                || session.saved_scenes().any(|scene| {
                    matches!(&scene.geometry, Geometry::Skinned(saved)
                        if &saved.asset == id && saved.loaded.as_deref().is_some_and(|loaded| loaded != skin.as_ref()))
                })
        });
        self.textures.retain(|id, (texture, _)| {
            project
                .textures
                .get(id)
                .is_some_and(|loaded| loaded != texture)
        });
        self.environments.retain(|id, map| {
            project
                .environments
                .get(id)
                .is_some_and(|loaded| loaded != map)
        });
        self.fonts.retain(|id, font| {
            project
                .ui_typefaces
                .get(id)
                .is_some_and(|loaded| loaded.hash != font.hash)
        });
        Ok(())
    }

    fn changes(&self, project: &Project) -> Result<CacheChanges> {
        let mut changes = CacheChanges::default();
        for (id, (replacement, _)) in &self.textures {
            let loaded = &project.textures[id];
            ensure!(
                !is_shared_gltf_texture_id(id) || embedded_texture_id(loaded.ktx2()) != *id,
                "texture {id} is pinned to its original content by imported materials"
            );
            changes
                .textures
                .insert(id.clone(), Some(replacement.clone()));
        }
        for (id, slot) in &self.meshes {
            changes.stage_embedded(project, id, slot.base.0.imported_materials())?;
            for dependency in slot.base.0.shared_texture_dependencies() {
                let (hash, texture) = &self.shared[&dependency.id];
                ensure!(
                    project
                        .shared_texture_hashes
                        .get(&dependency.id)
                        .is_none_or(|loaded| loaded == hash),
                    "mesh {id} shared texture {} conflicts with a loaded dependency",
                    dependency.id
                );
                changes.stage_texture(project, id, &dependency.id, texture)?;
                changes
                    .shared_hashes
                    .insert(dependency.id.clone(), Some(*hash));
            }
        }
        for (id, skin) in &self.animations {
            changes.stage_embedded(project, id, skin_materials(skin))?;
            if project.entity_skins.contains_key(id) {
                changes
                    .entity_skins
                    .insert(id.clone(), Some(Arc::clone(skin)));
            }
            if project.root_motion_sources.contains_key(id) {
                changes
                    .root_motion
                    .insert(id.clone(), Some(Arc::clone(skin)));
            }
        }
        changes.environments.extend(
            self.environments
                .iter()
                .map(|(id, map)| (id.clone(), Some(Arc::clone(map)))),
        );
        changes.fonts.extend(
            self.fonts
                .iter()
                .map(|(id, font)| (id.clone(), Some(Arc::clone(font)))),
        );
        Ok(changes)
    }

    fn rebind_scene(&self, scene: &mut Scene) {
        match &mut scene.geometry {
            Geometry::Skinned(current) => {
                if let Some(skin) = self.animations.get(&current.asset) {
                    current.loaded = Some(Arc::clone(skin));
                }
            }
            Geometry::Hybrid(hybrid) => {
                if let Some((_, sprite)) = self.textures.get(&hybrid.texture) {
                    hybrid.pick_texture = Some(Arc::clone(sprite));
                }
            }
            _ => {}
        }
    }
}

impl EditSession {
    pub fn apply_cooked_refresh(&mut self, mut prepared: PreparedCookedRefresh) -> Result<bool> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        let root = self.project.cooked_asset_root.as_deref();
        ensure!(
            root == Some(prepared.root.as_path())
                || cfg!(windows)
                    && root
                        .and_then(Path::to_str)
                        .zip(prepared.root.to_str())
                        .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right)),
            "cooked refresh belongs to a different project"
        );
        prepared.retain_resident(self)?;
        if prepared.meshes.is_empty()
            && prepared.animations.is_empty()
            && prepared.textures.is_empty()
            && prepared.environments.is_empty()
            && prepared.fonts.is_empty()
        {
            return Ok(false);
        }
        let mut caches = prepared.changes(&self.project)?;
        caches.meshes = mem::take(&mut prepared.meshes);
        let validation =
            validation::Constraints::new(&prepared, caches.meshes.keys().cloned().collect());
        caches.swap(&mut self.project);
        let mut retired = caches.retired_textures(self, &prepared);
        if let Err(error) = validation.validate(self, &mut retired) {
            caches.swap(&mut self.project);
            return Err(error);
        }
        for id in retired {
            self.project.textures.remove(&id);
            self.project.shared_texture_hashes.remove(&id);
        }
        for scene in &mut self.project.scenes {
            prepared.rebind_scene(scene);
        }
        for change in self
            .undo
            .iter_mut()
            .chain(&mut self.redo)
            .flat_map(|entry| &mut entry.changes)
        {
            if let Some(scene) = saved_scene_mut(change) {
                prepared.rebind_scene(scene);
            }
        }
        self.project.motion_source = Default::default();
        Ok(true)
    }

    fn saved_scenes(&self) -> impl Iterator<Item = &Scene> {
        self.undo
            .iter()
            .chain(&self.redo)
            .flat_map(|entry| &entry.changes)
            .filter_map(|change| match change {
                Change::AppendedScene(_, Some(scene)) | Change::ConvertedScene(_, scene) => {
                    Some(scene.as_ref())
                }
                _ => None,
            })
    }
}

fn saved_scene_mut(change: &mut Change) -> Option<&mut Scene> {
    match change {
        Change::AppendedScene(_, Some(scene)) | Change::ConvertedScene(_, scene) => {
            Some(scene.as_mut())
        }
        _ => None,
    }
}

#[derive(Default)]
struct CacheChanges {
    meshes: BTreeMap<AssetId, MeshSlot>,
    textures: BTreeMap<AssetId, Option<Texture>>,
    shared_hashes: BTreeMap<AssetId, Option<ContentHash>>,
    entity_skins: BTreeMap<AssetId, Option<Arc<SkinAsset>>>,
    root_motion: BTreeMap<AssetId, Option<Arc<SkinAsset>>>,
    environments: BTreeMap<AssetId, Option<Arc<EnvironmentMap>>>,
    fonts: BTreeMap<AssetId, Option<Arc<LoadedTypeface>>>,
}

impl CacheChanges {
    fn retired_textures(
        &self,
        session: &EditSession,
        prepared: &PreparedCookedRefresh,
    ) -> BTreeSet<AssetId> {
        let mut retired = BTreeSet::new();
        for slot in self.meshes.values() {
            retired.extend(mesh_texture_ids(&slot.base.0).cloned());
        }
        let replaced_scenes = session.project.scenes.iter().chain(session.saved_scenes());
        let old_scene_skins = replaced_scenes
            .filter_map(scene_skin)
            .filter_map(|(id, skin)| prepared.animations.contains_key(id).then_some(skin));
        let old_cached_skins = self
            .entity_skins
            .values()
            .chain(self.root_motion.values())
            .filter_map(Option::as_deref);
        for skin in old_scene_skins.chain(old_cached_skins) {
            retired.extend(skin_texture_ids(skin).cloned());
        }
        if retired.is_empty() {
            return retired;
        }
        let project = &session.project;
        let resident_meshes = project
            .mesh_ids
            .values()
            .map(|&index| &project.meshes[index as usize]);
        for id in resident_meshes.flat_map(mesh_texture_ids) {
            retired.remove(id);
        }
        let resident_skins = project
            .entity_skins
            .values()
            .chain(project.root_motion_sources.values())
            .map(Arc::as_ref);
        let resident_scene_skins = project
            .scenes
            .iter()
            .chain(session.saved_scenes())
            .filter_map(scene_skin)
            .map(|(id, skin)| prepared.animations.get(id).map_or(skin, Arc::as_ref));
        for id in resident_skins
            .chain(resident_scene_skins)
            .flat_map(skin_texture_ids)
        {
            retired.remove(id);
        }
        retired
    }

    fn stage_embedded(
        &mut self,
        project: &Project,
        asset: &AssetId,
        materials: Option<&MeshMaterials>,
    ) -> Result<()> {
        if let Some(materials) = materials {
            for (id, texture) in &materials.textures {
                self.stage_texture(project, asset, id, texture)?;
            }
        }
        Ok(())
    }

    fn stage_texture(
        &mut self,
        project: &Project,
        asset: &AssetId,
        id: &AssetId,
        texture: &Texture,
    ) -> Result<()> {
        let loaded = self
            .textures
            .get(id)
            .and_then(Option::as_ref)
            .or_else(|| project.textures.get(id));
        ensure!(
            loaded.is_none_or(|loaded| loaded == texture),
            "asset {asset} requires different content for loaded texture {id}"
        );
        if loaded.is_none() {
            self.textures.insert(id.clone(), Some(texture.clone()));
        }
        Ok(())
    }

    fn swap(&mut self, project: &mut Project) {
        swap_mesh_slots(project, &mut self.meshes);
        swap_map(&mut project.textures, &mut self.textures);
        swap_map(&mut project.shared_texture_hashes, &mut self.shared_hashes);
        swap_map(&mut project.entity_skins, &mut self.entity_skins);
        swap_map(&mut project.root_motion_sources, &mut self.root_motion);
        swap_map(&mut project.environments, &mut self.environments);
        swap_map(&mut project.ui_typefaces, &mut self.fonts);
    }
}

fn mesh_texture_ids(mesh: &Mesh) -> impl Iterator<Item = &AssetId> {
    mesh.shared_texture_dependencies()
        .iter()
        .map(|dependency| &dependency.id)
        .chain(
            mesh.imported_materials()
                .into_iter()
                .flat_map(|materials| materials.textures.keys()),
        )
}

fn skin_texture_ids(skin: &SkinAsset) -> impl Iterator<Item = &AssetId> {
    skin_materials(skin)
        .into_iter()
        .flat_map(|materials| materials.textures.keys())
}

fn scene_skin(scene: &Scene) -> Option<(&AssetId, &SkinAsset)> {
    let Geometry::Skinned(skin) = &scene.geometry else {
        return None;
    };
    Some((&skin.asset, skin.loaded.as_deref()?))
}

fn swap_map<T>(cache: &mut HashMap<AssetId, T>, updates: &mut BTreeMap<AssetId, Option<T>>) {
    for (id, value) in updates {
        *value = match (cache.entry(id.clone()), value.take()) {
            (Entry::Occupied(slot), None) => Some(slot.remove()),
            (Entry::Occupied(mut slot), Some(value)) => Some(slot.insert(value)),
            (Entry::Vacant(slot), Some(value)) => {
                slot.insert(value);
                None
            }
            (Entry::Vacant(_), None) => None,
        };
    }
}

#[derive(Debug)]
struct MeshSlot {
    base: (Mesh, MeshGeometryCache),
    levels: Vec<(Mesh, MeshGeometryCache)>,
}

impl MeshSlot {
    fn new(mesh: Mesh) -> Self {
        let levels = (0..mesh.lods().len())
            .map(|index| {
                (
                    mesh.lod_variant(index).expect("validated mesh LOD"),
                    MeshGeometryCache::default(),
                )
            })
            .collect();
        Self {
            base: (mesh, MeshGeometryCache::default()),
            levels,
        }
    }
}

fn swap_mesh_slots(project: &mut Project, updates: &mut BTreeMap<AssetId, MeshSlot>) {
    if updates.is_empty() {
        return;
    }
    // LOD ranges are contiguous, so replacing a mesh may shift the slots that follow it.
    let mut order = project.mesh_ids.iter_mut().collect::<Vec<_>>();
    order.sort_unstable_by_key(|(_, index)| **index);
    let mut old = mem::take(&mut project.meshes)
        .into_iter()
        .zip(mem::take(&mut project.mesh_geometry));
    project.meshes.reserve(old.len());
    project.mesh_geometry.reserve(old.len());
    project.mesh_lods.clear();
    for (id, index) in order {
        let base = old.next().expect("registered mesh slot");
        let levels = old.by_ref().take(base.0.lods().len());
        let replacement = updates.get_mut(id);
        *index = project.meshes.len() as u32;
        if let Some(replacement) = replacement {
            let original = MeshSlot {
                base,
                levels: levels.collect(),
            };
            let new = mem::replace(replacement, original);
            push_mesh(
                &mut project.meshes,
                &mut project.mesh_geometry,
                &mut project.mesh_lods,
                new.base,
                new.levels,
            );
        } else {
            push_mesh(
                &mut project.meshes,
                &mut project.mesh_geometry,
                &mut project.mesh_lods,
                base,
                levels,
            );
        }
    }
    debug_assert_eq!(old.len(), 0);
}

fn push_mesh(
    meshes: &mut Vec<Mesh>,
    mesh_geometry: &mut Vec<MeshGeometryCache>,
    lods: &mut Vec<MeshLods>,
    (mesh, geometry): (Mesh, MeshGeometryCache),
    levels: impl IntoIterator<Item = (Mesh, MeshGeometryCache)>,
) {
    lods.push(MeshLods::new(&mesh, meshes.len() as u32));
    meshes.push(mesh);
    mesh_geometry.push(geometry);
    for (level, geometry) in levels {
        meshes.push(level);
        mesh_geometry.push(geometry);
        lods.push(MeshLods::default());
    }
}
