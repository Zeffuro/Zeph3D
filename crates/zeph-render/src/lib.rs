pub mod action_replay;
mod animation_graph;
mod animation_machine;
mod animation_machine_runtime;
pub use animation_graph::AnimationGraphBinding;
pub use animation_machine::{
    AnimationCondition, AnimationControllerSample, AnimationControllerSpeed, AnimationDirection,
    AnimationMachineSnapshot, AnimationSpeedComparison, AnimationState, AnimationStateMachine,
    AnimationTransition,
};
pub mod ascii;
mod asset_placement;
mod behavior_graph;
pub use behavior_graph::{BehaviorGraphBinding, BehaviorGraphSlots};
mod behavior_graph_project;
mod behavior_machine;
mod behavior_machine_runtime;
mod branding;
mod camera;
mod character;
mod colliders;
pub mod components;
mod demo_pose;
mod duel;
pub mod editing;
mod entity_runtime;
mod entity_scene;
mod gameplay_saves;
mod gameplay_variables;
mod geometry;
mod hybrid;
mod input_workshop;
mod light_attachments;
mod material_detail;
mod material_library;
mod materials;
mod navigation;
mod particles;
mod physics_2d;
mod physics_3d;
mod picking;
mod prefab;
mod presenter;
mod project_meshes;
pub mod project_shaders;
mod recipe;
mod recipe_package;
mod runtime_ui;
mod ui_components;
pub use gameplay_saves::{GameplaySaveSettings, SaveSlotAction};
pub use runtime_ui::{
    GameplayUiAction, GameplayVisibilityBinding, HudGameplayLabelBinding, PlayerControls,
    PlayerSettingsLabels, SceneUiAction,
};
pub use zeph_gameplay::{
    CatalogDialogue, CatalogDialogueChoice, CatalogDraft, CatalogItem, CatalogQuest,
    CatalogQuestStage, GameplayCatalog, GameplayItem, GameplayItems, GameplayNumber,
    GameplayNumberOperation, GameplayValue, GameplayValueAction, MAX_DIALOGUE_CHOICES,
    MAX_GAMEPLAY_ITEMS, MAX_GAMEPLAY_ITEMS_JSON_BYTES, MAX_GAMEPLAY_TEXT_BYTES, MAX_QUEST_STAGES,
    valid_gameplay_name,
};
mod scene_2d;
mod scene_audio;
mod scene_documents;
mod scene_gameplay;
mod scene_lighting;
mod scene_physics;
mod scene_plugin;
mod scene_scripted;
mod scene_visibility;
mod script_asset_references;
pub mod script_properties;
pub mod settings;
mod skinned;
mod spatial_motors;
mod sprite_animation;
mod sprite_facing;
pub use sprite_animation::{SpriteAnimation, SpriteAnimationClip, SpriteAnimationFrame};
mod terrain;
mod trial_view;
#[cfg(feature = "wasm")]
mod wasm_module_cache;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry},
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{
    AssetId, ContentHash, CookedAssetDir, EnvironmentMap, Mesh, RuntimeAssetDir, Texture,
};
pub use zeph_gameplay::properties::{
    ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD, AnimationInputValue, MAX_ANIMATION_INPUTS,
};

