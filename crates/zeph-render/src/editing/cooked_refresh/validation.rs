use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, Texture};

use crate::{
    Geometry, Project, Scene,
    editing::{Change, EditSession, HistoryEntry, changes::reverse},
    project_meshes::{validate_decal_color_space, validate_terrain_texture},
    runtime_ui::{images, validate_font},
};

use super::PreparedCookedRefresh;

impl EditSession {
    pub fn validate_staged_terrain_textures(
        &mut self,
        textures: &BTreeMap<AssetId, Texture>,
    ) -> Result<()> {
        let invalid: BTreeSet<_> = textures
            .iter()
            .filter_map(|(id, texture)| {
                validate_terrain_texture(id, texture).is_err().then_some(id)
            })
            .collect();
        if invalid.is_empty() {
            return Ok(());
        }
        let validate = |project: &Project| {
            for id in project
                .terrain_texture_ids()
                .filter(|id| invalid.contains(id))
            {
                validate_terrain_texture(id, &textures[id])?;
            }
            Ok(())
        };
        let project = &mut self.project;
        validate(project)?;
        let mut edits = self
            .transaction
            .as_mut()
            .map(|preview| &mut preview.changes);
        let mut result = Ok(());
        if let Some(changes) = edits.as_mut() {
            reverse(project, changes);
            result = validate(project).context("before active edit");
        }
        let affects = |change: &Change| {
            matches!(
                change,
                Change::Entities(..)
                    | Change::EntityName(..)
                    | Change::AppendedScene(..)
                    | Change::ConvertedScene(..)
            )
        };
        let result = result
            .and_then(|()| validate_history(project, &mut self.undo, "undo", affects, validate))
            .and_then(|()| validate_history(project, &mut self.redo, "redo", affects, validate));
        if let Some(changes) = edits {
            reverse(project, changes);
        }
        result
    }
}

pub(super) struct Constraints<'a> {
    prepared: &'a PreparedCookedRefresh,
    meshes: BTreeSet<AssetId>,
}

impl<'a> Constraints<'a> {
    pub(super) fn new(prepared: &'a PreparedCookedRefresh, meshes: BTreeSet<AssetId>) -> Self {
        Self { prepared, meshes }
    }

    pub(super) fn validate(
        &self,
        session: &mut EditSession,
        retired: &mut BTreeSet<AssetId>,
    ) -> Result<()> {
        let textures = &self.prepared.textures;
        if self.meshes.is_empty() && self.prepared.animations.is_empty() && textures.is_empty() {
            return Ok(());
        }
        for (material, settings) in &session.project.materials {
            for (role, id, srgb) in settings.texture_roles() {
                if let Some(id) = id
                    && let Some((texture, _)) = textures.get(id)
                {
                    let space = if srgb { "sRGB" } else { "linear" };
                    ensure!(
                        texture.srgb() == srgb,
                        "material {material:?} {role} texture {id} must be {space}"
                    );
                }
            }
        }
        self.validate_state(&session.project, retired)?;
        let affects = |change: &Change| self.affects_constraints(change);
        let mut validate = |project: &Project| self.validate_state(project, retired);
        validate_history(
            &mut session.project,
            &mut session.undo,
            "undo",
            affects,
            &mut validate,
        )?;
        validate_history(
            &mut session.project,
            &mut session.redo,
            "redo",
            affects,
            validate,
        )
    }

    fn validate_state(&self, project: &Project, retired: &mut BTreeSet<AssetId>) -> Result<()> {
        if !retired.is_empty() {
            let recipe_assets = project.recipes.values().flat_map(|recipe| &recipe.assets);
            for id in project.cooked_asset_ids().chain(recipe_assets) {
                retired.remove(id);
            }
        }
        for (index, scene) in project.scenes.iter().enumerate() {
            self.validate_scene(project, scene, index)
                .with_context(|| format!("scene {:?}", scene.id))?;
        }
        if !self.prepared.animations.is_empty() {
            project.validate_prefab_skins(&project.prefabs, &Default::default())?;
        }
        if !self.prepared.textures.is_empty() {
            project.validate_prefab_sprite_animations(&project.prefabs, &Default::default())?;
            self.validate_texture_bindings(project)?;
        }
        Ok(())
    }

