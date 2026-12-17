use std::{
    collections::{BTreeMap, HashSet},
    mem,
};

use anyhow::Result;
use zeph_asset::AssetId;
use zeph_ui::Document;

use crate::{
    AmbientOcclusionSettings, AnimationMarker, AnimationPlayback, BloomSettings, ColliderFilter,
    CollisionLayer, EntityScene, EntityTransform, FogSettings, Geometry, GradeSettings,
    HdrSettings, HeightFogSettings, LocalLight, PhysicsCollider, PhysicsConstraint, PhysicsHinge,
    PrefabLibrary, Project, Projection, Scene, ScreenEdgeSettings, VisibilityTransparency,
    WorldSprite,
    recipe::RecipeLibrary,
    runtime_ui::{GameplayLabel, GameplayVisibility},
};

#[derive(Debug)]
pub(super) enum Change {
    RuntimeUi(AssetId, Option<Document>),
    LinkedRuntimeUi(Box<super::runtime_ui::LinkedChange>),
    GameplayValues(usize, BTreeMap<String, crate::GameplayValue>),
    ScriptVisualPointerEvents(usize, bool),
    WorldSelection(usize, Box<Option<crate::WorldSelectionSettings>>),
    GameVariables(BTreeMap<String, crate::GameplayValue>),
    GameplayCatalog(crate::GameplayCatalog),
    GameplayUiActions(usize, BTreeMap<String, crate::GameplayUiAction>),
    HudGameplayLabels(usize, Vec<GameplayLabel>),
    GameplayVisibility(usize, Vec<GameplayVisibility>),
    RuntimeUiAttachment(Box<super::runtime_ui::AttachmentChange>),
    FinishMarker(usize, Box<[Change; 2]>),
    DefaultRuntimeUi(Box<Option<crate::UiRoot>>),
    InputBindings(Option<zeph_input::ActionMap>),
    ProjectTitle(String),
    ProjectBranding(crate::ProjectBranding),
    ProjectSettings(crate::settings::SettingsPatch),
    CollisionLayers(Vec<CollisionLayer>),
    ProjectIdentity(
        Option<zeph_streamline::Uuid>,
        Option<zeph_streamline::Configuration>,
        Option<crate::GameplaySaveSettings>,
    ),
    DefaultScene(String),
    SceneTitle(usize, String),
    SceneFolder(usize, Option<String>),
    SceneCameras(usize, crate::SceneCameras),
    Background(usize, [f32; 3]),
    Projection(usize, Projection),
    PhysicsHinges(usize, Vec<PhysicsHinge>),
    PhysicsConstraints(usize, Vec<PhysicsConstraint>),
    PhysicsCollider(usize, usize, PhysicsCollider),
    ColliderFilter(usize, usize, ColliderFilter),
    AlphaToCoverage(usize, bool),
    MaterialAnisotropy(usize, u16),
    VisibilityMaterials(usize, bool),
    VisibilityTransparency(usize, VisibilityTransparency),
    HybridSprite(usize, usize, WorldSprite),
    AnimationPlayback(usize, AnimationPlayback),
    AnimationMarkers(usize, Vec<AnimationMarker>),
    AnimationGraph {
        id: AssetId,
        graph: Option<Box<crate::AnimationStateMachine>>,
        entities: Option<(usize, Box<EntityScene>)>,
    },
    BehaviorGraph {
        id: AssetId,
        graph: Option<Box<crate::BehaviorStateMachine>>,
        prefabs: Option<PrefabLibrary>,
        entities: Vec<(usize, EntityScene)>,
    },
    LightingSettings(usize, Option<Box<HdrSettings>>),
    Entities(usize, Box<EntityScene>),
    EntityName(usize, usize, String),
    Transform(usize, usize, EntityTransform),
    AppendedScene(usize, Option<Box<Scene>>),
    ConvertedScene(usize, Box<Scene>),
    Prefabs(PrefabLibrary, Vec<(usize, EntityScene)>),
    Recipes(RecipeLibrary),
    RecipePackages(Box<super::recipe_packages::PackageChange>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Target<'a> {
    RuntimeUi(&'a AssetId),
    LinkedRuntimeUi,
    GameplayValues(usize),
    ScriptVisualPointerEvents(usize),
    WorldSelection(usize),
    GameVariables,
    GameplayCatalog,
    GameplayUiActions(usize),
    HudGameplayLabels(usize),
    GameplayVisibility(usize),
    InputBindings,
    ProjectTitle,
    ProjectBranding,
    ProjectSettings,
    CollisionLayers,
    ProjectIdentity,
    DefaultScene,
    SceneTitle(usize),
    SceneFolder(usize),
    SceneCameras(usize),
    Background(usize),
    Projection(usize),
    PhysicsHinges(usize),
    PhysicsConstraints(usize),
    PhysicsCollider(usize, usize),
    ColliderFilter(usize, usize),
    AlphaToCoverage(usize),
    MaterialAnisotropy(usize),
    VisibilityMaterials(usize),
    VisibilityTransparency(usize),
    HybridSprite(usize, usize),
    AnimationPlayback(usize),
    AnimationMarkers(usize),
    LightingSettings(usize),
    Entities(usize),
    Transform(usize, usize),
}

impl Change {
    pub(super) fn compact_entity_name(mut self, id: &str) -> Self {
        let Self::Entities(scene, before) = &mut self else {
            return self;
        };
        // Prefab overrides and resolved behavior graphs can change during scene replacement.
        if !before.prefab_instances.is_empty()
            || before
                .entities
                .iter()
                .any(|entity| entity.components.behavior_graph_binding().is_some())
        {
            return self;
        }
        let entity = before
            .entities
            .iter()
            .position(|entity| entity.id == id)
            .expect("validated rename targets an existing entity");
        Self::EntityName(*scene, entity, mem::take(&mut before.entities[entity].name))
    }

    pub(super) fn affects_item_icons(&self) -> bool {
        matches!(
            self,
            Self::GameplayValues(..)
                | Self::GameVariables(_)
                | Self::GameplayUiActions(..)
                | Self::RuntimeUiAttachment(_)
                | Self::DefaultRuntimeUi(_)
                | Self::FinishMarker(..)
                | Self::Entities(..)
                | Self::EntityName(..)
                | Self::BehaviorGraph { .. }
                | Self::AppendedScene(..)
                | Self::ConvertedScene(..)
                | Self::Prefabs(..)
                | Self::RecipePackages(_)
        )
    }

    pub(super) fn validate_scene_dependencies(&self, project: &Project) -> Result<()> {
        let validate = |scene: &Scene| {
            scene.validate_light_attachments()?;
            scene.cameras.validate(scene)
        };
        match self {
            Self::AnimationGraph {
                entities: Some((scene, _)),
                ..
            } => validate(&project.scenes[*scene]),
            Self::Entities(scene, _)
            | Self::FinishMarker(scene, _)
            | Self::LightingSettings(scene, _)
            | Self::ConvertedScene(scene, _) => validate(&project.scenes[*scene]),
            Self::Prefabs(_, scenes) => scenes
                .iter()
                .try_for_each(|(scene, _)| validate(&project.scenes[*scene])),
            Self::BehaviorGraph { entities, .. } => entities
                .iter()
                .try_for_each(|(scene, _)| validate(&project.scenes[*scene])),
            Self::RecipePackages(_) => project.scenes.iter().try_for_each(validate),
            _ => Ok(()),
        }
    }

    fn target(&self) -> Target<'_> {
        match *self {
            Self::RuntimeUi(ref id, _) => Target::RuntimeUi(id),
            Self::LinkedRuntimeUi(_) => Target::LinkedRuntimeUi,
            Self::GameplayValues(scene, _) => Target::GameplayValues(scene),
            Self::ScriptVisualPointerEvents(scene, _) => Target::ScriptVisualPointerEvents(scene),
            Self::WorldSelection(scene, _) => Target::WorldSelection(scene),
            Self::GameVariables(_) => Target::GameVariables,
            Self::GameplayCatalog(_) => Target::GameplayCatalog,
            Self::GameplayUiActions(scene, _) => Target::GameplayUiActions(scene),
            Self::HudGameplayLabels(scene, _) => Target::HudGameplayLabels(scene),
            Self::GameplayVisibility(scene, _) => Target::GameplayVisibility(scene),
            Self::InputBindings(_) => Target::InputBindings,
            Self::ProjectTitle(_) => Target::ProjectTitle,
            Self::ProjectBranding(_) => Target::ProjectBranding,
            Self::ProjectSettings(_) => Target::ProjectSettings,
            Self::CollisionLayers(_) => Target::CollisionLayers,
            Self::ProjectIdentity(..) => Target::ProjectIdentity,
            Self::DefaultScene(_) => Target::DefaultScene,
            Self::SceneTitle(scene, _) => Target::SceneTitle(scene),
            Self::SceneFolder(scene, _) => Target::SceneFolder(scene),
            Self::SceneCameras(scene, _) => Target::SceneCameras(scene),
            Self::Background(scene, _) => Target::Background(scene),
            Self::Projection(scene, _) => Target::Projection(scene),
            Self::PhysicsHinges(scene, _) => Target::PhysicsHinges(scene),
            Self::PhysicsConstraints(scene, _) => Target::PhysicsConstraints(scene),
            Self::PhysicsCollider(scene, body, _) => Target::PhysicsCollider(scene, body),
            Self::ColliderFilter(scene, body, _) => Target::ColliderFilter(scene, body),
            Self::AlphaToCoverage(scene, _) => Target::AlphaToCoverage(scene),
            Self::MaterialAnisotropy(scene, _) => Target::MaterialAnisotropy(scene),
            Self::VisibilityMaterials(scene, _) => Target::VisibilityMaterials(scene),
            Self::VisibilityTransparency(scene, _) => Target::VisibilityTransparency(scene),
            Self::HybridSprite(scene, index, _) => Target::HybridSprite(scene, index),
            Self::AnimationPlayback(scene, _) => Target::AnimationPlayback(scene),
            Self::AnimationMarkers(scene, _) => Target::AnimationMarkers(scene),
            Self::LightingSettings(scene, _) => Target::LightingSettings(scene),
            Self::Entities(scene, _) => Target::Entities(scene),
            Self::EntityName(..) => unreachable!("compact rename history cannot be previewed"),
            Self::Transform(scene, entity, _) => Target::Transform(scene, entity),
            Self::AppendedScene(..)
            | Self::RuntimeUiAttachment(..)
            | Self::FinishMarker(..)
            | Self::AnimationGraph { .. }
            | Self::BehaviorGraph { .. }
            | Self::DefaultRuntimeUi(..)
            | Self::ConvertedScene(..)
            | Self::Prefabs(..)
            | Self::Recipes(..)
            | Self::RecipePackages(..) => {
                unreachable!("document structure edits cannot be previewed")
            }
        }
    }

    fn swap(&mut self, project: &mut Project) {
        match self {
            Self::AnimationGraph {
                id,
                graph,
                entities,
            } => {
                *graph = match graph.take() {
                    Some(value) => project.animation_graphs.insert(id.clone(), *value),
                    None => project.animation_graphs.remove(id),
                }
                .map(Box::new);
                if let Some((scene, saved)) = entities {
                    mem::swap(entity_scene_mut(project, *scene), saved.as_mut());
                }
            }
            Self::BehaviorGraph {
                id,
                graph,
                prefabs,
                entities,
            } => {
                *graph = match graph.take() {
                    Some(value) => project.behavior_graphs.insert(id.clone(), *value),
                    None => project.behavior_graphs.remove(id),
                }
                .map(Box::new);
                if let Some(library) = prefabs {
                    mem::swap(&mut project.prefabs, library);
                }
                for (scene, saved) in entities {
                    mem::swap(entity_scene_mut(project, *scene), saved);
                }
            }
            Self::RuntimeUiAttachment(change) => change.swap(project),
            Self::FinishMarker(_, changes) => reverse(project, changes.as_mut()),
            Self::DefaultRuntimeUi(root) => {
                mem::swap(root.as_mut(), &mut project.default_runtime_ui);
                project.refresh_inherited_runtime_ui();
            }
            Self::RuntimeUi(id, value) => {
                *value = match value.take() {
                    Some(document) => project.runtime_ui_overrides.insert(id.clone(), document),
                    None => project.runtime_ui_overrides.remove(id),
                };
            }
            Self::LinkedRuntimeUi(change) => change.swap(project),
            Self::GameplayValues(scene, values) => {
                mem::swap(
                    &mut entity_scene_mut(project, *scene).gameplay_values,
                    values,
                );
            }
            Self::GameVariables(values) => mem::swap(&mut project.game_variables, values),
            Self::ScriptVisualPointerEvents(scene, enabled) => {
                mem::swap(
                    &mut entity_scene_mut(project, *scene).script_visual_pointer_events,
                    enabled,
                );
            }
            Self::WorldSelection(scene, settings) => {
                mem::swap(
                    &mut entity_scene_mut(project, *scene).world_selection,
                    settings,
                );
            }
            Self::GameplayCatalog(catalog) => mem::swap(&mut project.gameplay_catalog, catalog),
            Self::GameplayUiActions(scene, actions) => {
                let ui = project.scenes[*scene]
                    .runtime_ui
                    .as_mut()
                    .expect("scene has Runtime UI");
                mem::swap(&mut ui.gameplay_actions, actions);
            }
            Self::HudGameplayLabels(scene, labels) => {
                let ui = project.scenes[*scene]
                    .runtime_ui
                    .as_mut()
                    .expect("scene has Runtime UI");
                mem::swap(&mut ui.gameplay_labels, labels);
            }
            Self::GameplayVisibility(scene, bindings) => {
                let ui = project.scenes[*scene]
                    .runtime_ui
                    .as_mut()
                    .expect("scene has Runtime UI");
                mem::swap(&mut ui.gameplay_visibility, bindings);
            }
            Self::InputBindings(map) => mem::swap(&mut project.input_bindings, map),
            Self::ProjectTitle(value) => mem::swap(&mut project.title, value),
            Self::ProjectBranding(value) => mem::swap(&mut project.branding, value),
            Self::ProjectSettings(value) => mem::swap(&mut project.settings, value),
            Self::CollisionLayers(value) => mem::swap(&mut project.collision_layers, value),
            Self::ProjectIdentity(id, config, saves) => {
                mem::swap(&mut project.project_id, id);
                mem::swap(&mut project.nvidia, config);
                mem::swap(&mut project.gameplay_saves, saves);
            }
            Self::DefaultScene(value) => mem::swap(&mut project.default_scene, value),
            Self::SceneTitle(scene, value) => mem::swap(&mut project.scenes[*scene].title, value),
            Self::SceneFolder(scene, value) => {
                mem::swap(&mut project.scenes[*scene].editor_folder, value)
            }
            Self::SceneCameras(scene, value) => {
                mem::swap(&mut project.scenes[*scene].cameras, value)
            }
            Self::Background(scene, value) => {
                mem::swap(&mut project.scenes[*scene].background, value)
            }
            Self::Projection(scene, value) => {
                mem::swap(&mut project.scenes[*scene].projection, value)
            }
            Self::PhysicsHinges(scene, value) => mem::swap(
                project.scenes[*scene]
                    .physics_hinges_mut()
                    .expect("change targets a physics scene"),
                value,
            ),
            Self::PhysicsConstraints(scene, value) => mem::swap(
                project.scenes[*scene]
                    .physics_constraints_mut()
                    .expect("change targets a physics scene"),
                value,
            ),
            Self::PhysicsCollider(scene, body, collider) => {
                *collider = project.scenes[*scene]
                    .swap_physics_collider(*body, *collider)
                    .expect("change targets an existing physics body");
            }
            Self::ColliderFilter(scene, body, filter) => {
                *filter = project.scenes[*scene]
                    .swap_collider_filter(*body, mem::take(filter))
                    .expect("change targets an existing physics body");
            }
            Self::AlphaToCoverage(scene, value) => {
                mem::swap(&mut project.scenes[*scene].alpha_to_coverage, value)
            }
            Self::MaterialAnisotropy(scene, value) => {
                mem::swap(&mut project.scenes[*scene].material_anisotropy, value)
            }
            Self::VisibilityMaterials(scene, value) => {
                let Geometry::MeshVisibility(target) = &mut project.scenes[*scene].geometry else {
                    unreachable!("visibility scene changed geometry during the edit");
                };
                mem::swap(&mut target.cooked_materials, value);
            }
            Self::VisibilityTransparency(scene, value) => {
                let Geometry::MeshVisibility(target) = &mut project.scenes[*scene].geometry else {
                    unreachable!("visibility scene changed geometry during the edit");
                };
                mem::swap(&mut target.transparency, value);
            }
            Self::HybridSprite(scene, index, value) => {
                let Geometry::Hybrid(target) = &mut project.scenes[*scene].geometry else {
                    unreachable!("sprite scene changed geometry during the edit");
                };
                mem::swap(&mut target.sprites[*index], value);
            }
            Self::AnimationPlayback(scene, value) => {
                let Geometry::Skinned(target) = &mut project.scenes[*scene].geometry else {
                    unreachable!("skinned scene changed geometry during the edit");
                };
                *value = target.replace_playback(*value);
            }
            Self::AnimationMarkers(scene, value) => {
                let Geometry::Skinned(target) = &mut project.scenes[*scene].geometry else {
                    unreachable!("skinned scene changed geometry during the edit");
                };
                mem::swap(&mut target.markers, value);
            }
            Self::LightingSettings(scene, value) => {
                let scene = &mut project.scenes[*scene];
                if let Geometry::HdrLighting(legacy) = &mut scene.geometry {
                    mem::swap(
                        &mut legacy.settings,
                        value.as_deref_mut().expect("legacy lighting is required"),
                    );
                } else {
                    mem::swap(&mut scene.hdr, value);
                }
            }
            Self::Entities(scene, value) => {
                mem::swap(entity_scene_mut(project, *scene), value.as_mut())
            }
            Self::EntityName(scene, entity, value) => mem::swap(
                &mut entity_scene_mut(project, *scene).entities[*entity].name,
                value,
            ),
            Self::Transform(scene, entity, value) => mem::swap(
                &mut entity_scene_mut(project, *scene).entities[*entity].transform,
                value,
            ),
            Self::AppendedScene(index, saved) => {
                if let Some(scene) = saved.take() {
                    debug_assert_eq!(project.scenes.len(), *index);
                    project.scenes.push(*scene);
                } else {
                    debug_assert_eq!(project.scenes.len(), *index + 1);
                    *saved = project.scenes.pop().map(Box::new);
                }
            }
            Self::ConvertedScene(index, scene) => {
                mem::swap(&mut project.scenes[*index], scene.as_mut());
            }
            Self::Prefabs(library, scenes) => {
                mem::swap(&mut project.prefabs, library);
                for (scene, value) in scenes {
                    mem::swap(entity_scene_mut(project, *scene), value);
                }
            }
            Self::Recipes(library) => mem::swap(&mut project.recipes, library),
            Self::RecipePackages(change) => change.swap(project),
        }
    }

    pub(super) fn differs(&self, project: &Project) -> bool {
        match self {
            Self::AnimationGraph {
                id,
                graph,
                entities,
            } => {
                project.animation_graphs().get(id) != graph.as_deref()
                    || entities.as_ref().is_some_and(|(scene, saved)| {
                        entity_scene(project, *scene) != saved.as_ref()
                    })
            }
            Self::BehaviorGraph {
                id,
                graph,
                prefabs,
                entities,
            } => {
                project.behavior_graphs().get(id) != graph.as_deref()
                    || prefabs
                        .as_ref()
                        .is_some_and(|library| &project.prefabs != library)
                    || entities
                        .iter()
                        .any(|(scene, saved)| entity_scene(project, *scene) != saved)
            }
            Self::RuntimeUi(id, value) => !super::runtime_ui::same_document(
                project.runtime_ui_overrides.get(id),
                value.as_ref(),
            ),
            Self::LinkedRuntimeUi(change) => change.differs(project),
            Self::GameplayValues(scene, values) => {
                &entity_scene(project, *scene).gameplay_values != values
            }
            Self::GameVariables(values) => &project.game_variables != values,
            Self::ScriptVisualPointerEvents(scene, enabled) => {
                entity_scene(project, *scene).script_visual_pointer_events != *enabled
            }
            Self::WorldSelection(scene, settings) => {
                entity_scene(project, *scene).world_selection != **settings
            }
            Self::GameplayCatalog(catalog) => &project.gameplay_catalog != catalog,
            Self::GameplayUiActions(scene, actions) => project.scenes[*scene]
                .runtime_ui
                .as_ref()
                .is_none_or(|ui| &ui.gameplay_actions != actions),
            Self::HudGameplayLabels(scene, labels) => project.scenes[*scene]
                .runtime_ui
                .as_ref()
                .is_none_or(|ui| !same_bindings(&ui.gameplay_labels, labels)),
            Self::GameplayVisibility(scene, bindings) => project.scenes[*scene]
                .runtime_ui
                .as_ref()
                .is_none_or(|ui| !same_bindings(&ui.gameplay_visibility, bindings)),
            Self::InputBindings(map) => &project.input_bindings != map,
            Self::ProjectTitle(value) => &project.title != value,
            Self::ProjectBranding(value) => &project.branding != value,
            Self::ProjectSettings(value) => &project.settings != value,
            Self::CollisionLayers(value) => &project.collision_layers != value,
            Self::ProjectIdentity(id, config, saves) => {
                (project.project_id, project.nvidia) != (*id, *config)
                    || &project.gameplay_saves != saves
            }
            Self::DefaultScene(value) => &project.default_scene != value,
            Self::SceneTitle(scene, value) => &project.scenes[*scene].title != value,
            Self::SceneFolder(scene, value) => &project.scenes[*scene].editor_folder != value,
            Self::SceneCameras(scene, value) => &project.scenes[*scene].cameras != value,
            Self::Background(scene, value) => {
                !same_vector(project.scenes[*scene].background, *value)
            }
            Self::Projection(scene, value) => project.scenes[*scene].projection != *value,
            Self::PhysicsHinges(scene, value) => {
                project.scenes[*scene]
                    .physics_hinges()
                    .map(|view| view.joints)
                    != Some(value.as_slice())
            }
            Self::PhysicsConstraints(scene, value) => {
                project.scenes[*scene]
                    .physics_constraints()
                    .map(|view| view.constraints)
                    != Some(value.as_slice())
            }
            Self::PhysicsCollider(scene, body, collider) => {
                project.scenes[*scene].physics_collider(*body) != Some(*collider)
            }
            Self::ColliderFilter(scene, body, filter) => {
                project.scenes[*scene].collider_filter(*body) != Some(filter)
            }
            Self::AlphaToCoverage(scene, value) => {
                project.scenes[*scene].alpha_to_coverage != *value
            }
            Self::MaterialAnisotropy(scene, value) => {
                project.scenes[*scene].material_anisotropy != *value
            }
            Self::VisibilityMaterials(scene, value) => {
                project.scenes[*scene].visibility_materials() != Some(*value)
            }
            Self::VisibilityTransparency(scene, value) => {
                project.scenes[*scene].visibility_transparency() != Some(*value)
            }
            Self::HybridSprite(scene, index, value) => {
                project.scenes[*scene]
                    .hybrid_sprites()
                    .map(|sprites| sprites[*index])
                    != Some(*value)
            }
            Self::AnimationPlayback(scene, value) => {
                project.scenes[*scene].animation_playback() != Some(*value)
            }
            Self::AnimationMarkers(scene, value) => {
                project.scenes[*scene].animation_markers() != Some(value.as_slice())
            }
            Self::LightingSettings(scene, value) => !same_optional(
                project.scenes[*scene].lighting_settings(),
                value.as_deref(),
                same_hdr,
            ),
            Self::Entities(scene, value) => {
                let current = entity_scene(project, *scene);
                current != value.as_ref()
                    || current
                        .entities
                        .iter()
                        .zip(&value.entities)
                        .any(|(a, b)| !same_transform(a.transform, b.transform))
            }
            Self::EntityName(scene, entity, value) => {
                entity_scene(project, *scene).entities[*entity].name != *value
            }
            Self::Transform(scene, entity, value) => !same_transform(
                entity_scene(project, *scene).entities[*entity].transform,
                *value,
            ),
            Self::AppendedScene(..) | Self::ConvertedScene(..) => true,
            Self::RuntimeUiAttachment(change) => change.differs(project),
            Self::FinishMarker(_, changes) => changes.iter().any(|change| change.differs(project)),
            Self::DefaultRuntimeUi(root) => **root != project.default_runtime_ui,
            Self::Prefabs(library, scenes) => {
                &project.prefabs != library
                    || scenes
                        .iter()
                        .any(|(index, before)| entity_scene(project, *index) != before)
            }
            Self::Recipes(library) => &project.recipes != library,
            Self::RecipePackages(change) => change.differs(project),
        }
    }
}

impl Target<'_> {
    fn capture(self, project: &Project) -> Change {
        match self {
            Self::RuntimeUi(id) => {
                Change::RuntimeUi(id.clone(), project.runtime_ui_overrides.get(id).cloned())
            }
            Self::LinkedRuntimeUi => {
                Change::LinkedRuntimeUi(Box::new(super::runtime_ui::LinkedChange::capture(project)))
            }
            Self::GameplayValues(scene) => {
                Change::GameplayValues(scene, entity_scene(project, scene).gameplay_values.clone())
            }
            Self::GameVariables => Change::GameVariables(project.game_variables.clone()),
            Self::ScriptVisualPointerEvents(scene) => Change::ScriptVisualPointerEvents(
                scene,
                entity_scene(project, scene).script_visual_pointer_events,
            ),
            Self::WorldSelection(scene) => Change::WorldSelection(
                scene,
                Box::new(entity_scene(project, scene).world_selection),
            ),
            Self::GameplayCatalog => Change::GameplayCatalog(project.gameplay_catalog.clone()),
            Self::GameplayUiActions(scene) => {
                let ui = project.scenes[scene]
                    .runtime_ui
                    .as_ref()
                    .expect("scene has Runtime UI");
                Change::GameplayUiActions(scene, ui.gameplay_actions.clone())
            }
            Self::HudGameplayLabels(scene) => {
                let ui = project.scenes[scene]
                    .runtime_ui
                    .as_ref()
                    .expect("scene has Runtime UI");
                Change::HudGameplayLabels(scene, ui.gameplay_labels.clone())
            }
            Self::GameplayVisibility(scene) => {
                let ui = project.scenes[scene]
                    .runtime_ui
                    .as_ref()
                    .expect("scene has Runtime UI");
                Change::GameplayVisibility(scene, ui.gameplay_visibility.clone())
            }
            Self::InputBindings => Change::InputBindings(project.input_bindings.clone()),
            Self::ProjectTitle => Change::ProjectTitle(project.title.clone()),
            Self::ProjectBranding => Change::ProjectBranding(project.branding.clone()),
            Self::ProjectSettings => Change::ProjectSettings(project.settings),
            Self::CollisionLayers => Change::CollisionLayers(project.collision_layers.clone()),
            Self::ProjectIdentity => Change::ProjectIdentity(
                project.project_id,
                project.nvidia,
                project.gameplay_saves.clone(),
            ),
            Self::DefaultScene => Change::DefaultScene(project.default_scene.clone()),
            Self::SceneTitle(scene) => {
                Change::SceneTitle(scene, project.scenes[scene].title.clone())
            }
            Self::SceneFolder(scene) => {
                Change::SceneFolder(scene, project.scenes[scene].editor_folder.clone())
            }
            Self::SceneCameras(scene) => {
                Change::SceneCameras(scene, project.scenes[scene].cameras.clone())
            }
            Self::Background(scene) => Change::Background(scene, project.scenes[scene].background),
            Self::Projection(scene) => Change::Projection(scene, project.scenes[scene].projection),
            Self::PhysicsHinges(scene) => Change::PhysicsHinges(
                scene,
                project.scenes[scene]
                    .physics_hinges()
                    .expect("change targets a physics scene")
                    .joints
                    .to_vec(),
            ),
            Self::PhysicsConstraints(scene) => Change::PhysicsConstraints(
                scene,
                project.scenes[scene]
                    .physics_constraints()
                    .expect("change targets a physics scene")
                    .constraints
                    .to_vec(),
            ),
            Self::PhysicsCollider(scene, body) => Change::PhysicsCollider(
                scene,
                body,
                project.scenes[scene]
                    .physics_collider(body)
                    .expect("change targets an existing physics body"),
            ),
            Self::ColliderFilter(scene, body) => Change::ColliderFilter(
                scene,
                body,
                project.scenes[scene]
                    .collider_filter(body)
                    .cloned()
                    .expect("change targets an existing physics body"),
            ),
            Self::AlphaToCoverage(scene) => {
                Change::AlphaToCoverage(scene, project.scenes[scene].alpha_to_coverage)
            }
            Self::MaterialAnisotropy(scene) => {
                Change::MaterialAnisotropy(scene, project.scenes[scene].material_anisotropy)
            }
            Self::VisibilityMaterials(scene) => Change::VisibilityMaterials(
                scene,
                project.scenes[scene]
                    .visibility_materials()
                    .expect("change targets an indexed mesh"),
            ),
            Self::VisibilityTransparency(scene) => Change::VisibilityTransparency(
                scene,
                project.scenes[scene]
                    .visibility_transparency()
                    .expect("change targets an indexed mesh"),
            ),
            Self::HybridSprite(scene, index) => Change::HybridSprite(
                scene,
                index,
                project.scenes[scene]
                    .hybrid_sprites()
                    .expect("change targets a sprite scene")[index],
            ),
            Self::AnimationPlayback(scene) => Change::AnimationPlayback(
                scene,
                project.scenes[scene]
                    .animation_playback()
                    .expect("change targets a skinned scene"),
            ),
            Self::AnimationMarkers(scene) => Change::AnimationMarkers(
                scene,
                project.scenes[scene]
                    .animation_markers()
                    .expect("change targets a skinned scene")
                    .to_vec(),
            ),
            Self::LightingSettings(scene) => Change::LightingSettings(
                scene,
                project.scenes[scene]
                    .lighting_settings()
                    .cloned()
                    .map(Box::new),
            ),
            Self::Entities(scene) => {
                Change::Entities(scene, Box::new(entity_scene(project, scene).clone()))
            }
            Self::Transform(scene, entity) => Change::Transform(
                scene,
                entity,
                entity_scene(project, scene).entities[entity].transform,
            ),
        }
    }
}

