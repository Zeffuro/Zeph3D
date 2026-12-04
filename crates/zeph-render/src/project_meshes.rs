use std::{
    collections::{BTreeMap, HashMap, HashSet, btree_map::Entry},
    sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use zeph_asset::{AssetId, CookedAssetDir, Mesh, MeshMaterials, SkinAsset, Texture};
use zeph_rhi::{AlphaMode, MAX_AUTHORED_INDEX_COUNT, MAX_LIGHTING_VERTICES, MAX_VERTICES};

use crate::{
    Entity, Geometry, PrefabLibrary, Project,
    entity_scene::{EntityScene, EntityVisual},
    geometry::{CUBE_VERTICES, QUAD_VERTICES},
    material_library::{PendingMeshTextures, imported_blend_draws},
};

mod indexed_budget;
mod sprite_assets;
mod terrain_assets;

pub(crate) use terrain_assets::validate_terrain_texture;

use indexed_budget::{EntityVertexBudget, indexed_submission_needed};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthoredBatching {
    Indexed,
    BelowThreshold,
    HdrDisabled,
    StandardAvatar,
    NoVisibleCompatibleGeometry,
    Navigation,
    Duel,
    GameComponents,
    ParticleEmitters,
    AnimationBursts,
    SkinnedEntities,
    SpriteEntities,
    DynamicBody2d,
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
            Self::StandardAvatar => "Root-motion avatars require streamed geometry in Standard",
            Self::NoVisibleCompatibleGeometry => "No visible compatible geometry",
            Self::Navigation => "Navigation requires streamed geometry",
            Self::Duel => "Duel requires streamed geometry",
            Self::GameComponents => "Game components require streamed geometry",
            Self::ParticleEmitters => "Particle emitters require streamed geometry",
            Self::AnimationBursts => "Animation particle bursts require streamed geometry",
            Self::SkinnedEntities => {
                "Skinned entities with a root-motion avatar require streamed geometry"
            }
            Self::SpriteEntities => "Source mesh coordinates do not support Sprite visuals",
            Self::DynamicBody2d => "Rotating 2D body visuals require streamed geometry",
            Self::CharacterWithoutAvatar => "Character lacks a root-motion avatar",
            Self::CharacterTrial => "Character trial requires streamed geometry",
            Self::TexturedAvatar => "Textured character avatar requires streamed geometry",
            Self::AvatarVertexBudget => {
                "Character avatar and terrain exceed the mixed vertex budget"
            }
            Self::CharacterRigidVisuals => {
                "These rigid character visuals require streamed geometry"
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
    sprites: BTreeMap<AssetId, Texture>,
    terrain_textures: BTreeMap<AssetId, Texture>,
}

impl PendingEntityAssets {
    pub(crate) fn mesh<'a>(&'a self, project: &'a Project, asset: &AssetId) -> Option<&'a Mesh> {
        project
            .mesh_ids
            .get(asset)
            .map(|&index| &project.meshes[index as usize])
            .or_else(|| self.meshes.get(asset))
    }

    pub(crate) fn prepare_decals<'a>(
        &mut self,
        project: &Project,
        ids: impl IntoIterator<Item = (&'a AssetId, bool)>,
    ) -> Result<()> {
        if let Some(directory) = &project.cooked_asset_root {
            let mut missing = Vec::new();
            for (id, srgb) in ids {
                if let Some(texture) = project
                    .textures
                    .get(id)
                    .or_else(|| self.shared_mesh_textures.get(id))
                    .or_else(|| self.decals.get(id))
                {
                    validate_decal_color_space(id, texture, srgb)?;
                } else {
                    missing.push((id, srgb));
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
        let staged = self
            .decals
            .iter()
            .chain(self.sprites.iter())
            .chain(self.terrain_textures.iter())
            .chain(self.shared_mesh_textures.iter());
        validate_pending_textures(project, materials, staged)
    }

    pub(crate) fn register(self, project: &mut Project) {
        self.shared_mesh_textures.register(project);
        project.textures.extend(self.decals);
        project.textures.extend(self.sprites);
        project.textures.extend(self.terrain_textures);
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

pub(super) fn validate_decal_color_space(
    id: &AssetId,
    texture: &Texture,
    srgb: bool,
) -> Result<()> {
    let expected = if srgb { "sRGB" } else { "linear" };
    ensure!(
        texture.srgb() == srgb,
        "projected decal texture {id} must be {expected}"
    );
    Ok(())
}

impl Project {
    pub(super) fn read_decal_textures<'a>(
        &self,
        assets: &CookedAssetDir,
        ids: impl IntoIterator<Item = (&'a AssetId, bool)>,
    ) -> Result<BTreeMap<AssetId, Texture>> {
        let mut textures = BTreeMap::new();
        for (id, srgb) in ids {
            if let Some(texture) = self.textures.get(id).or_else(|| textures.get(id)) {
                validate_decal_color_space(id, texture, srgb)?;
            } else if let Entry::Vacant(slot) = textures.entry(id.clone()) {
                let texture = assets
                    .load_texture(id)
                    .with_context(|| format!("projected decal texture {id}"))?;
                validate_decal_color_space(id, &texture, srgb)?;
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
        self.mesh_geometry.push(Default::default());
        for index in 0..count {
            let level = self.meshes[base]
                .lod_variant(index)
                .expect("validated mesh LOD");
            self.meshes.push(level);
            self.mesh_geometry.push(Default::default());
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
        self.validate_prefab_animation_machines(prefabs, self.input_map(), self.game_variables())?;
        self.validate_prefab_behavior_machines(prefabs, self.input_map(), self.game_variables())?;
        let mut has_bone_triggers = false;
        for (id, prefab) in prefabs {
            for entity in &prefab.entities {
                self.validate_entity_skin(entity, pending)
                    .with_context(|| format!("prefab {id:?}"))?;
                has_bone_triggers |= entity.components.bone_trigger_3d().is_some();
            }
        }
        if has_bone_triggers {
            let resolved = crate::prefab::ResolvedPrefabLibrary::new(prefabs)?;
            for id in prefabs.keys() {
                self.validate_bone_trigger_skins(resolved.entities(id)?, pending)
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
        self.scenes[index].validate_physics_2d(scene)?;
        self.scenes[index].validate_light_attachments_for(Some(scene))?;
        self.scenes[index]
            .cameras
            .validate_entity_targets(scene, self.scenes[index].projection)?;
        let values = self.gameplay_variables_for(Some(scene));
        scene.validate_box_trigger_layers(self.collision_layers())?;
        crate::gameplay_variables::validate_triggers(Some(scene), &values)?;
        self.validate_scene_animation_machines(scene, self.input_map(), &values)?;
        for (id, machine) in scene.behavior_machines() {
            machine
                .validate_actions(self.input_map())
                .with_context(|| format!("gameplay state machine on {id:?}"))?;
        }
        if let Some(character) = &scene.character {
            if let Some(settings) = &character.locomotion {
                let id = settings.asset(scene, &character.actor)?;
                if let Some(skin) = self.pending_skin(id, pending) {
                    settings.validate_skin(skin)?;
                }
            }
            if let Some((visual, joints)) = character.resolved_foot_placement()
                && let Some(id) = character.foot_placement_asset(scene)?
                && let Some(skin) = self.pending_skin(id, pending)
            {
                joints
                    .validate(skin)
                    .with_context(|| format!("Foot Placement on {visual:?} using {id}"))?;
            }
        }
        self.validate_bone_trigger_skins(&scene.entities, pending)?;
        if self.cooked_asset_root.is_some() {
            for (id, srgb) in scene.entities.iter().flat_map(Entity::decal_textures) {
                let texture = self
                    .textures
                    .get(id)
                    .or_else(|| pending.decals.get(id))
                    .or_else(|| pending.shared_mesh_textures.get(id))
                    .with_context(|| format!("missing projected decal texture {id}"))?;
                validate_decal_color_space(id, texture, srgb)?;
            }
            for id in scene.entities.iter().filter_map(Entity::sprite_texture) {
                ensure!(
                    self.textures.contains_key(id) || pending.sprites.contains_key(id),
                    "missing sprite texture {id}"
                );
            }
        }
        for entity in &scene.entities {
            self.validate_sprite_animation_texture(entity, pending)?;
        }
        let budget = self.entity_vertex_count_with_pending(scene, pending, avatar)?;
        let definition = &self.scenes[index];
        self.check_entity_submission(
            definition,
            scene,
            (definition.hdr(), &definition.cameras),
            budget,
            pending,
            avatar,
        )?;
        self.validate_entity_hud_budget(definition, scene)
    }

    fn validate_entity_hud_budget(
        &self,
        definition: &crate::Scene,
        scene: &EntityScene,
    ) -> Result<()> {
        if let Some(ui) = definition.effective_runtime_ui()
            && let Some(document) = self.runtime_ui(ui.document())
        {
            let values = self.gameplay_variables_for(Some(scene));
            let labels = ui.bound_hud(scene);
            crate::runtime_ui::validate_ui_budget(document, labels, Some((ui, &values)))?;
        }
        Ok(())
    }

    pub(crate) fn entity_vertex_count(&self, scene: &EntityScene) -> Result<usize> {
        let vertices = self
            .entity_vertex_count_with_pending(scene, &PendingEntityAssets::default(), None)?
            .total();
        check_entity_vertex_count(vertices, None)?;
        Ok(vertices)
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn remaining_spawn_vertices(&self, scene: &EntityScene) -> Result<usize> {
        let world = self.entity_vertex_count(scene)?;
        Ok((MAX_VERTICES - world).saturating_sub(self.outline_vertex_reserve(scene)))
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    fn outline_vertex_reserve(&self, scene: &EntityScene) -> usize {
        let mut visual_for = scene.visual_resolver();
        scene
            .entities
            .iter()
            .filter(|entity| entity.components.outline().is_some())
            .map(|entity| match visual_for(entity) {
                Some(EntityVisual::Cube) => CUBE_VERTICES,
                Some(EntityVisual::Sprite { .. }) => QUAD_VERTICES,
                Some(EntityVisual::Mesh { asset, .. }) => {
                    self.mesh_ids.get(asset).map_or(0, |&mesh| {
                        let base = expanded_vertices(&self.meshes[mesh as usize]);
                        self.mesh_lods
                            .get(mesh as usize)
                            .into_iter()
                            .flat_map(|lod| lod.meshes())
                            .map(|level| expanded_vertices(&self.meshes[level as usize]))
                            .fold(base, usize::max)
                    })
                }
                Some(EntityVisual::Skinned { asset, .. }) => self
                    .shared_animation_asset(asset)
                    // A triangle contributes at most one outline quad per edge.
                    .map_or(0, |skin| skin.indices().len().saturating_mul(QUAD_VERTICES)),
                None => 0,
            })
            .sum()
    }

    #[cfg(test)]
    pub(super) fn checked_streamed_vertices(
        &self,
        definition: &crate::Scene,
        scene: &EntityScene,
    ) -> Result<usize> {
        let pending = PendingEntityAssets::default();
        let budget = self.entity_vertex_count_with_pending(scene, &pending, None)?;
        self.check_entity_submission(
            definition,
            scene,
            (definition.hdr(), &definition.cameras),
            budget,
            &pending,
            None,
        )
    }

    pub(crate) fn uses_authored_indexed(&self, index: usize, scene: &EntityScene) -> Result<bool> {
        Ok(self.authored_batching(index, scene)? == AuthoredBatching::Indexed)
    }

    pub(crate) fn authored_batching(
        &self,
        index: usize,
        scene: &EntityScene,
    ) -> Result<AuthoredBatching> {
        self.authored_batching_with_bases(index, scene, std::iter::empty())
            .map(|(batching, _)| batching)
    }

    pub(crate) fn authored_batching_with_bases<'a>(
        &self,
        index: usize,
        scene: &'a EntityScene,
        script_owners: impl IntoIterator<Item = &'a str>,
    ) -> Result<(AuthoredBatching, HashSet<&'a str>)> {
        zeph_profile::scope!("Check authored indexed budget");
        let definition = &self.scenes[index];
        let pending = PendingEntityAssets::default();
        if let Some(reason) = self.authored_indexed_blocker(
            scene,
            definition.hdr(),
            &definition.cameras,
            &pending,
            None,
            definition.source_mesh_coordinates,
        ) {
            return Ok((reason, HashSet::new()));
        }
        let budget = self.entity_vertex_count_with_pending(scene, &pending, None)?;
        if indexed_submission_needed(definition, scene, budget.total()) {
            let changing = scene.changing_mesh_bases(script_owners)?;
            self.check_indexed_submission(scene, definition.hdr(), budget, &pending, &changing)?;
            return Ok((AuthoredBatching::Indexed, changing));
        }
        let batching = if budget.total() == 0 {
            AuthoredBatching::NoVisibleCompatibleGeometry
        } else {
            AuthoredBatching::BelowThreshold
        };
        Ok((batching, HashSet::new()))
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
        self.validate_entity_render_settings(index, hdr, &self.scenes[index].cameras)
    }

    pub(crate) fn validate_entity_render_settings(
        &self,
        index: usize,
        hdr: Option<&crate::HdrSettings>,
        cameras: &crate::SceneCameras,
    ) -> Result<()> {
        let definition = &self.scenes[index];
        if let Some(scene) = definition.entities() {
            let budget = self.entity_vertex_count_with_pending(
                scene,
                &PendingEntityAssets::default(),
                None,
            )?;
            self.check_entity_submission(
                definition,
                scene,
                (hdr, cameras),
                budget,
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
    ) -> Result<EntityVertexBudget> {
        let mut streamed = scene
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
            streamed += avatar
                .or_else(|| self.animation_asset(&settings.asset))
                .map_or(3, |skin| skin.indices().len());
        }
        if let Some(board) = &scene.navigation {
            streamed += crate::presenter::navigation_guide_budget(board.units.len());
            if board.bake.is_some() {
                streamed += crate::presenter::NAVIGATION_BLOCKER_GUIDE_BUDGET;
            }
            if let Some(lane) = &board.lane {
                streamed += crate::trial_view::vertex_reserve(lane.ability.targeting);
            }
        }
        if scene.duel.as_ref().is_some_and(|duel| duel.show_boxes) {
            streamed += crate::presenter::DUEL_BOX_VERTICES;
        }
        streamed += scene.particle_vertex_budget();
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
        let decals = usize::from(decals != 0) * crate::presenter::DECAL_VERTEX_RESERVE;
        streamed += scene
            .terrain
            .as_ref()
            .map_or(0, crate::TerrainSettings::vertex_budget);
        let mut visual_for = scene.visual_resolver();
        let mut tracks = 0;
        let mut marker_count = 0;
        let mut indexed = 0;
        let mut blend_pairs = 0;
        let mut sprites = 0;
        let mut rigid_draws = HashMap::new();
        let mut skin_draws = HashMap::new();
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
            indexed += match visual_for(entity) {
                Some(EntityVisual::Cube) => CUBE_VERTICES,
                Some(EntityVisual::Sprite { .. }) => {
                    sprites += QUAD_VERTICES;
                    0
                }
                Some(EntityVisual::Mesh { asset, material }) => {
                    let (indices, draws) = match rigid_draws.entry((asset, material.as_deref())) {
                        std::collections::hash_map::Entry::Occupied(draws) => *draws.get(),
                        std::collections::hash_map::Entry::Vacant(draws) => {
                            let counts = if let Some(mesh) = pending.mesh(self, asset) {
                                let override_mode = material
                                    .as_ref()
                                    .and_then(|id| self.materials.get(id))
                                    .map(|material| material.alpha_mode);
                                let blended = match override_mode {
                                    Some(AlphaMode::Blend) => mesh.primitives().len(),
                                    Some(_) => 0,
                                    None => {
                                        mesh.imported_materials().map_or(0, imported_blend_draws)
                                    }
                                };
                                (expanded_vertices(mesh), blended)
                            } else {
                                ensure!(
                                    self.manifest_mesh_ids.contains(asset),
                                    "unknown mesh asset {asset} for entity {:?}",
                                    entity.id
                                );
                                (3, 0)
                            };
                            *draws.insert(counts)
                        }
                    };
                    blend_pairs += draws;
                    indices
                }
                Some(EntityVisual::Skinned {
                    asset,
                    playback,
                    markers,
                }) => {
                    ensure!(
                        entity.components.foliage_wind().is_none()
                            && entity.components.foliage_density().is_none(),
                        "foliage wind and density require rigid geometry for entity {:?}",
                        entity.id
                    );
                    tracks += usize::from(!markers.is_empty());
                    marker_count += markers.len();
                    streamed +=
                        crate::particles::entity_burst_capacity(*playback, markers) * QUAD_VERTICES;
                    let (indices, draws) = *skin_draws.entry(asset).or_insert_with(|| {
                        self.pending_skin(asset, pending).map_or((3, 0), |skin| {
                            let materials = skin
                                .surfaces()
                                .and_then(|surfaces| surfaces.materials.as_ref());
                            (
                                skin.indices().len(),
                                materials.map_or(0, imported_blend_draws),
                            )
                        })
                    });
                    blend_pairs += draws;
                    indices
                }
                None => 0,
            };
        }
        ensure!(
            tracks <= 64 && marker_count <= 256,
            "entity scene supports up to 64 animation tracks and 256 total markers"
        );
        Ok(EntityVertexBudget {
            trails: scene.movement_trail_vertex_budget(),
            indexed,
            blend_pairs,
            streamed,
            sprites,
            decals,
        })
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

    fn validate_bone_trigger_skins(
        &self,
        entities: &[Entity],
        pending: &PendingEntityAssets,
    ) -> Result<()> {
        let mut lookup = None;
        for entity in entities {
            let Some(trigger) = entity.components.bone_trigger_3d() else {
                continue;
            };
            let lookup = lookup.get_or_insert_with(|| {
                entities
                    .iter()
                    .map(|entity| (entity.id.as_str(), entity))
                    .collect::<std::collections::HashMap<_, _>>()
            });
            let parent = entity
                .parent
                .as_deref()
                .and_then(|id| lookup.get(id))
                .copied();
            let asset = crate::entity_scene::bone_trigger::bone_trigger_asset(entity, parent)?;
            let Some(skin) = self.pending_skin(asset, pending) else {
                continue;
            };
            if let Some(name) = &trigger.joint {
                ensure!(
                    trigger.resolve_joint(skin).is_some(),
                    "Bone Trigger 3D on {:?} needs a unique joint {name:?} in {asset}. Reassign or clear Joint before replacing the rig",
                    entity.id
                );
            }
            if let Some(window) = &trigger.window {
                ensure!(
                    window.resolve_clip(skin).is_some(),
                    "Bone Trigger 3D on {:?} needs a unique clip {:?} in {asset} and a window within its duration. Edit Activation before replacing the rig",
                    entity.id,
                    window.clip
                );
            }
        }
        Ok(())
    }

    fn validate_entity_skin(&self, entity: &Entity, pending: &PendingEntityAssets) -> Result<()> {
        if let Some(EntityVisual::Skinned {
            asset,
            playback,
            markers,
        }) = &entity.visual
        {
            if let Some(skin) = self.pending_skin(asset, pending) {
                if let Some(machine) = self.animation_machine(entity)? {
                    crate::animation_machine_runtime::resolve(skin, &machine)
                        .with_context(|| format!("animation state machine on {:?}", entity.id))?;
                }
                playback
                    .validate_clips(asset, skin)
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

fn check_entity_vertex_count(vertices: usize, blocker: Option<AuthoredBatching>) -> Result<()> {
    if vertices <= MAX_VERTICES {
        return Ok(());
    }
    let limit = format!("entity scene exceeds the vertex submission limit of {MAX_VERTICES}");
    match blocker {
        None => bail!("{limit}"),
        Some(blocker) => bail!(
            "{limit}. {}. Use a simpler mesh or reduce visible geometry",
            blocker.label()
        ),
    }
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

impl Project {
    fn authored_indexed_blocker(
        &self,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
        cameras: &crate::SceneCameras,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
        source_mesh_coordinates: bool,
    ) -> Option<AuthoredBatching> {
        if source_mesh_coordinates && scene.sprite_texture_ids().next().is_some() {
            return Some(AuthoredBatching::SpriteEntities);
        }
        if scene
            .entities
            .iter()
            .any(crate::physics_2d::has_dynamic_body)
            && !moving_branches_have_no_rigid_visuals(scene, crate::physics_2d::has_dynamic_body)
        {
            return Some(AuthoredBatching::DynamicBody2d);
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
        let mut has_skin = false;
        for entity in &scene.entities {
            if let Some(EntityVisual::Skinned { markers, .. }) = visual_for(entity) {
                has_skin = true;
                if markers.iter().any(|marker| marker.burst.is_some()) {
                    return Some(AuthoredBatching::AnimationBursts);
                }
            }
        }
        let turns_with_motor = |entity: &crate::Entity| {
            entity
                .components
                .character_motor_3d()
                .is_some_and(|settings| settings.face_movement)
        };
        if scene.entities.iter().any(turns_with_motor)
            && !moving_branches_have_no_rigid_visuals(scene, turns_with_motor)
        {
            return Some(AuthoredBatching::CharacterRigidVisuals);
        }
        let character = scene.character.as_ref()?;
        if character.trial.is_some() {
            return Some(AuthoredBatching::CharacterTrial);
        }
        let root = character.root_motion.as_ref();
        let has_avatar = root.is_some_and(|root| root.avatar.is_some());
        if hdr.is_none() && has_avatar {
            return Some(AuthoredBatching::StandardAvatar);
        }
        if has_avatar && has_skin {
            return Some(AuthoredBatching::SkinnedEntities);
        }
        let asset = root
            .filter(|root| root.avatar.is_some())
            .and_then(|root| avatar.or_else(|| self.animation_asset(&root.asset)));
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
        let can_turn = root.is_some_and(|root| root.extract_yaw)
            || cameras
                .checkpoint_shot_settings()
                .is_some_and(|shot| shot.face_target)
            || (cfg!(feature = "luau") && cameras.scripted_shots());
        if (can_turn || has_avatar)
            && !moving_branches_have_no_rigid_visuals(scene, |entity| entity.id == character.actor)
        {
            return Some(AuthoredBatching::CharacterRigidVisuals);
        }
        if !source_mesh_coordinates
            && !scene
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
                pending
                    .mesh(self, asset)
                    .is_some_and(|mesh| !mesh.lods().is_empty())
            })
            .then_some(AuthoredBatching::CharacterMeshLods)
    }
}

fn moving_branches_have_no_rigid_visuals(
    scene: &EntityScene,
    root: impl Fn(&crate::Entity) -> bool,
) -> bool {
    let Ok((order, parents)) = scene.layout() else {
        return false;
    };
    let mut follows_actor = vec![false; parents.len()];
    let mut visual_for = scene.visual_resolver();
    order.into_iter().all(|index| {
        let entity = &scene.entities[index];
        let follows = root(entity) || parents[index].is_some_and(|parent| follows_actor[parent]);
        follows_actor[index] = follows;
        !follows
            || !matches!(
                visual_for(entity),
                Some(EntityVisual::Cube | EntityVisual::Mesh { .. })
            )
    })
}
