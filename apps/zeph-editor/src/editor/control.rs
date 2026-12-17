use std::{
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use zeph_render::{
    RecipePackage, SceneRenderer,
    editing::{
        EditCommand, EditSession, PropertyPatch, PropertyTarget, RecipeRefreshRequest,
        RecipeRequest, property_schema,
    },
};

use super::{
    Document, Editor, EditorApp, PreviewRestart,
    assets::{BrowserKind, ImportRequest, MoveRequest},
    exporter::{LaunchRequest, Request as ExportRequest},
    input::InputPreset,
    layout::Panel,
    navigation::CameraCommand,
    packages::INSTALL_RECIPE_PACKAGES,
    scene_entities,
    viewport::{TransformOperation, TransformSettings},
    workspace::documents::Unsaved,
};
use crate::preview::{Preview, SIZE};

const VERSION: u32 = 1;
const MAX_LINE_BYTES: u64 = 512 * 1024;
const QUEUE_SIZE: usize = 32;
const REQUESTS_PER_FRAME: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    id: u64,
    command: Command,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AsciiSource {
    #[default]
    Color,
    Depth,
    Contour,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Inspect,
    Actions,
    Invoke {
        action: String,
        edit: Option<Box<EditCommand>>,
    },
    CopyEntities {
        scene: Option<String>,
        entities: Option<Vec<String>>,
    },
    CopyWidgetBranch {
        document: zeph_asset::AssetId,
        widget: zeph_ui::WidgetId,
    },
    SelectScene {
        scene: String,
    },
    PreviewDemoConversion {
        scene: String,
        tick: u32,
    },
    CancelDemoConversion,
    PreviewComponentMigration,
    CancelComponentMigration,
    WriteComponentMigration {
        revision: u64,
        preview: String,
        output: PathBuf,
    },
    CloseSceneTab {
        scene: String,
    },
    MoveSceneTab {
        scene: String,
        index: usize,
    },
    InspectPrefabs {
        prefab: Option<String>,
    },
    SelectPrefab {
        prefab: Option<String>,
    },
    InspectRecipes {
        recipe: Option<String>,
    },
    InspectMaterials,
    InspectComponents,
    InspectProperties {
        target: Option<PropertyTarget>,
    },
    SetProperties {
        patch: PropertyPatch,
    },
    InspectRecipePackages,
    PreviewRecipePackage {
        package: Box<RecipePackage>,
    },
    PreviewRecipePackageFile {
        path: PathBuf,
    },
    PreviewRecipePackages {
        packages: Vec<RecipePackage>,
    },
    PreviewRecipePackageFiles {
        paths: Vec<PathBuf>,
    },
    InstallRecipePackageFiles {
        paths: Vec<PathBuf>,
    },
    PreviewRecipe {
        request: RecipeRequest,
    },
    PreviewRecipeRefresh {
        request: RecipeRefreshRequest,
    },
    InspectRecipePreview,
    ApplyRecipePreview,
    CancelRecipePreview,
    SelectEntity {
        entity: Option<String>,
        #[serde(default)]
        additive: bool,
    },
    Pick {
        cursor: [f64; 2],
        #[serde(default)]
        additive: bool,
    },
    TerrainHeight {
        position: [f32; 2],
    },
    TerrainHit {
        cursor: [f64; 2],
    },
    SetTerrainBrush {
        enabled: bool,
        radius: Option<f32>,
        amount: Option<f32>,
    },
    BeginEdit,
    PreviewEdit {
        edits: Vec<EditCommand>,
    },
    CommitEdit,
    CancelEdit,
    SetSavePath {
        path: PathBuf,
    },
    SaveAs {
        path: PathBuf,
    },
    OpenDocument {
        path: PathBuf,
        #[serde(default)]
        unsaved: Unsaved,
    },
    InspectRecentProjects,
    OpenRecentProject {
        path: PathBuf,
        #[serde(default)]
        unsaved: Unsaved,
    },
    RemoveMissingRecentProjects,
    Navigate {
        command: CameraCommand,
    },
    Play {
        command: super::play::Command,
    },
    GameView {
        command: super::play::ViewCommand,
    },
    InspectPlayFrame {
        skin_pose_for: Option<String>,
    },
    InspectPlayComponents {
        entity: String,
    },
    SavePlayRecording {
        path: PathBuf,
    },
    InspectPlayAudio,
    SetPlayAudioMuted {
        muted: bool,
    },
    InspectPlayPositions,
    ApplyPlayPositions {
        sample: String,
        entities: Vec<String>,
    },
    InspectNavigationBake,
    RestoreDuel {
        snapshot: Box<zeph_render::DuelSnapshot>,
    },
    NavigationOrder {
        command: zeph_render::NavigationCommand,
    },
    NavigationPointer {
        position: [f64; 2],
        intent: zeph_render::NavigationPointer,
    },
    InspectGameInput,
    ApplyInputPreset {
        preset: InputPreset,
    },
    InspectRuntimeUi,
    InspectUiAuthoring,
    SelectUiWidget {
        selection: Option<super::ui_authoring::WidgetSelection>,
    },
    PickUiWidget {
        position: [f32; 2],
    },
    SetUiPreview {
        settings: Option<super::ui_authoring::PreviewSettings>,
    },
    ScrollUiPreview {
        position: [f32; 2],
        rows: f32,
    },
    SetUiPreviewSectionDefaults {
        authored: bool,
    },
    SetUiFocusGuides {
        visible: bool,
    },
    RuntimeUi {
        command: zeph_ui::menu::Command,
    },
    GameInput {
        event: zeph_input::Event,
    },
    InspectExport,
    StartExport {
        request: ExportRequest,
    },
    CancelExport,
    LaunchExport {
        #[serde(default)]
        request: LaunchRequest,
    },
    StopExportPlayer,
    InspectProfiler {
        limit: Option<usize>,
    },
    InspectRenderGraph {
        sample: Option<u64>,
    },
    InspectGpuMemory,
    SetProfilerCapture {
        enabled: bool,
    },
    ClearProfilerSamples,
    SetColliderView {
        enabled: bool,
    },
    InspectAssets {
        #[serde(default)]
        offset: usize,
        limit: Option<usize>,
    },
    FilterAssets {
        #[serde(default)]
        query: String,
        asset_kind: Option<BrowserKind>,
    },
    SelectAsset {
        path: Option<PathBuf>,
    },
    RefreshAssets,
    CancelAssetJob,
    ImportAsset {
        request: ImportRequest,
    },
    InspectAssetReimport {
        source: PathBuf,
    },
    ReimportAsset {
        request: super::assets::ReimportRequest,
    },
    MoveAsset {
        request: MoveRequest,
    },
    SetAntiAliasing {
        mode: String,
    },
    SetViewportResolution {
        mode: String,
    },
    SetConstructionGrid {
        enabled: bool,
    },
    SetEditorAppearance {
        appearance: super::appearance::Settings,
    },
    SetLocalLightingPreview {
        enabled: bool,
    },
    SetFogPreview {
        enabled: bool,
    },
    SetBloomPreview {
        enabled: bool,
    },
    SetUngradedPreview {
        enabled: bool,
    },
    SetLightingPreview {
        view: zeph_render::LightingView,
        enabled: bool,
    },
    InspectPreferences,
    ResetPreferences,
    InspectExtensions,
    InstallExtensionPackage {
        path: PathBuf,
    },
    SetExtensionEnabled {
        owner: String,
        enabled: bool,
    },
    SetExtensionProperty {
        contribution: String,
        value: f32,
    },
    ImportExtensionAsset {
        contribution: String,
        request: ImportRequest,
    },
    SetPanel {
        panel: Panel,
        visible: bool,
    },
    ActivatePanel {
        panel: Panel,
    },
    ToolWindow {
        panel: Panel,
        operation: super::workspace::tool_windows::Operation,
    },
    FocusViewport {
        focused: bool,
    },
    ResetLayout,
    SaveLayout,
    InspectLayout,
    SetLayout {
        layout: Value,
    },
    SetShortcut {
        action: String,
        chord: String,
    },
    SetMoveTool {
        enabled: bool,
        local: bool,
    },
    SetTransformSettings {
        settings: TransformSettings,
    },
    SetMotionVectors {
        enabled: bool,
    },
    SetAsciiView {
        enabled: bool,
        #[serde(default)]
        source: AsciiSource,
    },
    TransformSelection {
        operation: TransformOperation,
    },
    StepPreview,
    ResetPreview,
    SetHierarchyFilter {
        filter: String,
    },
    SetExpanded {
        entity: String,
        expanded: bool,
    },
    RevealSelection,
}

struct Controller {
    live: bool,
}

impl Controller {
    fn respond(&self, app: &mut EditorApp, line: &[u8]) -> Value {
        if !self.live {
            app.exporter.poll();
        }
        let request = match serde_json::from_slice::<Request>(line) {
            Ok(request) => request,
            Err(error) => {
                let message = error.to_string();
                app.editor
                    .profiler
                    .note_command_error(&message, Some(&app.editor.selected));
                return json!({"version": VERSION, "id": null, "error": message});
            }
        };
        let result = if request.version == VERSION {
            self.execute(app, request.command)
        } else {
            Err(anyhow::anyhow!(
                "Unsupported editor control version {}",
                request.version
            ))
        };
        app.editor.note_console_status();
        match result {
            Ok(value) => json!({"version": VERSION, "id": request.id, "result": value}),
            Err(error) => {
                let message = format!("{error:#}");
                app.editor
                    .profiler
                    .note_command_error(&message, Some(&app.editor.selected));
                json!({"version": VERSION, "id": request.id, "error": message})
            }
        }
    }

    fn execute(&self, app: &mut EditorApp, command: Command) -> Result<Value> {
        let editor = &mut app.editor;
        match command {
            Command::Inspect => {
                let extent = editor.preview_extent();
                let render_extent = editor
                    .preview
                    .as_ref()
                    .map_or_else(|| editor.preview_render_extent(extent), Preview::extent);
                let lighting_preview = editor.local_lights().and(editor.lighting_preview);
                let viewport = json!({
                    "width": extent.width,
                    "height": extent.height,
                    "render_width": render_extent.width,
                    "render_height": render_extent.height,
                    "resolution_mode": editor.extensions.current().viewport_resolution,
                    "construction_grid": editor.extensions.current().construction_grid,
                    "grid_plane": editor.construction_grid_plane(),
                    "preview_tick": editor.preview.as_ref().map(Preview::tick),
                    "particle_preview": editor.particle_preview.as_ref().map(|preview| preview.inspect()),
                    "focused": app.viewport_focused,
                    "ready": self.live && editor.preview_ready && !editor.preview_pending,
                    "camera": editor.camera_state(),
                    "transform": editor.transform_settings(),
                    "terrain_brush": editor.terrain_tools.snapshot(),
                    "anti_aliasing": if editor.temporal_aa { "taa" } else { editor.anti_aliasing.as_str() },
                    "temporal_aa_samples": editor.preview.as_ref().and_then(Preview::temporal_samples),
                    "temporal_refinement_remaining": editor.temporal_refinement,
                    "motion_vectors_requested": editor.motion_vectors,
                    "ascii_view": editor.viewport_ascii_source().is_some(),
                    "ascii_source": editor.viewport_ascii_source().map(|source| match source {
                        zeph_rhi::ascii::Source::Color => "color",
                        zeph_rhi::ascii::Source::Depth => "depth",
                        zeph_rhi::ascii::Source::Contour => "contour",
                    }),
                    "motion_vectors": editor.preview.as_ref().and_then(Preview::motion_report),
                    "mesh_lods": editor.mesh_lod_reports().collect::<Vec<_>>(),
                    "indexed_lods": editor.active_scene_renderer().and_then(zeph_render::SceneRenderer::indexed_lod_report),
                    "projected_decals": editor.active_scene_renderer().and_then(zeph_render::SceneRenderer::decal_report),
                    "max_sampler_anisotropy": editor.max_sampler_anisotropy(),
                    "local_lighting_preview": lighting_preview == Some(zeph_render::LightingView::LocalLights),
                    "fog_preview": lighting_preview == Some(zeph_render::LightingView::Fog),
                    "bloom_preview": lighting_preview == Some(zeph_render::LightingView::Bloom),
                    "ungraded_preview": lighting_preview == Some(zeph_render::LightingView::Ungraded),
                    "lighting_preview": lighting_preview,
                    "recipe_preview": editor.showing_recipe_preview(),
                });
                #[cfg(feature = "wasm")]
                let rust_build = editor.project_rust.inspect();
                #[cfg(not(feature = "wasm"))]
                let rust_build = serde_json::Value::Null;
                return Ok(json!({
                    "project": editor.session.inspect(),
                    "rust_build": rust_build,
                    "scene": editor.session.inspect_scene(&editor.selected)?,
                    "demo_conversion": editor.demo_conversion_preview(),
                    "animation": editor.inspect_animation(),
                    "particle_emitter": editor.selected_particle_emitter(),
                    "terrain": editor.terrain(),
                    "hdr": editor.hdr(),
                    "indexed_transparency": editor.visibility_transparency(),
                    "alpha_to_coverage": editor.alpha_to_coverage(),
                    "material_anisotropy": editor.material_anisotropy(),
                    "supports_entity_hdr": editor.supports_entity_hdr(),
                    "supports_scene_hdr": editor.supports_scene_hdr(),
                    "scene_tabs": editor.open_scene_tabs(),
                    "manifest": editor.document.as_ref().map(Document::path),
                    "active_entity": editor.authored_hierarchy().selected(),
                    "play_selection": editor.play.session.as_ref().map(|play| json!({
                        "scene": editor.session.project().scenes[play.scene].id,
                        "entity": editor.inspected_hierarchy().selected(),
                    })),
                    "active_ui_widget": editor.selected_ui_widget(),
                    "selected_entities": editor.authored_hierarchy().selected_ids().collect::<Vec<_>>(),
                    "selection_count": editor.authored_hierarchy().selection_count(),
                    "revision": editor.session.revision(),
                    "saved_revision": editor.session.saved_revision(),
                    "dirty": editor.session.is_dirty(),
                    "editing": editor.session.has_active_transaction(),
                    "play": editor.play.state(),
                    "viewport": viewport,
                    "editor_appearance": editor.extensions.current().appearance,
                    "panels": Panel::ALL.into_iter()
                        .chain(editor.extensions.dock_panels().map(|(id, _)| Panel::Plugin(id)))
                        .map(|panel| {
                            let window = app.tool_windows.contains(panel);
                            json!({
                                "panel": panel,
                                "visible": window || app.layout.panel_visible(panel),
                                "window": window,
                                "active": window || if app.viewport_focused { panel == Panel::Viewport }
                                    else { app.layout.panel_active(panel) },
                            })
                        })
                        .collect::<Vec<_>>(),
                }));
            }
            Command::PreviewDemoConversion { scene, tick } => {
                return Ok(json!(editor.session.preview_demo_conversion(&scene, tick)?));
            }
            Command::CancelDemoConversion => editor.demo_conversion = None,
            Command::PreviewComponentMigration => {
                let migration = editor.session.preview_component_migration()?;
                let preview = editor.component_migration_token(&migration)?;
                return Ok(
                    json!({"revision": editor.session.revision(), "preview": preview, "steps": migration.steps()}),
                );
            }
            Command::CancelComponentMigration => editor.component_migration = None,
            Command::WriteComponentMigration {
                revision,
                preview,
                output,
            } => {
                let migration = editor.session.preview_component_migration()?;
                ensure!(
                    preview == editor.component_migration_token(&migration)?,
                    "the project changed; preview the migration again"
                );
                let output = editor.publish_component_migration(&migration, revision, &output)?;
                return Ok(
                    json!({"output": output, "revision": revision, "steps": migration.steps()}),
                );
            }
            Command::Actions => return Ok(json!(editor.action_catalog())),
            Command::Invoke { action, edit } => {
                ensure!(
                    self.live || action != super::actions::FIND,
                    "Find Action requires a window"
                );
                ensure!(
                    self.live
                        || !matches!(
                            action.as_str(),
                            super::actions::RUN_CURRENT_SCENE | super::actions::RUN_SPECIFIC_SCENE
                        ),
                    "Running a standalone scene requires an editor window"
                );
                editor.invoke_action(&action, edit.map(|edit| *edit))?;
            }
            Command::CopyEntities { scene, entities } => {
                return Ok(serde_json::to_value(
                    editor.copy_entities(scene.as_deref(), entities.as_deref())?,
                )?);
            }
            Command::CopyWidgetBranch { document, widget } => {
                return Ok(serde_json::to_value(
                    editor.copy_widget_branch(&document, widget)?,
                )?);
            }
            Command::SelectScene { scene } => editor.activate_scene_tab(scene)?,
            Command::CloseSceneTab { scene } => editor.close_scene_tab(&scene)?,
            Command::MoveSceneTab { scene, index } => editor.move_scene_tab(&scene, index)?,
            Command::InspectPrefabs { prefab } => return editor.inspect_prefabs(prefab.as_deref()),
            Command::SelectPrefab { prefab } => editor.select_prefab(prefab)?,
            Command::InspectRecipes { recipe } => return editor.inspect_recipes(recipe.as_deref()),
            Command::InspectComponents => {
                return Ok(json!({ "types": zeph_render::components::descriptors() }));
            }
            Command::InspectProperties { target } => {
                return match target {
                    Some(target) => editor
                        .session
                        .inspect_entity_properties(&target.scene, &target.entity),
                    None => Ok(property_schema()),
                };
            }
            Command::SetProperties { patch } => {
                editor.ensure_editing()?;
                let result = editor.session.apply_property_patch(patch)?;
                if result.changed {
                    editor.clear_recipe_preview();
                    refresh_document(editor);
                }
                return Ok(json!(result));
            }
            Command::InspectMaterials => {
                return Ok(json!({"materials": editor.session.project().materials()}));
            }
            Command::SetLocalLightingPreview { enabled } => {
                editor.set_lighting_preview(zeph_render::LightingView::LocalLights, enabled)?;
            }
            Command::SetFogPreview { enabled } => {
                editor.set_lighting_preview(zeph_render::LightingView::Fog, enabled)?;
            }
            Command::SetBloomPreview { enabled } => {
                editor.set_lighting_preview(zeph_render::LightingView::Bloom, enabled)?;
            }
            Command::SetUngradedPreview { enabled } => {
                editor.set_lighting_preview(zeph_render::LightingView::Ungraded, enabled)?;
            }
            Command::SetLightingPreview { view, enabled } => {
                editor.set_lighting_preview(view, enabled)?;
            }
            Command::InspectRecipePackages => {
                return Ok(json!({"installed": editor.session.project().recipe_packages()}));
            }
            Command::PreviewRecipePackage { package } => {
                return Ok(serde_json::to_value(
                    editor.preview_recipe_package(&package)?,
                )?);
            }
            Command::PreviewRecipePackageFile { path } => {
                let (_, plan) = editor.load_recipe_package_preview(&path)?;
                return Ok(serde_json::to_value(plan)?);
            }
            Command::PreviewRecipePackages { packages } => {
                return Ok(serde_json::to_value(
                    editor.preview_recipe_packages(&packages)?,
                )?);
            }
            Command::PreviewRecipePackageFiles { paths } => {
                let packages = editor.load_recipe_packages(&paths)?;
                return Ok(serde_json::to_value(
                    editor.preview_recipe_packages(&packages)?,
                )?);
            }
            Command::InstallRecipePackageFiles { paths } => {
                let packages = editor.load_recipe_packages(&paths)?;
                editor.invoke_action(
                    INSTALL_RECIPE_PACKAGES,
                    Some(EditCommand::InstallRecipePackages { packages }),
                )?;
            }
            Command::PreviewRecipe { request } => return editor.preview_recipe(request),
            Command::PreviewRecipeRefresh { request } => {
                return editor.preview_recipe_refresh(request);
            }
            Command::InspectRecipePreview => return Ok(editor.inspect_recipe_preview()),
            Command::ApplyRecipePreview => editor.apply_recipe_preview()?,
            Command::CancelRecipePreview => {
                return Ok(json!({"cleared": editor.clear_recipe_preview()}));
            }
            Command::SelectEntity { entity, additive } => {
                if editor.play.active() {
                    editor.select_play_entity(entity.as_deref(), additive)?;
                } else {
                    select_authored_entity(editor, entity.as_deref(), additive)?;
                }
            }
            Command::Pick { cursor, additive } => {
                editor.ensure_editing()?;
                ensure!(
                    !editor.showing_recipe_preview(),
                    "Apply or cancel the recipe preview before picking an entity"
                );
                ensure!(
                    cursor[0].is_finite()
                        && cursor[1].is_finite()
                        && cursor[0] >= 0.0
                        && cursor[0] < f64::from(SIZE.width)
                        && cursor[1] >= 0.0
                        && cursor[1] < f64::from(SIZE.height),
                    "Pick coordinates are outside the render extent"
                );
                let hit = self.pick(editor, cursor)?;
                if hit.is_some() || !additive {
                    select_authored_entity(editor, hit.as_deref(), additive)?;
                }
                return Ok(json!({"hit": hit, "active_entity": editor.entities.selected()}));
            }
            Command::TerrainHeight { position } => {
                let height = editor
                    .terrain()
                    .and_then(|terrain| terrain.surface_height(position));
                return Ok(json!({"height": height}));
            }
            Command::TerrainHit { cursor } => {
                editor.ensure_editing()?;
                let hit = if self.live {
                    ensure!(
                        !editor.preview_pending && editor.preview_ready,
                        "No current viewport frame"
                    );
                    editor
                        .preview
                        .as_ref()
                        .and_then(|preview| preview.terrain_hit(cursor))
                } else {
                    authored_renderer(editor)?.terrain_hit(SIZE, cursor)
                };
                return Ok(json!({"hit": hit}));
            }
            Command::SetTerrainBrush {
                enabled,
                radius,
                amount,
            } => {
                editor.set_terrain_brush(enabled, radius, amount)?;
                return Ok(editor.terrain_tools.snapshot());
            }
            Command::BeginEdit => {
                editor.ensure_editing()?;
                editor.session.begin_transaction()?;
                editor.clear_recipe_preview();
            }
            Command::PreviewEdit { edits } => {
                ensure!(
                    !editor.has_gesture(),
                    "A pointer gesture owns the active transaction"
                );
                let includes_metadata = edits.iter().any(|edit| {
                    matches!(
                        edit,
                        EditCommand::SetSceneTitle { .. } | EditCommand::SetSceneFolder { .. }
                    )
                });
                editor.session.preview_transaction(edits)?;
                editor
                    .scene_browser
                    .replace_metadata_preview(includes_metadata);
                refresh_preview(editor);
            }
            Command::CommitEdit => {
                ensure!(
                    !editor.has_gesture(),
                    "A pointer gesture owns the active transaction"
                );
                let changed = editor.session.commit_transaction()?;
                refresh_document(editor);
                return Ok(json!({"changed": changed, "revision": editor.session.revision()}));
            }
            Command::CancelEdit => {
                if editor.has_gesture() {
                    editor.cancel_gesture();
                } else {
                    editor.session.cancel_transaction()?;
                    refresh_document(editor);
                }
            }
            Command::SetSavePath { path } => {
                editor.save_path = path
                    .into_os_string()
                    .into_string()
                    .ok()
                    .context("Save path must be UTF-8")?;
            }
            Command::SaveAs { path } => app.save_document_as(&path)?,
            Command::OpenDocument { path, unsaved } => app.open_document(&path, unsaved)?,
            Command::InspectRecentProjects => return Ok(app.inspect_recent_projects()),
            Command::OpenRecentProject { path, unsaved } => {
                app.open_recent_project(&path, unsaved)?
            }
            Command::RemoveMissingRecentProjects => {
                app.remove_missing_recent_projects();
                return Ok(app.inspect_recent_projects());
            }
            Command::Navigate { command } => editor.navigate(command)?,
            Command::Play { command } => {
                editor.change_play(command)?;
                return Ok(json!(editor.play.state()));
            }
            Command::GameView { command } => editor.change_game_view(command)?,
            Command::InspectPlayFrame { skin_pose_for } => {
                return editor.inspect_play_frame(skin_pose_for.as_deref());
            }
            Command::InspectPlayComponents { entity } => {
                return editor.inspect_play_components(&entity);
            }
            Command::SavePlayRecording { path } => return editor.save_play_recording(&path),
            Command::InspectPlayAudio => return Ok(editor.inspect_play_audio()),
            Command::SetPlayAudioMuted { muted } => {
                editor.set_play_audio_muted(muted);
                return Ok(editor.inspect_play_audio());
            }
            Command::InspectPlayPositions => return Ok(json!(editor.inspect_play_positions()?)),
            Command::ApplyPlayPositions { sample, entities } => {
                let applied = editor.apply_play_positions(&sample, &entities)?;
                return Ok(json!({"applied": applied, "revision": editor.session.revision()}));
            }
            Command::InspectNavigationBake => return Ok(editor.inspect_navigation_bake()),
            Command::RestoreDuel { snapshot } => editor.restore_duel(*snapshot)?,
            Command::NavigationOrder { command } => editor.navigation_order(command)?,
            Command::NavigationPointer { position, intent } => {
                editor.navigation_pointer(position, intent)?
            }
            Command::InspectGameInput => return Ok(editor.inspect_game_input()),
            Command::ApplyInputPreset { preset } => editor.apply_input_preset(preset)?,
            Command::InspectRuntimeUi => return editor.inspect_runtime_ui(),
            Command::InspectUiAuthoring => return editor.inspect_ui_authoring(),
            Command::SelectUiWidget { selection } => editor.select_ui_widget(selection)?,
            Command::PickUiWidget { position } => return editor.pick_ui_widget(position),
            Command::SetUiPreview { settings } => editor.set_ui_preview(settings)?,
            Command::ScrollUiPreview { position, rows } => {
                return Ok(json!({"consumed": editor.scroll_ui_preview(position, rows)?}));
            }
            Command::SetUiPreviewSectionDefaults { authored } => {
                editor.set_ui_preview_section_defaults(authored)?
            }
            Command::SetUiFocusGuides { visible } => editor.set_ui_focus_guides(visible),
            Command::RuntimeUi { command } => return editor.runtime_ui_command(command),
            Command::GameInput { event } => editor.game_input_event(event)?,
            Command::InspectExport => return Ok(serde_json::to_value(app.exporter.inspect())?),
            Command::StartExport { request } => app.start_export(request)?,
            Command::CancelExport => return Ok(json!({"cancelled": app.exporter.cancel()})),
            Command::LaunchExport { request } => app.exporter.launch(request)?,
            Command::StopExportPlayer => {
                return Ok(json!({"stopping": app.exporter.stop_player()}));
            }
            Command::InspectProfiler { limit } => {
                return editor.inspect_profiler(limit.unwrap_or(60));
            }
            Command::InspectRenderGraph { sample } => {
                return editor.profiler.inspect_render_graph(sample);
            }
            Command::InspectGpuMemory => return editor.inspect_gpu_memory(),
            Command::SetProfilerCapture { enabled } => editor.profiler.set_enabled(enabled),
            Command::ClearProfilerSamples => editor.profiler.clear_samples(),
            Command::SetColliderView { enabled } => editor.set_collider_view(enabled)?,
            Command::InspectAssets { offset, limit } => {
                editor.poll_assets();
                return Ok(serde_json::to_value(
                    editor.assets.inspect(offset, limit.unwrap_or(50)),
                )?);
            }
            Command::FilterAssets { query, asset_kind } => {
                editor.assets.set_filter(query, asset_kind)?
            }
            Command::SelectAsset { path } => editor.assets.select(path)?,
            Command::RefreshAssets => editor.assets.refresh()?,
            Command::CancelAssetJob => return Ok(json!({"cancelled": editor.assets.cancel()})),
            Command::ImportAsset { request } => editor.assets.start_import(request)?,
            Command::InspectAssetReimport { source } => {
                return Ok(serde_json::to_value(
                    editor.assets.inspect_reimport(&source)?,
                )?);
            }
            Command::ReimportAsset { request } => editor.assets.start_reimport(request)?,
            Command::MoveAsset { request } => editor.assets.start_move(request)?,
            Command::SetAntiAliasing { mode } => {
                if mode == "taa" {
                    ensure!(
                        !editor.has_gesture(),
                        "Finish or cancel the pointer gesture first"
                    );
                    editor.set_temporal_aa(true);
                } else {
                    let mode = mode
                        .parse()
                        .map_err(|error: &'static str| anyhow::anyhow!(error))?;
                    editor.set_workspace_aa(mode)?;
                    editor.set_temporal_aa(false);
                }
            }
            Command::SetViewportResolution { mode } => {
                editor
                    .set_workspace_viewport_resolution(mode.parse().map_err(anyhow::Error::msg)?)?;
            }
            Command::SetConstructionGrid { enabled } => {
                editor.set_workspace_construction_grid(enabled)?;
            }
            Command::SetEditorAppearance { appearance } => {
                editor.set_editor_appearance(appearance)?;
            }
            Command::InspectPreferences => return Ok(json!(editor.extensions.current())),
            Command::ResetPreferences => {
                editor.reset_workspace_preferences()?;
                app.sync_extension_panels();
            }
            Command::InspectExtensions => return Ok(editor.extensions.inspect()),
            Command::InstallExtensionPackage { path } => {
                editor.install_extension_package(&path)?;
                app.sync_extension_panels();
            }
            Command::SetExtensionEnabled { owner, enabled } => {
                editor.set_extension_enabled(&owner, enabled)?;
                app.sync_extension_panels();
            }
            Command::SetExtensionProperty {
                contribution,
                value,
            } => editor.set_extension_property(&contribution, value)?,
            Command::ImportExtensionAsset {
                contribution,
                request,
            } => editor.import_extension_asset(&contribution, request)?,
            Command::SetPanel { panel, visible } => {
                app.set_panel_visible(panel, visible)?;
            }
            Command::ActivatePanel { panel } => {
                app.activate_panel(panel)?;
            }
            Command::ToolWindow { panel, operation } => {
                ensure!(self.live, "Separate tool windows require a running editor");
                app.tool_window(panel, operation)?;
            }
            Command::FocusViewport { focused } => app.viewport_focused = focused,
            Command::ResetLayout => {
                app.close_tool_windows();
                app.layout.reset();
                app.viewport_focused = false;
            }
            Command::SaveLayout => return Ok(json!({"changed": app.layout.save_if_changed()?})),
            Command::InspectLayout => return app.layout.snapshot(),
            Command::SetLayout { layout } => {
                app.layout.apply_snapshot(layout)?;
                app.viewport_focused = false;
                editor.sync_profiler_visibility(false);
                app.close_tool_windows();
                app.sync_extension_panels();
            }
            Command::SetShortcut { action, chord } => editor.keymap.set_binding(action, chord)?,
            Command::SetMoveTool { enabled, local } => editor.set_move_tool(enabled, local)?,
            Command::SetTransformSettings { settings } => {
                editor.set_transform_settings(settings)?
            }
            Command::SetMotionVectors { enabled } => editor.set_motion_vectors(enabled),
            Command::SetAsciiView { enabled, source } => {
                let source = match source {
                    AsciiSource::Color => zeph_rhi::ascii::Source::Color,
                    AsciiSource::Depth => zeph_rhi::ascii::Source::Depth,
                    AsciiSource::Contour => zeph_rhi::ascii::Source::Contour,
                };
                editor.set_ascii_source(enabled.then_some(source))?;
            }
            Command::TransformSelection { operation } => {
                let changed = editor.apply_selection_transform(operation)?;
                return Ok(json!({"changed": changed, "revision": editor.session.revision()}));
            }
            Command::StepPreview => editor.step_preview()?,
            Command::ResetPreview => editor.reset_preview()?,
            Command::SetHierarchyFilter { filter } => editor.entities.set_filter(filter),
            Command::SetExpanded { entity, expanded } => ensure!(
                editor.entities.set_expanded(&entity, expanded),
                "The hierarchy has no branch {entity:?}"
            ),
            Command::RevealSelection => editor.entities.reveal_selected(),
        }
        Ok(Value::Null)
    }

    fn pick(&self, editor: &Editor, cursor: [f64; 2]) -> Result<Option<String>> {
        let scene = scene_entities(&editor.session, &editor.selected)
            .context("The active scene has no authored picking frame")?;
        if self.live {
            ensure!(
                !editor.preview_pending && editor.preview_ready,
                "No current viewport frame"
            );
            let frame = editor
                .preview
                .as_ref()
                .and_then(crate::preview::Preview::authored_pick_frame)
                .context("The active viewport has no authored picking frame")?;
            return Ok(
                super::viewport::pick_authored_entity(&frame, scene, cursor).map(str::to_owned)
            );
        }
        let renderer = authored_renderer(editor)?;
        let frame = renderer
            .authored_pick_frame(SIZE)
            .context("The active scene has no authored picking frame")?;
        Ok(super::viewport::pick_authored_entity(&frame, scene, cursor).map(str::to_owned))
    }
}

fn authored_renderer(editor: &Editor) -> Result<SceneRenderer> {
    let project = editor.session.project();
    let index = project.scene_index(Some(&editor.selected))?;
    let mut renderer = SceneRenderer::authored(project, index)?;
    if let Some(camera) = editor.navigation.camera(&editor.selected) {
        renderer.frame_at_current_pose_with_camera(project, SIZE, Duration::ZERO, &camera)?;
    } else {
        renderer.frame_at_current_pose(project, SIZE, Duration::ZERO)?;
    }
    Ok(renderer)
}

pub(super) fn select_authored_entity(
    editor: &mut Editor,
    entity: Option<&str>,
    additive: bool,
) -> Result<()> {
    editor.ensure_editing()?;
    ensure!(
        !editor.session.has_active_transaction(),
        "Finish or cancel the current edit first"
    );
    let scene = scene_entities(&editor.session, &editor.selected)
        .context("This scene has no authored entities")?;
    ensure!(
        entity.is_none_or(|id| !scene.editor_state(id).locked),
        "Selection is locked for this entity"
    );
    ensure!(
        editor
            .entities
            .select_entity(&editor.selected, scene, entity, additive),
        "Entity is unavailable in the active scene"
    );
    editor.reconcile_particle_preview();
    editor.status =
        entity.map_or_else(|| "Selection cleared".into(), |id| format!("Selected {id}"));
    Ok(())
}

fn refresh_preview(editor: &mut Editor) {
    editor.invalidate_ui_authoring();
    editor.restart_preview = Some(PreviewRestart::PreserveTick);
    editor.preview_pending = true;
}

fn refresh_document(editor: &mut Editor) {
    editor.hdr_draft = super::lighting::Draft::default();
    if editor.local_lights().is_none() {
        editor.lighting_preview = None;
    }
    editor.terrain_tools.reset_draft();
    if editor.terrain().is_none() {
        editor.terrain_tools.enabled = false;
    }
    editor.reload_inspector();
    editor.refresh_entities(None);
    refresh_preview(editor);
}

fn read_request(input: &mut impl BufRead, line: &mut Vec<u8>) -> Result<bool> {
    line.clear();
    let size = input.take(MAX_LINE_BYTES + 1).read_until(b'\n', line)?;
    ensure!(
        size as u64 <= MAX_LINE_BYTES,
        "Editor control request is too large"
    );
    Ok(size != 0)
}

fn write_response(output: &mut impl Write, response: &Value) -> Result<()> {
    serde_json::to_writer(&mut *output, response)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

pub(crate) fn run_control(
    document: Document,
    session: EditSession,
    root: &Path,
    state_directory: Option<PathBuf>,
) -> Result<()> {
    let mut editor = Editor::open_session(session, root, None, None);
    editor.document = Some(document);
    let mut app = EditorApp::from_editor(editor, root, state_directory);
    let controller = Controller { live: false };
    let (mut input, mut output) = (io::stdin().lock(), io::stdout().lock());
    let mut line = Vec::new();
    while read_request(&mut input, &mut line)? {
        app.editor.poll_assets();
        write_response(&mut output, &controller.respond(&mut app, &line))?;
    }
    Ok(())
}

pub(super) struct LiveControl {
    input: Receiver<Vec<u8>>,
    output: SyncSender<Value>,
}

impl LiveControl {
    pub fn start(ctx: egui::Context) -> Self {
        let (send_request, input) = mpsc::sync_channel(QUEUE_SIZE);
        let (output, receive_response) = mpsc::sync_channel(QUEUE_SIZE);
        let (slot_complete, available) = mpsc::sync_channel(QUEUE_SIZE);
        for _ in 0..QUEUE_SIZE {
            slot_complete.try_send(()).expect("initial response slot");
        }
        std::thread::spawn(move || {
            let mut reader = io::stdin().lock();
            let mut line = Vec::new();
            while available.recv().is_ok() {
                match read_request(&mut reader, &mut line) {
                    Ok(true) => {
                        if send_request.send(std::mem::take(&mut line)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                    Ok(false) => break,
                    Err(error) => {
                        eprintln!("zeph-editor control: {error:#}");
                        break;
                    }
                }
            }
            ctx.request_repaint();
        });
        std::thread::spawn(move || {
            let mut writer = io::stdout().lock();
            while let Ok(response) = receive_response.recv() {
                if let Err(error) = write_response(&mut writer, &response) {
                    eprintln!("zeph-editor control: {error:#}");
                    break;
                }
                let _ = slot_complete.try_send(());
            }
        });
        Self { input, output }
    }

    pub fn poll(&mut self, app: &mut EditorApp, ctx: &egui::Context) -> bool {
        let controller = Controller { live: true };
        for _ in 0..REQUESTS_PER_FRAME {
            let line = match self.input.try_recv() {
                Ok(line) => line,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            };
            if self
                .output
                .try_send(controller.respond(app, &line))
                .is_err()
            {
                app.editor.error = Some("Editor control output stopped accepting responses".into());
                return false;
            }
        }
        ctx.request_repaint();
        true
    }
}
