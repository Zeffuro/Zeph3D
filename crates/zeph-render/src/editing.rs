use std::{io::Read, mem, path::Path};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use crate::{
    AmbientOcclusionSettings, AnimationMarker, AnimationPlayback, BloomSettings, ColliderFilter,
    CollisionLayer, Entity, EntityTransform, EntityVisual, FogSettings, Geometry, GradeSettings,
    HdrSettings, HeightFogSettings, LocalLight, PhysicsCollider, PhysicsConstraint, PhysicsHinge,
    PrefabDefinition, PreparedManifest, Project, Projection, Scene, SceneDocuments,
    ScreenEdgeSettings, ShadowCascadeSettings, VisibilityTransparency, WorldSprite,
    recipe::RecipeDefinition, skinned::SkinnedScene, validate_color,
};

mod animation_graphs;
mod behavior_graphs;
mod changes;
#[cfg(test)]
mod clipboard_tests;
mod component_migration;
#[cfg(test)]
mod component_tests;
mod cooked_refresh;
mod demo_conversion;
pub mod document;
#[cfg(test)]
mod duplicate_tests;
mod effects;
mod entities;
mod gameplay;
mod history;
mod lighting;
mod prefabs;
mod project_shaders;
mod properties;
mod property_access;
mod recipe_packages;
mod recipes;
mod runtime_ui;
mod visibility;
mod visual_fields;
#[cfg(test)]
mod world_selection_tests;

pub use behavior_graphs::BehaviorGraphOwner;
use changes::Change;
pub use component_migration::{ComponentMigration, ComponentMigrationStep};
pub use cooked_refresh::PreparedCookedRefresh;
pub use demo_conversion::DemoConversionPreview;
pub use effects::SceneEditEffects;
pub use properties::{
    ENTITY_TRANSFORM_PROPERTIES, EntityAxis, EntityPropertyEdit, EntityTransformField,
    PropertyType, PropertyUnits, TransformProperty,
};
pub use property_access::{
    MarkerSize, PropertyPatch, PropertyPatchOutcome, PropertyTarget, animation_input_field,
    animation_state_field, property_schema,
};
pub use recipes::{
    RecipeConflict, RecipeMode, RecipePreview, RecipePreviewRow, RecipePreviewSummary,
    RecipeRefreshRequest, RecipeRequest,
};
pub use runtime_ui::{RuntimeUiEdit, RuntimeUiStarter, SiblingPlacement};
pub use visual_fields::EntityVisualFields;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReparentMode {
    #[default]
    KeepLocal,
    KeepWorld,
}

