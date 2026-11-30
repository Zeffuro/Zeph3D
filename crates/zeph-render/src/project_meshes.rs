use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_asset::{AssetId, CookedAssetDir, Mesh, MeshMaterials, SkinAsset, Texture};
use zeph_rhi::{MAX_AUTHORED_INDEX_COUNT, MAX_LIGHTING_VERTICES, MAX_VERTICES};

use crate::{
    Entity, Geometry, PrefabLibrary, Project,
    entity_scene::{EntityScene, EntityVisual},
    geometry::{CUBE_VERTICES, QUAD_VERTICES},
    material_library::PendingMeshTextures,
};

mod indexed_budget;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthoredBatching {
    Indexed,
    BelowThreshold,
    HdrDisabled,
    NoVisibleCompatibleGeometry,
    Navigation,
    Duel,
    GameComponents,
    ParticleEmitters,
    SkinnedEntities,
    ProjectedDecals,
    CharacterWithoutAvatar,
    CharacterTrial,
    TexturedAvatar,
    AvatarVertexBudget,
    CharacterRigidVisuals,
    CharacterMeshLods,
}

impl AuthoredBatching {
    pub fn label(self) -> &'static str {
        match self {
            Self::Indexed => "Authored indexed batching selected",
            Self::BelowThreshold => "Below the authored batching threshold",
            Self::HdrDisabled => "Scene HDR is disabled",
            Self::NoVisibleCompatibleGeometry => "No visible compatible geometry",
            Self::Navigation => "Navigation requires streamed geometry",
            Self::Duel => "Duel requires streamed geometry",
            Self::GameComponents => "Game components require streamed geometry",
            Self::ParticleEmitters => "Particle emitters require streamed geometry",
            Self::SkinnedEntities => "Skinned entities require streamed geometry",
            Self::ProjectedDecals => "Active projected decals require streamed geometry",
            Self::CharacterWithoutAvatar => "Character lacks a root-motion avatar",
            Self::CharacterTrial => "Character trial requires streamed geometry",
            Self::TexturedAvatar => "Textured character avatar requires streamed geometry",
            Self::AvatarVertexBudget => {
                "Character avatar and terrain exceed the mixed vertex budget"
            }
            Self::CharacterRigidVisuals => {
                "Rigid visuals attached to the character require streamed geometry"
            }
            Self::CharacterMeshLods => "Mesh LODs in character scenes require streamed geometry",
        }
    }
}

#[derive(Default)]
pub(crate) struct PendingEntityAssets {
    meshes: BTreeMap<AssetId, Mesh>,
    shared_mesh_textures: PendingMeshTextures,
    skins: BTreeMap<AssetId, Arc<SkinAsset>>,
    decals: BTreeMap<AssetId, Texture>,
}

