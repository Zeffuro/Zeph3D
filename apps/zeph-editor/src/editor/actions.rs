use std::{mem, path::Path};

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::{CameraPerspective, RuntimeUiMode, editing::EditCommand};

use super::animation::{CREATE_SKINNED_SCENE, SET_ANIMATION_MARKERS, SET_ANIMATION_PLAYBACK};
use super::board::{BAKE_NAVIGATION, SET_NAVIGATION};
use super::character::SET_CHARACTER;
use super::character::rig::{FIRST_PERSON_RIG, THIRD_PERSON_RIG};
use super::document::DraftRecovery;
use super::duel::SET_DUEL;
use super::goal::{ADD_GOAL, ADD_GOAL_TRIGGER};
use super::lighting::{
    SET_ALPHA_TO_COVERAGE, SET_AO, SET_BLOOM, SET_ENTITY_HDR, SET_FOG, SET_GRADE, SET_HEIGHT_FOG,
    SET_LOCAL_LIGHTS, SET_SCREEN_EDGES, SET_SHADOW_CASCADES, SET_VISIBILITY_TRANSPARENCY,
};
use super::material_sampling::SET_MATERIAL_ANISOTROPY;
use super::packages::{INSTALL_RECIPE_PACKAGE, INSTALL_RECIPE_PACKAGES};
use super::particles::SET_PARTICLE_EMITTER;
use super::physics_colliders::{SET_COLLIDER_FILTER, SET_PHYSICS_COLLIDER};
use super::physics_constraints::{SET_PHYSICS_CONSTRAINTS, active_constraints};
use super::physics_hinges::{SET_PHYSICS_HINGES, active_hinges};
use super::recipes::{APPLY_RECIPE, DEFINE_RECIPE, REFRESH_RECIPE};
use super::recovery::SHOW_RECOVERY;
use super::sprites::SET_HYBRID_SPRITE;
use super::terrain::{SCULPT_TERRAIN, SET_TERRAIN};
use super::ui_authoring::{
    CREATE_RUNTIME_UI, EDIT_RUNTIME_UI, LINK_RUNTIME_UI, SET_DEFAULT_RUNTIME_UI,
    SET_HUD_GAMEPLAY_LABEL, SET_RUNTIME_UI_STARTUP_PAGE, SET_SCENE_RUNTIME_UI_MODE,
    SET_WIDGET_GAMEPLAY_VISIBILITY, default_document_name, document_for_scene,
};
use super::{Editor, save_manifest, scene_entities};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Scope {
    Document,
    Scene,
    EntityScene,
    ActiveEntity,
}

#[derive(Clone, Copy)]
struct Action {
    id: &'static str,
    label: &'static str,
    group: &'static str,
    scope: Scope,
    arguments: &'static str,
}

const fn action(
    id: &'static str,
    label: &'static str,
    group: &'static str,
    scope: Scope,
    arguments: &'static str,
) -> Action {
    Action {
        id,
        label,
        group,
        scope,
        arguments,
    }
}

pub(super) const UNDO: &str = "undo";
pub(super) const REDO: &str = "redo";
pub(super) const SAVE_COPY: &str = "save_copy";
pub(super) const SAVE: &str = "save";
pub(super) const SAVE_ALL: &str = "save_all";
pub(super) const RENAME: &str = "rename_entity";
pub(super) const DELETE_ENTITY: &str = "delete_entity";
pub(super) const COPY: &str = "copy_entities";
pub(super) const PASTE: &str = "paste_entities";
pub(super) const DUPLICATE: &str = "duplicate_entities";
pub(super) const FIND: &str = "find_action";
pub(super) const SEARCH_EVERYWHERE: &str = "search_everywhere";
pub(super) const FIND_IN_FILES: &str = "find_in_files";
pub(super) const CREATE_SCENE: &str = "create_scene";
pub(super) const NEXT_SCENE_TAB: &str = "next_scene_tab";
pub(super) const PREVIOUS_SCENE_TAB: &str = "previous_scene_tab";
pub(super) const CLOSE_ACTIVE_SCENE_TAB: &str = "close_active_scene_tab";
pub(super) const TOOL_SELECT: &str = "tool_select";
pub(super) const TOOL_MOVE: &str = "tool_move";
pub(super) const TOOL_ROTATE: &str = "tool_rotate";
pub(super) const TOOL_SCALE: &str = "tool_scale";
pub(super) const FRAME_SELECTION: &str = "frame_selection";
pub(super) const CONVERT_DEMO_GEOMETRY: &str = "convert_demo_geometry";
pub(super) const MIGRATE_COMPONENTS: &str = "migrate_component_schemas";
pub(super) const WRITE_DRAFT: &str = "write_recovery_draft";
pub(super) const RESTORE_DRAFT: &str = "restore_recovery_draft";
pub(super) const PLAY_START: &str = "play";
pub(super) const PLAY_PAUSE: &str = "pause_or_resume";
pub(super) const PLAY_STEP: &str = "step_play";
pub(super) const PLAY_STOP: &str = "stop_play";
pub(super) const FOLLOW_LIVE_SCENE: &str = "follow_live_scene";
pub(super) const OPEN_LAST_PLAYED_SCENE: &str = "open_last_played_scene";
pub(super) const RUN_CURRENT_SCENE: &str = "run_current_scene";
pub(super) const RUN_SPECIFIC_SCENE: &str = "run_specific_scene";
pub(super) const PLAY_MUTE_AUDIO: &str = "toggle_play_audio_mute";
pub(super) const APPLY_PLAY_POSITIONS: &str = "apply_play_positions";
pub(super) const TEST_UI: &str = "test_runtime_ui";
pub(super) const SET_SCRIPT_WIDGET: &str = "set_script_widget";
const SET_SENSOR_CONNECTIONS_2D: &str = "set_sensor_connections2d";

use Scope::{ActiveEntity, Document, EntityScene, Scene};

