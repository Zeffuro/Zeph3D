use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use crate::{
    Geometry, Project, Scene,
    editing::{Change, EditSession, HistoryEntry, changes::reverse},
    project_meshes::validate_decal_color_space,
    runtime_ui::{images, validate_font},
};

use super::PreparedCookedRefresh;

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
        self.validate_history(&mut session.project, &mut session.undo, "undo", retired)?;
        self.validate_history(&mut session.project, &mut session.redo, "redo", retired)
    }

    fn validate_history(
        &self,
        project: &mut Project,
        history: &mut [HistoryEntry],
        direction: &str,
        retired: &mut BTreeSet<AssetId>,
    ) -> Result<()> {
        let start = history.iter().position(|entry| {
            entry
                .changes
                .iter()
                .any(|change| self.affects_constraints(change))
        });
        let Some(start) = start else {
            return Ok(());
        };
        let mut restored_from = history.len();
        let mut result = Ok(());
        // Inspect both history branches against the staged caches and restore all swaps.
        for (index, entry) in history.iter_mut().enumerate().skip(start).rev() {
            reverse(project, &mut entry.changes);
            restored_from = index;
            if entry
                .changes
                .iter()
                .any(|change| self.affects_constraints(change))
            {
                result = self
                    .validate_state(project, retired)
                    .with_context(|| format!("{direction} entry {:?}", entry.label));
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
        for id in project.decal_texture_ids() {
            if let Some((texture, _)) = textures.get(id) {
                validate_decal_color_space(id, texture)?;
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
                | Change::GameplayCatalog(..)
                | Change::HudGameplayLabels(..)
                | Change::GameplayVisibility(..)
                | Change::RuntimeUiAttachment(..)
                | Change::DefaultRuntimeUi(..)
                | Change::VisibilityMaterials(..)
                | Change::VisibilityTransparency(..)
                | Change::HybridSprite(..)
                | Change::AnimationPlayback(..)
                | Change::AnimationMarkers(..)
                | Change::LightingSettings(..)
                | Change::Entities(..)
                | Change::AppendedScene(..)
                | Change::ConvertedScene(..)
                | Change::Prefabs(..)
                | Change::Recipes(..)
                | Change::RecipePackages(..)
        ) || !self.meshes.is_empty() && matches!(change, Change::Transform(..))
    }
}