fn same_local_lights(a: &[LocalLight], b: &[LocalLight]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same_authored_value(b))
}

fn same_optional<T>(a: Option<T>, b: Option<T>, matches: impl FnOnce(T, T) -> bool) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => matches(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn same_hdr(a: &HdrSettings, b: &HdrSettings) -> bool {
    a.exposure_ev.to_bits() == b.exposure_ev.to_bits()
        && a.environment == b.environment
        && a.environment_map == b.environment_map
        && a.environment_intensity.to_bits() == b.environment_intensity.to_bits()
        && a.sun_intensity.to_bits() == b.sun_intensity.to_bits()
        && same_optional(a.sun_direction, b.sun_direction, same_vector)
        && same_local_lights(&a.local_lights, &b.local_lights)
        && same_optional(a.fog, b.fog, FogSettings::same_authored_value)
        && same_optional(
            a.height_fog,
            b.height_fog,
            HeightFogSettings::same_authored_value,
        )
        && a.shadow_cascades == b.shadow_cascades
        && same_optional(a.bloom, b.bloom, BloomSettings::same_authored_value)
        && same_optional(
            a.screen_edges,
            b.screen_edges,
            ScreenEdgeSettings::same_authored_value,
        )
        && same_optional(a.grade, b.grade, GradeSettings::same_authored_value)
        && same_optional(
            a.ambient_occlusion,
            b.ambient_occlusion,
            AmbientOcclusionSettings::same_authored_value,
        )
}

fn entity_scene(project: &Project, scene: usize) -> &EntityScene {
    project.scenes[scene]
        .entities()
        .expect("change targets an authored entity scene")
}

pub(super) fn entity_scene_mut(project: &mut Project, scene: usize) -> &mut EntityScene {
    let Geometry::Entities(target) = &mut project.scenes[scene].geometry else {
        unreachable!("change targets an authored entity scene");
    };
    target
}

fn same_vector(a: [f32; 3], b: [f32; 3]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

fn same_bindings<T: Eq>(a: &[T], b: &[T]) -> bool {
    a == b || (a.len() == b.len() && a.iter().all(|binding| b.contains(binding)))
}

fn same_transform(a: EntityTransform, b: EntityTransform) -> bool {
    same_vector(a.translation, b.translation)
        && same_vector(a.rotation_degrees, b.rotation_degrees)
        && same_vector(a.scale, b.scale)
}

pub(super) fn reverse(project: &mut Project, changes: &mut [Change]) {
    for change in changes.iter_mut().rev() {
        change.swap(project);
    }
    changes.reverse();
    if changes.iter().any(Change::affects_item_icons) {
        project.item_icon_textures = project
            .collect_item_icon_texture_ids()
            .expect("committed item icon IDs were validated");
    }
}

pub(super) fn coalesce(project: &mut Project, mut changes: Vec<Change>) -> Vec<Change> {
    if changes.len() <= 1 {
        changes.retain(|change| change.differs(project));
        return changes;
    }

    let replaced_scenes: HashSet<_> = changes
        .iter()
        .filter_map(|change| match change {
            Change::Entities(scene, _) => Some(*scene),
            _ => None,
        })
        .collect();
    let mut seen = HashSet::new();
    let mut final_values: Vec<_> = changes
        .iter()
        .map(Change::target)
        .filter(|target| match *target {
            Target::Transform(scene, _) | Target::GameplayValues(scene) => {
                !replaced_scenes.contains(&scene)
            }
            _ => true,
        })
        .filter(|target| seen.insert(*target))
        .map(|target| target.capture(project))
        .collect();

    reverse(project, &mut changes);
    final_values.retain(|change| change.differs(project));
    reverse(project, &mut final_values);
    final_values
}