pub use asset_placement::{AssetPlacementShape, LoadAssetPlacement};
pub use behavior_machine::{
    BehaviorCondition, BehaviorMotion, BehaviorMotorAction, BehaviorState, BehaviorStateMachine,
    BehaviorTransition, BehaviorWrite, IntegerComparison, MAX_BEHAVIOR_CONDITIONS,
    MAX_BEHAVIOR_ENTRY_WRITES, MAX_BEHAVIOR_MOTION_OFFSET, MAX_BEHAVIOR_MOTION_SPEED,
    MAX_BEHAVIOR_STATES, MAX_BEHAVIOR_TRANSITIONS,
};
pub use branding::{BrandingIcon, ProjectBranding, default_branding_icon};
pub use camera::{
    CameraCollisionSource, CameraDisplay, CameraFollow, CameraFollowCollision, CameraInterpolation,
    CameraKey, CameraMotion, CameraOffsetSpace, CameraPath, CameraPose, CheckpointShotSettings,
    EditorAxisView, EditorCamera, EditorProjection, SceneCamera, SceneCameras,
};
pub use character::{
    AirborneClipSnapshot, CharacterCollider, CharacterCollisionSettings, CharacterFacing,
    CharacterJumpSource, CharacterSettings, CharacterSnapshot, CharacterTriggerEvent,
    CharacterTriggerPhase, CheckpointTarget, FirstPersonCameraSettings, FootContactSnapshot,
    FootEdgeSnapshot, FootPlacementBinding, FootPlacementJoint, FootPlacementSettings,
    FootPlacementSnapshot, LocomotionSettings, LocomotionSnapshot, MAX_TRIGGER_CONNECTIONS,
    MovementBasis, PlatformMotion, ProjectileSnapshot, RootMotionSettings, RootMotionSnapshot,
    TrialContactSettings, TrialDelivery, TrialSettings, TrialSnapshot, TrialSummary,
    TrialTargetSettings, TrialTargetSnapshot, TriggerConnection, validate_trigger_connections,
};
pub use components::BEHAVIOR_STATE_MACHINE_ID;
pub use duel::{DuelBox, DuelInputFrame, DuelRules, DuelSettings, DuelSnapshot, DuelStrike};
pub use editing::PreparedCookedRefresh;
pub use entity_runtime::{pack_rust_script_properties, rust_script_properties};
pub use entity_scene::{
    Entity, EntityEditorState, EntityScene, EntityTransform, EntityVisual, EntityWorldTransforms,
    MAX_SCENE_ENTITIES, SpriteFacing, WorldSelectionSettings,
};
pub use hybrid::{PickTarget, SpriteAlphaMode, WorldSprite};
pub use material_library::{
    AuthoredMaterial, MATERIAL_ANISOTROPY_LEVELS, MaterialLibrary, PreparedTexture,
    PreparedTextureBatch, SceneTextureCache, TextureSource,
};
use materials::MaterialSphere;
pub use navigation::{
    NavigationBakeData, NavigationBakeSettings, NavigationBakeStatus, NavigationCell,
    NavigationCommand, NavigationCrowdSnapshot, NavigationGridSettings, NavigationOrderSnapshot,
    NavigationSettings, NavigationSnapshot, NavigationUnitSnapshot,
};
pub use particles::ParticleEmitterSettings;
pub use particles::{AnimationBurstSnapshot, AnimationParticleBurst};
pub use physics_2d::{BodySnapshot2d, PhysicsSnapshot2d, SensorEvent2d, SensorPhase2d};
pub use physics_3d::RigidBodySnapshot3d;
pub use picking::{AuthoredPickFrame, ViewportProjection};
pub use prefab::{
    EntityClipboard, EntityOverride, MAX_ENTITY_CLIPBOARD_BYTES, PREFAB_VERSION, PrefabDefinition,
    PrefabInstance, PrefabLibrary, PrefabMember, PrefabPlacement, PrefabProperty,
    PrefabPropertyLayer, PropertyOrigin, RecipeProvenance, TransformOverride,
    validate_prefab_library,
};
pub use presenter::{
    DecalReport, DirectClipSnapshot, DuelReport, IndexedTextureDemand, MeshLodReport, MotionFrame,
    MotionHistory, NavigationPointer, RigidBatching, SceneFrame, SceneRenderer, SkinPoseSnapshot,
    SpawnedClipSnapshot,
};
pub use project_meshes::AuthoredBatching;
pub use recipe::{
    RECIPE_VERSION, RecipeDefinition, RecipeExpansion, RecipeInspection, RecipeLibrary,
    RecipeNumberTarget, RecipeParameter, RecipeTextTarget, RecipeValue, RecipeValues,
    validate_recipe_library,
};
pub use recipe_package::{
    MAX_RECIPE_PACKAGES, PackagePlan, RecipePackage, RecipePackagePin, RecipePackagePins,
};
use runtime_ui::UiRoot;
pub use runtime_ui::{
    RuntimeUiMode, UiButtonAction, WidgetUiOperation, read_runtime_ui_asset,
    read_runtime_ui_asset_in, runtime_ui_relative_path, valid_script_widget_name,
};
use scene_2d::Scene2d;
pub use scene_audio::SceneAudio;
pub use scene_documents::{PreparedManifest, SceneDocuments};
pub use scene_lighting::{
    AmbientOcclusionSettings, BloomSettings, ColorBalance, FogSettings, GradeSettings, HdrSettings,
    HeightFogSettings, LightingEnvironment, LightingOverrides, LightingView, LocalLight,
    RadianceCascades, SceneEffects, ScreenEdgeSettings, ShadowCascadeSettings, ShadowFilter,
    SpotCone, SunPreview,
};
pub use scene_physics::{
    ColliderFilter, CollisionLayer, ConstraintMotion, MAX_COLLISION_LAYERS, MAX_PHYSICS_HINGES,
    MAX_PHYSICS_JOINTS, PhysicsCollider, PhysicsConstraint, PhysicsConstraints, PhysicsHinge,
    PhysicsHinges,
};
pub use scene_visibility::{IndexedLodReport, VisibilityTransparency};
pub use skinned::{
    AnimationEvent, AnimationEventSnapshot, AnimationMarker, AnimationPlayback,
    EntityAnimationEventSnapshot, EntityAnimationTrackSnapshot, MAX_ANIMATION_MARKERS,
};
pub use spatial_motors::SpatialMotorSnapshot;
pub use terrain::{MAX_TERRAIN_LAYERS, TerrainBrush, TerrainLayer, TerrainSettings};
pub use ui_components::LinkedUiWidget;
pub use zeph_fs::{
    PROJECT_EXTENSION, PROJECT_MANIFEST, is_project_descriptor, project_manifest_path,
};
pub use zeph_gameplay::ability::{AbilityConfig, Targeting};
pub use zeph_gameplay::character::{CameraObstruction, CameraPerspective, CameraRigConfig};
pub use zeph_gameplay::{
    ability::{AbilityConfig as LaneAbilityConfig, Targeting as LaneTargeting},
    lane::{LanePhase, LaneSettings, LaneSnapshot, LaneSummary, LaneUnitSettings},
};
pub use zeph_rhi::{MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_FACES};
#[cfg(feature = "wasm")]
pub use zeph_scene::validate_entity_wasm;
pub use zeph_scene::{EntityId, SpawnedHierarchyNode};
pub use zeph_text::FONT_NOTICES;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    version: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "ProjectBranding::is_empty")]
    branding: ProjectBranding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_id: Option<zeph_streamline::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nvidia: Option<zeph_streamline::Configuration>,
    default_scene: String,
    #[serde(default)]
    pub scenes: Vec<Scene>,
    #[serde(default, skip_serializing)]
    scene_files: Option<Vec<scene_documents::SceneFile>>,
    #[serde(skip)]
    scene_documents: scene_documents::SceneDocuments,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_bindings: Option<zeph_input::ActionMap>,
    #[serde(default, skip_serializing_if = "settings::SettingsPatch::is_empty")]
    settings: settings::SettingsPatch,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    collision_layers: Vec<CollisionLayer>,
    #[serde(
        default,
        deserialize_with = "recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    game_variables: BTreeMap<String, GameplayValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gameplay_saves: Option<GameplaySaveSettings>,
    #[serde(default, skip_serializing_if = "GameplayCatalog::is_empty")]
    gameplay_catalog: GameplayCatalog,
    #[serde(default, skip_serializing_if = "PrefabLibrary::is_empty")]
    prefabs: PrefabLibrary,
    #[serde(
        default,
        deserialize_with = "recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub(crate) animation_graphs: BTreeMap<AssetId, AnimationStateMachine>,
    #[serde(
        default,
        deserialize_with = "recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub(crate) behavior_graphs: BTreeMap<AssetId, BehaviorStateMachine>,
    #[serde(
        default,
        deserialize_with = "recipe::deserialize_unique_map",
        skip_serializing_if = "RecipeLibrary::is_empty"
    )]
    recipes: RecipeLibrary,
    #[serde(
        default,
        deserialize_with = "recipe::deserialize_unique_map",
        skip_serializing_if = "RecipePackagePins::is_empty"
    )]
    recipe_packages: RecipePackagePins,
    #[serde(
        default,
        deserialize_with = "recipe::deserialize_unique_map",
        skip_serializing_if = "MaterialLibrary::is_empty"
    )]
    materials: MaterialLibrary,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    runtime_ui_overrides: BTreeMap<AssetId, zeph_ui::Document>,
    #[serde(default, skip_serializing_if = "ui_components::Library::is_empty")]
    runtime_ui_components: ui_components::Library,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_runtime_ui: Option<UiRoot>,
    #[serde(skip)]
    meshes: Vec<Mesh>,
    #[serde(skip)]
    mesh_geometry: Vec<material_detail::MeshGeometryCache>,
    #[serde(skip)]
    mesh_lods: Vec<presenter::MeshLods>,
    #[serde(skip)]
    mesh_ids: HashMap<AssetId, u32>,
    #[serde(skip)]
    motion_source: std::sync::OnceLock<u64>,
    #[serde(skip)]
    cooked_asset_root: Option<PathBuf>,
    #[serde(skip)]
    project_shaders: BTreeMap<AssetId, project_shaders::LoadedShader>,
    #[serde(skip)]
    root_motion_sources: HashMap<AssetId, std::sync::Arc<zeph_asset::SkinAsset>>,
    #[serde(skip)]
    entity_skins: HashMap<AssetId, std::sync::Arc<zeph_asset::SkinAsset>>,
    #[serde(skip)]
    manifest_animation_ids: HashSet<AssetId>,
    #[serde(skip)]
    manifest_mesh_ids: HashSet<AssetId>,
    #[serde(skip)]
    textures: HashMap<AssetId, Texture>,
    #[serde(skip)]
    item_icon_textures: BTreeSet<AssetId>,
    #[serde(skip)]
    ui_typefaces: HashMap<AssetId, std::sync::Arc<runtime_ui::typefaces::LoadedTypeface>>,
    #[serde(skip)]
    shared_texture_hashes: HashMap<AssetId, ContentHash>,
    #[serde(skip)]
    environments: HashMap<AssetId, std::sync::Arc<EnvironmentMap>>,
    #[serde(skip)]
    ui_documents: HashMap<AssetId, zeph_ui::Document>,
    #[serde(skip)]
    audio_paths: HashMap<AssetId, PathBuf>,
    #[serde(skip)]
    button_sound_paths: HashMap<AssetId, PathBuf>,
    #[cfg(feature = "luau")]
    #[serde(skip)]
    scripts: HashMap<AssetId, String>,
    #[cfg(feature = "wasm")]
    #[serde(skip)]
    plugins: HashMap<AssetId, Vec<u8>>,
    #[cfg(feature = "wasm")]
    #[serde(skip)]
    wasm_modules: wasm_module_cache::ModuleCache,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_folder: Option<String>,
    #[serde(default, skip_serializing_if = "SceneCameras::is_empty")]
    pub cameras: SceneCameras,
    #[serde(skip)]
    camera_terrain_probe: camera::TerrainProbeCache,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    source_mesh_coordinates: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    occlusion_culling: bool,
    background: [f32; 3],
    #[serde(default)]
    style: ViewStyle,
    #[serde(default)]
    projection: Projection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_ui: Option<UiRoot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_ui_mode: Option<RuntimeUiMode>,
    #[serde(skip)]
    inherited_runtime_ui: Option<std::sync::Arc<UiRoot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hdr: Option<Box<HdrSettings>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    alpha_to_coverage: bool,
    #[serde(
        default = "isotropic_sampling",
        skip_serializing_if = "is_isotropic_sampling"
    )]
    material_anisotropy: u16,
    geometry: Geometry,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ViewStyle {
    #[default]
    Standard,
    WorldNormals,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Projection {
    #[default]
    Perspective,
    Isometric,
    Orthographic,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep the common authored entity scene inline in the scene record"
)]
enum Geometry {
    Clear {
        alternate: [f32; 3],
    },
    Triangle {},
    Cube {
        spin_radians_per_second: f32,
    },
    Hierarchy {
        spin_radians_per_second: f32,
    },
    MaterialSpheres {
        spheres: Vec<MaterialSphere>,
    },
    Mesh {
        asset: AssetId,
        spin_radians_per_second: f32,
    },
    Entities(EntityScene),
    TexturedQuad {
        asset: AssetId,
    },
    SpriteTiles(Scene2d),
    Hybrid(hybrid::Hybrid),
    #[serde(rename = "physics_2d")]
    Physics2d(scene_physics::Physics2d),
    #[serde(rename = "physics_3d")]
    Physics3d(scene_physics::Physics3d),
    Skinned(skinned::SkinnedScene),
    SpatialAudio(SceneAudio),
    GameplayReload {},
    InputWorkshop {},
    HdrLighting(scene_lighting::LightingScene),
    ScriptedMotion {
        script: AssetId,
    },
    PluginMotion {
        plugin: AssetId,
    },
    VisibilityGrid {},
    MeshVisibility(scene_visibility::MeshGrid),
}