    fn validate_scene(&self, project: &Project, scene: &Scene, index: usize) -> Result<()> {
        let animated = &self.prepared.animations;
        let textures = &self.prepared.textures;
        let mesh_changed = scene.mesh_ids().any(|id| self.meshes.contains(id));
        if mesh_changed {
            project.validate_scene_mesh_assets(scene)?;
        }
        let root = scene
            .character()
            .and_then(|character| character.root_motion.as_ref());
        let root_changed = root.filter(|settings| animated.contains_key(&settings.asset));
        if let Some(settings) = root_changed {
            project
                .validate_root_motion(settings)
                .with_context(|| format!("root motion from {}", settings.asset))?;
        }
        if let Some(entities) = scene.entities()
            && (mesh_changed
                || root_changed.is_some()
                || entities
                    .sprite_texture_ids()
                    .any(|id| textures.contains_key(id))
                || scene.entity_skin_ids().any(|id| animated.contains_key(id)))
        {
            project.validate_entity_assets(index, entities)?;
        }
        match &scene.geometry {
            Geometry::Skinned(skin) => {
                if let Some(replacement) = animated.get(&skin.asset) {
                    skin.validate_asset(replacement)?;
                }
            }
            Geometry::SpriteTiles(tiles) => {
                if let Some((texture, _)) = scene.texture_id().and_then(|id| textures.get(id)) {
                    tiles.validate_texture(texture.dimensions())?;
                }
            }
            Geometry::Hybrid(hybrid) => {
                if let Some((_, sprite)) = textures.get(&hybrid.texture) {
                    for instance in &hybrid.sprites {
                        sprite.validate_mode(instance.alpha_mode)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn validate_texture_bindings(&self, project: &Project) -> Result<()> {
        let textures = &self.prepared.textures;
        if project
            .item_icon_textures
            .iter()
            .any(|id| textures.contains_key(id))
        {
            project.validate_item_icon_budget()?;
        }
        for id in project.terrain_texture_ids() {
            if let Some((texture, _)) = textures.get(id) {
                validate_terrain_texture(id, texture)?;
            }
        }
        for (id, srgb) in project.decal_textures() {
            if let Some((texture, _)) = textures.get(id) {
                validate_decal_color_space(id, texture, srgb)?;
            }
        }
        for root in project.authored_runtime_ui_roots() {
            let font = root.font();
            if let Some((texture, _)) = textures.get(font) {
                validate_font(font, texture.dimensions(), root.shaped_font())?;
            }
        }
        for id in project.runtime_ui_asset_ids() {
            if let Some(document) = project.runtime_ui(id)
                && document
                    .image_textures()
                    .any(|id| textures.contains_key(id))
            {
                images::validate_layouts(document, |id| {
                    project
                        .textures
                        .get(id)
                        .map(zeph_asset::Texture::dimensions)
                })
                .with_context(|| format!("runtime UI document {id}"))?;
            }
        }
        Ok(())
    }

    fn affects_constraints(&self, change: &Change) -> bool {
        matches!(
            change,
            Change::RuntimeUi(..)
                | Change::LinkedRuntimeUi(..)
                | Change::GameplayValues(..)
                | Change::GameVariables(..)
                | Change::GameplayUiActions(..)
                | Change::GameplayCatalog(..)
                | Change::HudGameplayLabels(..)
                | Change::GameplayVisibility(..)
                | Change::RuntimeUiAttachment(..)
                | Change::FinishMarker(..)
                | Change::DefaultRuntimeUi(..)
                | Change::VisibilityMaterials(..)
                | Change::VisibilityTransparency(..)
                | Change::HybridSprite(..)
                | Change::AnimationPlayback(..)
                | Change::AnimationMarkers(..)
                | Change::AnimationGraph { .. }
                | Change::BehaviorGraph { .. }
                | Change::LightingSettings(..)
                | Change::Entities(..)
                | Change::EntityName(..)
                | Change::AppendedScene(..)
                | Change::ConvertedScene(..)
                | Change::Prefabs(..)
                | Change::Recipes(..)
                | Change::RecipePackages(..)
        ) || !self.meshes.is_empty() && matches!(change, Change::Transform(..))
    }
}

fn validate_history(
    project: &mut Project,
    history: &mut [HistoryEntry],
    direction: &str,
    affects: impl Fn(&Change) -> bool,
    mut validate: impl FnMut(&Project) -> Result<()>,
) -> Result<()> {
    let affects_entry = |entry: &HistoryEntry| entry.changes.iter().any(&affects);
    let Some(start) = history.iter().position(affects_entry) else {
        return Ok(());
    };
    let mut restored_from = history.len();
    let mut result = Ok(());
    // History inspection uses in-memory swaps and restores them even on failure.
    for (index, entry) in history.iter_mut().enumerate().skip(start).rev() {
        reverse(project, &mut entry.changes);
        restored_from = index;
        if affects_entry(entry) {
            result =
                validate(project).with_context(|| format!("{direction} entry {:?}", entry.label));
            if result.is_err() {
                break;
            }
        }
    }
    for entry in &mut history[restored_from..] {
        reverse(project, &mut entry.changes);
    }
    result
}