impl PendingEntityAssets {
    pub(crate) fn prepare_decals<'a>(
        &mut self,
        project: &Project,
        ids: impl IntoIterator<Item = &'a AssetId>,
    ) -> Result<()> {
        if let Some(directory) = &project.cooked_asset_root {
            let mut missing = Vec::new();
            for id in ids {
                if let Some(texture) = project
                    .textures
                    .get(id)
                    .or_else(|| self.shared_mesh_textures.get(id))
                {
                    validate_decal_color_space(id, texture)?;
                } else if !self.decals.contains_key(id) {
                    missing.push(id);
                }
            }
            if !missing.is_empty() {
                self.decals.extend(
                    project.read_decal_textures(&CookedAssetDir::open(directory)?, missing)?,
                );
            }
        }
        Ok(())
    }

    pub(crate) fn prepare_meshes<'a>(
        &mut self,
        project: &Project,
        ids: impl IntoIterator<Item = &'a AssetId>,
    ) -> Result<()> {
        let mut directory = None;
        for id in ids {
            if !project.manifest_mesh_ids.contains(id)
                && let Entry::Vacant(slot) = self.meshes.entry(id.clone())
            {
                if directory.is_none() {
                    directory = Some(project.edit_mesh_directory(id)?);
                }
                let directory = directory.as_ref().unwrap();
                let mesh = checked_mesh(directory, id)?;
                self.shared_mesh_textures
                    .prepare(project, directory, id, &mesh)?;
                slot.insert(mesh);
            }
        }
        Ok(())
    }

    pub(crate) fn prepare_skins<'a>(
        &mut self,
        project: &Project,
        ids: impl IntoIterator<Item = &'a AssetId>,
    ) -> Result<()> {
        for id in ids {
            if project.entity_skins.contains_key(id) {
                continue;
            }
            if project.cooked_asset_root.is_none() {
                ensure!(
                    project.manifest_animation_ids.contains(id),
                    "unknown animation asset {id} in a manifest-only session"
                );
            } else if let Entry::Vacant(slot) = self.skins.entry(id.clone()) {
                slot.insert(project.load_animation_asset(id)?);
            }
        }
        Ok(())
    }

    pub(crate) fn validate_textures(
        &self,
        project: &Project,
        avatar: Option<(&AssetId, &SkinAsset)>,
    ) -> Result<()> {
        let materials = self
            .meshes
            .iter()
            .map(|(id, mesh)| (id, mesh.imported_materials()))
            .chain(
                self.skins
                    .iter()
                    .map(|(id, skin)| (id, crate::skinned::skin_materials(skin))),
            )
            .chain(avatar.map(|(id, skin)| (id, crate::skinned::skin_materials(skin))));
        let staged = self.decals.iter().chain(self.shared_mesh_textures.iter());
        validate_pending_textures(project, materials, staged)
    }

    pub(crate) fn register(self, project: &mut Project) {
        self.shared_mesh_textures.register(project);
        project.textures.extend(self.decals);
        for (id, mesh) in self.meshes {
            project.register_edit_mesh(id, mesh);
        }
        for (id, skin) in self.skins {
            project.register_entity_skin(id, skin);
        }
    }
}

fn validate_pending_textures<'a>(
    project: &Project,
    assets: impl IntoIterator<Item = (&'a AssetId, Option<&'a MeshMaterials>)>,
    staged: impl IntoIterator<Item = (&'a AssetId, &'a Texture)>,
) -> Result<()> {
    let mut pending = BTreeMap::new();
    for (id, texture) in staged {
        ensure!(
            *pending.entry(id).or_insert(texture) == texture,
            "texture {id} differs between staged assets"
        );
    }
    for (asset, materials) in assets {
        project.validate_embedded_textures(asset, materials)?;
        if let Some(materials) = materials {
            for (id, texture) in &materials.textures {
                let existing = pending.entry(id).or_insert(texture);
                ensure!(
                    *existing == texture,
                    "asset {asset} embeds texture {id} with different content from another edited asset"
                );
            }
        }
    }
    Ok(())
}

pub(super) fn validate_decal_color_space(id: &AssetId, texture: &Texture) -> Result<()> {
    ensure!(texture.srgb(), "projected decal texture {id} must be sRGB");
    Ok(())
}