impl ReparentMode {
    fn is_keep_local(&self) -> bool {
        *self == Self::KeepLocal
    }
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "crate::EntityEditorState", deny_unknown_fields)]
struct EditorStateCommand {
    hidden: bool,
    locked: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "Boxing an edit payload would change the public command constructors"
)]
pub enum EditCommand {
    SetAnimationGraph {
        id: AssetId,
        graph: crate::AnimationStateMachine,
    },
    ShareAnimationStateMachine {
        scene: String,
        entity: String,
        id: AssetId,
    },
    SetBehaviorGraph {
        id: AssetId,
        graph: Box<crate::BehaviorStateMachine>,
    },
    MigrateBehaviorGraph {
        id: AssetId,
        graph: Box<crate::BehaviorStateMachine>,
        bindings: Vec<(BehaviorGraphOwner, crate::BehaviorGraphBinding)>,
    },
    ShareBehaviorGraph {
        scene: String,
        entity: String,
        id: AssetId,
    },
    CreateRuntimeUi {
        scene: String,
        document: AssetId,
        font: AssetId,
        starter: RuntimeUiStarter,
    },
    MakeFinishMarker {
        scene: String,
        entity: String,
        document: AssetId,
        font: AssetId,
    },
    AddGoalTrigger {
        scene: String,
        entity: String,
        #[serde(default)]
        offers_restart: bool,
    },
    LinkRuntimeUi {
        scene: String,
        source_scene: String,
    },
    SetDefaultRuntimeUi {
        source_scene: Option<String>,
    },
    SetSceneRuntimeUiMode {
        scene: String,
        mode: crate::RuntimeUiMode,
    },
    SetRuntimeUiStartupPage {
        scene: String,
        page: Option<zeph_ui::Layer>,
    },
    EditRuntimeUi {
        document: AssetId,
        operation: RuntimeUiEdit,
    },
    #[serde(alias = "set_gameplay_integer")]
    SetGameplayValue {
        scene: String,
        name: String,
        value: Option<crate::GameplayValue>,
    },
    SetGameVariable {
        name: String,
        value: Option<crate::GameplayValue>,
    },
    SetScriptVisualPointerEvents {
        scene: String,
        enabled: bool,
    },
    SetWorldSelection {
        scene: String,
        settings: Option<crate::WorldSelectionSettings>,
    },
    SetGameplayUiAction {
        scene: String,
        id: AssetId,
        binding: Option<crate::GameplayUiAction>,
    },
    #[serde(alias = "set_hud_integer_label")]
    SetHudGameplayLabel {
        scene: String,
        widget: zeph_ui::WidgetId,
        binding: Option<crate::HudGameplayLabelBinding>,
    },
    SetWidgetGameplayVisibility {
        scene: String,
        widget: zeph_ui::WidgetId,
        binding: Option<crate::GameplayVisibilityBinding>,
    },
    SetScriptWidget {
        scene: String,
        widget: zeph_ui::WidgetId,
        name: Option<String>,
    },
    SetInputMap {
        map: zeph_input::ActionMap,
    },
    SetProjectTitle {
        title: String,
    },
    SetProjectBranding {
        branding: crate::ProjectBranding,
    },
    SetGameplayCatalog {
        catalog: crate::GameplayCatalog,
    },
    SetGameplaySaves {
        settings: Option<crate::GameplaySaveSettings>,
        project_id: zeph_streamline::Uuid,
    },
    SetProjectSettings {
        settings: crate::settings::SettingsPatch,
    },
    SetCollisionLayers {
        layers: Vec<CollisionLayer>,
    },
    SetNvidiaSettings {
        project_id: zeph_streamline::Uuid,
        configuration: Option<zeph_streamline::Configuration>,
    },
    SetDefaultScene {
        scene: String,
    },
    CreateScene {
        id: String,
        title: String,
    },
    #[serde(rename = "create_scene_2d")]
    CreateScene2d {
        id: String,
        title: String,
    },
    ConvertDemoGeometry {
        scene: String,
        tick: u32,
    },
    CreateSkinnedScene {
        id: String,
        title: String,
        asset: AssetId,
        #[serde(default)]
        playback: AnimationPlayback,
    },
    SetAnimationPlayback {
        scene: String,
        playback: AnimationPlayback,
    },
    SetAnimationMarkers {
        scene: String,
        markers: Vec<AnimationMarker>,
    },
    SetSceneTitle {
        scene: String,
        title: String,
    },
    SetSceneFolder {
        scene: String,
        folder: Option<String>,
    },
    SetSceneCameras {
        scene: String,
        cameras: crate::SceneCameras,
    },
    SetSceneBackground {
        scene: String,
        color: [f32; 3],
    },
    SetSceneProjection {
        scene: String,
        projection: CameraProjection,
    },
    SetPhysicsHinges {
        scene: String,
        joints: Vec<PhysicsHinge>,
    },
    SetPhysicsConstraints {
        scene: String,
        constraints: Vec<PhysicsConstraint>,
    },
    SetPhysicsCollider {
        scene: String,
        body: usize,
        collider: PhysicsCollider,
    },
    SetColliderFilter {
        scene: String,
        body: usize,
        filter: ColliderFilter,
    },
    SetSceneAlphaToCoverage {
        scene: String,
        enabled: bool,
    },
    SetMaterialAnisotropy {
        scene: String,
        anisotropy: u16,
    },
    SetVisibilityMaterials {
        scene: String,
        cooked_materials: bool,
    },
    SetVisibilityTransparency {
        scene: String,
        transparency: VisibilityTransparency,
    },
    SetHybridSprite {
        scene: String,
        index: usize,
        sprite: WorldSprite,
    },
    SetEntityHdr {
        scene: String,
        hdr: Option<Box<HdrSettings>>,
    },
    SetLocalLights {
        scene: String,
        lights: Vec<LocalLight>,
    },
    SetFog {
        scene: String,
        fog: Option<FogSettings>,
    },
    SetHeightFog {
        scene: String,
        height_fog: Option<HeightFogSettings>,
    },
    SetShadowCascades {
        scene: String,
        shadow_cascades: Option<ShadowCascadeSettings>,
    },
    SetBloom {
        scene: String,
        bloom: Option<BloomSettings>,
    },
    SetScreenEdges {
        scene: String,
        screen_edges: Option<ScreenEdgeSettings>,
    },
    SetGrade {
        scene: String,
        grade: Option<GradeSettings>,
    },
    SetAmbientOcclusion {
        scene: String,
        ambient_occlusion: Option<AmbientOcclusionSettings>,
    },
    SetCharacter {
        scene: String,
        character: Option<Box<crate::CharacterSettings>>,
    },
    SetSensorConnections2d {
        scene: String,
        entity: String,
        connections: Vec<crate::TriggerConnection>,
    },
    SetNavigation {
        scene: String,
        navigation: Option<Box<crate::NavigationSettings>>,
    },
    BakeNavigation {
        scene: String,
    },
    SetDuel {
        scene: String,
        duel: Option<Box<crate::DuelSettings>>,
    },
    CreateEntity {
        scene: String,
        entity: Entity,
    },
    PlaceMeshOnGround {
        scene: String,
        entity: Entity,
    },
    DuplicateEntities {
        scene: String,
        entities: Vec<String>,
    },
    PasteEntities {
        scene: String,
        #[serde(default)]
        parent: Option<String>,
        clipboard: Box<crate::EntityClipboard>,
    },
    DeleteEntity {
        scene: String,
        entity: String,
    },
    RenameEntity {
        scene: String,
        entity: String,
        name: String,
    },
    SetEntityEditorState {
        scene: String,
        entity: String,
        #[serde(with = "EditorStateCommand")]
        state: crate::EntityEditorState,
    },
    SetEntityTransform {
        scene: String,
        entity: String,
        transform: EntityTransform,
    },
    SetParticleEmitter {
        scene: String,
        entity: String,
        emitter: Option<crate::ParticleEmitterSettings>,
    },
    SetTerrain {
        scene: String,
        terrain: Option<crate::TerrainSettings>,
    },
    SculptTerrain {
        scene: String,
        brush: crate::TerrainBrush,
    },
    ReparentEntity {
        scene: String,
        entity: String,
        parent: Option<String>,
        #[serde(default, skip_serializing_if = "ReparentMode::is_keep_local")]
        mode: ReparentMode,
    },
    SetEntityVisual {
        scene: String,
        entity: String,
        visual: Option<EntityVisual>,
    },
    SetEntityProperty {
        scene: String,
        entities: Vec<String>,
        property: EntityPropertyEdit,
    },
    CapturePrefab {
        scene: String,
        prefab: String,
        entities: Vec<String>,
    },
    DefinePrefab {
        prefab: String,
        definition: PrefabDefinition,
    },
    InstantiatePrefab {
        scene: String,
        prefab: String,
        instance: String,
        parent: Option<String>,
        #[serde(default)]
        transform: EntityTransform,
    },
    RevertPrefabOverrides {
        scene: String,
        instance: String,
        entity: Option<String>,
    },
    ApplyPrefabOverrides {
        scene: String,
        instance: String,
    },
    DetachPrefab {
        scene: String,
        instance: String,
    },
    DefineRecipe {
        recipe: String,
        definition: RecipeDefinition,
    },
    InstallRecipePackage {
        package: Box<crate::RecipePackage>,
    },
    InstallRecipePackages {
        packages: Vec<crate::RecipePackage>,
    },
    ApplyRecipe {
        request: RecipeRequest,
    },
    RefreshRecipe {
        request: RecipeRefreshRequest,
    },
    Undo {},
    Redo {},
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraProjection {
    Perspective,
    Isometric,
    Orthographic,
}

impl From<Projection> for CameraProjection {
    fn from(projection: Projection) -> Self {
        match projection {
            Projection::Perspective => Self::Perspective,
            Projection::Isometric => Self::Isometric,
            Projection::Orthographic => Self::Orthographic,
        }
    }
}

impl From<CameraProjection> for Projection {
    fn from(projection: CameraProjection) -> Self {
        match projection {
            CameraProjection::Perspective => Self::Perspective,
            CameraProjection::Isometric => Self::Isometric,
            CameraProjection::Orthographic => Self::Orthographic,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectInspection<'a> {
    pub version: u32,
    pub title: &'a str,
    pub default_scene: &'a str,
    pub scenes: Vec<SceneListEntry<'a>>,
    pub assets: Vec<&'a AssetId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prefabs: Vec<&'a str>,
    #[serde(skip_serializing_if = "crate::GameplayCatalog::is_empty")]
    pub gameplay_catalog: &'a crate::GameplayCatalog,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gameplay_saves: Option<&'a crate::GameplaySaveSettings>,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Debug, Serialize)]
pub struct SceneListEntry<'a> {
    pub id: &'a str,
    pub title: &'a str,
}

#[derive(Debug, Serialize)]
pub struct SceneInspection<'a> {
    #[serde(flatten)]
    pub scene: &'a Scene,
    pub camera_editable: bool,
    pub assets: Vec<&'a AssetId>,
}