impl Project {
    pub fn prefabs(&self) -> &PrefabLibrary {
        &self.prefabs
    }

    pub fn project_id(&self) -> Option<zeph_streamline::Uuid> {
        self.project_id
    }

    pub fn nvidia(&self) -> Option<zeph_streamline::Configuration> {
        self.nvidia
    }

    pub fn streamline_identity(&self) -> zeph_streamline::Identity {
        zeph_streamline::Identity {
            project_id: self.project_id(),
            application_id: self.nvidia().and_then(|config| config.application_id),
        }
    }

    pub fn default_settings(&self) -> &settings::SettingsPatch {
        &self.settings
    }

    pub fn load(directory: &Path) -> Result<Self> {
        Self::load_manifest(&project_manifest_path(directory))
    }

    pub fn load_manifest(path: &Path) -> Result<Self> {
        let directory = path
            .parent()
            .context("project manifest has no parent directory")?;
        let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        Self::read_with_assets(directory, BufReader::new(file))
            .with_context(|| format!("load {}", path.display()))
    }

    pub(crate) fn read_with_assets(directory: &Path, reader: impl std::io::Read) -> Result<Self> {
        let mut project = Self::read_manifest_from(directory, reader)?;
        let directory = directory.join("assets");
        let assets = CookedAssetDir::open(&directory)?;
        let runtime_assets = RuntimeAssetDir::open(&directory)?;
        project.load_cooked_textures(&assets)?;
        let terrain_textures = project.read_terrain_textures(
            project.terrain_texture_ids(),
            |_| false,
            |id| assets.load_texture(id),
        )?;
        project.textures.extend(terrain_textures);
        let decals = project.read_decal_textures(&assets, project.decal_textures())?;
        project.textures.extend(decals);
        let sprites = project.read_sprite_textures(&assets, project.sprite_texture_ids())?;
        project.textures.extend(sprites);
        project.load_runtime_ui_sources(&runtime_assets)?;
        project.button_sound_paths =
            runtime_ui::load_button_sound_paths(&runtime_assets, project.button_sound_asset_ids())?;
        project.load_project_shaders(&runtime_assets)?;
        let images = project.read_ui_image_textures(&assets, project.ui_image_textures())?;
        project.validate_ui_image_layouts(&images)?;
        project.textures.extend(images);
        let icons = project.read_item_icon_textures(
            &assets,
            project.item_icon_textures.iter(),
            &project.item_icon_textures,
        )?;
        project.textures.extend(icons);
        project.ui_typefaces = project.read_ui_typefaces(&assets, project.ui_typeface_ids())?;
        for scene in &project.scenes {
            if let Some(id) = scene.environment_asset()
                && let Entry::Vacant(slot) = project.environments.entry(id.clone())
            {
                slot.insert(
                    assets
                        .load_environment(id)
                        .with_context(|| format!("scene {}", scene.id))?
                        .into(),
                );
            }
            #[cfg(feature = "luau")]
            if let Some(script) = scene.script_id()
                && let Entry::Vacant(slot) = project.scripts.entry(script.clone())
            {
                slot.insert(
                    runtime_assets
                        .load_script(script)
                        .with_context(|| format!("scene {}", scene.id))?,
                );
            }
            #[cfg(feature = "wasm")]
            if let Some(plugin) = scene.plugin_id()
                && let Entry::Vacant(slot) = project.plugins.entry(plugin.clone())
            {
                slot.insert(
                    runtime_assets
                        .load_wasm_plugin(plugin)
                        .with_context(|| format!("scene {}", scene.id))?,
                );
            }
            if let Some(audio) = scene.audio()
                && let Entry::Vacant(slot) = project.audio_paths.entry(audio.asset().clone())
            {
                slot.insert(
                    runtime_assets
                        .load_audio_path(audio.asset())
                        .with_context(|| format!("scene {}", scene.id))?,
                );
            }
        }
        project.load_scene_skins(&assets)?;
        project.load_scene_meshes(&assets)?;
        project.cooked_asset_root = Some(assets.directory().to_owned());
        project.validate_prefab_sprite_animations(&project.prefabs, &Default::default())?;
        project.load_entity_skins(&assets)?;
        project.load_root_motion_sources()?;
        project.validate_entity_scene_assets()?;
        let mut scripts = HashSet::new();
        for id in project
            .entity_script_asset_ids()
            .filter(|id| scripts.insert(*id))
        {
            runtime_assets.load_script(id)?;
        }
        let mut plugins = HashSet::new();
        for id in project
            .entity_plugin_asset_ids()
            .filter(|id| plugins.insert(*id))
        {
            runtime_assets.load_wasm_plugin(id)?;
        }
        for (id, document) in &project.ui_documents {
            project.validate_scene_ui(id, document)?;
        }
        Ok(project)
    }

