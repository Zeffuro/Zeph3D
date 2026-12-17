use std::{collections::HashSet, path::Path};

use anyhow::{Context, Result};
use eframe::egui::{self, RichText};
use eframe::egui_wgpu;
use zeph_render::editing::{CameraProjection, EditCommand, EditSession};
use zeph_render::{
    AmbientOcclusionSettings, AnimationMarker, AnimationPlayback, BloomSettings, EntityScene,
    FogSettings, GradeSettings, HeightFogSettings, LightingView, LocalLight, PhysicsConstraint,
    PhysicsHinge, ShadowCascadeSettings,
};
use zeph_rhi::{AntiAliasing, TEMPORAL_SAMPLES};

use crate::preview::{CameraMonitor, MotionMode, Preview};

mod actions;
mod animation;
mod appearance;
mod asset_refresh;
mod assets;
mod board;
mod character;
mod clipboard;
mod color;
mod component_migration;
mod control;
mod demo_conversion;
mod dock_drag;
mod document;
mod duel;
mod entities;
mod exporter;
mod extensions;
mod gameplay_fields;
mod goal;
mod input;
mod inspector_session;
mod keymap;
mod layout;
mod lighting;
mod material_sampling;
mod navigation;
mod packages;
mod particles;
mod physics_colliders;
mod physics_constraints;
mod physics_hinges;
#[cfg(test)]
mod physics_preview_tests;
mod play;
mod prefabs;
mod preferences;
#[cfg(test)]
mod preview_history_tests;
mod profiler;
#[cfg(feature = "wasm")]
mod project_rust;
mod project_settings;
mod project_shader;
mod recipes;
mod recovery;
#[cfg(test)]
mod scale;
mod scene_browser;
mod scene_cameras;
mod scene_settings;
mod scene_tabs;
mod scene_view;
mod script_authoring;
mod script_editor;
mod script_properties_ui;
mod sprites;
mod telemetry;
mod terrain;
mod theme;
mod ui_authoring;
mod viewport;
mod workbench_inspector;
mod workspace;

pub(crate) use control::run_control;
pub(crate) use document::Document;
use entities::{EntityEditor, HierarchyAction, HierarchyOptions, PresetAvailability};
pub(crate) use workspace::{EditorApp, LaunchApp, default_state_directory};

pub(super) struct Editor {
    session: EditSession,
    selected: String,
    entities: EntityEditor,
    title: String,
    background: [f32; 3],
    save_path: String,
    save_copy_dialog: Option<workspace::documents::SaveCopyDialog>,
    status: String,
    error: Option<String>,
    render_state: Option<egui_wgpu::RenderState>,
    preview: Option<Preview>,
    preview_ready: bool,
    preview_pending: bool,
    anti_aliasing: AntiAliasing,
    motion_vectors: bool,
    ascii_source: Option<zeph_rhi::ascii::Source>,
    camera_settings: scene_cameras::Settings,
    camera_monitor: CameraMonitor,
    temporal_aa: bool,
    temporal_refinement: u8,
    restart_preview: Option<PreviewRestart>,
    palette: actions::Palette,
    demo_conversion: Option<demo_conversion::Dialog>,
    component_migration: Option<component_migration::Dialog>,
    keymap: keymap::Keymap,
    document: Option<Document>,
    viewport_tools: viewport::Tools,
    viewport_resolution: viewport::AdaptiveResolution,
    inspector_drag: bool,
    navigation: navigation::Navigation,
    play: play::Play,
    goal_setup: Option<goal::Setup>,
    recovery: recovery::Recovery,
    scene_run_action: Option<workspace::SceneRunAction>,
    search_request: Option<workspace::SearchMode>,
    assets: assets::AssetBrowser,
    asset_refresh: asset_refresh::Refresh,
    script_editor: script_editor::ScriptEditor,
    project_shader: project_shader::EditorState,
    #[cfg(feature = "wasm")]
    project_rust: project_rust::Projects,
    prefab_browser: prefabs::Browser,
    recipe_packages: packages::Browser,
    recipes: recipes::Recipes,
    scene_browser: scene_browser::SceneBrowser,
    scene_tabs: scene_tabs::SceneTabs,
    project_settings: project_settings::ProjectSettings,
    input_map_editor: input::MapEditor,
    entity_paste: Option<clipboard::PasteRequest>,
    profiler: profiler::Profiler,
    collider_view: bool,
    input_binding: Option<(egui::ViewportId, input::Rebind)>,
    ui_authoring: ui_authoring::Authoring,
    scene_view: scene_view::SceneView,
    character_draft: character::Draft,
    board_draft: board::Draft,
    duel_draft: duel::Draft,
    animation_draft: lighting::Draft<AnimationPlayback>,
    animation_marker_draft: lighting::Draft<Vec<AnimationMarker>>,
    hinge_draft: lighting::Draft<Vec<PhysicsHinge>>,
    collider_draft: lighting::Draft<physics_colliders::ColliderDraft>,
    constraint_draft: lighting::Draft<Vec<PhysicsConstraint>>,
    particle_draft: particles::Draft,
    particle_preview: Option<particles::Preview>,
    terrain_tools: terrain::Tools,
    hdr_draft: lighting::Draft<lighting::LightingDraft>,
    lighting_open: bool,
    environment_picker: assets::AssetPicker,
    local_light_draft: lighting::Draft<Vec<LocalLight>>,
    shadow_cascade_draft: lighting::Draft<Option<ShadowCascadeSettings>>,
    fog_draft: lighting::Draft<Option<FogSettings>>,
    height_fog_draft: lighting::Draft<Option<HeightFogSettings>>,
    bloom_draft: lighting::Draft<Option<BloomSettings>>,
    screen_edge_draft: lighting::Draft<zeph_render::ScreenEdgeSettings>,
    grade_draft: lighting::Draft<Option<GradeSettings>>,
    ao_draft: lighting::Draft<Option<AmbientOcclusionSettings>>,
    lighting_preview: Option<LightingView>,
    extensions: extensions::Extensions,
}