impl SceneInspection<'_> {
    pub fn background(&self) -> [f32; 3] {
        self.scene.background
    }

    pub fn camera_projection(&self) -> Option<CameraProjection> {
        self.camera_editable.then(|| self.scene.projection.into())
    }
}

#[derive(Debug)]
pub struct EditSession {
    project: Project,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    transaction: Option<EditPreview>,
    revision: u64,
    saved_revision: u64,
    last_revision: u64,
}

#[derive(Debug)]
struct HistoryEntry {
    label: &'static str,
    revision: u64,
    changes: Vec<Change>,
}

#[derive(Debug, Default)]
struct EditPreview {
    label: Option<&'static str>,
    changes: Vec<Change>,
}

impl EditSession {
    pub fn load(directory: &Path) -> Result<Self> {
        Ok(Self::new(Project::load(directory)?))
    }

    pub fn load_manifest(path: &Path) -> Result<Self> {
        Ok(Self::new(Project::load_manifest(path)?))
    }

    pub fn read_manifest(reader: impl Read) -> Result<Self> {
        Ok(Self::new(Project::read_manifest(reader)?))
    }

    pub fn restore_manifest(&mut self, directory: &Path, contents: impl Read) -> Result<()> {
        self.restore_manifest_with(directory, contents, || Ok(()))
    }

    pub fn restore_manifest_with<T>(
        &mut self,
        directory: &Path,
        contents: impl Read,
        before_restore: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        ensure!(
            self.transaction.is_none() && !self.is_dirty(),
            "finish or save the current edit before recovering a draft"
        );
        let recovered = Project::read_with_assets(directory, contents)?;
        let revision = self
            .last_revision
            .checked_add(1)
            .context("edit revision limit reached")?;
        let prepared = before_restore()?;
        self.project = recovered;
        self.undo.clear();
        self.redo.clear();
        self.last_revision = revision;
        self.revision = revision;
        Ok(prepared)
    }

    fn new(project: Project) -> Self {
        Self {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
            transaction: None,
            revision: 0,
            saved_revision: 0,
            last_revision: 0,
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn validate_runtime_ui_sources(&self, directory: &Path) -> Result<()> {
        for id in self.project.runtime_ui_source_ids() {
            let source = crate::runtime_ui::load_document(directory, id)?;
            let loaded = self
                .project
                .runtime_ui(id)
                .context("Runtime UI source was not loaded")?;
            ensure!(
                source.same_authored_values(loaded),
                "Runtime UI source {id} changed on disk. Reopen the project to load the new source",
            );
        }
        self.project.validate_ui_image_sources(directory)?;
        let mut typefaces = self.project.ui_typeface_ids().peekable();
        if typefaces.peek().is_some() {
            let assets = zeph_asset::CookedAssetDir::open(&directory.join("assets"))?;
            self.project.read_ui_typefaces(&assets, typefaces)?;
        }
        Ok(())
    }

    pub fn prefabs(&self) -> &crate::PrefabLibrary {
        self.project.prefabs()
    }

    pub fn inspect(&self) -> ProjectInspection<'_> {
        let project = &self.project;
        let mut assets: Vec<_> = project.asset_ids().collect();
        assets.sort_unstable();
        assets.dedup();
        ProjectInspection {
            version: project.version,
            title: &project.title,
            default_scene: &project.default_scene,
            scenes: project
                .scenes
                .iter()
                .map(|scene| SceneListEntry {
                    id: &scene.id,
                    title: &scene.title,
                })
                .collect(),
            assets,
            prefabs: project.prefabs().keys().map(String::as_str).collect(),
            gameplay_catalog: project.gameplay_catalog(),
            gameplay_saves: project.gameplay_saves(),
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
        }
    }

    pub fn inspect_scene(&self, id: &str) -> Result<SceneInspection<'_>> {
        let scene = &self.project.scenes[self.project.scene_index(Some(id))?];
        let mut assets: Vec<_> = scene
            .mesh_ids()
            .chain(scene.entity_skin_ids())
            .chain(
                scene
                    .entities()
                    .and_then(|entities| entities.terrain.as_ref())
                    .into_iter()
                    .flat_map(crate::TerrainSettings::texture_ids),
            )
            .chain(
                scene
                    .entities()
                    .into_iter()
                    .flat_map(|scene| &scene.entities)
                    .filter_map(|entity| match &entity.visual {
                        Some(EntityVisual::Mesh {
                            material: Some(material),
                            ..
                        }) => self.project.materials().get(material),
                        _ => None,
                    })
                    .flat_map(crate::AuthoredMaterial::texture_ids),
            )
            .chain(
                [
                    scene.texture_id(),
                    scene.skin_id(),
                    scene.root_motion_asset(),
                    scene.audio().map(crate::SceneAudio::asset),
                    scene.script_id(),
                    scene.plugin_id(),
                    scene.runtime_ui_id(),
                ]
                .into_iter()
                .flatten(),
            )
            .collect();
        assets.sort_unstable();
        assets.dedup();
        Ok(SceneInspection {
            scene,
            camera_editable: has_camera(scene),
            assets,
        })
    }

    pub fn mesh_assets(&self) -> impl Iterator<Item = &AssetId> {
        let mut assets: Vec<_> = self.project.manifest_mesh_ids.iter().collect();
        assets.sort_unstable();
        assets.into_iter()
    }

    pub fn manifest_json(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(&self.project)?;
        bytes.push(b'\n');
        Project::read_manifest(bytes.as_slice()).context("validate serialized project manifest")?;
        Ok(bytes)
    }

    pub fn prepare_manifest(
        &self,
        root: &Path,
        split: Option<&SceneDocuments>,
    ) -> Result<PreparedManifest> {
        PreparedManifest::new(&self.project, root, self.manifest_json()?, split)
    }