    pub fn read_manifest(reader: impl std::io::Read) -> Result<Self> {
        Self::read_manifest_with_root(None, reader)
    }

    /// Reads an inline project from a manifest already held in memory.
    pub fn read_manifest_bytes(bytes: &[u8]) -> Result<Self> {
        Self::validate_manifest(None, serde_json::from_slice(bytes)?)
    }

    pub fn read_manifest_from(directory: &Path, reader: impl std::io::Read) -> Result<Self> {
        Self::read_manifest_with_root(Some(directory), reader)
    }

    fn read_manifest_with_root(
        directory: Option<&Path>,
        reader: impl std::io::Read,
    ) -> Result<Self> {
        Self::validate_manifest(directory, serde_json::from_reader(reader)?)
    }

    fn validate_manifest(directory: Option<&Path>, mut project: Self) -> Result<Self> {
        ensure!(
            project.version == 1,
            "unsupported project version {}",
            project.version
        );
        if let Some(files) = project.scene_files.take() {
            ensure!(
                project.scenes.is_empty(),
                "use either inline scenes or scene_files"
            );
            let directory = directory.context("scene_files require a project directory")?;
            (project.scenes, project.scene_documents) = scene_documents::read(directory, files)?;
        }
        ensure!(!project.title.trim().is_empty(), "project title is empty");
        project.branding.validate()?;
        ensure!(
            project.project_id.is_none_or(|id| !id.is_nil()),
            "project_id must be a nonzero UUID"
        );
        if let Some(config) = project.nvidia {
            ensure!(
                project.project_id.is_some(),
                "NVIDIA configuration requires a stable project_id"
            );
            ensure!(
                config.application_id != Some(0),
                "NVIDIA application_id must be nonzero"
            );
        }
        if let Some(map) = &project.input_bindings {
            map.validate().context("validate project input bindings")?;
        }
        project.validate_world_selection_actions(project.input_map())?;
        validate_recipe_library(&project.recipes)?;
        project.validate_animation_graphs()?;
        project.validate_behavior_graphs(project.input_map())?;
        zeph_scene::validate_gameplay_values(&project.game_variables).context("game variables")?;
        if let Some(settings) = project.gameplay_saves() {
            ensure!(
                project.project_id().is_some(),
                "gameplay saves require a stable project_id"
            );
            settings.validate(project.game_variables())?;
        }
        material_library::validate_library(&project.materials)?;
        project.validate_prefab_materials(&project.prefabs)?;
        project.refresh_inherited_runtime_ui();
        project.validate_default_runtime_ui_gameplay(&project.game_variables)?;
        recipe_package::validate_pins(
            &project.recipe_packages,
            &project.prefabs,
            &project.recipes,
        )?;
        let library = prefab::ResolvedPrefabLibrary::new(&project.prefabs)?;
        project.validate_prefab_animation_machines(
            &project.prefabs,
            project.input_map(),
            project.game_variables(),
        )?;
        project.validate_prefab_behavior_machines(
            &project.prefabs,
            project.input_map(),
            project.game_variables(),
        )?;
        for definition in project.prefabs.values() {
            script_properties::validate_prefab_references(&definition.entities, &project.prefabs)?;
        }
        let mut scene_ids = HashSet::new();
        for scene in &mut project.scenes {
            validate_scene_id(&scene.id)?;
            ensure!(
                scene_ids.insert(scene.id.clone()),
                "duplicate scene ID {:?}",
                scene.id
            );
            if let Geometry::Entities(definition) = &mut scene.geometry {
                definition
                    .resolve_prefabs_with(&library)
                    .and_then(|()| definition.resolve_behavior_graphs(&project.behavior_graphs))
                    .and_then(|()| {
                        script_properties::validate_prefab_references(
                            &definition.entities,
                            &project.prefabs,
                        )
                    })
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
            scene
                .validate()
                .and_then(|()| gameplay_variables::validate_scene(scene, &project.game_variables))
                .with_context(|| format!("scene {:?}", scene.id))?;
        }
        project.scene_index(Some(&project.default_scene))?;
        project.validate_collision_layers(&project.collision_layers)?;
        project.manifest_mesh_ids = project
            .scenes
            .iter()
            .flat_map(Scene::mesh_ids)
            .chain(project.prefab_mesh_ids())
            .cloned()
            .collect();
        project.manifest_animation_ids = project
            .entity_skin_ids()
            .chain(project.scenes.iter().filter_map(Scene::skin_id))
            .chain(project.scenes.iter().filter_map(Scene::root_motion_asset))
            .cloned()
            .collect();
        let ui_ids: HashSet<_> = project.runtime_ui_asset_ids().collect();
        for (id, document) in &project.runtime_ui_overrides {
            ensure!(
                ui_ids.contains(id),
                "runtime UI override {id} is not referenced by any scene"
            );
            runtime_ui::validate_document(id, document)?;
            project.validate_scene_ui(id, document)?;
        }
        project
            .runtime_ui_components
            .validate(&project.runtime_ui_overrides)?;
        project.validate_entity_scene_assets()?;
        project.item_icon_textures = project.collect_item_icon_texture_ids()?;
        project
            .scene_documents
            .record_validated_scenes(&project.scenes)?;
        Ok(project)
    }

    pub fn scene_index(&self, id: Option<&str>) -> Result<usize> {
        let id = id.unwrap_or(&self.default_scene);
        self.scenes
            .iter()
            .position(|scene| scene.id == id)
            .with_context(|| format!("unknown scene {id:?}"))
    }

    pub fn input_map(&self) -> &zeph_input::ActionMap {
        static DEFAULT: std::sync::LazyLock<zeph_input::ActionMap> =
            std::sync::LazyLock::new(zeph_input::ActionMap::default);
        self.input_bindings.as_ref().unwrap_or(&DEFAULT)
    }

    pub(crate) fn validate_world_selection_actions(
        &self,
        map: &zeph_input::ActionMap,
    ) -> Result<()> {
        for scene in &self.scenes {
            if let Some(settings) = scene.entities().and_then(|world| world.world_selection) {
                settings
                    .validate(map)
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
        }
        Ok(())
    }

    pub fn scene_uses_action_input(&self, index: usize) -> bool {
        self.scenes[index].uses_action_input() || self.scene_uses_named_input(index)
    }

    pub fn scene_supports_replay(&self, index: usize) -> bool {
        self.scenes[index].supports_replay() || self.scene_uses_named_input(index)
    }

    pub fn scene_may_support_replay(&self, index: usize) -> bool {
        self.scene_supports_replay(index)
            || (cfg!(feature = "luau") && self.scenes[index].has_luau_scripts())
            || (cfg!(feature = "wasm")
                && self.scenes[index]
                    .entities()
                    .is_some_and(EntityScene::has_wasm_scripts))
    }

    fn scene_uses_named_input(&self, index: usize) -> bool {
        cfg!(feature = "luau")
            && !self.input_map().named_actions.is_empty()
            && self.scenes[index].has_luau_scripts()
    }

    pub fn asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.cooked_asset_ids()
            .chain(self.audio_asset_ids())
            .chain(self.button_sound_asset_ids())
            .chain(self.script_asset_ids())
            .chain(self.plugin_asset_ids())
            .chain(self.runtime_ui_asset_ids())
            .chain(self.project_shader_ids())
    }

    pub fn cooked_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.non_decal_cooked_asset_ids()
            .chain(self.decal_textures().map(|(id, _)| id))
    }