#[derive(Clone, Copy)]
enum PreviewRestart {
    Reset,
    PreserveTick,
}

impl Editor {
    pub fn new(
        context: &egui::Context,
        render_state: Option<egui_wgpu::RenderState>,
        document: Document,
        session: EditSession,
        root: &Path,
    ) -> Self {
        let mut editor = Self::open_session(session, root, render_state, Some(context.clone()));
        editor.document = Some(document);
        editor.sync_appearance(context);
        editor
    }

    #[cfg(test)]
    fn from_session(
        session: EditSession,
        root: &Path,
        render_state: Option<egui_wgpu::RenderState>,
    ) -> Self {
        Self::with_assets(session, root, render_state, assets::AssetBrowser::new(root))
    }

    fn open_session(
        session: EditSession,
        root: &Path,
        render_state: Option<egui_wgpu::RenderState>,
        repaint: Option<egui::Context>,
    ) -> Self {
        Self::with_assets(
            session,
            root,
            render_state,
            assets::AssetBrowser::watched(root, repaint),
        )
    }

    fn with_assets(
        session: EditSession,
        root: &Path,
        render_state: Option<egui_wgpu::RenderState>,
        assets: assets::AssetBrowser,
    ) -> Self {
        let selected = session.inspect().default_scene.to_owned();
        let (keymap, keymap_error) = keymap::Keymap::load(root);
        let (extensions, preferences_error) = extensions::Extensions::load(root);
        let anti_aliasing = extensions
            .current()
            .viewport_anti_aliasing
            .parse()
            .unwrap_or_default();
        let mut editor = Self {
            session,
            scene_browser: scene_browser::SceneBrowser::default(),
            scene_tabs: scene_tabs::SceneTabs::new(&selected),
            project_settings: project_settings::ProjectSettings::default(),
            input_map_editor: input::MapEditor::default(),
            entity_paste: None,
            selected,
            entities: EntityEditor::default(),
            title: String::new(),
            background: [0.0; 3],
            save_path: root
                .join("project.edited.zephproject")
                .display()
                .to_string(),
            save_copy_dialog: None,
            status: String::from("Project loaded"),
            error: preferences_error
                .map(|error| format!("Default preferences loaded: {error:#}"))
                .or_else(|| {
                    keymap_error.map(|error| format!("Default shortcuts restored: {error:#}"))
                }),
            render_state,
            preview: None,
            preview_ready: false,
            preview_pending: true,
            anti_aliasing,
            motion_vectors: false,
            ascii_source: None,
            camera_settings: Default::default(),
            camera_monitor: Default::default(),
            temporal_aa: false,
            temporal_refinement: 0,
            restart_preview: Some(PreviewRestart::Reset),
            palette: actions::Palette::default(),
            demo_conversion: None,
            component_migration: None,
            keymap,
            document: None,
            viewport_tools: viewport::Tools::default(),
            viewport_resolution: viewport::AdaptiveResolution::default(),
            inspector_drag: false,
            navigation: navigation::Navigation::default(),
            play: play::Play::default(),
            goal_setup: None,
            recovery: recovery::Recovery::default(),
            scene_run_action: None,
            search_request: None,
            assets,
            asset_refresh: asset_refresh::Refresh::default(),
            script_editor: script_editor::ScriptEditor::default(),
            project_shader: Default::default(),
            #[cfg(feature = "wasm")]
            project_rust: project_rust::Projects::default(),
            prefab_browser: prefabs::Browser::default(),
            recipe_packages: packages::Browser::default(),
            recipes: recipes::Recipes::default(),
            profiler: profiler::Profiler::default(),
            collider_view: false,
            input_binding: None,
            ui_authoring: ui_authoring::Authoring::default(),
            scene_view: scene_view::SceneView::default(),
            character_draft: character::Draft::default(),
            board_draft: board::Draft::default(),
            duel_draft: duel::Draft::default(),
            animation_draft: lighting::Draft::default(),
            animation_marker_draft: lighting::Draft::default(),
            hinge_draft: lighting::Draft::default(),
            collider_draft: lighting::Draft::default(),
            constraint_draft: lighting::Draft::default(),
            particle_draft: particles::Draft::default(),
            particle_preview: None,
            terrain_tools: terrain::Tools::default(),
            hdr_draft: lighting::Draft::default(),
            lighting_open: false,
            environment_picker: assets::AssetPicker::default(),
            local_light_draft: lighting::Draft::default(),
            shadow_cascade_draft: lighting::Draft::default(),
            fog_draft: lighting::Draft::default(),
            height_fog_draft: lighting::Draft::default(),
            bloom_draft: lighting::Draft::default(),
            screen_edge_draft: lighting::Draft::default(),
            grade_draft: lighting::Draft::default(),
            ao_draft: lighting::Draft::default(),
            lighting_preview: None,
            extensions,
        };
        editor.reload_inspector();
        editor.refresh_entities(None);
        editor
    }