const ACTIONS: &[Action] = &[
    action(UNDO, "Undo", "Edit", Document, ""),
    action(REDO, "Redo", "Edit", Document, ""),
    action(COPY, "Copy", "Edit", ActiveEntity, ""),
    action(PASTE, "Paste", "Edit", EntityScene, ""),
    action(DUPLICATE, "Duplicate", "Edit", EntityScene, ""),
    action(SAVE_COPY, "Save copy…", "File", Document, ""),
    action(SAVE, "Save", "File", Document, ""),
    action(SAVE_ALL, "Save All", "File", Document, ""),
    action(SHOW_RECOVERY, "Recovery Copies…", "File", Document, ""),
    action(
        MIGRATE_COMPONENTS,
        "Migrate component schemas…",
        "File",
        Document,
        "",
    ),
    action(WRITE_DRAFT, "Write recovery draft", "File", Document, ""),
    action(
        RESTORE_DRAFT,
        "Restore recovery draft",
        "File",
        Document,
        "",
    ),
    action(FIND, "Find Action", "Edit", Document, ""),
    action(SEARCH_EVERYWHERE, "Search Everywhere", "Edit", Document, ""),
    action(FIND_IN_FILES, "Find in Files", "Edit", Document, ""),
    action(FRAME_SELECTION, "Frame selection", "View", ActiveEntity, ""),
    action(TOOL_SELECT, "Select tool", "View", Document, ""),
    action(TOOL_MOVE, "Move tool", "View", Document, ""),
    action(TOOL_ROTATE, "Rotate tool", "View", Document, ""),
    action(TOOL_SCALE, "Scale tool", "View", Document, ""),
    action(PLAY_START, "Play", "Scene", Document, ""),
    action(PLAY_PAUSE, "Pause or resume", "Scene", Document, ""),
    action(PLAY_STEP, "Step play", "Scene", Document, ""),
    action(PLAY_STOP, "Stop play", "Scene", Document, ""),
    action(
        FOLLOW_LIVE_SCENE,
        "Follow live scene",
        "Scene",
        Document,
        "",
    ),
    action(
        OPEN_LAST_PLAYED_SCENE,
        "Open last played scene",
        "Scene",
        Document,
        "",
    ),
    action(
        RUN_CURRENT_SCENE,
        "Run current scene externally",
        "Scene",
        Document,
        "",
    ),
    action(
        RUN_SPECIFIC_SCENE,
        "Run specific scene externally…",
        "Scene",
        Document,
        "",
    ),
    action(
        PLAY_MUTE_AUDIO,
        "Toggle Play Audio Mute",
        "Scene",
        Document,
        "",
    ),
    action(
        APPLY_PLAY_POSITIONS,
        "Apply Play Positions",
        "Scene",
        Document,
        "",
    ),
    action(
        TEST_UI,
        "Test runtime UI at preview size",
        "Runtime UI",
        Document,
        "",
    ),
    action(CREATE_SCENE, "New scene…", "Scene", Document, "id, title"),
    action(
        FIRST_PERSON_RIG,
        "First Person Rig",
        "Gameplay",
        EntityScene,
        "",
    ),
    action(
        THIRD_PERSON_RIG,
        "Third Person Rig",
        "Gameplay",
        EntityScene,
        "",
    ),
    action(ADD_GOAL, "Goal / Finish", "Gameplay", EntityScene, ""),
    action(
        ADD_GOAL_TRIGGER,
        "Add goal trigger to entity",
        "Gameplay",
        ActiveEntity,
        "entity, offers_restart",
    ),
    action(NEXT_SCENE_TAB, "Next scene tab", "Scene", Document, ""),
    action(
        PREVIOUS_SCENE_TAB,
        "Previous scene tab",
        "Scene",
        Document,
        "",
    ),
    action(
        CLOSE_ACTIVE_SCENE_TAB,
        "Close scene tab",
        "Scene",
        Document,
        "",
    ),
    action(
        CONVERT_DEMO_GEOMETRY,
        "Convert Demo Geometry…",
        "Scene",
        Scene,
        "scene, tick",
    ),
    action(
        CREATE_SKINNED_SCENE,
        "Create skinned scene",
        "Scene",
        Document,
        "id, title, asset, playback",
    ),
    action(
        SET_ANIMATION_PLAYBACK,
        "Set animation playback",
        "Scene",
        Scene,
        "scene, playback",
    ),
    action(
        SET_ANIMATION_MARKERS,
        "Set animation markers",
        "Scene",
        Scene,
        "scene, markers (clip, time_ms, name per marker)",
    ),
    action(
        SET_PARTICLE_EMITTER,
        "Set particle emitter",
        "Entity",
        ActiveEntity,
        "scene, entity, emitter",
    ),
    action(
        SET_TERRAIN,
        "Set terrain",
        "Scene",
        EntityScene,
        "scene, terrain",
    ),
    action(
        SCULPT_TERRAIN,
        "Sculpt terrain",
        "Scene",
        EntityScene,
        "scene, brush",
    ),
    action(
        SET_CHARACTER,
        "Edit character settings",
        "Scene",
        EntityScene,
        "scene, character",
    ),
    action(
        SET_SENSOR_CONNECTIONS_2D,
        "Set 2D sensor connections",
        "Entity",
        ActiveEntity,
        "scene, entity, connections",
    ),
    action(
        SET_NAVIGATION,
        "Edit navigation board",
        "Scene",
        EntityScene,
        "scene, navigation",
    ),
    action(BAKE_NAVIGATION, "Bake navigation", "Scene", EntityScene, ""),
    action(
        SET_DUEL,
        "Edit duel frame data",
        "Scene",
        EntityScene,
        "scene, duel",
    ),
    action(
        CREATE_RUNTIME_UI,
        "Create and attach runtime UI",
        "Runtime UI",
        Scene,
        "scene, document, font, starter",
    ),
    action(
        super::character::MAKE_FINISH_MARKER,
        "Make Finish Marker",
        "Gameplay",
        ActiveEntity,
        "",
    ),
    action(
        EDIT_RUNTIME_UI,
        "Edit runtime UI widget",
        "Runtime UI",
        Document,
        "document, operation",
    ),
    action(
        LINK_RUNTIME_UI,
        "Link a scene to existing runtime UI",
        "Runtime UI",
        Scene,
        "scene, source_scene",
    ),
    action(
        SET_DEFAULT_RUNTIME_UI,
        "Set project Default UI",
        "Project",
        Document,
        "source_scene",
    ),
    action(
        SET_SCENE_RUNTIME_UI_MODE,
        "Set scene UI mode",
        "Runtime UI",
        EntityScene,
        "scene, mode",
    ),
    action(
        SET_RUNTIME_UI_STARTUP_PAGE,
        "Set this scene's runtime UI startup page",
        "Runtime UI",
        Scene,
        "scene, page",
    ),
    action(
        "set_gameplay_value",
        "Set gameplay variable",
        "Scene",
        EntityScene,
        "scene, name, value",
    ),
    action(
        "set_game_variable",
        "Set game variable",
        "Project",
        Document,
        "name, value",
    ),
    action(
        "set_script_visual_pointer_events",
        "Set script visual pointer events",
        "Scene",
        EntityScene,
        "scene, enabled",
    ),
    action(
        "set_world_selection",
        "Set world selection",
        "Scene",
        EntityScene,
        "scene, settings",
    ),
    action(
        "set_gameplay_saves",
        "Set gameplay save slots",
        "Project",
        Document,
        "settings, project_id",
    ),
    action(
        "set_gameplay_ui_action",
        "Set gameplay button action",
        "Runtime UI",
        EntityScene,
        "scene, id, binding",
    ),
    action(
        SET_HUD_GAMEPLAY_LABEL,
        "Bind HUD label to gameplay variable",
        "Runtime UI",
        EntityScene,
        "scene, widget, binding",
    ),
    action(
        SET_WIDGET_GAMEPLAY_VISIBILITY,
        "Bind widget visibility to a gameplay toggle",
        "Runtime UI",
        EntityScene,
        "scene, widget, binding",
    ),
    action(
        SET_SCRIPT_WIDGET,
        "Name UI widget for scripts",
        "Runtime UI",
        EntityScene,
        "scene, widget, name",
    ),
    action(
        "set_input_map",
        "Edit input bindings",
        "Tools",
        Document,
        "map",
    ),
    action(
        "set_animation_graph",
        "Edit animation graph asset",
        "Assets",
        Document,
        "id, graph",
    ),
    action(
        "share_animation_state_machine",
        "Share animation state machine",
        "Assets",
        ActiveEntity,
        "scene, entity, id",
    ),
    action(
        "set_behavior_graph",
        "Edit gameplay graph asset",
        "Assets",
        Document,
        "id, graph",
    ),
    action(
        "migrate_behavior_graph",
        "Edit shared gameplay graph and bindings",
        "Assets",
        Document,
        "id, graph, bindings",
    ),
    action(
        "share_behavior_graph",
        "Share gameplay state machine",
        "Assets",
        ActiveEntity,
        "scene, entity, id",
    ),
    action(
        "set_gameplay_catalog",
        "Edit gameplay catalog",
        "Tools",
        Document,
        "catalog",
    ),
    action(
        "capture_prefab",
        "Capture prefab",
        "Prefabs",
        ActiveEntity,
        "prefab, entities",
    ),
    action(
        "define_prefab",
        "Edit prefab definition",
        "Prefabs",
        Document,
        "prefab, definition",
    ),
    action(
        "instantiate_prefab",
        "Instantiate prefab",
        "Prefabs",
        EntityScene,
        "prefab, instance, parent, transform",
    ),
    action(
        "revert_prefab_overrides",
        "Revert prefab overrides",
        "Prefabs",
        EntityScene,
        "instance, entity",
    ),
    action(
        "apply_prefab_overrides",
        "Apply overrides to prefab",
        "Prefabs",
        EntityScene,
        "instance",
    ),
    action(
        "detach_prefab",
        "Detach prefab instance",
        "Prefabs",
        EntityScene,
        "instance",
    ),
    action(
        APPLY_RECIPE,
        "Apply recipe",
        "Prefabs",
        EntityScene,
        "request",
    ),
    action(
        REFRESH_RECIPE,
        "Refresh recipe",
        "Prefabs",
        EntityScene,
        "request",
    ),
    action(
        DEFINE_RECIPE,
        "Edit recipe definition",
        "Prefabs",
        Document,
        "recipe, definition",
    ),
    action(
        INSTALL_RECIPE_PACKAGE,
        "Install recipe package",
        "Prefabs",
        Document,
        "package",
    ),
    action(
        INSTALL_RECIPE_PACKAGES,
        "Install recipe package set",
        "Prefabs",
        Document,
        "packages",
    ),
    action(
        "set_entity_property",
        "Edit selected property",
        "Scene",
        ActiveEntity,
        "entities, property",
    ),
    action(
        "create_entity",
        "Create entity",
        "Scene",
        EntityScene,
        "entity",
    ),
    action(RENAME, "Rename entity", "Scene", ActiveEntity, "name"),
    action(
        "set_entity_transform",
        "Set entity transform",
        "Scene",
        ActiveEntity,
        "transform",
    ),
    action(
        "reparent_entity",
        "Reparent entity",
        "Scene",
        ActiveEntity,
        "parent, mode",
    ),
    action(
        "set_entity_editor_state",
        "Set entity editor visibility and lock",
        "Scene",
        EntityScene,
        "entity, state",
    ),
    action(
        "set_entity_visual",
        "Set entity visual",
        "Scene",
        ActiveEntity,
        "visual",
    ),
    action(DELETE_ENTITY, "Delete entity", "Scene", ActiveEntity, ""),
    action(
        "set_project_title",
        "Set project title",
        "File",
        Document,
        "title",
    ),
    action(
        "set_project_settings",
        "Set project player defaults",
        "File",
        Document,
        "settings",
    ),
    action(
        "set_project_branding",
        "Set project branding",
        "Project",
        Document,
        "branding",
    ),
    action(
        "set_collision_layers",
        "Set project collision layers",
        "File",
        Document,
        "layers",
    ),
    action(
        "set_nvidia_settings",
        "Set NVIDIA project configuration",
        "File",
        Document,
        "project_id, configuration",
    ),
    action("set_default_scene", "Set default scene", "Scene", Scene, ""),
    action(
        "set_scene_title",
        "Set scene title",
        "Scene",
        Scene,
        "title",
    ),
    action(
        "set_scene_folder",
        "Set scene folder",
        "Scene",
        Scene,
        "folder",
    ),
    action(
        super::scene_cameras::SET_SCENE_CAMERAS,
        "Set scene cameras",
        "Scene",
        Scene,
        "cameras",
    ),
    action(
        "set_scene_background",
        "Set scene background",
        "Scene",
        Scene,
        "color",
    ),
    action(
        "set_scene_projection",
        "Set camera projection",
        "Scene",
        Scene,
        "projection",
    ),
    action(SET_ENTITY_HDR, "Set HDR lighting", "Scene", Scene, "hdr"),
    action(
        SET_PHYSICS_HINGES,
        "Set physics hinges",
        "Scene",
        Scene,
        "joints",
    ),
    action(
        SET_PHYSICS_CONSTRAINTS,
        "Set fixed and slider joints",
        "Scene",
        Scene,
        "constraints",
    ),
    action(
        SET_PHYSICS_COLLIDER,
        "Set physics collider",
        "Scene",
        Scene,
        "collider",
    ),
    action(
        SET_COLLIDER_FILTER,
        "Set collider filter",
        "Scene",
        Scene,
        "body, filter",
    ),
    action(
        SET_ALPHA_TO_COVERAGE,
        "Set alpha-to-coverage",
        "Scene",
        Scene,
        "enabled",
    ),
    action(
        SET_MATERIAL_ANISOTROPY,
        "Set material anisotropy",
        "Scene",
        Scene,
        "anisotropy",
    ),
    action(
        "set_visibility_materials",
        "Set indexed materials",
        "Scene",
        Scene,
        "cooked_materials",
    ),
    action(
        SET_VISIBILITY_TRANSPARENCY,
        "Set indexed transparency",
        "Scene",
        Scene,
        "transparency",
    ),
    action(
        SET_HYBRID_SPRITE,
        "Set world sprite",
        "Scene",
        Scene,
        "index, sprite",
    ),
    action(
        SET_LOCAL_LIGHTS,
        "Set local lights",
        "Scene",
        Scene,
        "lights",
    ),
    action(
        SET_SHADOW_CASCADES,
        "Set shadow cascades",
        "Scene",
        Scene,
        "shadow_cascades",
    ),
    action(SET_FOG, "Set fog", "Scene", Scene, "fog"),
    action(
        SET_HEIGHT_FOG,
        "Set height fog",
        "Scene",
        Scene,
        "height_fog",
    ),
    action(SET_BLOOM, "Set bloom", "Scene", Scene, "bloom"),
    action(
        SET_SCREEN_EDGES,
        "Set screen edges",
        "Scene",
        Scene,
        "screen outline",
    ),
    action(SET_GRADE, "Set color grade", "Scene", Scene, "grade"),
    action(
        SET_AO,
        "Set ambient occlusion",
        "Scene",
        Scene,
        "ambient_occlusion",
    ),
];