    pub fn can_undo(&self) -> bool {
        self.transaction.is_none() && !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.transaction.is_none() && !self.redo.is_empty()
    }

    /// Returns committed labels in stack order, with the next undo at the back.
    pub fn undo_history(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator {
        self.undo.iter().map(|entry| entry.label)
    }

    /// Returns committed labels in stack order, with the next redo at the back.
    pub fn redo_history(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator {
        self.redo.iter().map(|entry| entry.label)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn saved_revision(&self) -> u64 {
        self.saved_revision
    }

    /// Reports whether the committed revision differs from the saved revision.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// Marks the current committed revision after the caller has saved it.
    pub fn mark_saved(&mut self) -> Result<()> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        self.saved_revision = self.revision;
        Ok(())
    }

    pub fn has_active_transaction(&self) -> bool {
        self.transaction.is_some()
    }

    /// Validates positions together so simultaneous moves can exchange occupied cells.
    pub fn apply_entity_translations(
        &mut self,
        scene: &str,
        translations: &[(&str, [f32; 3])],
    ) -> Result<bool> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        let inverse = entities::set_translations(&mut self.project, scene, translations)?;
        let changed = inverse.differs(&self.project);
        if changed {
            self.record("Apply entity positions", vec![inverse], true);
        }
        Ok(changed)
    }

    pub fn begin_transaction(&mut self) -> Result<()> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        self.transaction = Some(EditPreview::default());
        Ok(())
    }

    /// Replaces the preview with commands evaluated from the transaction's starting state.
    /// A rejected batch leaves the previous preview in place.
    pub fn preview_transaction(
        &mut self,
        commands: impl IntoIterator<Item = EditCommand>,
    ) -> Result<()> {
        let prior = self
            .transaction
            .as_mut()
            .context("no active edit transaction")?;
        changes::reverse(&mut self.project, &mut prior.changes);
        let mut candidate = EditPreview::default();
        for command in commands {
            let label = command.history_label();
            let result = if command.is_document_structure() {
                Err(anyhow::anyhow!(
                    "scene and prefab operations require a committed edit"
                ))
            } else {
                apply(&mut self.project, command)
            };
            match result {
                Ok(inverse) => {
                    candidate.changes.push(inverse);
                    candidate.label = Some(match candidate.label {
                        Some(previous) if previous != label => "Compound edit",
                        _ => label,
                    });
                }
                Err(error) => {
                    changes::reverse(&mut self.project, &mut candidate.changes);
                    changes::reverse(&mut self.project, &mut prior.changes);
                    return Err(error);
                }
            }
        }
        *prior = candidate;
        Ok(())
    }

    pub fn commit_transaction(&mut self) -> Result<bool> {
        let preview = self
            .transaction
            .take()
            .context("no active edit transaction")?;
        let changes = changes::coalesce(&mut self.project, preview.changes);
        if changes.is_empty() {
            return Ok(false);
        }
        let label = preview.label.expect("nonempty edit preview has a label");
        self.record(label, changes, true);
        Ok(true)
    }

    pub fn cancel_transaction(&mut self) -> Result<()> {
        let mut preview = self
            .transaction
            .take()
            .context("no active edit transaction")?;
        changes::reverse(&mut self.project, &mut preview.changes);
        Ok(())
    }

    pub fn execute(&mut self, command: EditCommand) -> Result<()> {
        self.execute_edit(command, None).map(|_| ())
    }

    pub fn execute_batch(
        &mut self,
        label: &'static str,
        commands: impl IntoIterator<Item = EditCommand>,
    ) -> Result<()> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        let mut batch = Vec::new();
        for command in commands {
            let result = if matches!(command, EditCommand::Undo {} | EditCommand::Redo {}) {
                Err(anyhow::anyhow!(
                    "Undo and Redo must run outside an edit batch"
                ))
            } else {
                apply(&mut self.project, command)
            };
            match result {
                Ok(change) if change.differs(&self.project) => batch.push(change),
                Ok(_) => {}
                Err(error) => {
                    changes::reverse(&mut self.project, &mut batch);
                    return Err(error);
                }
            }
        }
        if !batch.is_empty() {
            self.record(label, batch, true);
        }
        Ok(())
    }

    /// Applies an edit and reports relevant committed changes for the observed scene.
    pub fn execute_for_scene(
        &mut self,
        command: EditCommand,
        scene: &str,
    ) -> Result<SceneEditEffects> {
        let index = self.project.scene_index(Some(scene)).ok();
        self.execute_edit(command, index)
    }

    fn execute_edit(
        &mut self,
        command: EditCommand,
        scene: Option<usize>,
    ) -> Result<SceneEditEffects> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        let (source, destination, empty) = match command {
            EditCommand::Undo {} => (&mut self.undo, &mut self.redo, "nothing to undo"),
            EditCommand::Redo {} => (&mut self.redo, &mut self.undo, "nothing to redo"),
            command => {
                let ignore_noop = command.is_document_structure()
                    || matches!(
                        command,
                        EditCommand::SetEntityProperty { .. }
                            | EditCommand::SetSensorConnections2d { .. }
                            | EditCommand::SetInputMap { .. }
                            | EditCommand::EditRuntimeUi { .. }
                            | EditCommand::SetGameplayValue { .. }
                            | EditCommand::SetGameVariable { .. }
                            | EditCommand::SetScriptVisualPointerEvents { .. }
                            | EditCommand::SetWorldSelection { .. }
                            | EditCommand::SetGameplaySaves { .. }
                            | EditCommand::SetGameplayUiAction { .. }
                            | EditCommand::SetHudGameplayLabel { .. }
                            | EditCommand::SetWidgetGameplayVisibility { .. }
                            | EditCommand::SetScriptWidget { .. }
                            | EditCommand::SetNavigation { .. }
                            | EditCommand::BakeNavigation { .. }
                            | EditCommand::SetDuel { .. }
                            | EditCommand::SetVisibilityMaterials { .. }
                            | EditCommand::SetSceneAlphaToCoverage { .. }
                            | EditCommand::SetMaterialAnisotropy { .. }
                            | EditCommand::SetVisibilityTransparency { .. }
                            | EditCommand::SetHybridSprite { .. }
                            | EditCommand::SetEntityHdr { .. }
                            | EditCommand::SetLocalLights { .. }
                            | EditCommand::SetFog { .. }
                            | EditCommand::SetHeightFog { .. }
                            | EditCommand::SetShadowCascades { .. }
                            | EditCommand::SetBloom { .. }
                            | EditCommand::SetScreenEdges { .. }
                            | EditCommand::SetGrade { .. }
                            | EditCommand::SetAmbientOcclusion { .. }
                            | EditCommand::SetAnimationPlayback { .. }
                            | EditCommand::SetAnimationMarkers { .. }
                            | EditCommand::SetPhysicsHinges { .. }
                            | EditCommand::SetPhysicsConstraints { .. }
                            | EditCommand::SetPhysicsCollider { .. }
                            | EditCommand::SetCollisionLayers { .. }
                            | EditCommand::SetColliderFilter { .. }
                            | EditCommand::SetEntityEditorState { .. }
                            | EditCommand::ReparentEntity {
                                mode: ReparentMode::KeepWorld,
                                ..
                            }
                            | EditCommand::SetParticleEmitter { .. }
                            | EditCommand::SetTerrain { .. }
                            | EditCommand::SculptTerrain { .. }
                    );
                let label = command.history_label();
                let renamed_entity = match &command {
                    EditCommand::RenameEntity { entity, .. } => Some(entity.clone()),
                    _ => None,
                };
                let inverse = apply(&mut self.project, command)?;
                let changed = inverse.differs(&self.project);
                let mut effects = SceneEditEffects::default();
                if let Some(scene) = scene {
                    effects.include(&self.project, &inverse, scene, || changed);
                }
                if changed || !ignore_noop {
                    let inverse = match renamed_entity {
                        Some(entity) => inverse.compact_entity_name(&entity),
                        None => inverse,
                    };
                    self.record(label, vec![inverse], changed);
                }
                return Ok(effects);
            }
        };
        let mut entry = source.pop().context(empty)?;
        let effects = SceneEditEffects::for_history(&self.project, &entry.changes, scene);
        changes::reverse(&mut self.project, &mut entry.changes);
        mem::swap(&mut self.revision, &mut entry.revision);
        destination.push(entry);
        Ok(effects)
    }

    fn record(&mut self, label: &'static str, changes: Vec<Change>, changed: bool) {
        self.undo.push(HistoryEntry {
            label,
            revision: self.revision,
            changes,
        });
        if changed {
            self.last_revision += 1;
            self.revision = self.last_revision;
        }
        self.redo.clear();
    }
}