    fn reload_inspector(&mut self) {
        if let Ok(scene) = self.session.inspect_scene(&self.selected) {
            self.title.clone_from(&scene.scene.title);
            self.background = scene.background();
        }
    }

    #[cfg(target_os = "linux")]
    fn invalidate_wayland_file_drops(&self) {
        if let Some(context) = self.assets.repaint_context() {
            assets::invalidate_wayland_file_drops(&context);
        }
    }

    fn select(&mut self, id: String) {
        let result = self.ensure_editing().and_then(|_| {
            self.session.project().scene_index(Some(&id))?;
            anyhow::ensure!(
                !self.session.has_active_transaction() || self.has_gesture(),
                "Finish or cancel the current edit first"
            );
            Ok(())
        });
        if let Err(error) = result {
            self.error = Some(error.to_string());
            return;
        }
        self.cancel_gesture();
        self.navigation.abandon_capture();
        self.clear_recipe_preview();
        self.recipes.leave_scene();
        self.lighting_preview = None;
        self.lighting_open = false;
        self.hdr_draft = lighting::Draft::default();
        self.environment_picker = assets::AssetPicker::default();
        self.particle_draft = particles::Draft::default();
        self.particle_preview = None;
        self.terrain_tools.leave_scene();
        let changed_scene = self.selected != id;
        if changed_scene {
            self.remember_scene_ui();
        }
        self.selected = id;
        #[cfg(target_os = "linux")]
        if changed_scene {
            self.invalidate_wayland_file_drops();
        }
        self.scene_tabs.remember(&self.selected);
        self.reload_inspector();
        self.refresh_entities(None);
        if changed_scene {
            self.restore_scene_ui();
        }
        self.invalidate_ui_authoring();
        self.preview_ready = false;
        self.error = None;
        self.status = format!("Selected {}", self.selected);
        self.restart_preview = Some(PreviewRestart::Reset);
        self.preview_pending = true;
    }

    fn projection(&self) -> Option<CameraProjection> {
        self.session
            .inspect_scene(&self.selected)
            .ok()?
            .camera_projection()
    }

    fn visibility_materials(&self) -> Option<bool> {
        let project = self.session.project();
        let index = project.scene_index(Some(&self.selected)).ok()?;
        project.scenes[index].visibility_materials()
    }

    fn refresh_entities(&mut self, preferred: Option<&str>) {
        self.entities.refresh(
            &self.selected,
            scene_entities(&self.session, &self.selected),
            preferred,
        );
        self.reconcile_particle_preview();
    }