fn lookup(id: &str) -> Result<Action> {
    let id = match id {
        "set_gameplay_integer" => "set_gameplay_value",
        "set_hud_integer_label" => SET_HUD_GAMEPLAY_LABEL,
        id => id,
    };
    ACTIONS
        .iter()
        .find(|action| action.id == id)
        .copied()
        .with_context(|| format!("Unknown action {id:?}"))
}

pub(super) fn action_label(id: &str) -> Option<&'static str> {
    lookup(id).ok().map(|action| action.label)
}

fn command_action(command: &EditCommand) -> &'static str {
    match command {
        EditCommand::SetAnimationGraph { .. } => "set_animation_graph",
        EditCommand::ShareAnimationStateMachine { .. } => "share_animation_state_machine",
        EditCommand::SetBehaviorGraph { .. } => "set_behavior_graph",
        EditCommand::MigrateBehaviorGraph { .. } => "migrate_behavior_graph",
        EditCommand::ShareBehaviorGraph { .. } => "share_behavior_graph",
        EditCommand::CreateRuntimeUi { .. } => CREATE_RUNTIME_UI,
        EditCommand::MakeFinishMarker { .. } => super::character::MAKE_FINISH_MARKER,
        EditCommand::AddGoalTrigger { .. } => ADD_GOAL_TRIGGER,
        EditCommand::LinkRuntimeUi { .. } => LINK_RUNTIME_UI,
        EditCommand::SetDefaultRuntimeUi { .. } => SET_DEFAULT_RUNTIME_UI,
        EditCommand::SetSceneRuntimeUiMode { .. } => SET_SCENE_RUNTIME_UI_MODE,
        EditCommand::SetRuntimeUiStartupPage { .. } => SET_RUNTIME_UI_STARTUP_PAGE,
        EditCommand::EditRuntimeUi { .. } => EDIT_RUNTIME_UI,
        EditCommand::SetGameplayValue { .. } => "set_gameplay_value",
        EditCommand::SetGameVariable { .. } => "set_game_variable",
        EditCommand::SetScriptVisualPointerEvents { .. } => "set_script_visual_pointer_events",
        EditCommand::SetWorldSelection { .. } => "set_world_selection",
        EditCommand::SetGameplaySaves { .. } => "set_gameplay_saves",
        EditCommand::SetGameplayCatalog { .. } => "set_gameplay_catalog",
        EditCommand::SetGameplayUiAction { .. } => "set_gameplay_ui_action",
        EditCommand::SetHudGameplayLabel { .. } => SET_HUD_GAMEPLAY_LABEL,
        EditCommand::SetWidgetGameplayVisibility { .. } => SET_WIDGET_GAMEPLAY_VISIBILITY,
        EditCommand::SetScriptWidget { .. } => SET_SCRIPT_WIDGET,
        EditCommand::SetInputMap { .. } => "set_input_map",
        EditCommand::Undo {} => UNDO,
        EditCommand::Redo {} => REDO,
        EditCommand::CreateEntity { .. } | EditCommand::PlaceMeshOnGround { .. } => "create_entity",
        EditCommand::DuplicateEntities { .. } => DUPLICATE,
        EditCommand::PasteEntities { .. } => PASTE,
        EditCommand::RenameEntity { .. } => RENAME,
        EditCommand::SetEntityTransform { .. } => "set_entity_transform",
        EditCommand::ReparentEntity { .. } => "reparent_entity",
        EditCommand::SetEntityEditorState { .. } => "set_entity_editor_state",
        EditCommand::SetEntityVisual { .. } => "set_entity_visual",
        EditCommand::SetEntityProperty { .. } => "set_entity_property",
        EditCommand::DeleteEntity { .. } => DELETE_ENTITY,
        EditCommand::SetProjectTitle { .. } => "set_project_title",
        EditCommand::SetProjectBranding { .. } => "set_project_branding",
        EditCommand::SetProjectSettings { .. } => "set_project_settings",
        EditCommand::SetCollisionLayers { .. } => "set_collision_layers",
        EditCommand::SetNvidiaSettings { .. } => "set_nvidia_settings",
        EditCommand::SetDefaultScene { .. } => "set_default_scene",
        EditCommand::CreateScene { .. } | EditCommand::CreateScene2d { .. } => CREATE_SCENE,
        EditCommand::ConvertDemoGeometry { .. } => CONVERT_DEMO_GEOMETRY,
        EditCommand::CreateSkinnedScene { .. } => CREATE_SKINNED_SCENE,
        EditCommand::SetAnimationPlayback { .. } => SET_ANIMATION_PLAYBACK,
        EditCommand::SetAnimationMarkers { .. } => SET_ANIMATION_MARKERS,
        EditCommand::SetParticleEmitter { .. } => SET_PARTICLE_EMITTER,
        EditCommand::SetTerrain { .. } => SET_TERRAIN,
        EditCommand::SculptTerrain { .. } => SCULPT_TERRAIN,
        EditCommand::SetSceneTitle { .. } => "set_scene_title",
        EditCommand::SetSceneFolder { .. } => "set_scene_folder",
        EditCommand::SetSceneCameras { .. } => super::scene_cameras::SET_SCENE_CAMERAS,
        EditCommand::SetSceneBackground { .. } => "set_scene_background",
        EditCommand::SetSceneProjection { .. } => "set_scene_projection",
        EditCommand::SetPhysicsHinges { .. } => SET_PHYSICS_HINGES,
        EditCommand::SetPhysicsConstraints { .. } => SET_PHYSICS_CONSTRAINTS,
        EditCommand::SetPhysicsCollider { .. } => SET_PHYSICS_COLLIDER,
        EditCommand::SetColliderFilter { .. } => SET_COLLIDER_FILTER,
        EditCommand::SetSceneAlphaToCoverage { .. } => SET_ALPHA_TO_COVERAGE,
        EditCommand::SetMaterialAnisotropy { .. } => SET_MATERIAL_ANISOTROPY,
        EditCommand::SetVisibilityMaterials { .. } => "set_visibility_materials",
        EditCommand::SetVisibilityTransparency { .. } => SET_VISIBILITY_TRANSPARENCY,
        EditCommand::SetHybridSprite { .. } => SET_HYBRID_SPRITE,
        EditCommand::SetEntityHdr { .. } => SET_ENTITY_HDR,
        EditCommand::SetLocalLights { .. } => SET_LOCAL_LIGHTS,
        EditCommand::SetShadowCascades { .. } => SET_SHADOW_CASCADES,
        EditCommand::SetFog { .. } => SET_FOG,
        EditCommand::SetHeightFog { .. } => SET_HEIGHT_FOG,
        EditCommand::SetBloom { .. } => SET_BLOOM,
        EditCommand::SetScreenEdges { .. } => SET_SCREEN_EDGES,
        EditCommand::SetGrade { .. } => SET_GRADE,
        EditCommand::SetAmbientOcclusion { .. } => SET_AO,
        EditCommand::SetCharacter { .. } => SET_CHARACTER,
        EditCommand::SetSensorConnections2d { .. } => SET_SENSOR_CONNECTIONS_2D,
        EditCommand::SetNavigation { .. } => SET_NAVIGATION,
        EditCommand::BakeNavigation { .. } => BAKE_NAVIGATION,
        EditCommand::SetDuel { .. } => SET_DUEL,
        EditCommand::CapturePrefab { .. } => "capture_prefab",
        EditCommand::DefinePrefab { .. } => "define_prefab",
        EditCommand::InstantiatePrefab { .. } => "instantiate_prefab",
        EditCommand::RevertPrefabOverrides { .. } => "revert_prefab_overrides",
        EditCommand::ApplyPrefabOverrides { .. } => "apply_prefab_overrides",
        EditCommand::DetachPrefab { .. } => "detach_prefab",
        EditCommand::ApplyRecipe { .. } => APPLY_RECIPE,
        EditCommand::RefreshRecipe { .. } => REFRESH_RECIPE,
        EditCommand::DefineRecipe { .. } => DEFINE_RECIPE,
        EditCommand::InstallRecipePackage { .. } => INSTALL_RECIPE_PACKAGE,
        EditCommand::InstallRecipePackages { .. } => INSTALL_RECIPE_PACKAGES,
    }
}