impl Project {
    pub(super) fn read_decal_textures<'a>(
        &self,
        assets: &CookedAssetDir,
        ids: impl IntoIterator<Item = &'a AssetId>,
    ) -> Result<BTreeMap<AssetId, Texture>> {
        let mut textures = BTreeMap::new();
        for id in ids {
            if let Some(texture) = self.textures.get(id) {
                validate_decal_color_space(id, texture)?;
            } else if let Entry::Vacant(slot) = textures.entry(id.clone()) {
                let texture = assets
                    .load_texture(id)
                    .with_context(|| format!("projected decal texture {id}"))?;
                validate_decal_color_space(id, &texture)?;
                slot.insert(texture);
            }
        }
        Ok(textures)
    }

    pub(super) fn load_scene_meshes(&mut self, directory: &CookedAssetDir) -> Result<()> {
        let mut assets: Vec<_> = self.manifest_mesh_ids.iter().cloned().collect();
        assets.sort_unstable();
        for asset in assets {
            if !self.mesh_ids.contains_key(&asset) {
                let mesh = checked_mesh(directory, &asset)?;
                let mut textures = PendingMeshTextures::default();
                textures.prepare(self, directory, &asset, &mesh)?;
                textures.register(self);
                self.register_mesh(asset, mesh);
            }
        }
        for scene in &self.scenes {
            self.validate_scene_mesh_assets(scene)?;
        }
        Ok(())
    }

    pub(super) fn validate_scene_mesh_assets(&self, scene: &crate::Scene) -> Result<()> {
        match &scene.geometry {
            Geometry::MeshVisibility(grid) if !grid.additional_meshes.is_empty() => {
                crate::scene_visibility::validate_meshes(self, grid)
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
            Geometry::MeshVisibility(grid) => {
                let mesh = &self.meshes[self.mesh_ids[&grid.mesh] as usize];
                check_streamed_mesh(&grid.mesh, mesh)?;
                if grid.cooked_materials {
                    crate::scene_visibility::validate_mesh(mesh, grid.instance_count())
                        .with_context(|| format!("scene {:?}", scene.id))?;
                }
                ensure!(
                    !grid.lods || !mesh.lods().is_empty(),
                    "scene {:?} requires a mesh cooked with indexed detail levels",
                    scene.id
                );
            }
            Geometry::Hybrid(hybrid) => {
                let mesh = &self.meshes[self.mesh_ids[&hybrid.mesh] as usize];
                ensure!(
                    expanded_vertices(mesh) + hybrid.sprites.len() * QUAD_VERTICES <= MAX_VERTICES,
                    "hybrid scene {} exceeds the vertex submission limit",
                    scene.id
                );
            }
            Geometry::Mesh { asset, .. } => {
                check_streamed_mesh(asset, &self.meshes[self.mesh_ids[asset] as usize])?;
            }
            Geometry::HdrLighting(lighting) => {
                let asset = &lighting.asset;
                check_streamed_mesh(asset, &self.meshes[self.mesh_ids[asset] as usize])?;
            }
            _ => {}
        }
        Ok(())
    }

    fn edit_mesh_directory(&self, asset: &AssetId) -> Result<CookedAssetDir> {
        let directory = self
            .cooked_asset_root
            .as_deref()
            .with_context(|| format!("unknown mesh asset {asset} in a manifest-only session"))?;
        CookedAssetDir::open(directory)
    }

    fn register_edit_mesh(&mut self, asset: AssetId, mesh: Mesh) {
        self.manifest_mesh_ids.insert(asset.clone());
        self.register_mesh(asset, mesh);
    }

    fn register_mesh(&mut self, asset: AssetId, mesh: Mesh) {
        self.register_mesh_textures(&mesh);
        let base = self.meshes.len();
        let count = mesh.lods().len();
        self.mesh_ids.insert(asset, base as u32);
        self.mesh_lods
            .push(crate::presenter::MeshLods::new(&mesh, base as u32));
        self.meshes.push(mesh);
        self.mesh_tangents.push(Default::default());
        for index in 0..count {
            let level = self.meshes[base]
                .lod_variant(index)
                .expect("validated mesh LOD");
            self.meshes.push(level);
            self.mesh_tangents.push(Default::default());
            self.mesh_lods.push(Default::default());
        }
    }

    pub(crate) fn validate_package_mesh(&self, asset: &AssetId) -> Result<()> {
        let index = self.mesh_ids.get(asset).with_context(|| {
            format!(
                "package mesh asset {asset} is missing or has not been validated in this project"
            )
        })?;
        let root = self
            .cooked_asset_root
            .as_deref()
            .context("project meshes have no source directory")?;
        let directory = CookedAssetDir::open(root)?;
        let current = directory
            .load_mesh(asset)
            .with_context(|| format!("validate package mesh asset {asset}"))?;
        ensure!(
            current == self.meshes[*index as usize],
            "package mesh asset {asset} changed on disk. Reopen the project to load the new mesh"
        );
        for dependency in current.shared_texture_dependencies() {
            directory
                .load_shared_texture(dependency)
                .with_context(|| format!("validate package mesh asset {asset}"))?;
        }
        Ok(())
    }

    pub(super) fn validate_entity_scene_assets(&self) -> Result<()> {
        for (index, scene) in self.scenes.iter().enumerate() {
            if let Some(entities) = scene.entities() {
                self.validate_entity_assets(index, entities)
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_entity_assets(&self, index: usize, scene: &EntityScene) -> Result<()> {
        self.validate_entity_assets_with_pending(
            index,
            scene,
            &PendingEntityAssets::default(),
            None,
        )
    }

    pub(crate) fn validate_prefab_skins(
        &self,
        prefabs: &PrefabLibrary,
        pending: &PendingEntityAssets,
    ) -> Result<()> {
        for (id, prefab) in prefabs {
            for entity in &prefab.entities {
                self.validate_entity_skin(entity, pending)
                    .with_context(|| format!("prefab {id:?}"))?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_entity_assets_with_pending(
        &self,
        index: usize,
        scene: &EntityScene,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> Result<()> {
        self.scenes[index].validate_light_attachments_for(Some(scene))?;
        self.scenes[index]
            .cameras
            .validate_entity_targets(scene, self.scenes[index].projection)?;
        let values = self.gameplay_variables_for(Some(scene));
        crate::gameplay_variables::validate_triggers(Some(scene), &values)?;
        if self.cooked_asset_root.is_some() {
            for id in scene.entities.iter().filter_map(Entity::decal_texture) {
                ensure!(
                    self.textures.contains_key(id)
                        || pending.decals.contains_key(id)
                        || pending.shared_mesh_textures.get(id).is_some(),
                    "missing projected decal texture {id}"
                );
            }
        }
        let vertices = self.entity_vertex_count_with_pending(scene, pending, avatar)?;
        let definition = &self.scenes[index];
        self.check_entity_submission(
            definition,
            scene,
            definition.hdr(),
            vertices,
            pending,
            avatar,
        )?;
        if let Some(ui) = self.scenes[index].effective_runtime_ui()
            && let Some(document) = self.runtime_ui(ui.document())
        {
            let labels = ui.bound_hud(scene);
            let world = self.ui_world_vertices(definition, scene, vertices, pending, avatar);
            crate::runtime_ui::validate_world_budget(document, world, labels, Some((ui, &values)))?;
        }
        Ok(())
    }

    pub(crate) fn entity_vertex_count(&self, scene: &EntityScene) -> Result<usize> {
        let vertices =
            self.entity_vertex_count_with_pending(scene, &PendingEntityAssets::default(), None)?;
        check_entity_vertex_count(vertices, MAX_VERTICES)?;
        Ok(vertices)
    }

    pub(super) fn entity_ui_world_vertices(
        &self,
        definition: &crate::Scene,
        scene: &EntityScene,
    ) -> Result<usize> {
        let pending = PendingEntityAssets::default();
        let vertices = self.entity_vertex_count_with_pending(scene, &pending, None)?;
        Ok(self.ui_world_vertices(definition, scene, vertices, &pending, None))
    }

    pub(crate) fn uses_authored_indexed(&self, index: usize, scene: &EntityScene) -> Result<bool> {
        Ok(self.authored_batching(index, scene)? == AuthoredBatching::Indexed)
    }

    pub(crate) fn authored_batching(
        &self,
        index: usize,
        scene: &EntityScene,
    ) -> Result<AuthoredBatching> {
        zeph_profile::scope!("Check authored indexed budget");
        let definition = &self.scenes[index];
        let pending = PendingEntityAssets::default();
        if let Some(reason) = self.authored_indexed_blocker(scene, definition.hdr(), &pending, None)
        {
            return Ok(reason);
        }
        let vertices = self.entity_vertex_count_with_pending(scene, &pending, None)?;
        self.check_indexed_budget(scene, &pending, vertices)?;
        Ok(if indexed_submission_needed(definition, scene, vertices) {
            AuthoredBatching::Indexed
        } else if vertices == 0 {
            AuthoredBatching::NoVisibleCompatibleGeometry
        } else {
            AuthoredBatching::BelowThreshold
        })
    }

    pub fn supports_attached_local_lights(&self, scene: usize) -> bool {
        self.scenes
            .get(scene)
            .is_some_and(crate::Scene::supports_entity_hdr)
    }

    pub(crate) fn validate_entity_hdr_change(
        &self,
        index: usize,
        hdr: Option<&crate::HdrSettings>,
    ) -> Result<()> {
        let definition = &self.scenes[index];
        if let Some(scene) = definition.entities() {
            let vertices = self.entity_vertex_count_with_pending(
                scene,
                &PendingEntityAssets::default(),
                None,
            )?;
            self.check_entity_submission(
                definition,
                scene,
                hdr,
                vertices,
                &PendingEntityAssets::default(),
                None,
            )?;
        }
        Ok(())
    }

    fn entity_vertex_count_with_pending(
        &self,
        scene: &EntityScene,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> Result<usize> {
        let mut vertices = scene
            .character
            .as_ref()
            .and_then(|character| character.trial.as_ref())
            .map(|trial| crate::trial_view::trial_vertex_reserve(trial))
            .transpose()?
            .unwrap_or_default();
        if let Some(settings) = scene
            .character
            .as_ref()
            .and_then(|character| character.root_motion.as_ref())
            .filter(|root| root.avatar.is_some())
        {
            // Manifest-only validation has no decoded index counts.
            vertices += avatar
                .or_else(|| self.animation_asset(&settings.asset))
                .map_or(3, |skin| skin.indices().len());
        }
        if let Some(board) = &scene.navigation {
            vertices += crate::presenter::navigation_guide_budget(board.units.len());
            if board.bake.is_some() {
                vertices += crate::presenter::NAVIGATION_BLOCKER_GUIDE_BUDGET;
            }
            if let Some(lane) = &board.lane {
                vertices += crate::trial_view::vertex_reserve(lane.ability.targeting);
            }
        }
        if scene.duel.as_ref().is_some_and(|duel| duel.show_boxes) {
            vertices += crate::presenter::DUEL_BOX_VERTICES;
        }
        vertices += scene.particle_vertex_budget();
        let decals = scene
            .entities
            .iter()
            .filter_map(|entity| entity.components.projected_decal())
            .filter(|decal| decal.enabled && decal.opacity > 0.0 && decal.texture.is_some())
            .count();
        ensure!(
            decals <= crate::presenter::MAX_PROJECTORS,
            "entity scene supports up to {} active decal projectors",
            crate::presenter::MAX_PROJECTORS
        );
        if decals != 0 {
            vertices += crate::presenter::DECAL_VERTEX_RESERVE;
        }
        vertices += scene
            .terrain
            .as_ref()
            .map_or(0, crate::TerrainSettings::vertex_budget);
        let mut visual_for = scene.visual_resolver();
        let mut tracks = 0;
        let mut marker_count = 0;
        for entity in &scene.entities {
            self.validate_entity_skin(entity, pending)?;
            if let Some(EntityVisual::Mesh {
                material: Some(material),
                ..
            }) = &entity.visual
            {
                ensure!(
                    self.materials.contains_key(material),
                    "unknown material {material:?} for entity {:?}",
                    entity.id
                );
            }
            vertices += match visual_for(entity) {
                Some(EntityVisual::Cube) => CUBE_VERTICES,
                Some(EntityVisual::Mesh { asset, .. }) => {
                    if let Some(&index) = self.mesh_ids.get(asset) {
                        expanded_vertices(&self.meshes[index as usize])
                    } else if let Some(mesh) = pending.meshes.get(asset) {
                        expanded_vertices(mesh)
                    } else {
                        ensure!(
                            self.manifest_mesh_ids.contains(asset),
                            "unknown mesh asset {asset} for entity {:?}",
                            entity.id
                        );
                        // Manifest-only validation has no decoded index counts.
                        3
                    }
                }
                Some(EntityVisual::Skinned {
                    asset,
                    playback,
                    markers,
                }) => {
                    tracks += usize::from(!markers.is_empty());
                    marker_count += markers.len();
                    self.pending_skin(asset, pending)
                        .map_or(3, |skin| skin.indices().len())
                        + crate::particles::entity_burst_capacity(*playback, markers)
                            * QUAD_VERTICES
                }
                None => 0,
            };
        }
        ensure!(
            tracks <= 64 && marker_count <= 256,
            "entity scene supports up to 64 animation tracks and 256 total markers"
        );
        Ok(vertices)
    }

    fn pending_skin<'a>(
        &'a self,
        asset: &AssetId,
        pending: &'a PendingEntityAssets,
    ) -> Option<&'a SkinAsset> {
        pending
            .skins
            .get(asset)
            .map(Arc::as_ref)
            .or_else(|| self.animation_asset(asset))
    }

    fn validate_entity_skin(&self, entity: &Entity, pending: &PendingEntityAssets) -> Result<()> {
        if let Some(EntityVisual::Skinned {
            asset,
            playback,
            markers,
        }) = &entity.visual
        {
            if let Some(skin) = self.pending_skin(asset, pending) {
                playback
                    .validate_asset(asset, skin)
                    .with_context(|| format!("animation of entity {:?}", entity.id))?;
                crate::skinned::validate_markers(skin, markers)
                    .with_context(|| format!("animation markers of entity {:?}", entity.id))?;
            } else {
                ensure!(
                    self.cooked_asset_root.is_none() && self.manifest_animation_ids.contains(asset),
                    "unknown animation asset {asset} for entity {:?}",
                    entity.id
                );
            }
        }
        Ok(())
    }
}

pub(super) fn scene_has_trial(scene: &EntityScene) -> bool {
    scene
        .character
        .as_ref()
        .is_some_and(|character| character.trial.is_some())
}

fn expanded_vertices(mesh: &Mesh) -> usize {
    mesh.primitives()
        .iter()
        .map(|primitive| primitive.indices.len())
        .sum()
}

fn checked_mesh(directory: &CookedAssetDir, asset: &AssetId) -> Result<Mesh> {
    directory
        .load_mesh(asset)
        .with_context(|| format!("mesh asset {asset}"))
}

fn check_streamed_mesh(asset: &AssetId, mesh: &Mesh) -> Result<()> {
    ensure!(
        expanded_vertices(mesh) <= MAX_VERTICES,
        "mesh {asset} exceeds the current vertex submission limit of {MAX_VERTICES}"
    );
    Ok(())
}

fn check_entity_vertex_count(vertices: usize, limit: usize) -> Result<()> {
    ensure!(
        vertices <= limit,
        "entity scene exceeds the vertex submission limit of {limit}"
    );
    Ok(())
}

fn has_foliage_wind(scene: &EntityScene) -> bool {
    scene
        .entities
        .iter()
        .any(|entity| entity.components.foliage_wind().is_some())
}

pub(crate) fn has_foliage_density(scene: &EntityScene) -> bool {
    scene
        .entities
        .iter()
        .any(|entity| entity.components.foliage_density().is_some())
}

fn indexed_submission_needed(
    definition: &crate::Scene,
    scene: &EntityScene,
    vertices: usize,
) -> bool {
    definition.source_mesh_coordinates
        || vertices > MAX_VERTICES
        || has_foliage_wind(scene)
        || has_foliage_density(scene)
}

impl Project {
    fn ui_world_vertices(
        &self,
        definition: &crate::Scene,
        scene: &EntityScene,
        vertices: usize,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> usize {
        if indexed_submission_needed(definition, scene, vertices)
            && self.supports_authored_indexed(scene, definition.hdr(), pending, avatar)
        {
            0
        } else {
            vertices
        }
    }

    pub(crate) fn supports_authored_indexed(
        &self,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> bool {
        self.authored_indexed_blocker(scene, hdr, pending, avatar)
            .is_none()
    }

    fn authored_indexed_blocker(
        &self,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> Option<AuthoredBatching> {
        if hdr.is_none() {
            return Some(AuthoredBatching::HdrDisabled);
        }
        if scene.navigation.is_some() {
            return Some(AuthoredBatching::Navigation);
        }
        if scene.duel.is_some() {
            return Some(AuthoredBatching::Duel);
        }
        if scene.has_game_components() {
            return Some(AuthoredBatching::GameComponents);
        }
        if !scene.particle_emitters.is_empty() {
            return Some(AuthoredBatching::ParticleEmitters);
        }
        let mut visual_for = scene.visual_resolver();
        for entity in &scene.entities {
            if matches!(visual_for(entity), Some(EntityVisual::Skinned { .. })) {
                return Some(AuthoredBatching::SkinnedEntities);
            }
            if entity.components.projected_decal().is_some_and(|decal| {
                decal.enabled && decal.opacity != 0.0 && decal.texture.is_some()
            }) {
                return Some(AuthoredBatching::ProjectedDecals);
            }
        }
        let character = scene.character.as_ref()?;
        let Some(root) = character
            .root_motion
            .as_ref()
            .filter(|root| root.avatar.is_some())
        else {
            return Some(AuthoredBatching::CharacterWithoutAvatar);
        };
        let asset = avatar.or_else(|| self.animation_asset(&root.asset));
        if character.trial.is_some() {
            return Some(AuthoredBatching::CharacterTrial);
        }
        if let Some(asset) = asset {
            let terrain = scene
                .terrain
                .as_ref()
                .map_or(0, crate::TerrainSettings::vertex_budget);
            if asset.surfaces().is_some() {
                return Some(AuthoredBatching::TexturedAvatar);
            }
            if terrain + asset.indices().len() > MAX_LIGHTING_VERTICES {
                return Some(AuthoredBatching::AvatarVertexBudget);
            }
        }
        if !character_branch_has_no_rigid_visuals(scene, &character.actor) {
            return Some(AuthoredBatching::CharacterRigidVisuals);
        }
        if !scene
            .entities
            .iter()
            .any(|entity| visual_for(entity).is_some())
        {
            return Some(AuthoredBatching::NoVisibleCompatibleGeometry);
        }
        scene
            .entities
            .iter()
            .any(|entity| {
                let Some(EntityVisual::Mesh { asset, .. }) = visual_for(entity) else {
                    return false;
                };
                self.mesh_ids
                    .get(asset)
                    .map(|&index| &self.meshes[index as usize])
                    .or_else(|| pending.meshes.get(asset))
                    .is_some_and(|mesh| !mesh.lods().is_empty())
            })
            .then_some(AuthoredBatching::CharacterMeshLods)
    }
}

fn character_branch_has_no_rigid_visuals(scene: &EntityScene, actor: &str) -> bool {
    let Ok((order, parents)) = scene.layout() else {
        return false;
    };
    let mut follows_actor = vec![false; parents.len()];
    let mut visual_for = scene.visual_resolver();
    order.into_iter().all(|index| {
        let entity = &scene.entities[index];
        let follows =
            entity.id == actor || parents[index].is_some_and(|parent| follows_actor[parent]);
        follows_actor[index] = follows;
        !follows || visual_for(entity).is_none()
    })
}