    fn apply_edit(&mut self, command: EditCommand) -> Result<()> {
        self.ensure_editing()?;
        if !self.session.has_active_transaction()
            && match command {
                EditCommand::Undo {} => !self.session.can_undo(),
                EditCommand::Redo {} => !self.session.can_redo(),
                _ => false,
            }
        {
            return Ok(());
        }
        match &command {
            EditCommand::CreateRuntimeUi {
                scene,
                document,
                font,
                starter,
            } => {
                self.prepare_runtime_ui_creation(scene, document, font, starter)?;
            }
            EditCommand::MakeFinishMarker {
                scene,
                entity,
                document,
                font,
            } => {
                let target = self.session.inspect_scene(scene)?.scene;
                if let Some(reason) = target.finish_marker_unavailable(entity) {
                    anyhow::bail!("{reason}");
                }
                self.session
                    .project()
                    .validate_runtime_ui_creation(scene, document)?;
                self.prepare_runtime_ui_font(font)?;
            }
            _ => {}
        }
        let projection = self.projection();
        let visibility_materials = self.visibility_materials();
        let history = matches!(command, EditCommand::Undo {} | EditCommand::Redo {});
        let tracks_animation = history
            || matches!(
                &command,
                EditCommand::SetAnimationPlayback { scene, .. } if scene == &self.selected
            );
        let prior_animation = tracks_animation.then(|| self.animation_playback());
        let camera_edit = matches!(&command, EditCommand::SetSceneCameras { scene, .. } if scene == &self.selected);
        let layer_edit = matches!(&command, EditCommand::SetCollisionLayers { .. });
        let prior_camera_tracking = history.then(|| {
            (
                self.camera_scene().map(|scene| scene.cameras.clone()),
                self.session.project().collision_layers().to_vec(),
            )
        });
        let prior_camera = (history || camera_edit || layer_edit)
            .then(|| (self.editor_camera(), self.viewport_ascii_source()));
        let updates_scene_only = matches!(
            command,
            EditCommand::SetParticleEmitter { .. }
                | EditCommand::SetTerrain { .. }
                | EditCommand::SculptTerrain { .. }
        );
        let prior_ui = self.ui_attachment();
        let opens_ui = matches!(
            &command,
            EditCommand::CreateRuntimeUi { scene, .. } | EditCommand::LinkRuntimeUi { scene, .. }
                if scene == &self.selected
        );
        let copy_before = if matches!(&command, EditCommand::DuplicateEntities { scene, .. } | EditCommand::PasteEntities { scene, .. } if scene == &self.selected)
        {
            scene_entities(&self.session, &self.selected).map(|scene| {
                scene
                    .entities
                    .iter()
                    .map(|entity| entity.id.clone())
                    .collect::<HashSet<_>>()
            })
        } else {
            None
        };
        let selection = match &command {
            EditCommand::CreateEntity { scene, entity }
            | EditCommand::PlaceMeshOnGround { scene, entity }
                if scene == &self.selected =>
            {
                Some(Some(entity.id.clone()))
            }
            EditCommand::InstantiatePrefab {
                scene, instance, ..
            } if scene == &self.selected => Some(Some(instance.clone())),
            EditCommand::ApplyRecipe { request } if request.scene == self.selected => {
                Some(Some(request.instance.clone()))
            }
            EditCommand::RefreshRecipe { request } if request.scene == self.selected => {
                Some(Some(request.instance.clone()))
            }
            EditCommand::DeleteEntity { scene, entity }
                if scene == &self.selected
                    && self.entities.selected() == Some(entity.as_str())
                    && self.entities.selection_count() == 1 =>
            {
                let parent = scene_entities(&self.session, scene)
                    .and_then(|data| {
                        data.entities
                            .iter()
                            .find(|candidate| candidate.id == *entity)
                    })
                    .and_then(|candidate| candidate.parent.clone());
                Some(parent)
            }
            _ => None,
        };
        let created_scene = match &command {
            EditCommand::CreateScene { id, .. }
            | EditCommand::CreateScene2d { id, .. }
            | EditCommand::CreateSkinnedScene { id, .. } => Some(id.clone()),
            _ => None,
        };
        let ui_command = matches!(command, EditCommand::EditRuntimeUi { .. });
        let revision = self.session.revision();
        let effects = self.session.execute_for_scene(command, &self.selected)?;
        if self.session.revision() != revision {
            if self.session.revision() < revision {
                self.cancel_timed_recovery();
            }
            self.clear_recipe_preview();
            self.recipe_packages.clear_preview();
            self.hdr_draft = lighting::Draft::default();
        }
        if ui_command && self.session.revision() == revision {
            return Ok(());
        }
        if let Some(id) = created_scene {
            self.select(id);
            return Ok(());
        }
        if history {
            self.reconcile_scene_tabs();
            self.reload_inspector();
            self.entities.discard_state_machine_drafts();
        }
        let refresh_hierarchy = (effects.entities && !updates_scene_only) || selection.is_some();
        if refresh_hierarchy {
            self.refresh_entities(selection.as_ref().and_then(|id| id.as_deref()));
            if let Some(before) = copy_before
                && let Some(scene) = scene_entities(&self.session, &self.selected)
            {
                let roots = scene.entities.iter().filter(|entity| {
                    !before.contains(&entity.id)
                        && entity
                            .parent
                            .as_ref()
                            .is_none_or(|parent| before.contains(parent))
                        && !scene.editor_state(&entity.id).locked
                });
                for (index, entity) in roots.enumerate() {
                    self.entities.select_entity(
                        &self.selected,
                        scene,
                        Some(&entity.id),
                        index != 0,
                    );
                }
            }
        } else if self.projection() != projection {
            self.restart_preview = Some(PreviewRestart::Reset);
        }
        if self.visibility_materials() != visibility_materials {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        let ui_attachment_changed = self.update_ui_attachment(prior_ui, opens_ui);
        if effects.runtime_ui || ui_attachment_changed {
            self.invalidate_ui_authoring();
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if effects.physics
            || camera_edit
            || layer_edit
            || prior_camera_tracking.is_some_and(|(cameras, layers)| {
                self.camera_scene().map(|scene| &scene.cameras) != cameras.as_ref()
                    || self.session.project().collision_layers() != layers
            })
        {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if prior_animation.is_some_and(|prior| prior != self.animation_playback()) {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if effects.entities || refresh_hierarchy {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
            if self.terrain_tools.enabled && self.terrain().is_none() {
                self.terrain_tools.enabled = false;
            }
        }
        if effects.lighting {
            if self.local_lights().is_none() {
                self.lighting_preview = None;
            }
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if prior_camera
            .is_some_and(|prior| prior != (self.editor_camera(), self.viewport_ascii_source()))
        {
            self.invalidate_motion_history();
            self.update_motion_mode();
        }
        self.preview_pending = true;
        self.error = None;
        self.status = format!("Edited {}", self.selected);
        Ok(())
    }

    fn invalidate_motion_history(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.reset_motion_history();
        }
    }

    fn update_preview(&mut self) {
        self.reconcile_particle_preview();
        let changed = std::mem::take(&mut self.preview_pending);
        let now = std::time::Instant::now();
        let monitor_due = self.camera_monitor.delay(now) == Some(std::time::Duration::ZERO);
        let particle_due = !self.has_gesture()
            && self
                .particle_preview
                .as_ref()
                .is_some_and(|preview| preview.due(now));
        if !changed && self.temporal_refinement == 0 && !monitor_due && !particle_due {
            return;
        }
        let mode = self.preview_motion_mode();
        let ascii = self.viewport_ascii_source();
        let camera = if self.play.active() {
            None
        } else {
            self.preview_scene_camera()
                .zip(self.camera_scene())
                .and_then(|(view, scene)| self.scrubbed_scene_camera(scene, view).ok())
                .or_else(|| self.navigation.camera(&self.selected))
                .or_else(|| self.terrain_stroke_camera())
                .or_else(|| {
                    self.camera_scene()
                        .filter(|scene| scene.cameras.play.is_some())
                        .map(|scene| {
                            zeph_render::EditorCamera::for_scene_with_layers(
                                scene,
                                self.session.project().collision_layers(),
                            )
                        })
                })
        };
        if changed {
            self.temporal_refinement = if mode == Some(MotionMode::Temporal) {
                TEMPORAL_SAMPLES
            } else {
                0
            };
        }
        let sample = self
            .profiler
            .active()
            .then(|| (self.profiler.next_id(), std::time::Instant::now()));
        let ui_preview = self.runtime_ui_preview();
        let hide_scene_ui = ui_preview.is_none() && self.scene_ui_hidden();
        let ui_section_defaults = self.ui_preview_section_defaults();
        let ui_scroll = self.ui_preview_scroll().cloned();
        let ui_text = self
            .ui_preview_text()
            .map(|(id, text)| (id, text.to_owned()));
        let ui_progress = self
            .ui_progress_preview()
            .map(|(id, bar)| (id, bar.clone()));
        let scene_effects = self.viewport_scene_effects();
        let sun = self.viewport_sun();
        let capture_projection =
            self.construction_grid_requested() || self.entity_guide_requested();
        let monitor = self.monitor_camera().cloned();
        let monitor_path = self
            .camera_scene()
            .zip(monitor.as_ref())
            .and_then(|(scene, view)| {
                matches!(
                    scene.cameras.motion(&view.id),
                    Some(zeph_render::CameraMotion::Path(_))
                )
                .then(|| self.scrubbed_scene_camera(scene, view).ok())
                .flatten()
            });
        let logical_extent = self.preview_extent();
        let render_extent = self.preview_render_extent(logical_extent);
        let anti_aliasing = self.preview_spatial_aa();
        let indexed_update = self.viewport_tools.pending_indexed_update.take();
        let particle_sample = self
            .particle_preview
            .as_ref()
            .map(|preview| preview.sample(now));
        let mut particle_available = true;
        let result = (|| {
            let state = self
                .render_state
                .as_ref()
                .context("eframe wgpu render state unavailable")?;
            let preview = match &mut self.preview {
                Some(preview) => {
                    preview.set_anti_aliasing(state, anti_aliasing)?;
                    preview
                }
                slot @ None => slot.insert(Preview::for_egui(state, anti_aliasing, render_extent)?),
            };
            preview.set_extents(state, render_extent, logical_extent)?;
            preview.set_ascii_source(ascii)?;
            preview.set_motion_mode(mode);
            preview.prepare_sample(sample.map(|(id, _)| id));
            let project = self.session.project();
            if let Some(session) = &mut self.play.session {
                session.renderer.set_collider_debug(self.collider_view);
                session
                    .renderer
                    .capture_viewport_projection(capture_projection);
                return preview.render_play(
                    project,
                    session.scene,
                    &mut session.renderer,
                    session.tick,
                );
            }
            let index = project.scene_index(Some(&self.selected))?;
            if let Some(restart) = self.restart_preview {
                if let Some(scene) = self
                    .recipes
                    .preview_scene(&self.selected, self.session.revision())
                {
                    preview.preview_entities(
                        project,
                        index,
                        scene,
                        matches!(restart, PreviewRestart::Reset),
                    )?;
                } else {
                    match restart {
                        PreviewRestart::Reset => preview.select(project, index)?,
                        PreviewRestart::PreserveTick => preview.rebuild(project, index)?,
                    }
                }
                self.restart_preview = None;
            } else if let Some(update) = indexed_update {
                match update {
                    viewport::IndexedPreviewUpdate::Move => {
                        preview.update_indexed_translation(project, false)?;
                    }
                    viewport::IndexedPreviewUpdate::Deform { finish } => {
                        if !preview.update_indexed_deformation(project, finish) {
                            self.viewport_tools.use_transform_rebuild();
                            preview.rebuild(project, index)?;
                        }
                    }
                }
            }
            preview.set_graphics_preview(self.project_settings.preview_settings(project));
            if let Some(sun) = sun
                && preview
                    .scene_renderer_mut()
                    .is_some_and(|renderer| renderer.set_sun_preview(sun))
            {
                preview.reset_motion_history();
            }
            if let Some((authored, draft)) = scene_effects {
                preview.set_scene_effects(authored, draft);
            }
            if project.scenes[index].is_lighting()
                && let Some(view) = self.lighting_preview
            {
                preview.set_lighting_view(view)?;
            }
            preview.set_ui_preview(ui_preview, ui_section_defaults, ui_scroll)?;
            if preview
                .scene_renderer_mut()
                .is_some_and(|renderer| renderer.set_authored_ui_hidden(hide_scene_ui))
            {
                preview.reset_motion_history();
            }
            preview.set_collider_view(self.collider_view);
            if let Some(renderer) = preview.scene_renderer_mut() {
                renderer
                    .set_ui_preview_text(ui_text.as_ref().map(|(id, text)| (*id, text.as_str())));
                renderer.set_ui_progress_preview(ui_progress.as_ref().map(|(id, bar)| (*id, bar)));
                particle_available = renderer.set_particle_preview(particle_sample);
            }
            let particle_active = particle_available && particle_sample.is_some();
            let mut reuse = false;
            if let Some(view) = monitor.as_ref()
                && self
                    .camera_monitor
                    .needs_render(&self.selected, &view.id, changed)
            {
                preview.sample_editor_pose()?;
                self.camera_monitor.render(
                    state,
                    preview,
                    project,
                    index,
                    view,
                    scene_cameras::display_source(view.display),
                    monitor_path,
                );
                reuse = true;
            }
            if particle_active && !reuse && changed {
                preview.sample_editor_pose()?;
            }
            preview.capture_viewport_projection(capture_projection);
            if reuse || particle_active {
                preview.render_editor_pose(project, index, camera.as_ref(), true)
            } else if let Some(camera) = camera.as_ref() {
                preview.render_with_camera(project, index, Some(camera))
            } else {
                preview.render(project, index)
            }
        })();
        if !particle_available {
            self.particle_preview = None;
            self.status = "The selected emitter is unavailable in this preview".into();
        } else if result.is_err() {
            self.particle_preview = None;
        } else if let Some(preview) = &mut self.particle_preview {
            preview.record_sample(now);
        }
        if let Some((id, start)) = sample
            && result.is_ok()
        {
            self.record_viewport_sample(id, start.elapsed());
        }
        self.preview_ready = result.is_ok();
        if self.preview_ready
            && self
                .preview
                .as_ref()
                .and_then(Preview::temporal_samples)
                .is_some()
        {
            self.temporal_refinement = self.temporal_refinement.saturating_sub(1);
        } else {
            self.temporal_refinement = 0;
        }
        if let Err(error) = result {
            if matches!(
                indexed_update,
                Some(viewport::IndexedPreviewUpdate::Deform { .. })
            ) {
                self.viewport_tools.use_transform_rebuild();
                self.invalidate_transform_preview();
            }
            if indexed_update.is_some() {
                self.cancel_viewport_gesture();
            }
            if self.play.active() {
                self.fail_play();
            }
            self.error = Some(format!("Preview: {error:#}"));
        }
    }

    fn project_header(&self, ui: &mut egui::Ui, viewport_focused: bool) -> bool {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.label(
            RichText::new("Zeph3D")
                .size(theme::BRAND_SIZE)
                .strong()
                .color(theme::accent(ui)),
        );
        ui.separator();
        let title = &self.session.project().title;
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(title)
                        .size(theme::PROJECT_TITLE_SIZE)
                        .strong(),
                )
                .truncate(),
            )
            .on_hover_text(title);
        });
        if self.session.is_dirty() {
            ui.colored_label(theme::unsaved(ui), "Unsaved");
        }
        if self.session.has_active_transaction() {
            ui.colored_label(theme::editing(ui), "Editing");
        }
        if let Some(play) = &self.play.session {
            let project = self.session.project();
            let authored_scene = project
                .scene_index(Some(&self.selected))
                .ok()
                .map(|index| &project.scenes[index]);
            let live = &project.scenes[play.scene];
            let play_color = theme::play(ui);
            if let Some(authored) = authored_scene
                && authored.id != live.id
                && authored.title == live.title
            {
                ui.add(
                    egui::Label::new(format!(
                        "Editing: {}",
                        scene_browser::scene_caption(authored, true)
                    ))
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Playing: {}",
                            scene_browser::scene_caption(live, true)
                        ))
                        .color(play_color),
                    )
                    .wrap(),
                );
            } else {
                let authored =
                    authored_scene.map_or(self.selected.as_str(), |scene| scene.title.as_str());
                ui.label(format!("Editing: {authored}"));
                ui.colored_label(play_color, format!("Playing: {}", live.title));
            }
            if self.play.mode() == play::Mode::Paused {
                ui.weak("Paused");
            }
        }
        if viewport_focused || (!self.play.active() && self.navigation.focused(ui.ctx())) {
            ui.colored_label(theme::accent(ui), "Focused viewport");
        }
        self.error.as_deref().is_some_and(|error| {
            ui.small_button(RichText::new("Error").color(ui.visuals().error_fg_color))
                .on_hover_text(error)
                .clicked()
        })
    }

    fn hierarchy(&mut self, ui: &mut egui::Ui) -> Option<layout::Panel> {
        if self.play.active() {
            self.play_hierarchy(ui);
            return None;
        }
        self.scene_browser.sync(&self.session);
        let reveal_ui_page = self.take_ui_page_reveal();
        let title = self
            .scene_browser
            .index(&self.selected)
            .map(|index| self.session.project().scenes[index].title.as_str());
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let availability = PresetAvailability::for_editor(self, self.assets.textures());
            let widgets = ui_authoring::authored_hierarchy_widgets(
                &self.session,
                &self.selected,
                self.assets.textures(),
                &self.ui_authoring,
                self.hierarchy_ui_page(),
                self.entities.selected().is_some(),
            );
            let heading_action = title
                .and_then(|title| {
                    ui_authoring::scene_hierarchy_heading(
                        ui,
                        title,
                        &self.selected,
                        widgets.as_ref(),
                    )
                })
                .map(HierarchyAction::Widget);
            let create_ui_document = widgets.is_none()
                && self.scene_navigation_enabled()
                && self.runtime_ui_creation_unavailable().is_none();
            let script_drop_root = if !self.play.active() && !self.session.has_active_transaction()
            {
                self.document.as_ref().map(Document::root)
            } else {
                None
            };
            let action = self.entities.browser_with_widgets(
                ui,
                &self.selected,
                scene,
                Some(availability),
                widgets,
                HierarchyOptions {
                    create_ui_document,
                    reveal_ui_page,
                    script_drop_root,
                    definition: lighting::scene(&self.session, &self.selected),
                    ..Default::default()
                },
            );
            let action = heading_action.or(action);
            if matches!(
                &action,
                Some(
                    HierarchyAction::Edit(_)
                        | HierarchyAction::Create(..)
                        | HierarchyAction::AttachScript { .. }
                        | HierarchyAction::SceneSettings
                        | HierarchyAction::SelectionChanged
                )
            ) && !self.finish_ui_widget_input(ui.ctx())
            {
                self.entities.clear_selection();
                return None;
            }
            let result = match action {
                Some(HierarchyAction::Edit(command)) => {
                    let reparenting =
                        matches!(command.as_ref(), EditCommand::ReparentEntity { .. });
                    self.execute(*command);
                    if reparenting && let Some(message) = &self.error {
                        EntityEditor::report_drop_error(ui, &self.selected, message.clone());
                    }
                    if self.entities.selected().is_some() && self.selected_ui_widget().is_some() {
                        Self::request_ui_inspector(ui.ctx());
                        self.select_ui_widget(None)
                    } else {
                        Ok(())
                    }
                }
                Some(HierarchyAction::Create(preset, parent)) => {
                    self.create_entity_preset(preset, parent).and_then(|()| {
                        Self::request_ui_inspector(ui.ctx());
                        self.select_ui_widget(None)
                    })
                }
                Some(HierarchyAction::Copy(entity)) => {
                    self.copy_branches_to_clipboard(ui.ctx(), Some(&[entity]))
                }
                Some(HierarchyAction::SavePrefab(entity)) => self.open_prefab_capture(vec![entity]),
                Some(HierarchyAction::PasteAtRoot) => self.start_action(actions::PASTE, ui.ctx()),
                Some(HierarchyAction::SceneSettings) => return Some(layout::Panel::SceneSettings),
                Some(HierarchyAction::OpenAssets) => {
                    self.assets.show_texture_import();
                    return Some(layout::Panel::Assets);
                }
                Some(HierarchyAction::SelectionChanged) => {
                    Self::request_ui_inspector(ui.ctx());
                    self.select_ui_widget(None)
                }
                Some(HierarchyAction::Widget(action)) => {
                    self.apply_widget_hierarchy_action(ui.ctx(), action)
                }
                Some(HierarchyAction::AttachScript { entity, asset }) => {
                    self.attach_dropped_script(&entity, &asset).and_then(|()| {
                        Self::request_ui_inspector(ui.ctx());
                        self.select_ui_widget(None)
                    })
                }
                Some(HierarchyAction::CreateUiDocument) => {
                    self.entities.clear_selection();
                    self.inspect_new_ui_document();
                    Self::request_ui_inspector(ui.ctx());
                    Ok(())
                }
                None => Ok(()),
            };
            if let Err(error) = result {
                self.error = Some(format!("{error:#}"));
            }
        } else {
            if let Some(title) = title {
                let _ = ui_authoring::scene_hierarchy_heading(ui, title, &self.selected, None);
            }
            if ui.button("Scene Settings").clicked() {
                return Some(layout::Panel::SceneSettings);
            }
            if self.can_convert_selected_demo() {
                ui.weak("This scene generates its objects. Convert it to edit them individually.");
                self.tool_action(ui, actions::CONVERT_DEMO_GEOMETRY, None);
            } else {
                ui.weak("This scene generates its objects during preview. Move, Rotate, and Scale act on authored entities.");
            }
            let action = ui_authoring::authored_hierarchy_widgets(
                &self.session,
                &self.selected,
                self.assets.textures(),
                &self.ui_authoring,
                self.hierarchy_ui_page(),
                false,
            )
            .and_then(|mut widgets| widgets.show_document_only(ui, reveal_ui_page));
            if let Some(action) = action
                && let Err(error) = self.apply_widget_hierarchy_action(ui.ctx(), action)
            {
                self.error = Some(format!("Runtime UI: {error:#}"));
            }
        }
        None
    }

    fn diagnostics(&mut self, ui: &mut egui::Ui) -> Option<profiler::LogTarget> {
        let fallback = self.preview_ready
            && self
                .preview
                .as_ref()
                .is_some_and(|preview| self.preview_spatial_aa() != preview.anti_aliasing());
        self.show_interactive_console(ui, fallback)
    }

    fn note_console_status(&mut self) {
        self.profiler
            .note_scene_status(&self.status, self.error.as_deref(), Some(&self.selected));
    }

    fn select_console_entity(&mut self, location: profiler::LogLocation) -> Result<()> {
        anyhow::ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let scene = scene_entities(&self.session, &location.scene)
            .context("The Console entry's scene is unavailable")?;
        anyhow::ensure!(
            scene
                .entities
                .iter()
                .any(|entity| entity.id == location.entity),
            "Entity {} is no longer in scene {}",
            location.entity,
            location.scene
        );
        anyhow::ensure!(
            !scene.editor_state(&location.entity).locked,
            "Selection is locked for this entity"
        );
        if let Some(play) = self.play.session.as_mut() {
            anyhow::ensure!(
                self.session.project().scenes[play.scene].id == location.scene,
                "Stop Play to select an entity in another scene"
            );
            self.select_play_entity(Some(&location.entity), false)?;
            self.status = format!("Selected {}", location.entity);
            return Ok(());
        }
        self.ui_authoring.ensure_widget_input_finished()?;
        if self.selected != location.scene {
            self.select(location.scene);
        }
        self.select_ui_widget(None)?;
        anyhow::ensure!(
            self.entities.select_entity(
                &self.selected,
                scene_entities(&self.session, &self.selected)
                    .context("This scene has no authored entities")?,
                Some(&location.entity),
                false,
            ),
            "Entity is unavailable in the active scene"
        );
        self.status = format!("Selected {}", location.entity);
        Ok(())
    }
}

fn scene_entities<'a>(session: &'a EditSession, id: &str) -> Option<&'a EntityScene> {
    let project = session.project();
    let index = project.scene_index(Some(id)).ok()?;
    project.scenes[index].entities()
}

fn save_manifest(session: &EditSession, path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    session.validate_runtime_ui_sources(parent)?;
    let independent = zeph_render::SceneDocuments::default();
    let prepared = session.prepare_manifest(
        parent,
        zeph_render::is_project_descriptor(path).then_some(&independent),
    )?;
    document::install_copy(path, prepared.bytes())?;
    prepared.commit();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_copy_preserves_an_existing_manifest() -> Result<()> {
        let mut session = EditSession::read_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"triangle",
                "scenes":[{"id":"triangle","title":"Triangle","background":[0,0,0],"geometry":{"type":"triangle"}}]
            }"#
            .as_slice(),
        )?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("project.json");
        save_manifest(&session, &path)?;
        session.execute(EditCommand::SetProjectTitle {
            title: "Another title".into(),
        })?;
        assert!(save_manifest(&session, &path).is_err());
        assert_eq!(
            EditSession::load(directory.path())?.project().title,
            "Project"
        );
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }
}