impl EditCommand {
    fn is_document_structure(&self) -> bool {
        matches!(
            self,
            Self::CreateScene { .. }
                | Self::SetAnimationGraph { .. }
                | Self::ShareAnimationStateMachine { .. }
                | Self::SetBehaviorGraph { .. }
                | Self::MigrateBehaviorGraph { .. }
                | Self::ShareBehaviorGraph { .. }
                | Self::CreateScene2d { .. }
                | Self::CreateRuntimeUi { .. }
                | Self::MakeFinishMarker { .. }
                | Self::LinkRuntimeUi { .. }
                | Self::SetDefaultRuntimeUi { .. }
                | Self::SetSceneRuntimeUiMode { .. }
                | Self::SetRuntimeUiStartupPage { .. }
                | Self::EditRuntimeUi {
                    operation: RuntimeUiEdit::DefineComponent { .. }
                        | RuntimeUiEdit::InsertComponent { .. }
                        | RuntimeUiEdit::ResetComponentWidget { .. }
                        | RuntimeUiEdit::MakeComponentIndependent { .. }
                        | RuntimeUiEdit::RemoveComponentSource { .. },
                    ..
                }
                | Self::ConvertDemoGeometry { .. }
                | Self::CreateSkinnedScene { .. }
                | Self::CapturePrefab { .. }
                | Self::DefinePrefab { .. }
                | Self::InstantiatePrefab { .. }
                | Self::RevertPrefabOverrides { .. }
                | Self::ApplyPrefabOverrides { .. }
                | Self::DetachPrefab { .. }
                | Self::DefineRecipe { .. }
                | Self::InstallRecipePackage { .. }
                | Self::InstallRecipePackages { .. }
                | Self::ApplyRecipe { .. }
                | Self::RefreshRecipe { .. }
        )
    }
}

fn has_camera(scene: &Scene) -> bool {
    !matches!(
        scene.geometry,
        Geometry::Clear { .. }
            | Geometry::Triangle { .. }
            | Geometry::SpriteTiles(_)
            | Geometry::Physics2d(_)
    )
}

fn append_scene(
    project: &mut Project,
    id: String,
    title: String,
    geometry: Geometry,
    projection: Projection,
) -> Result<Change> {
    crate::validate_scene_id(&id)?;
    ensure!(
        !project.scenes.iter().any(|scene| scene.id == id),
        "duplicate scene ID {id:?}"
    );
    let scene = Scene {
        id,
        title,
        editor_folder: None,
        cameras: Default::default(),
        camera_terrain_probe: Default::default(),
        source_mesh_coordinates: false,
        occlusion_culling: false,
        background: [0.012, 0.021, 0.033],
        style: Default::default(),
        projection,
        runtime_ui: None,
        runtime_ui_mode: None,
        inherited_runtime_ui: project
            .scenes
            .first()
            .and_then(|scene| scene.inherited_runtime_ui.clone()),
        hdr: None,
        alpha_to_coverage: false,
        material_anisotropy: 1,
        geometry,
    };
    scene.validate()?;
    crate::gameplay_variables::validate_scene(&scene, project.game_variables())?;
    if let Some(ui) = scene.effective_runtime_ui()
        && let Some(document) = project.runtime_ui(ui.document())
    {
        project.validate_scene_ui_binding(&scene, ui, document)?;
    }
    let index = project.scenes.len();
    project.scenes.push(scene);
    Ok(Change::AppendedScene(index, None))
}

fn apply(project: &mut Project, command: EditCommand) -> Result<Change> {
    let mut inverse = apply_command(project, command)?;
    let result = inverse.validate_scene_dependencies(project).and_then(|()| {
        if inverse.affects_item_icons() {
            project.load_edited_item_icons()?;
        }
        Ok(())
    });
    if let Err(error) = result {
        changes::reverse(project, std::slice::from_mut(&mut inverse));
        return Err(error);
    }
    Ok(inverse)
}