    fn non_decal_cooked_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .flat_map(|scene| {
                scene
                    .mesh_ids()
                    .chain(scene.texture_id())
                    .chain(scene.skin_id())
                    .chain(scene.root_motion_asset())
                    .chain(scene.environment_asset())
            })
            .chain(self.prefab_mesh_ids())
            .chain(self.entity_skin_ids())
            .chain(self.authored_runtime_ui_roots().map(UiRoot::font))
            .chain(self.ui_image_textures())
            .chain(&self.item_icon_textures)
            .chain(self.ui_typeface_ids())
            .chain(self.terrain_texture_ids())
            .chain(self.sprite_texture_ids())
            .chain(self.script_property_assets(false))
            .chain(
                self.materials
                    .values()
                    .flat_map(AuthoredMaterial::texture_ids),
            )
    }

    fn prefab_mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.prefabs
            .values()
            .flat_map(|definition| &definition.entities)
            .flat_map(Entity::mesh_ids)
    }

    fn decal_textures(&self) -> impl Iterator<Item = (&AssetId, bool)> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .flat_map(|scene| &scene.entities)
            .chain(self.prefabs.values().flat_map(|prefab| &prefab.entities))
            .flat_map(Entity::decal_textures)
    }

    fn sprite_texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .flat_map(EntityScene::sprite_texture_ids)
            .chain(
                self.prefabs
                    .values()
                    .flat_map(|prefab| &prefab.entities)
                    .flat_map(Entity::sprite_texture_ids),
            )
    }

    fn terrain_texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .filter_map(|scene| scene.terrain.as_ref())
            .flat_map(TerrainSettings::texture_ids)
    }

    fn entity_skin_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes.iter().flat_map(Scene::entity_skin_ids).chain(
            self.prefabs
                .values()
                .flat_map(|definition| &definition.entities)
                .filter_map(Entity::skin_id),
        )
    }

    pub fn audio_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.scenes
            .iter()
            .filter_map(|scene| scene.audio().map(SceneAudio::asset))
            .chain(self.script_property_assets(true))
            .filter(move |id| seen.insert(*id))
    }

    pub fn audio_path(&self, id: &AssetId) -> Option<&Path> {
        self.audio_paths.get(id).map(PathBuf::as_path)
    }

    pub fn script_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.scenes
            .iter()
            .filter_map(Scene::script_id)
            .chain(self.entity_script_asset_ids())
            .filter(move |id| seen.insert(*id))
    }

    fn entity_script_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .flat_map(|scene| &scene.entities)
            .chain(self.prefabs.values().flat_map(|prefab| &prefab.entities))
            .filter_map(|entity| entity.components.luau_source())
    }

    pub fn plugin_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.scenes
            .iter()
            .filter_map(Scene::plugin_id)
            .chain(self.entity_plugin_asset_ids())
            .filter(move |id| seen.insert(*id))
    }

    fn entity_plugin_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .flat_map(|scene| &scene.entities)
            .chain(self.prefabs.values().flat_map(|prefab| &prefab.entities))
            .filter_map(|entity| entity.components.wasm_source())
    }

    pub fn runtime_ui_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.authored_runtime_ui_roots()
            .map(UiRoot::document)
            .chain(self.runtime_ui_components.documents())
            .filter(move |id| seen.insert(*id))
    }

    pub fn runtime_ui_source_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.runtime_ui_asset_ids()
            .filter(|id| !self.runtime_ui_overrides.contains_key(*id))
    }

    pub fn runtime_ui(&self, id: &AssetId) -> Option<&zeph_ui::Document> {
        self.runtime_ui_overrides
            .get(id)
            .or_else(|| self.ui_documents.get(id))
    }

    pub(crate) fn validate_scene_ui(
        &self,
        id: &AssetId,
        document: &zeph_ui::Document,
    ) -> Result<()> {
        runtime_ui::validate_menu_actions(document, self.input_map())
            .with_context(|| format!("runtime UI document {id}"))?;
        if let Some(ui) = self
            .default_runtime_ui
            .as_ref()
            .filter(|ui| ui.document() == id)
        {
            self.validate_default_runtime_ui_document(ui, document)?;
        }
        for scene in &self.scenes {
            for ui in scene.runtime_ui_bindings().filter(|ui| ui.document() == id) {
                self.validate_scene_ui_binding(scene, ui, document)?;
            }
        }
        Ok(())
    }

    fn validate_default_runtime_ui_document(
        &self,
        ui: &UiRoot,
        document: &zeph_ui::Document,
    ) -> Result<()> {
        let scope = "Project Default UI";
        let values = self.gameplay_variables_for(None);
        self.validate_ui_document_binding(ui, document, scope, &values)?;
        runtime_ui::validate_ui_budget(document, None, Some((ui, &values))).context(scope)
    }

    fn validate_scene_ui_binding(
        &self,
        scene: &Scene,
        ui: &UiRoot,
        document: &zeph_ui::Document,
    ) -> Result<()> {
        let scope = format!("Scene {:?}", scene.id);
        ensure!(
            ui.script_widgets.is_empty() || scene.entities().is_some(),
            "{scope} needs authored entities to expose UI widgets to scripts"
        );
        ensure!(
            ui.player_controls.is_none() || scene.duel().is_none(),
            "{scope} cannot use player controls with the fixed local duel layout"
        );
        let values = self.gameplay_variables_for(scene.entities());
        self.validate_ui_document_binding(ui, document, &scope, &values)?;
        if let Some(entities) = scene.entities() {
            let bound = ui.bound_hud(entities);
            runtime_ui::validate_ui_budget(document, bound, Some((ui, &values)))
                .with_context(|| format!("scene {:?}", scene.id))?;
        } else {
            document.visit_host_actions(|widget, _, id| {
                ensure!(
                    UiButtonAction::from_id(id.as_str()).is_none(),
                    "{scope} widget {widget} needs authored entities to use action {id}"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    fn validate_ui_document_binding(
        &self,
        ui: &UiRoot,
        document: &zeph_ui::Document,
        scope: &str,
        values: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        if let Some(page) = ui.startup_page {
            ensure!(
                document.can_start_at(page),
                "{scope} starts on unavailable UI page {}",
                page.as_str()
            );
        }
        ensure!(
            ui.shaped_font()
                || document.nodes.iter().all(|node| {
                    let node = document.styled_node(node);
                    !matches!(node.kind, zeph_ui::Widget::ShapedLabel { .. })
                        && node.font != zeph_ui::TextFace::Proportional
                        && node.typeface.is_none()
                }),
            "{scope} needs a shaped font atlas for proportional text"
        );
        if let Some((hud, kind)) = ui.combat_hud() {
            hud.validate(document, kind)
                .with_context(|| scope.to_owned())?;
        }
        if let Some(labels) = ui.player_settings {
            labels
                .validate(document)
                .with_context(|| scope.to_owned())?;
        }
        if let Some(controls) = ui.player_controls {
            controls
                .validate(document)
                .with_context(|| scope.to_owned())?;
        }
        ui.validate_gameplay_widgets(document)
            .with_context(|| scope.to_owned())?;
        runtime_ui::progress::validate(document, values).with_context(|| scope.to_owned())?;
        runtime_ui::item_lists::validate(document, values).with_context(|| scope.to_owned())?;
        runtime_ui::validate_action_lists(document).with_context(|| scope.to_owned())?;
        document
            .visit_host_actions(|widget, layer, id| {
                if runtime_ui::is_gameplay_action(id) {
                    ensure!(
                        ui.gameplay_actions.contains_key(id.as_str()),
                        "widget {widget} references undefined gameplay action {id}"
                    );
                } else if let Some(action) = UiButtonAction::from_id(id.as_str()) {
                    if let UiButtonAction::Widget { target, .. } = action {
                        ensure!(
                            ui.script_widgets.contains_key(target),
                            "widget {widget} action {id} needs a widget with Script name {target:?}"
                        );
                    }
                } else if let Some(action) = settings::SettingsUiAction::from_id(id.as_str()) {
                    ensure!(
                        ui.player_settings.is_some(),
                        "widget {widget} needs a player settings binding"
                    );
                    ensure!(
                        layer == action.layer(),
                        "widget {widget} action {id} belongs on {:?}",
                        action.layer()
                    );
                } else if PlayerControls::is_action(id.as_str()) {
                    ensure!(
                        ui.player_controls
                            .is_some_and(|controls| controls.page == layer),
                        "widget {widget} action {id} requires its player controls page"
                    );
                } else if id.as_str().starts_with(SaveSlotAction::PREFIX) {
                    gameplay_saves::validate_action(self.gameplay_saves(), widget, layer, id)?;
                } else if let Some(action) = runtime_ui::SceneUiAction::from_id(id.as_str()) {
                    ensure!(
                        action.available_on(layer),
                        "widget {widget} action {id} requires Pause or a named page"
                    );
                    if let runtime_ui::SceneUiAction::Start(target) = action {
                        self.scene_index(Some(target))?;
                    }
                } else {
                    anyhow::bail!("widget {widget} has unknown runtime action {id}");
                }
                Ok(())
            })
            .with_context(|| scope.to_owned())?;
        Ok(())
    }
}

fn validate_scene_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "invalid scene ID {id:?}"
    );
    Ok(())
}

fn validate_scene_folder(folder: Option<&str>) -> Result<()> {
    if let Some(folder) = folder {
        ensure!(
            folder.len() <= 192 && folder.split('/').count() <= 8,
            "Scene folder paths are limited to 192 bytes and eight levels"
        );
        ensure!(
            folder
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..")
                    && part == part.trim()
                    && !part.contains(['\\', ':'])
                    && !part.chars().any(char::is_control)),
            "Use nonempty folder names separated by /"
        );
    }
    Ok(())
}

impl Scene {
    pub fn supports_material_anisotropy(&self) -> bool {
        self.style == ViewStyle::Standard
            && matches!(
                &self.geometry,
                Geometry::Mesh { .. }
                    | Geometry::Entities(_)
                    | Geometry::Hybrid(_)
                    | Geometry::Skinned(_)
                    | Geometry::HdrLighting(_)
                    | Geometry::MeshVisibility(_)
            )
    }

    pub fn material_anisotropy(&self) -> u16 {
        self.material_anisotropy
    }

    fn validate_material_anisotropy(&self, value: u16) -> Result<()> {
        ensure!(
            MATERIAL_ANISOTROPY_LEVELS.contains(&value),
            "material anisotropy must be 1, 2, 4, 8 or 16"
        );
        ensure!(
            value == 1 || self.supports_material_anisotropy(),
            "scene has no material sampler path"
        );
        Ok(())
    }

    pub fn supports_alpha_to_coverage(&self) -> bool {
        self.style == ViewStyle::Standard
            && matches!(
                self.geometry,
                Geometry::Mesh { .. }
                    | Geometry::Entities(_)
                    | Geometry::Skinned(_)
                    | Geometry::MeshVisibility(_)
            )
    }

    pub fn alpha_to_coverage(&self) -> bool {
        self.alpha_to_coverage
    }

    fn validate(&self) -> Result<()> {
        ensure!(!self.title.trim().is_empty(), "scene title is empty");
        validate_scene_folder(self.editor_folder.as_deref())?;
        self.cameras.validate(self)?;
        ensure!(
            !self.source_mesh_coordinates || matches!(self.geometry, Geometry::Entities(_)),
            "source mesh coordinates require an authored entity scene"
        );
        ensure!(
            !self.occlusion_culling || matches!(self.geometry, Geometry::Entities(_)),
            "occlusion culling requires an authored entity scene"
        );
        self.validate_material_anisotropy(self.material_anisotropy)?;
        validate_color(self.background)?;
        if let Some(hdr) = self.hdr() {
            self.validate_scene_hdr_compatibility()?;
            hdr.validate()?;
        }
        ensure!(
            self.runtime_ui_mode() != RuntimeUiMode::Override || self.has_runtime_ui_override(),
            "scene runtime UI override requires an attachment"
        );
        if let Some(ui) = &self.runtime_ui {
            ui.validate()?;
        }
        if let Some(ui) = self.effective_runtime_ui() {
            ensure!(
                self.texture_id() == Some(ui.font()),
                "runtime UI requires its font atlas in the scene texture slot"
            );
        }
        if self.style == ViewStyle::WorldNormals {
            ensure!(
                matches!(
                    self.geometry,
                    Geometry::Mesh { .. }
                        | Geometry::MaterialSpheres { .. }
                        | Geometry::Skinned(_)
                        | Geometry::HdrLighting(_)
                ),
                "the world normal view requires geometry with normals"
            );
        }
        match &self.geometry {
            Geometry::Clear { alternate } => validate_color(*alternate)?,
            Geometry::Cube {
                spin_radians_per_second,
            }
            | Geometry::Hierarchy {
                spin_radians_per_second,
            }
            | Geometry::Mesh {
                spin_radians_per_second,
                ..
            } => ensure!(
                spin_radians_per_second.is_finite(),
                "scene rotation must be finite"
            ),
            Geometry::MaterialSpheres { spheres } => materials::validate_spheres(spheres)?,
            Geometry::Entities(definition) => {
                definition.validate()?;
                self.validate_physics_2d(definition)?;
            }
            Geometry::Triangle {}
            | Geometry::TexturedQuad { .. }
            | Geometry::GameplayReload {}
            | Geometry::InputWorkshop {}
            | Geometry::VisibilityGrid {} => {}
            Geometry::MeshVisibility(definition) => definition.validate()?,
            Geometry::SpriteTiles(definition) => definition.validate()?,
            Geometry::Hybrid(definition) => definition.validate()?,
            Geometry::Physics2d(definition) => scene_physics::validate_2d(definition)?,
            Geometry::Physics3d(definition) => scene_physics::validate_3d(definition)?,
            Geometry::Skinned(definition) => definition.validate()?,
            Geometry::SpatialAudio(definition) => definition.validate()?,
            Geometry::HdrLighting(definition) => definition.validate()?,
            Geometry::ScriptedMotion { script } => {
                script.script_relative_path()?;
            }
            Geometry::PluginMotion { plugin } => {
                plugin.plugin_relative_path()?;
            }
        }
        self.validate_light_attachments()
    }

    pub fn audio(&self) -> Option<&SceneAudio> {
        match &self.geometry {
            Geometry::SpatialAudio(audio) => Some(audio),
            _ => None,
        }
    }

    pub fn is_visibility(&self) -> bool {
        matches!(
            self.geometry,
            Geometry::VisibilityGrid {} | Geometry::MeshVisibility(_)
        )
    }

    pub fn visibility_materials(&self) -> Option<bool> {
        match &self.geometry {
            Geometry::MeshVisibility(grid) => Some(grid.cooked_materials),
            _ => None,
        }
    }

    pub fn visibility_transparency(&self) -> Option<VisibilityTransparency> {
        match &self.geometry {
            Geometry::MeshVisibility(grid) => Some(grid.transparency),
            _ => None,
        }
    }

    pub fn is_physics(&self) -> bool {
        matches!(
            self.geometry,
            Geometry::Physics2d(_) | Geometry::Physics3d(_)
        )
    }

    pub fn uses_action_input(&self) -> bool {
        matches!(self.geometry, Geometry::InputWorkshop {})
            || self.character().is_some()
            || self.navigation().is_some()
            || self.duel().is_some()
            || self.entities().is_some_and(EntityScene::has_movement_2d)
            || self.entities().is_some_and(|scene| {
                scene.world_selection.is_some()
                    || scene.behavior_machines().next().is_some()
                    || scene.entities.iter().any(|entity| {
                        entity.components.has_animation_state_machine()
                            || entity.components.sprite_animation().is_some()
                            || entity.components.character_motor_3d().is_some()
                            || entity
                                .components
                                .bone_trigger_3d()
                                .is_some_and(|trigger| trigger.joint.is_some())
                            || physics_3d::has_dynamic_body(entity)
                    })
            })
            || self.has_runtime_ui()
    }

    pub fn supports_replay(&self) -> bool {
        self.uses_action_input() || self.has_game_components()
    }

    pub fn has_game_components(&self) -> bool {
        self.entities()
            .is_some_and(EntityScene::has_game_components)
    }

    pub fn has_luau_scripts(&self) -> bool {
        self.entities().is_some_and(EntityScene::has_luau_scripts)
    }

    pub fn player_settings_labels(&self) -> Option<PlayerSettingsLabels> {
        self.effective_runtime_ui()?.player_settings
    }

    pub fn navigation(&self) -> Option<&NavigationSettings> {
        self.entities()?.navigation.as_deref()
    }

    pub fn duel(&self) -> Option<&DuelSettings> {
        self.entities()?.duel.as_deref()
    }

    pub fn character(&self) -> Option<&CharacterSettings> {
        self.entities()?.character.as_ref()
    }

    pub fn texture_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::TexturedQuad { asset } => Some(asset),
            Geometry::SpriteTiles(definition) => Some(&definition.atlas.asset),
            Geometry::Hybrid(definition) => Some(&definition.texture),
            _ => self.effective_runtime_ui().map(UiRoot::font),
        }
    }

    pub fn has_runtime_ui(&self) -> bool {
        self.effective_runtime_ui().is_some()
    }

    pub fn uses_shaped_ui_font(&self) -> bool {
        self.effective_runtime_ui().is_some_and(UiRoot::shaped_font)
    }

    pub fn hybrid_sprites(&self) -> Option<&[WorldSprite]> {
        match &self.geometry {
            Geometry::Hybrid(hybrid) => Some(&hybrid.sprites),
            _ => None,
        }
    }

    pub fn supports_opaque_sprites(&self) -> bool {
        matches!(&self.geometry, Geometry::Hybrid(hybrid)
            if hybrid.pick_texture.as_ref().is_some_and(|texture| texture.opaque))
    }

    pub fn runtime_ui_id(&self) -> Option<&AssetId> {
        self.effective_runtime_ui().map(UiRoot::document)
    }

    pub fn runtime_ui_startup_page(&self) -> Option<zeph_ui::Layer> {
        self.effective_runtime_ui()?.startup_page
    }

    pub fn player_controls(&self) -> Option<PlayerControls> {
        self.effective_runtime_ui()?.player_controls
    }

    pub fn entities(&self) -> Option<&EntityScene> {
        match &self.geometry {
            Geometry::Entities(definition) => Some(definition),
            _ => None,
        }
    }

    pub fn mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        let additional = match &self.geometry {
            Geometry::MeshVisibility(grid) => grid.additional_meshes.as_slice(),
            _ => &[],
        };
        self.mesh_id()
            .into_iter()
            .chain(additional)
            .chain(self.entities().into_iter().flat_map(EntityScene::mesh_ids))
    }

    fn mesh_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::Mesh { asset, .. } => Some(asset),
            Geometry::MeshVisibility(definition) => Some(&definition.mesh),
            Geometry::Hybrid(definition) => Some(&definition.mesh),
            Geometry::HdrLighting(definition) => Some(&definition.asset),
            _ => None,
        }
    }

    pub fn skin_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::Skinned(definition) => Some(&definition.asset),
            _ => None,
        }
    }

    pub(crate) fn entity_skin_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.entities().into_iter().flat_map(EntityScene::skin_ids)
    }

    fn script_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::ScriptedMotion { script } => Some(script),
            _ => None,
        }
    }

    fn plugin_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::PluginMotion { plugin } => Some(plugin),
            _ => None,
        }
    }

    fn clear(&self, seconds: f32) -> [f32; 4] {
        let mut color = self.background;
        if let Geometry::Clear { alternate } = self.geometry {
            let blend = (1.0 - seconds.cos()) * 0.5;
            for (value, target) in color.iter_mut().zip(alternate) {
                *value += (target - *value) * blend;
            }
        }
        [color[0], color[1], color[2], 1.0]
    }
}