fn parse_arguments(action: Action, arguments: &str) -> Result<EditCommand> {
    let mut fields: serde_json::Map<String, Value> = serde_json::from_str(arguments)
        .context("Expected a JSON object with the action arguments")?;
    ensure!(
        !fields.contains_key("command"),
        "The action supplies the command ID"
    );
    fields.insert("command".into(), Value::String(action.id.into()));
    serde_json::from_value(Value::Object(fields))
        .with_context(|| format!("Invalid arguments for {}", action.label))
}

#[derive(Default)]
pub(super) struct Palette {
    open: bool,
    focus: bool,
    query: String,
    form: Option<(Action, String)>,
    error: Option<String>,
}

impl Palette {
    pub fn is_open(&self) -> bool {
        self.open
    }
}

impl Editor {
    pub(super) fn editor_action_ids(&self) -> impl Iterator<Item = &str> {
        ACTIONS
            .iter()
            .map(|action| action.id)
            .chain(self.extension_actions().map(|(id, _, _)| id))
    }

    pub(super) fn project_search_actions(
        &self,
    ) -> impl Iterator<Item = (&str, &str, &str, Option<&str>)> {
        ACTIONS
            .iter()
            .copied()
            .filter(|action| !matches!(action.id, SEARCH_EVERYWHERE | FIND_IN_FILES))
            .map(|action| {
                (
                    action.id,
                    action.label,
                    action.group,
                    self.unavailable(action, true),
                )
            })
            .chain(
                self.extension_actions()
                    .map(|(id, label, reason)| (id, label, "Extensions", reason)),
            )
    }

    pub(super) fn action_catalog(&self) -> Vec<Value> {
        ACTIONS
            .iter()
            .map(|&action| {
                json!({
                    "id": action.id,
                    "label": action.label,
                    "group": action.group,
                    "arguments": match action.id {
                        COPY => "Optional scene and entity IDs in a copy_entities request",
                        PASTE => "scene, optional parent, clipboard from a copy_entities response",
                        APPLY_PLAY_POSITIONS => "sample from inspect_play_positions and chosen entity IDs in an apply_play_positions request",
                        _ => action.arguments,
                    },
                    "unavailable": self.unavailable(action, true),
                })
            })
            .chain(self.extension_actions().map(|(id, label, reason)| {
                json!({
                    "id": id, "label": label, "group": "Extensions", "arguments": "",
                    "unavailable": reason,
                })
            }))
            .collect()
    }

    pub(super) fn execute(&mut self, command: EditCommand) {
        let id = command_action(&command);
        if let Err(error) = self.invoke_action(id, Some(command)) {
            self.report_action_error(format!("{error:#}"));
        }
    }