fn apply_command(project: &mut Project, command: EditCommand) -> Result<Change> {
    let inverse = match command {
        EditCommand::SetAnimationGraph { id, graph } => {
            return animation_graphs::set(project, id, graph);
        }
        EditCommand::ShareAnimationStateMachine { scene, entity, id } => {
            return animation_graphs::share(project, &scene, &entity, id);
        }
        EditCommand::SetBehaviorGraph { id, graph } => {
            return behavior_graphs::set(project, id, *graph);
        }
        EditCommand::MigrateBehaviorGraph {
            id,
            graph,
            bindings,
        } => return behavior_graphs::migrate(project, id, *graph, bindings),
        EditCommand::ShareBehaviorGraph { scene, entity, id } => {
            return behavior_graphs::share(project, &scene, &entity, id);
        }
        EditCommand::CreateRuntimeUi {
            scene,
            document,
            font,
            starter,
        } => {
            return runtime_ui::create(project, &scene, document, font, starter);
        }
        EditCommand::MakeFinishMarker {
            scene,
            entity,
            document,
            font,
        } => return runtime_ui::make_finish_marker(project, &scene, &entity, document, font),
        EditCommand::AddGoalTrigger {
            scene,
            entity,
            offers_restart,
        } => {
            return runtime_ui::add_goal_trigger(project, &scene, &entity, offers_restart);
        }
        EditCommand::EditRuntimeUi {
            document,
            operation,
        } => {
            return runtime_ui::apply(project, document, operation);
        }
        EditCommand::LinkRuntimeUi {
            scene,
            source_scene,
        } => {
            return runtime_ui::link(project, &scene, &source_scene);
        }
        EditCommand::SetDefaultRuntimeUi { source_scene } => {
            return runtime_ui::set_default(project, source_scene.as_deref());
        }
        EditCommand::SetSceneRuntimeUiMode { scene, mode } => {
            return runtime_ui::set_mode(project, &scene, mode);
        }
        EditCommand::SetRuntimeUiStartupPage { scene, page } => {
            return runtime_ui::set_startup_page(project, &scene, page);
        }
        EditCommand::SetGameplayValue { scene, name, value } => {
            return gameplay::set_value(project, &scene, name, value);
        }
        EditCommand::SetGameVariable { name, value } => {
            return gameplay::set_game_variable(project, name, value);
        }
        EditCommand::SetScriptVisualPointerEvents { scene, enabled } => {
            let index = project.scene_index(Some(&scene))?;
            let Geometry::Entities(world) = &mut project.scenes[index].geometry else {
                bail!("Script pointer events require an entity scene");
            };
            Change::ScriptVisualPointerEvents(
                index,
                mem::replace(&mut world.script_visual_pointer_events, enabled),
            )
        }
        EditCommand::SetWorldSelection { scene, settings } => {
            let index = project.scene_index(Some(&scene))?;
            if let Some(settings) = &settings {
                settings.validate(project.input_map())?;
            }
            let Geometry::Entities(world) = &mut project.scenes[index].geometry else {
                bail!("World Selection requires an entity scene");
            };
            Change::WorldSelection(
                index,
                Box::new(mem::replace(&mut world.world_selection, settings)),
            )
        }
        EditCommand::SetGameplayUiAction { scene, id, binding } => {
            return gameplay::set_ui_action(project, &scene, id, binding);
        }
        EditCommand::SetHudGameplayLabel {
            scene,
            widget,
            binding,
        } => {
            return gameplay::set_hud_gameplay_label(project, &scene, widget, binding);
        }
        EditCommand::SetWidgetGameplayVisibility {
            scene,
            widget,
            binding,
        } => return gameplay::set_widget_visibility(project, &scene, widget, binding),
        EditCommand::SetScriptWidget {
            scene,
            widget,
            name,
        } => {
            return runtime_ui::set_script_widget(project, &scene, widget, name);
        }
        EditCommand::SetInputMap { map } => {
            map.validate().context("validate input bindings")?;
            project.validate_world_selection_actions(&map)?;
            project.validate_animation_graph_actions(&map)?;
            project.validate_behavior_graphs(&map)?;
            project.validate_prefab_behavior_machines(
                &project.prefabs,
                &map,
                project.game_variables(),
            )?;
            project.validate_prefab_animation_machines(
                &project.prefabs,
                &map,
                project.game_variables(),
            )?;
            for scene in project.scenes.iter().filter_map(Scene::entities) {
                let values = project.gameplay_variables_for(Some(scene));
                project.validate_scene_animation_machines(scene, &map, &values)?;
            }
            for (id, machine) in project
                .scenes
                .iter()
                .filter_map(Scene::entities)
                .flat_map(crate::EntityScene::behavior_machines)
            {
                machine
                    .validate_actions(&map)
                    .with_context(|| format!("gameplay state machine on {id:?}"))?;
            }
            for id in project.runtime_ui_asset_ids() {
                if let Some(document) = project.runtime_ui(id) {
                    crate::runtime_ui::validate_menu_actions(document, &map)
                        .with_context(|| format!("runtime UI document {id}"))?;
                }
            }
            let map = (!map.is_default()).then_some(map);
            Change::InputBindings(mem::replace(&mut project.input_bindings, map))
        }
        EditCommand::SetProjectTitle { title } => {
            ensure!(!title.trim().is_empty(), "project title is empty");
            Change::ProjectTitle(mem::replace(&mut project.title, title))
        }
        EditCommand::SetProjectBranding { branding } => {
            branding.validate()?;
            Change::ProjectBranding(mem::replace(&mut project.branding, branding))
        }
        EditCommand::SetGameplayCatalog { catalog } => {
            Change::GameplayCatalog(mem::replace(&mut project.gameplay_catalog, catalog))
        }
        EditCommand::SetGameplaySaves {
            settings,
            project_id,
        } => {
            return gameplay::set_save_settings(project, settings, project_id);
        }
        EditCommand::SetProjectSettings { settings } => {
            Change::ProjectSettings(mem::replace(&mut project.settings, settings))
        }
        EditCommand::SetCollisionLayers { layers } => {
            project.validate_collision_layers(&layers)?;
            Change::CollisionLayers(mem::replace(&mut project.collision_layers, layers))
        }
        EditCommand::SetNvidiaSettings {
            project_id,
            configuration,
        } => {
            ensure!(!project_id.is_nil(), "project_id must be a nonzero UUID");
            ensure!(
                project.project_id().is_none_or(|id| id == project_id),
                "The title already has a stable project ID"
            );
            ensure!(
                configuration.is_none_or(|config| config.application_id != Some(0)),
                "NVIDIA application_id must be nonzero"
            );
            Change::ProjectIdentity(
                project.project_id.replace(project_id),
                mem::replace(&mut project.nvidia, configuration),
                project.gameplay_saves.clone(),
            )
        }
        EditCommand::SetDefaultScene { scene } => {
            project.scene_index(Some(&scene))?;
            Change::DefaultScene(mem::replace(&mut project.default_scene, scene))
        }
        EditCommand::CreateScene { id, title } => append_scene(
            project,
            id,
            title,
            Geometry::Entities(Default::default()),
            Projection::default(),
        )?,
        EditCommand::CreateScene2d { id, title } => append_scene(
            project,
            id,
            title,
            Geometry::Entities(Default::default()),
            Projection::Orthographic,
        )?,
        EditCommand::ConvertDemoGeometry { scene, tick } => {
            return demo_conversion::apply(project, &scene, tick);
        }
        EditCommand::CreateSkinnedScene {
            id,
            title,
            asset,
            playback,
        } => {
            ensure!(
                asset.as_str().starts_with("anim/"),
                "animation asset ID must start with anim/"
            );
            let mut scene = SkinnedScene::new(asset, playback);
            scene.validate()?;
            let skin = project.load_animation_asset(&scene.asset)?;
            scene.validate_asset(&skin)?;
            let materials = crate::skinned::skin_materials(&skin);
            project.validate_embedded_textures(&scene.asset, materials)?;
            let asset = scene.asset.clone();
            scene.loaded = Some(skin.clone());
            let change = append_scene(
                project,
                id,
                title,
                Geometry::Skinned(scene),
                Projection::default(),
            )?;
            project.register_embedded_textures(materials);
            project.manifest_animation_ids.insert(asset);
            change
        }
        EditCommand::SetAnimationPlayback { scene, playback } => {
            let index = project.scene_index(Some(&scene))?;
            let Geometry::Skinned(target) = &mut project.scenes[index].geometry else {
                bail!("scene {scene:?} has no skinned animation");
            };
            let skin = target
                .loaded
                .as_deref()
                .context("missing cooked animation")?;
            target.validate_playback(playback, skin)?;
            let before = target.playback();
            if before != playback {
                target.replace_playback(playback);
            }
            Change::AnimationPlayback(index, before)
        }
        EditCommand::SetAnimationMarkers { scene, markers } => {
            let index = project.scene_index(Some(&scene))?;
            let Geometry::Skinned(target) = &mut project.scenes[index].geometry else {
                bail!("scene {scene:?} has no skinned animation");
            };
            Change::AnimationMarkers(index, target.replace_markers(markers)?)
        }
        EditCommand::SetSceneTitle { scene, title } => {
            let index = project.scene_index(Some(&scene))?;
            ensure!(!title.trim().is_empty(), "scene title is empty");
            Change::SceneTitle(index, mem::replace(&mut project.scenes[index].title, title))
        }
        EditCommand::SetSceneFolder { scene, folder } => {
            let index = project.scene_index(Some(&scene))?;
            crate::validate_scene_folder(folder.as_deref())?;
            Change::SceneFolder(
                index,
                mem::replace(&mut project.scenes[index].editor_folder, folder),
            )
        }
        EditCommand::SetSceneCameras { scene, cameras } => {
            let index = project.scene_index(Some(&scene))?;
            let scene = &project.scenes[index];
            cameras.validate(scene)?;
            cameras.validate_collision_layers(project.collision_layers())?;
            project.validate_entity_render_settings(index, scene.hdr(), &cameras)?;
            Change::SceneCameras(
                index,
                mem::replace(&mut project.scenes[index].cameras, cameras),
            )
        }
        EditCommand::SetSceneBackground { scene, color } => {
            let index = project.scene_index(Some(&scene))?;
            validate_color(color)?;
            Change::Background(
                index,
                mem::replace(&mut project.scenes[index].background, color),
            )
        }
        EditCommand::SetSceneProjection { scene, projection } => {
            let index = project.scene_index(Some(&scene))?;
            let target = &mut project.scenes[index];
            ensure!(has_camera(target), "scene {scene:?} has no 3D camera");
            ensure!(
                projection == CameraProjection::Orthographic
                    || !target
                        .entities()
                        .is_some_and(crate::EntityScene::has_physics_2d),
                "Remove the 2D physics components before changing the scene projection"
            );
            Change::Projection(
                index,
                mem::replace(&mut target.projection, projection.into()),
            )
        }
        EditCommand::SetPhysicsHinges { scene, joints } => {
            let index = project.scene_index(Some(&scene))?;
            Change::PhysicsHinges(index, project.scenes[index].replace_physics_hinges(joints)?)
        }
        EditCommand::SetPhysicsConstraints { scene, constraints } => {
            let index = project.scene_index(Some(&scene))?;
            Change::PhysicsConstraints(
                index,
                project.scenes[index].replace_physics_constraints(constraints)?,
            )
        }
        EditCommand::SetPhysicsCollider {
            scene,
            body,
            collider,
        } => {
            let index = project.scene_index(Some(&scene))?;
            Change::PhysicsCollider(
                index,
                body,
                project.scenes[index].replace_physics_collider(body, collider)?,
            )
        }
        EditCommand::SetColliderFilter {
            scene,
            body,
            filter,
        } => {
            let index = project.scene_index(Some(&scene))?;
            filter.resolve(project.collision_layers())?;
            Change::ColliderFilter(
                index,
                body,
                project.scenes[index].swap_collider_filter(body, filter)?,
            )
        }
        EditCommand::SetSceneAlphaToCoverage { scene, enabled } => {
            let index = project.scene_index(Some(&scene))?;
            let target = &mut project.scenes[index];
            ensure!(
                target.supports_alpha_to_coverage(),
                "scene {scene:?} has no supported mesh mask pass"
            );
            Change::AlphaToCoverage(index, mem::replace(&mut target.alpha_to_coverage, enabled))
        }
        EditCommand::SetMaterialAnisotropy { scene, anisotropy } => {
            let index = project.scene_index(Some(&scene))?;
            let target = &mut project.scenes[index];
            target.validate_material_anisotropy(anisotropy)?;
            Change::MaterialAnisotropy(
                index,
                mem::replace(&mut target.material_anisotropy, anisotropy),
            )
        }
        EditCommand::SetVisibilityMaterials {
            scene,
            cooked_materials,
        } => return visibility::set_materials(project, &scene, cooked_materials),
        EditCommand::SetVisibilityTransparency {
            scene,
            transparency,
        } => {
            return visibility::set_transparency(project, &scene, transparency);
        }
        EditCommand::SetHybridSprite {
            scene,
            index,
            sprite,
        } => {
            let scene_index = project.scene_index(Some(&scene))?;
            let Geometry::Hybrid(hybrid) = &mut project.scenes[scene_index].geometry else {
                bail!("scene {scene:?} has no world sprites");
            };
            sprite.validate()?;
            hybrid
                .pick_texture
                .as_ref()
                .context("world sprite texture is not loaded")?
                .validate_mode(sprite.alpha_mode)?;
            let current = hybrid
                .sprites
                .get_mut(index)
                .context("world sprite index is out of range")?;
            Change::HybridSprite(scene_index, index, mem::replace(current, sprite))
        }
        command @ (EditCommand::SetEntityHdr { .. }
        | EditCommand::SetLocalLights { .. }
        | EditCommand::SetFog { .. }
        | EditCommand::SetHeightFog { .. }
        | EditCommand::SetShadowCascades { .. }
        | EditCommand::SetBloom { .. }
        | EditCommand::SetScreenEdges { .. }
        | EditCommand::SetGrade { .. }
        | EditCommand::SetAmbientOcclusion { .. }) => return lighting::apply(project, command),
        EditCommand::SetEntityTransform {
            scene,
            entity,
            transform,
        } => {
            return entities::set_transform(project, &scene, &entity, transform);
        }
        EditCommand::SetCharacter { scene, character } => {
            let (index, source) = prefabs::authored(project, &scene)?;
            if let Some(settings) = &character {
                settings.validate_collision_layers(project.collision_layers())?;
            }
            let root_motion_source = character
                .as_ref()
                .and_then(|character| character.root_motion.as_ref())
                .map(|settings| -> Result<_> {
                    let asset = project.validate_root_motion(settings)?;
                    Ok((settings.asset.clone(), asset, settings.avatar.is_some()))
                })
                .transpose()?;
            ensure!(
                character.is_some()
                    || entities::can_remove_character(&project.scenes[index], source),
                "remove the scene's runtime UI reference before removing its action input"
            );
            let mut draft = source.clone();
            draft.character = character.map(|value| *value);
            let avatar = root_motion_source
                .as_ref()
                .filter(|(_, _, avatar)| *avatar)
                .map(|(id, asset, _)| (id, asset.as_ref()));
            let change = entities::replace_with_avatar(project, index, draft, avatar)?;
            if let Some((id, asset, avatar)) = root_motion_source {
                if avatar {
                    project.register_embedded_textures(crate::skinned::skin_materials(&asset));
                }
                project.manifest_animation_ids.insert(id.clone());
                project.root_motion_sources.insert(id, asset);
            }
            return Ok(change);
        }
        EditCommand::SetNavigation { scene, navigation } => {
            let (index, source) = prefabs::authored(project, &scene)?;
            ensure!(
                navigation.is_none() || project.scenes[index].cameras.is_empty(),
                "Navigation Board uses its own camera. Use a separate scene for the board to keep this scene's cameras"
            );
            ensure!(
                navigation.is_some()
                    || source.character.is_some()
                    || source.duel.is_some()
                    || project.scenes[index].runtime_ui_id().is_none(),
                "remove the scene's runtime UI reference before removing its action input"
            );
            let mut draft = source.clone();
            draft.navigation = navigation;
            return entities::replace(project, index, draft);
        }
        EditCommand::BakeNavigation { scene } => {
            let (index, source) = prefabs::authored(project, &scene)?;
            let mut board = source
                .navigation
                .clone()
                .context("scene has no navigation board")?;
            board.bake_terrain(source)?;
            let mut draft = source.clone();
            draft.navigation = Some(board);
            return entities::replace(project, index, draft);
        }
        EditCommand::SetDuel { scene, duel } => {
            let (index, source) = prefabs::authored(project, &scene)?;
            ensure!(
                duel.is_some()
                    || source.character.is_some()
                    || source.navigation.is_some()
                    || project.scenes[index].runtime_ui_id().is_none(),
                "remove the scene's runtime UI reference before removing its action input"
            );
            let mut draft = source.clone();
            draft.duel = duel;
            return entities::replace(project, index, draft);
        }
        command @ (EditCommand::CreateEntity { .. }
        | EditCommand::PlaceMeshOnGround { .. }
        | EditCommand::DuplicateEntities { .. }
        | EditCommand::PasteEntities { .. }
        | EditCommand::DeleteEntity { .. }
        | EditCommand::RenameEntity { .. }
        | EditCommand::ReparentEntity { .. }
        | EditCommand::SetEntityEditorState { .. }
        | EditCommand::SetEntityVisual { .. }
        | EditCommand::SetParticleEmitter { .. }
        | EditCommand::SetSensorConnections2d { .. }
        | EditCommand::SetTerrain { .. }
        | EditCommand::SculptTerrain { .. }
        | EditCommand::SetEntityProperty { .. }) => return entities::apply(project, command),
        command @ (EditCommand::CapturePrefab { .. }
        | EditCommand::DefinePrefab { .. }
        | EditCommand::InstantiatePrefab { .. }
        | EditCommand::RevertPrefabOverrides { .. }
        | EditCommand::ApplyPrefabOverrides { .. }
        | EditCommand::DetachPrefab { .. }) => return prefabs::apply(project, command),
        EditCommand::DefineRecipe { recipe, definition } => {
            return recipes::define(project, recipe, definition);
        }
        EditCommand::InstallRecipePackage { package } => {
            return recipe_packages::install(project, std::slice::from_ref(package.as_ref()));
        }
        EditCommand::InstallRecipePackages { packages } => {
            return recipe_packages::install(project, &packages);
        }
        EditCommand::ApplyRecipe { request } => return recipes::apply(project, &request),
        EditCommand::RefreshRecipe { request } => return recipes::refresh(project, &request),
        EditCommand::Undo {} | EditCommand::Redo {} => {
            bail!("history commands cannot be previewed")
        }
    };
    Ok(inverse)
}

#[cfg(test)]
mod editor_state_tests;
#[cfg(test)]
mod lighting_tests;
#[cfg(test)]
mod linked_ui_tests;
#[cfg(test)]
mod prefab_tests;
#[cfg(test)]
mod property_tests;
#[cfg(test)]
mod recipe_tests;
#[cfg(test)]
mod reparent_tests;
#[cfg(test)]
mod runtime_ui_tests;
#[cfg(test)]
mod tests;