fn isotropic_sampling() -> u16 {
    1
}

fn is_isotropic_sampling(value: &u16) -> bool {
    *value == isotropic_sampling()
}

fn validate_color(color: [f32; 3]) -> Result<()> {
    ensure!(
        color.iter().all(|value| (0.0..=1.0).contains(value)),
        "background colors must be in 0..=1"
    );
    Ok(())
}

#[cfg(test)]
fn read_showcase_manifest() -> Result<Project> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    Project::read_manifest_from(&root, std::fs::File::open(root.join(PROJECT_MANIFEST))?)
}

#[cfg(test)]
#[path = "tests/manifest_bytes.rs"]
mod manifest_bytes;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use zeph_rhi::{Extent, TextureSlots};

    #[test]
    fn showcase_loads_cooked_assets_and_extracts_each_scene() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        assert_eq!(project.scenes[project.scene_index(None)?].id, "cube");
        let fixtures = [
            ("clear", 0),
            ("triangle", 3),
            ("cube", 36),
            ("hierarchy", 72),
            ("beacon", 72),
            ("checker", 12),
            ("sprite-tiles", 390),
            ("materials", 3240),
            ("normals", 72),
            ("bitmap-text", 294),
            ("hybrid", 84),
            ("physics-2d", 228),
            ("physics-3d", 2340),
            ("signal-arm", 1152),
            ("spatial-audio", 2304),
            ("gameplay-reload", 1440),
            ("hdr-lighting", 2520),
            ("scripted-motion", 3708),
            ("plugin-motion", 1116),
            ("visibility-grid", 0),
        ];
        let fixtures_with_counts = fixtures.iter().map(|&(id, count)| (id, Some(count)));
        let other_lighting_scenes = project.scenes.iter().filter_map(|scene| {
            let id = scene.id.as_str();
            (scene.is_lighting() && !fixtures.iter().any(|&(known, _)| id == known))
                .then_some((id, None))
        });
        let mut handles = TextureSlots::default();
        let mut textures = SceneTextureCache::default();
        for (id, expected_count) in fixtures_with_counts.chain(other_lighting_scenes) {
            let index = project.scene_index(Some(id))?;
            let definition = &project.scenes[index];
            let mut scene = SceneRenderer::new(&project, index)?;
            let validate_frame = definition.is_lighting() || definition.is_visibility();
            if validate_frame {
                scene.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
            }
            let frame = scene.frame(
                &project,
                Extent {
                    width: 960,
                    height: 600,
                },
                Duration::from_millis(100),
            )?;
            if let Some(count) = expected_count {
                assert_eq!(frame.vertex_count(), count, "scene {id}");
            }
            if validate_frame {
                frame
                    .with_textures(&textures, definition.texture_id(), |frame| {
                        assert_eq!(frame.lighting.is_some(), definition.is_lighting(), "{id}");
                        frame.validate()
                    })
                    .with_context(|| format!("validate showcase frame {id:?}"))?;
                continue;
            }
            assert!(
                frame.vertices.iter().all(|vertex| {
                    let [x, y, z, w] = vertex.clip_position;
                    x.abs() < w && y.abs() < w && (0.0..w).contains(&z)
                }),
                "{id} left its frame"
            );
        }
        Ok(())
    }

    #[test]
    fn invalid_project_data_returns_context() {
        let fixture = r#"{
            "version":1,"title":"Scene validation","default_scene":"clear","scenes":[
                {"id":"clear","title":"Clear","background":[0,0,0],"geometry":{"type":"triangle"}},
                {"id":"other","title":"Other","background":[0,0,0],"geometry":{"type":"triangle"}}
            ]
        }"#;
        let duplicate = fixture.replace("\"id\":\"other\"", "\"id\":\"clear\"");
        assert!(
            Project::read_manifest(duplicate.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("duplicate scene ID")
        );
        let unknown_default = fixture.replace(
            "\"default_scene\":\"clear\"",
            "\"default_scene\":\"unknown\"",
        );
        assert!(
            Project::read_manifest(unknown_default.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("unknown scene")
        );
    }

    #[test]
    fn plugin_references_are_validated_and_listed_without_loading_the_asset() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Shuttles","default_scene":"track-a","scenes":[
                {"id":"track-a","title":"A","background":[0,0,0],
                 "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}},
                {"id":"track-b","title":"B","background":[0,0,0],
                 "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}}
            ]
        }"#;
        let project = Project::read_manifest(manifest.as_slice())?;
        assert_eq!(
            project
                .plugin_asset_ids()
                .map(AssetId::as_str)
                .collect::<Vec<_>>(),
            ["plugin/shuttle"]
        );
        assert_eq!(project.asset_ids().count(), 1);
        assert!(project.cooked_asset_ids().next().is_none());
        #[cfg(not(feature = "wasm"))]
        SceneRenderer::new(&project, 0)?.frame_at_current_pose(
            &project,
            Extent {
                width: 960,
                height: 600,
            },
            Duration::from_millis(100),
        )?;
        let invalid = std::str::from_utf8(manifest)?.replace("plugin/shuttle", "script/shuttle");
        assert!(Project::read_manifest(invalid.as_bytes()).is_err());
        Ok(())
    }

    #[test]
    fn orbit_and_zoom_change_the_same_fixed_tick_view() -> Result<()> {
        let project = read_showcase_manifest()?;
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("cube"))?)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let initial = scene.frame(&project, extent, Duration::ZERO)?.vertices[0].clip_position;
        scene.orbit(0.45, -0.3);
        let orbited = scene.frame(&project, extent, Duration::ZERO)?.vertices[0].clip_position;
        assert_ne!(orbited, initial);
        scene.zoom(-0.4);
        let zoomed = scene.frame(&project, extent, Duration::ZERO)?.vertices[0].clip_position;
        assert_ne!(zoomed[3], orbited[3]);
        Ok(())
    }

    #[test]
    fn material_comparison_and_normal_view_use_the_same_world_space_contract() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("materials"))?)?;
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        let mut samples = frame
            .vertices
            .as_chunks::<1080>()
            .0
            .iter()
            .map(|sphere| &sphere[0]);
        let dielectric = samples.next().unwrap();
        let polished = samples.next().unwrap();
        let rough = samples.next().unwrap();
        assert_eq!(dielectric.color, polished.color);
        assert_eq!(polished.color, rough.color);
        assert_eq!(
            [
                dielectric.view_metallic[3],
                polished.view_metallic[3],
                rough.view_metallic[3]
            ],
            [0.0, 1.0, 1.0]
        );
        assert_eq!(dielectric.normal_roughness[3], polished.normal_roughness[3]);
        assert!(rough.normal_roughness[3] > polished.normal_roughness[3]);

        let mut mesh = SceneRenderer::new(&project, project.scene_index(Some("beacon"))?)?;
        let mut normals = SceneRenderer::new(&project, project.scene_index(Some("normals"))?)?;
        let mesh = mesh.frame(&project, extent, Duration::ZERO)?;
        let frame = normals.frame(&project, extent, Duration::ZERO)?;
        for (lit, debug) in mesh.vertices.iter().zip(frame.vertices) {
            assert_eq!(lit.clip_position, debug.clip_position);
            assert_eq!(lit.normal_roughness[..3], debug.normal_roughness[..3]);
            assert_eq!(debug.normal_roughness[3], -1.0);
        }
        let world_normal = frame.vertices[0].normal_roughness;
        let clip = frame.vertices[0].clip_position;
        normals.orbit(0.5, 0.3);
        let frame = normals.frame(&project, extent, Duration::ZERO)?;
        assert_eq!(frame.vertices[0].normal_roughness, world_normal);
        assert_ne!(frame.vertices[0].clip_position, clip);
        Ok(())
    }

    #[test]
    fn hybrid_showcase_picks_the_visible_object_and_switches_projection() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("hybrid"))?)?;
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        let mut covered_back = None;
        let mut front_sprite = None;
        for y in (135..425).step_by(7) {
            for x in (275..735).step_by(7) {
                let cursor = [f64::from(x), f64::from(y)];
                let on_mesh =
                    hybrid::pick(&frame.vertices[..72], 72, extent, cursor, 0, None).is_some();
                if on_mesh
                    && hybrid::pick(&frame.vertices[72..78], 0, extent, cursor, 0, None).is_some()
                    && hybrid::pick(frame.vertices, 72, extent, cursor, 0, None)
                        == Some(PickTarget::Mesh)
                {
                    covered_back = Some(cursor);
                }
                if on_mesh
                    && hybrid::pick(frame.vertices, 72, extent, cursor, 0, None)
                        == Some(PickTarget::Sprite(1))
                {
                    front_sprite = Some(cursor);
                }
            }
        }
        let orthographic = frame.vertices[0].clip_position;
        assert_eq!(
            scene.pick(
                extent,
                covered_back.context("mesh never occluded the rear sprite")?
            ),
            Some(PickTarget::Mesh)
        );
        assert_eq!(
            scene.pick(
                extent,
                front_sprite.context("front sprite never occluded the mesh")?
            ),
            Some(PickTarget::Sprite(1))
        );
        assert_eq!(scene.pick(extent, [40.0, 40.0]), None);
        scene.toggle_projection();
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        assert_eq!(orthographic[3], 1.0);
        assert_ne!(frame.vertices[0].clip_position[3], orthographic[3]);
        Ok(())
    }
}