    pub(super) fn action_unavailable(&self, id: &str) -> Option<&'static str> {
        self.unavailable(lookup(id).ok()?, true)
    }

    fn unavailable(&self, action: Action, use_selection: bool) -> Option<&'static str> {
        if self.session.has_active_transaction() {
            return Some("Finish or cancel the current edit first");
        }
        use super::play::Mode;
        let mode = self.play.mode();
        match action.id {
            RUN_CURRENT_SCENE | RUN_SPECIFIC_SCENE => {
                return self
                    .document
                    .is_none()
                    .then_some("Open a project manifest first");
            }
            PLAY_START => return (mode == Mode::Playing).then_some("Play is already running"),
            PLAY_PAUSE | PLAY_STOP => return (mode == Mode::Editing).then_some("Start play first"),
            FOLLOW_LIVE_SCENE => return (mode == Mode::Editing).then_some("Start play first"),
            OPEN_LAST_PLAYED_SCENE if mode == Mode::Editing => {
                return self
                    .last_played_scene()
                    .is_none()
                    .then_some("Play a scene first");
            }
            PLAY_STEP => return (mode != Mode::Paused).then_some("Pause play before stepping"),
            PLAY_MUTE_AUDIO => return None,
            FIRST_PERSON_RIG | THIRD_PERSON_RIG if mode == Mode::Editing => {
                return self.player_rig_unavailable(None);
            }
            ADD_GOAL if mode == Mode::Editing => return self.goal_unavailable(),
            SHOW_RECOVERY if mode == Mode::Editing => {
                return (!self.recovery_available())
                    .then_some("Open a project with an editor state directory");
            }
            NEXT_SCENE_TAB | PREVIOUS_SCENE_TAB | CLOSE_ACTIVE_SCENE_TAB
                if mode == Mode::Editing && self.open_scene_tabs().len() < 2 =>
            {
                return Some("Open another scene tab first");
            }
            APPLY_PLAY_POSITIONS => return self.play_positions_unavailable(),
            FIND | SAVE | SAVE_ALL | SAVE_COPY | WRITE_DRAFT => {}
            _ if mode != Mode::Editing => {
                return Some("Stop play before changing the edit session");
            }
            _ => {}
        }
        if !use_selection {
            return None;
        }
        match action.id {
            MIGRATE_COMPONENTS if self.document.is_none() => {
                return Some("Open a project manifest first");
            }
            CONVERT_DEMO_GEOMETRY if !self.can_convert_selected_demo() => {
                return Some("Open a standard cube, parented-cube or cooked mesh demo");
            }
            SET_HYBRID_SPRITE if self.world_sprites().is_none() => {
                return Some("Open a hybrid scene with world sprites");
            }
            TEST_UI if self.runtime_ui_preview().is_none() => {
                return Some("Enable runtime UI authoring preview first");
            }
            CREATE_RUNTIME_UI | LINK_RUNTIME_UI => return self.runtime_ui_creation_unavailable(),
            super::character::MAKE_FINISH_MARKER => return self.finish_marker_unavailable(),
            EDIT_RUNTIME_UI
            | SET_RUNTIME_UI_STARTUP_PAGE
            | SET_HUD_GAMEPLAY_LABEL
            | SET_WIDGET_GAMEPLAY_VISIBILITY
            | SET_SCRIPT_WIDGET
            | "set_gameplay_ui_action"
                if document_for_scene(&self.session, &self.selected).is_none() =>
            {
                return Some("Open a scene with a runtime UI document");
            }
            SET_RUNTIME_UI_STARTUP_PAGE
            | SET_HUD_GAMEPLAY_LABEL
            | SET_WIDGET_GAMEPLAY_VISIBILITY
            | SET_SCRIPT_WIDGET
            | "set_gameplay_ui_action"
                if self
                    .session
                    .inspect_scene(&self.selected)
                    .is_ok_and(|scene| {
                        scene.scene.runtime_ui_mode() != RuntimeUiMode::Override
                    }) =>
            {
                return Some("Choose Use scene attachment in Scene Settings first");
            }
            APPLY_RECIPE | DEFINE_RECIPE if self.session.project().recipes().is_empty() => {
                return Some("This project has no recipes");
            }
            REFRESH_RECIPE if self.selected_recipe_instance().is_none() => {
                return Some("Select a linked recipe instance");
            }
            UNDO if !self.session.can_undo() => return Some("There is no edit to undo"),
            REDO if !self.session.can_redo() => return Some("There is no edit to redo"),
            SAVE if self.document.is_none() => return Some("No document is open"),
            WRITE_DRAFT if self.document.is_none() || !self.session.is_dirty() => {
                return Some("There are no committed unsaved edits");
            }
            RESTORE_DRAFT if self.session.is_dirty() => {
                return Some("Save the current edits first");
            }
            RESTORE_DRAFT
                if !self
                    .document
                    .as_ref()
                    .is_some_and(super::Document::draft_exists) =>
            {
                return Some("There is no recovery draft for this project");
            }
            "set_scene_projection" if self.projection().is_none() => {
                return Some("This scene has no editable camera");
            }
            SET_PHYSICS_HINGES
            | SET_PHYSICS_COLLIDER
            | SET_PHYSICS_CONSTRAINTS
            | SET_COLLIDER_FILTER
                if active_hinges(&self.session, &self.selected).is_none() =>
            {
                return Some("Open a physics scene");
            }
            "set_visibility_materials" if self.visibility_materials().is_none() => {
                return Some("Open a scene with an indexed mesh");
            }
            "set_visibility_materials" if self.hdr().is_some() => {
                return Some("Disable HDR lighting to change material mode");
            }
            SET_VISIBILITY_TRANSPARENCY if self.visibility_materials() != Some(true) => {
                return Some("Open an indexed scene with cooked materials enabled");
            }
            SET_ALPHA_TO_COVERAGE if self.alpha_to_coverage().is_none() => {
                return Some("Open a scene with mesh materials");
            }
            SET_MATERIAL_ANISOTROPY if self.material_anisotropy().is_none() => {
                return Some("Open a scene with material sampling");
            }
            CREATE_SKINNED_SCENE if self.assets.selected_animation().is_none() => {
                return Some("Select a cooked animation in Assets");
            }
            SET_ANIMATION_PLAYBACK if self.animation_playback().is_none() => {
                return Some("Open a skinned scene");
            }
            SET_ANIMATION_MARKERS if self.animation_markers().is_none() => {
                return Some("Open a skinned scene");
            }
            SET_PARTICLE_EMITTER if self.entities.selection_count() != 1 => {
                return Some("Select one entity");
            }
            DUPLICATE if self.entities.selection_count() == 0 => {
                return Some("Select an entity first");
            }
            SCULPT_TERRAIN if self.terrain().is_none() => {
                return Some("Add terrain to the active scene first");
            }
            BAKE_NAVIGATION => {
                if let Some(reason) = self.navigation_bake_unavailable() {
                    return Some(reason);
                }
            }
            SET_ENTITY_HDR if !self.supports_scene_hdr() => {
                return Some("Open a scene that supports HDR lighting authoring");
            }
            SET_LOCAL_LIGHTS | SET_SHADOW_CASCADES | SET_FOG | SET_HEIGHT_FOG | SET_BLOOM
            | SET_SCREEN_EDGES | SET_GRADE | SET_AO
                if self.local_lights().is_none() =>
            {
                return Some("Open a scene with HDR lighting");
            }
            _ => {}
        }
        if matches!(action.scope, EntityScene | ActiveEntity) {
            if action.id == COPY && self.selected_ui_widget().is_some() {
                return None;
            }
            let Some(scene) = scene_entities(&self.session, &self.selected) else {
                return Some("Open a scene with editable entities");
            };
            if action.scope == ActiveEntity {
                let Some(id) = self.entities.selected() else {
                    return Some("Select an entity first");
                };
                if action.id == SET_SENSOR_CONNECTIONS_2D
                    && (self.entities.selection_count() != 1
                        || !scene.entities.iter().any(|entity| {
                            entity.id == id
                                && entity
                                    .components
                                    .collider_2d()
                                    .is_some_and(|shape| shape.sensor)
                        }))
                {
                    return Some("Select an enabled 2D sensor");
                }
                if action.id == DELETE_ENTITY {
                    if self.entities.selection_count() != 1 {
                        return Some("Select one entity to delete");
                    }
                    if scene.editor_state(id).locked || scene.prefab_member(id).is_some() {
                        return Some("Unlock the entity or detach its prefab first");
                    }
                    if scene.has_character_collider(id) {
                        return Some("Remove its collider in Scene Settings → Character first");
                    }
                    if scene
                        .entities
                        .iter()
                        .any(|entity| entity.parent.as_deref() == Some(id))
                    {
                        return Some("Move or delete its children first");
                    }
                }
            }
        }
        None
    }

    fn default_arguments(&self, action: Action) -> Result<Value> {
        let mut args = match action.scope {
            Document => json!({}),
            Scene | EntityScene => json!({ "scene": self.selected }),
            ActiveEntity => json!({ "scene": self.selected, "entity": self.entities.selected() }),
        };
        let selected = || {
            let id = self.entities.selected().context("Select an entity first")?;
            scene_entities(&self.session, &self.selected)
                .and_then(|scene| scene.entities.iter().find(|entity| entity.id == id))
                .context("The selected entity no longer exists")
        };
        if action.id == "set_entity_property" {
            return Ok(json!({
                "scene": self.selected,
                "entities": self.entities.selected_ids().collect::<Vec<_>>(),
                "property": {"field":"transform","property":"translation","axis":"x",
                    "value": selected()?.transform.translation[0]},
            }));
        }
        if let Some(args) = self
            .prefab_arguments(action.id)
            .or_else(|| self.recipe_arguments(action.id))
            .or_else(|| self.recipe_package_arguments(action.id))
        {
            return Ok(args);
        }
        match action.id {
            DUPLICATE => args["entities"] = json!(self.entities.selected_ids().collect::<Vec<_>>()),
            SET_CHARACTER => args["character"] = json!(self.editable_character_settings()),
            SET_SENSOR_CONNECTIONS_2D => {
                let entity = selected()?;
                let connections = scene_entities(&self.session, &self.selected)
                    .and_then(|scene| scene.sensor_connections.get(&entity.id))
                    .map_or(&[][..], Vec::as_slice);
                args["connections"] = json!(connections);
            }
            SET_NAVIGATION => args["navigation"] = json!(self.editable_board_settings()),
            SET_DUEL => args["duel"] = json!(self.editable_duel_settings()),
            SET_ANIMATION_PLAYBACK => args["playback"] = json!(self.animation_playback()),
            SET_ANIMATION_MARKERS => args["markers"] = json!(self.animation_markers()),
            SET_PARTICLE_EMITTER => {
                args["emitter"] = json!(self.selected_particle_emitter().unwrap_or_default());
            }
            SET_TERRAIN => {
                let terrain = self.terrain().cloned().unwrap_or_default();
                args["terrain"] = json!(terrain);
            }
            SCULPT_TERRAIN => {
                let terrain = self.terrain().context("Add terrain first")?;
                let center = [
                    terrain.origin[0] + f32::from(terrain.width - 1) * terrain.cell_size * 0.5,
                    terrain.origin[2] + f32::from(terrain.depth - 1) * terrain.cell_size * 0.5,
                ];
                args["brush"] = json!(self.terrain_brush(center));
            }
            CREATE_SKINNED_SCENE => {
                let (id, title, asset) = self.skinned_scene_defaults()?;
                return Ok(json!({
                    "id": id, "title": title, "asset": asset,
                    "playback": zeph_render::AnimationPlayback::default(),
                }));
            }
            SET_ENTITY_HDR => args["hdr"] = json!(self.hdr().cloned().unwrap_or_default()),
            SET_LOCAL_LIGHTS => args["lights"] = json!(self.local_lights()),
            SET_SHADOW_CASCADES => args["shadow_cascades"] = json!(self.shadow_cascades()),
            SET_FOG => args["fog"] = json!(self.fog()),
            SET_HEIGHT_FOG => args["height_fog"] = json!(self.height_fog()),
            SET_BLOOM => args["bloom"] = json!(self.bloom()),
            SET_SCREEN_EDGES => args["screen_edges"] = json!(self.screen_edges()),
            SET_GRADE => args["grade"] = json!(self.grade()),
            SET_AO => args["ambient_occlusion"] = json!(self.ambient_occlusion()),
            CREATE_RUNTIME_UI => {
                args["document"] = json!(format!("ui/{}", default_document_name(&self.selected)));
                args["font"] = json!(super::assets::STARTER_FONT);
                args["starter"] = json!({"kind": "hud"});
            }
            super::character::MAKE_FINISH_MARKER => {
                let scene = self.selected.get(..237).unwrap_or(&self.selected);
                args["document"] = json!(format!("ui/{scene}-finish-ui"));
                args["font"] = json!(super::assets::STARTER_FONT);
            }
            LINK_RUNTIME_UI => {
                let source = self
                    .session
                    .project()
                    .scenes
                    .iter()
                    .find(|scene| scene.id != self.selected && scene.has_runtime_ui())
                    .context("No scene has an existing runtime UI document")?;
                args["source_scene"] = json!(source.id);
            }
            SET_DEFAULT_RUNTIME_UI => {
                let source = self.session.project().scenes.iter().find(|scene| {
                    scene.id == self.selected && scene.runtime_ui_mode() == RuntimeUiMode::Override
                });
                args["source_scene"] = json!(source.map(|scene| &scene.id));
            }
            SET_SCENE_RUNTIME_UI_MODE => {
                let scene = self.session.inspect_scene(&self.selected)?;
                args["mode"] = json!(scene.scene.runtime_ui_mode());
            }
            SET_RUNTIME_UI_STARTUP_PAGE => {
                let scene = self
                    .session
                    .project()
                    .scenes
                    .iter()
                    .find(|scene| scene.id == self.selected)
                    .context("Choose a scene")?;
                args["page"] = json!(scene.runtime_ui_startup_page());
            }
            EDIT_RUNTIME_UI => {
                let (id, document) = document_for_scene(&self.session, &self.selected)
                    .context("This scene has no runtime UI")?;
                let node = self
                    .selected_ui_widget()
                    .and_then(|selection| {
                        document
                            .nodes
                            .iter()
                            .find(|node| node.id == selection.widget)
                    })
                    .or_else(|| document.nodes.first());
                let operation = node.map_or_else(
                    || zeph_render::editing::RuntimeUiEdit::AddWidget {
                        node: zeph_ui::Node {
                            id: 1,
                            ..Default::default()
                        },
                    },
                    |node| zeph_render::editing::RuntimeUiEdit::SetWidget { node: node.clone() },
                );
                args["document"] = json!(id);
                args["operation"] = json!(operation);
            }
            "set_gameplay_value" => {
                let values = scene_entities(&self.session, &self.selected)
                    .context("Open an authored entity scene")?;
                let (name, value) = values
                    .gameplay_values
                    .first_key_value()
                    .map_or(("score", json!(0)), |(name, value)| {
                        (name.as_str(), json!(value))
                    });
                args["name"] = json!(name);
                args["value"] = json!(value);
            }
            "set_game_variable" => {
                let (name, value) = self
                    .session
                    .project()
                    .game_variables()
                    .first_key_value()
                    .map_or(("score", json!(0)), |(name, value)| {
                        (name.as_str(), json!(value))
                    });
                args["name"] = json!(name);
                args["value"] = value;
            }
            "set_script_visual_pointer_events" => {
                let world = scene_entities(&self.session, &self.selected)
                    .context("Open an authored entity scene")?;
                args["enabled"] = json!(!world.script_visual_pointer_events);
            }
            "set_world_selection" => {
                let world = scene_entities(&self.session, &self.selected)
                    .context("Open an authored entity scene")?;
                args["settings"] = json!(world.world_selection);
            }
            "set_gameplay_saves" => {
                let project = self.session.project();
                args["settings"] = json!(project.gameplay_saves());
                args["project_id"] = json!(
                    project
                        .project_id()
                        .unwrap_or_else(zeph_streamline::Uuid::new_v4)
                );
            }
            "set_gameplay_ui_action" => {
                let project = self.session.project();
                let scene = &project.scenes[project.scene_index(Some(&self.selected))?];
                let (id, binding) = scene
                    .gameplay_ui_actions()
                    .next()
                    .context("Create a button action in Scene Settings first")?;
                args["id"] = json!(id);
                args["binding"] = json!(binding);
            }
            SET_HUD_GAMEPLAY_LABEL => {
                let (_, document) = document_for_scene(&self.session, &self.selected)
                    .context("This scene has no Runtime UI")?;
                let definition = self
                    .session
                    .project()
                    .scenes
                    .iter()
                    .find(|scene| scene.id == self.selected)
                    .context("Scene is missing")?;
                let mut widget = None;
                let selected = self.selected_ui_widget().map(|selection| selection.widget);
                document.visit_widgets(|node, layer| {
                    if layer == zeph_ui::Layer::Hud
                        && matches!(node.kind, zeph_ui::Widget::Label)
                        && !definition.hud_label_has_builtin_binding(node.id)
                        && (widget.is_none() || selected == Some(node.id))
                    {
                        widget = Some(node.id);
                    }
                })?;
                let widget = widget.context("Add an ordinary label on the HUD first")?;
                let binding = definition
                    .hud_gameplay_label(widget)
                    .or_else(|| {
                        let variables = self
                            .session
                            .project()
                            .gameplay_variables_for(definition.entities());
                        let variable = variables.keys().next()?;
                        Some(zeph_render::HudGameplayLabelBinding {
                            variable: variable.clone(),
                            prefix: String::new(),
                        })
                    })
                    .context(
                        "Add a gameplay variable in Scene Settings or Project Settings first",
                    )?;
                args["widget"] = json!(widget);
                args["binding"] = json!(binding);
            }
            SET_WIDGET_GAMEPLAY_VISIBILITY => {
                let selection = self
                    .selected_ui_widget()
                    .context("Select a UI widget first")?;
                let project = self.session.project();
                let scene = &project.scenes[project.scene_index(Some(&self.selected))?];
                let binding = scene
                    .gameplay_visibility(selection.widget)
                    .or_else(|| {
                        let variables = project.gameplay_variables_for(scene.entities());
                        variables
                            .iter()
                            .find(|(_, value)| {
                                matches!(value, zeph_render::GameplayValue::Toggle(_))
                            })
                            .map(|(name, _)| zeph_render::GameplayVisibilityBinding {
                                variable: name.clone(),
                                visible_when: true,
                            })
                    })
                    .context("Add a Toggle in Scene Settings or Project Settings first")?;
                args["widget"] = json!(selection.widget);
                args["binding"] = json!(binding);
            }
            SET_SCRIPT_WIDGET => bail!("Use Script name in the widget Inspector"),
            "set_input_map" => args["map"] = json!(self.session.project().input_map()),
            "set_gameplay_catalog" => {
                args["catalog"] = json!(self.session.project().gameplay_catalog())
            }
            "create_entity" => {
                let scene = scene_entities(&self.session, &self.selected)
                    .context("This scene has no editable entities")?;
                let id = (1..=scene.entities.len() + 1)
                    .map(|number| format!("entity-{number}"))
                    .find(|id| scene.entities.iter().all(|entity| entity.id != *id))
                    .context("No unused entity ID")?;
                args["entity"] = json!({ "id": id, "name": "Cube", "visual": { "type": "cube" } });
            }
            RENAME => args["name"] = json!(selected()?.name),
            "set_entity_transform" => args["transform"] = json!(selected()?.transform),
            "reparent_entity" => {
                args["parent"] = json!(selected()?.parent);
                args["mode"] = json!(zeph_render::editing::ReparentMode::KeepWorld);
            }
            "set_entity_editor_state" => {
                let scene = scene_entities(&self.session, &self.selected)
                    .context("Open a scene with authored entities")?;
                let entity = self
                    .entities
                    .selected()
                    .or_else(|| scene.entities.first().map(|entity| entity.id.as_str()));
                args["entity"] = json!(entity);
                let state = entity.map(|id| scene.editor_state(id)).unwrap_or_default();
                args["state"] = json!({"hidden": state.hidden, "locked": state.locked});
            }
            "set_entity_visual" => args["visual"] = json!(selected()?.visual),
            "set_project_title" => args["title"] = json!(self.session.project().title),
            "set_project_branding" => args["branding"] = json!(self.session.project().branding()),
            "set_project_settings" => {
                args["settings"] = json!(self.session.project().default_settings())
            }
            "set_collision_layers" => {
                args["layers"] = json!(self.session.project().collision_layers());
            }
            "set_nvidia_settings" => {
                let project = self.session.project();
                args["project_id"] = json!(
                    project
                        .project_id()
                        .unwrap_or_else(zeph_streamline::Uuid::new_v4)
                );
                args["configuration"] = json!(project.nvidia());
            }
            "set_scene_title" => args["title"] = json!(self.title),
            "set_scene_folder" => {
                args["folder"] = json!(
                    self.session
                        .inspect_scene(&self.selected)?
                        .scene
                        .editor_folder
                )
            }
            super::scene_cameras::SET_SCENE_CAMERAS => {
                args["cameras"] = json!(self.camera_scene().map(|scene| &scene.cameras))
            }
            "set_scene_background" => args["color"] = json!(self.background),
            "set_scene_projection" => args["projection"] = json!(self.projection()),
            SET_PHYSICS_HINGES => {
                args["joints"] =
                    json!(active_hinges(&self.session, &self.selected).map(|view| view.joints));
            }
            SET_PHYSICS_CONSTRAINTS => {
                args["constraints"] = json!(
                    active_constraints(&self.session, &self.selected).map(|view| view.constraints)
                );
            }
            SET_PHYSICS_COLLIDER => {
                args["body"] = json!(0);
                args["collider"] = json!(
                    super::lighting::scene(&self.session, &self.selected)
                        .and_then(|scene| scene.physics_collider(0))
                );
            }
            SET_COLLIDER_FILTER => {
                args["body"] = json!(0);
                args["filter"] = json!(
                    super::lighting::scene(&self.session, &self.selected)
                        .and_then(|scene| scene.collider_filter(0))
                        .cloned()
                        .unwrap_or_default()
                );
            }
            "set_visibility_materials" => {
                args["cooked_materials"] = json!(self.visibility_materials())
            }
            SET_VISIBILITY_TRANSPARENCY => {
                args["transparency"] = json!(self.visibility_transparency())
            }
            SET_HYBRID_SPRITE => {
                args["index"] = json!(0);
                args["sprite"] = json!(self.world_sprites().and_then(|sprites| sprites.first()));
            }
            SET_ALPHA_TO_COVERAGE => args["enabled"] = json!(self.alpha_to_coverage()),
            SET_MATERIAL_ANISOTROPY => args["anisotropy"] = json!(self.material_anisotropy()),
            _ => {}
        }
        Ok(args)
    }

    pub(super) fn invoke_action(&mut self, id: &str, command: Option<EditCommand>) -> Result<()> {
        if id.contains('/') {
            ensure!(
                command.is_none(),
                "This registered action takes no edit arguments"
            );
            return self.invoke_extension_action(id);
        }
        let action = lookup(id)?;
        let use_selection = command.is_none() && !matches!(id, UNDO | REDO);
        if let Some(reason) = self.unavailable(action, use_selection) {
            anyhow::bail!("{reason}");
        }
        if let Some(command) = command {
            ensure!(
                command_action(&command) == action.id,
                "Arguments do not match {}",
                action.label
            );
            return self.apply_edit(command);
        }
        ensure!(
            id != COPY,
            "Use the copy_entities request to read selected branches"
        );
        ensure!(
            id != PASTE,
            "Supply the copied entity clipboard in the paste edit"
        );
        ensure!(
            id != APPLY_PLAY_POSITIONS,
            "Use the apply_play_positions request to choose the runtime positions to keep"
        );
        if id == FIND {
            self.open_palette();
            return Ok(());
        }
        if matches!(id, SEARCH_EVERYWHERE | FIND_IN_FILES) {
            self.search_request = Some(if id == FIND_IN_FILES {
                super::workspace::SearchMode::Text
            } else {
                super::workspace::SearchMode::Named
            });
            return Ok(());
        }
        if matches!(id, RUN_CURRENT_SCENE | RUN_SPECIFIC_SCENE) {
            self.scene_run_action = Some(if id == RUN_CURRENT_SCENE {
                super::workspace::SceneRunAction::Current
            } else {
                super::workspace::SceneRunAction::Choose
            });
            return Ok(());
        }
        if id == FRAME_SELECTION {
            return self.navigate(super::navigation::CameraCommand::FrameSelection);
        }
        if matches!(id, NEXT_SCENE_TAB | PREVIOUS_SCENE_TAB) {
            return self.cycle_scene_tab(id == NEXT_SCENE_TAB);
        }
        if id == CLOSE_ACTIVE_SCENE_TAB {
            return self.close_scene_tab(&self.selected.clone());
        }
        if let Some(tool) = super::viewport::TransformTool::from_action(id) {
            return self.set_transform_settings(super::viewport::TransformSettings {
                tool,
                ..self.transform_settings()
            });
        }
        if id == CONVERT_DEMO_GEOMETRY {
            return self.open_demo_conversion();
        }
        if id == MIGRATE_COMPONENTS {
            return self.open_component_migration();
        }
        use super::play::{Command as PlayCommand, Mode};
        let mode = self.play.mode();
        let play_command = match id {
            PLAY_START if mode == Mode::Paused => Some(PlayCommand::Resume),
            PLAY_START => Some(PlayCommand::Start),
            PLAY_PAUSE if mode == Mode::Paused => Some(PlayCommand::Resume),
            PLAY_PAUSE => Some(PlayCommand::Pause),
            PLAY_STEP => Some(PlayCommand::Step),
            PLAY_STOP => Some(PlayCommand::Stop),
            TEST_UI => Some(PlayCommand::StartUiTest),
            _ => None,
        };
        if let Some(command) = play_command {
            return self.change_play(command);
        }
        if id == FOLLOW_LIVE_SCENE {
            self.toggle_follow_live_scene();
            return Ok(());
        }
        if id == OPEN_LAST_PLAYED_SCENE {
            return self.open_last_played_scene();
        }
        if id == ADD_GOAL {
            return self.open_goal_setup(None);
        }
        if matches!(id, FIRST_PERSON_RIG | THIRD_PERSON_RIG) {
            let perspective = if id == FIRST_PERSON_RIG {
                CameraPerspective::FirstPerson
            } else {
                CameraPerspective::ThirdPerson
            };
            return self.create_player_rig(perspective, None);
        }
        if id == PLAY_MUTE_AUDIO {
            self.set_play_audio_muted(!self.play_audio_muted());
            return Ok(());
        }
        if id == WRITE_DRAFT {
            self.document
                .as_ref()
                .context("No document is open")?
                .write_draft(&self.session)?;
            self.status = "Recovery draft written".into();
            self.error = None;
            return Ok(());
        }
        if id == RESTORE_DRAFT {
            self.document
                .as_ref()
                .context("No document is open")?
                .restore_draft(&mut self.session)?;
            self.reconcile_scene_tabs();
            let project = self.session.project();
            let id = if project.scene_index(Some(&self.selected)).is_ok() {
                self.selected.clone()
            } else {
                self.session.inspect().default_scene.to_owned()
            };
            self.select(id);
            self.status = "Recovery draft restored".into();
            return Ok(());
        }
        if id == SAVE {
            self.save_project()?;
            return Ok(());
        }
        if id == SAVE_ALL {
            self.save_all_documents()?;
            return Ok(());
        }
        if id == SHOW_RECOVERY {
            self.open_recovery();
            return Ok(());
        }
        if id == SAVE_COPY {
            ensure!(
                !self.save_path.trim().is_empty(),
                "Choose a destination first"
            );
            let path = Path::new(&self.save_path);
            save_manifest(&self.session, path).context("Save copy")?;
            self.status = format!("Saved {}", path.display());
            self.error = None;
            return Ok(());
        }
        ensure!(
            action.arguments.is_empty(),
            "{} requires arguments",
            action.label
        );
        let command = parse_arguments(action, &self.default_arguments(action)?.to_string())?;
        self.apply_edit(command)
    }

    pub(super) fn action_button(&mut self, ui: &mut egui::Ui, id: &str) {
        if self.tool_action(ui, id, None) {
            ui.close();
        }
    }

    pub(super) fn tool_action(&mut self, ui: &mut egui::Ui, id: &str, label: Option<&str>) -> bool {
        let action = lookup(id).expect("registered button action");
        let clicked = self
            .action_row(ui, action, label.unwrap_or(action.label))
            .clicked();
        if clicked && let Err(error) = self.start_action(id, ui.ctx()) {
            self.report_action_error(format!("{error:#}"));
        }
        clicked
    }

    pub(super) fn toolbar_action(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        label: &str,
        icon: impl FnOnce(&mut egui::Ui, &str) -> egui::Response,
    ) {
        let action = lookup(id).expect("registered toolbar action");
        let unavailable = self.unavailable(action, true);
        let title = self.action_shortcut_text(ui.ctx(), id).map_or_else(
            || label.to_owned(),
            |shortcut| format!("{label} ({shortcut})"),
        );
        let response = ui
            .add_enabled_ui(unavailable.is_none(), |ui| icon(ui, label))
            .inner;
        let response = if let Some(reason) = unavailable {
            response.on_disabled_hover_text(format!("{title}\n{reason}"))
        } else {
            response.on_hover_text(title)
        };
        if response.clicked()
            && let Err(error) = self.start_action(id, ui.ctx())
        {
            self.report_action_error(format!("{error:#}"));
        }
    }

    fn action_row(&self, ui: &mut egui::Ui, action: Action, label: &str) -> egui::Response {
        let unavailable = self.unavailable(action, true);
        let mut button = egui::Button::new(label);
        if let Some(shortcut) = self.action_shortcut_text(ui.ctx(), action.id) {
            button = button.shortcut_text(shortcut);
        }
        let response = ui.add_enabled(unavailable.is_none(), button);
        if let Some(reason) = unavailable {
            response.on_disabled_hover_text(reason)
        } else {
            response
        }
    }

    pub(super) fn action_shortcut_text(&self, ctx: &egui::Context, id: &str) -> Option<String> {
        let shortcut = self
            .keymap
            .shortcut(id)
            .or_else(|| super::clipboard::shortcut(id))?;
        let mut label = ctx.format_shortcut(&shortcut);
        if id == REDO
            && let Some(alternate) = self.keymap.redo_alternate()
        {
            label.push_str(" / ");
            label.push_str(&ctx.format_shortcut(&alternate));
        }
        Some(label)
    }

    fn open_palette(&mut self) {
        self.palette = Palette {
            open: true,
            focus: true,
            ..Palette::default()
        };
    }

    pub(super) fn apply_action_arguments(&mut self, id: &str, arguments: &str) -> Result<()> {
        let command = parse_arguments(lookup(id)?, arguments)?;
        self.invoke_action(id, Some(command))
    }

    pub(super) fn start_action(&mut self, id: &str, ctx: &egui::Context) -> Result<()> {
        if matches!(id, UNDO | REDO) {
            return self.invoke_action(id, None);
        }
        let action = lookup(id)?;
        if let Some(reason) = self.unavailable(action, true) {
            anyhow::bail!("{reason}");
        }
        match id {
            COPY => return self.copy_to_clipboard(ctx),
            SAVE_COPY => {
                self.open_save_copy_dialog();
                return Ok(());
            }
            CREATE_SCENE => return self.open_new_scene_dialog(),
            CONVERT_DEMO_GEOMETRY => return self.invoke_action(id, None),
            APPLY_PLAY_POSITIONS => return self.open_play_position_dialog(),
            PASTE => {
                self.request_entity_paste(ctx);
                return Ok(());
            }
            _ if action.arguments.is_empty() => return self.invoke_action(id, None),
            _ => {}
        }
        let arguments = serde_json::to_string_pretty(&self.default_arguments(action)?)?;
        self.open_palette();
        self.palette.form = Some((action, arguments));
        Ok(())
    }

    pub(super) fn action_palette(&mut self, ui: &egui::Ui) {
        if !self.palette.open {
            return;
        }
        let mut state = mem::take(&mut self.palette);
        let modal = egui::Modal::new(egui::Id::new("find-action")).show(ui.ctx(), |ui| {
            ui.set_width(410.0);
            ui.heading("Find Action");
            if let Some((action, arguments)) = &mut state.form {
                ui.strong(action.label);
                ui.weak(action.arguments);
                let input = ui.add(
                    egui::TextEdit::multiline(arguments)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(7),
                );
                if mem::take(&mut state.focus) {
                    input.request_focus();
                }
                if ui
                    .horizontal(|ui| {
                        if ui.button("Run").clicked() {
                            match self.apply_action_arguments(action.id, arguments) {
                                Ok(()) => state.open = false,
                                Err(error) => state.error = Some(format!("{error:#}")),
                            }
                        }
                        ui.button("Back").clicked()
                    })
                    .inner
                {
                    state.form = None;
                    state.focus = true;
                    state.error = None;
                }
            } else {
                let query = ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .hint_text("Search actions")
                        .desired_width(f32::INFINITY),
                );
                if mem::take(&mut state.focus) {
                    query.request_focus();
                }
                let search = state.query.trim().to_ascii_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for &action in ACTIONS {
                            if action.id == FIND
                                || (!action.label.to_ascii_lowercase().contains(&search)
                                    && !action.id.contains(&search)
                                    && !action.group.to_ascii_lowercase().contains(&search))
                            {
                                continue;
                            }
                            let label = format!("{}: {}", action.group, action.label);
                            if !self.action_row(ui, action, &label).clicked() {
                                continue;
                            }
                            if action.arguments.is_empty()
                                || matches!(action.id, CONVERT_DEMO_GEOMETRY | CREATE_SCENE)
                            {
                                match self.start_action(action.id, ui.ctx()) {
                                    Ok(()) => state.open = false,
                                    Err(error) => state.error = Some(format!("{error:#}")),
                                }
                            } else {
                                match self
                                    .default_arguments(action)
                                    .and_then(|args| Ok(serde_json::to_string_pretty(&args)?))
                                {
                                    Ok(args) => {
                                        state.form = Some((action, args));
                                        state.focus = true;
                                        state.error = None;
                                    }
                                    Err(error) => state.error = Some(format!("{error:#}")),
                                }
                            }
                        }
                        let mut selected = None;
                        for (id, label, reason) in self.extension_actions() {
                            if label.to_ascii_lowercase().contains(&search)
                                || id.contains(&search)
                                || "extensions".contains(&search)
                            {
                                let response =
                                    ui.add_enabled(reason.is_none(), egui::Button::new(label));
                                if let Some(reason) = reason {
                                    response.on_disabled_hover_text(reason);
                                } else if response.clicked() {
                                    selected = Some(id.to_owned());
                                }
                            }
                        }
                        if let Some(id) = selected {
                            match self.invoke_action(&id, None) {
                                Ok(()) => state.open = false,
                                Err(error) => state.error = Some(format!("{error:#}")),
                            }
                        }
                    });
            }
            if let Some(error) = &state.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if ui.button("Close").clicked() {
                state.open = false;
            }
        });
        if modal.should_close() {
            state.open = false;
        }
        self.palette = state;
    }
}

#[cfg(test)]
mod tests;
