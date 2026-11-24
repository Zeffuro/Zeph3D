use std::{collections::HashSet, path::Path};

use anyhow::{Context, Result};
use eframe::egui::{self, RichText};
use eframe::egui_wgpu;
use zeph_render::editing::{CameraProjection, EditCommand, EditSession};
use zeph_render::{
    AmbientOcclusionSettings, AnimationMarker, AnimationPlayback, BloomSettings, EntityScene,
    FogSettings, GradeSettings, HdrSettings, HeightFogSettings, LightingView, LocalLight,
    PhysicsCollider, PhysicsConstraint, PhysicsHinge, ShadowCascadeSettings,
};
use zeph_rhi::{AntiAliasing, TEMPORAL_SAMPLES};

use crate::preview::{MotionMode, Preview};

mod actions;
mod animation;
mod appearance;
mod assets;
mod board;
mod character;
mod clipboard;
mod component_migration;
mod control;
mod demo_conversion;
mod document;
mod duel;
mod entities;
mod exporter;
mod extensions;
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
mod profiler;
mod project_settings;
mod recipes;
#[cfg(test)]
mod scale;
mod scene_browser;
mod scene_cameras;
mod scene_tabs;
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
use entities::{EntityEditor, HierarchyAction};
pub(crate) use workspace::{EditorApp, default_state_directory};

use theme::{ACCENT, ERROR, MUTED};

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
    assets: assets::AssetBrowser,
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
    character_draft: character::Draft,
    board_draft: board::Draft,
    duel_draft: duel::Draft,
    animation_draft: lighting::Draft<AnimationPlayback>,
    animation_marker_draft: lighting::Draft<Vec<AnimationMarker>>,
    hinge_draft: lighting::Draft<Vec<PhysicsHinge>>,
    collider_draft: lighting::Draft<physics_colliders::ColliderDraft>,
    constraint_draft: lighting::Draft<Vec<PhysicsConstraint>>,
    particle_draft: particles::Draft,
    terrain_tools: terrain::Tools,
    hdr_draft: lighting::Draft<HdrSettings>,
    environment_picker: assets::AssetPicker,
    local_light_draft: lighting::Draft<Vec<LocalLight>>,
    shadow_cascade_draft: lighting::Draft<Option<ShadowCascadeSettings>>,
    fog_draft: lighting::Draft<Option<FogSettings>>,
    height_fog_draft: lighting::Draft<Option<HeightFogSettings>>,
    bloom_draft: lighting::Draft<Option<BloomSettings>>,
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

#[derive(PartialEq)]
struct PhysicsPreviewState {
    colliders: Vec<PhysicsCollider>,
    hinges: Vec<PhysicsHinge>,
    constraints: Vec<PhysicsConstraint>,
}

impl Editor {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        document: Document,
        session: EditSession,
        root: &Path,
    ) -> Self {
        let mut editor = Self::open_session(
            session,
            root,
            context.wgpu_render_state.clone(),
            Some(context.egui_ctx.clone()),
        );
        editor.document = Some(document);
        editor.sync_appearance(&context.egui_ctx);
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
            save_path: root.join("project.edited.json").display().to_string(),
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
            assets,
            prefab_browser: prefabs::Browser::default(),
            recipe_packages: packages::Browser::default(),
            recipes: recipes::Recipes::default(),
            profiler: profiler::Profiler::default(),
            collider_view: false,
            input_binding: None,
            ui_authoring: ui_authoring::Authoring::default(),
            character_draft: character::Draft::default(),
            board_draft: board::Draft::default(),
            duel_draft: duel::Draft::default(),
            animation_draft: lighting::Draft::default(),
            animation_marker_draft: lighting::Draft::default(),
            hinge_draft: lighting::Draft::default(),
            collider_draft: lighting::Draft::default(),
            constraint_draft: lighting::Draft::default(),
            particle_draft: particles::Draft::default(),
            terrain_tools: terrain::Tools::default(),
            hdr_draft: lighting::Draft::default(),
            environment_picker: assets::AssetPicker::default(),
            local_light_draft: lighting::Draft::default(),
            shadow_cascade_draft: lighting::Draft::default(),
            fog_draft: lighting::Draft::default(),
            height_fog_draft: lighting::Draft::default(),
            bloom_draft: lighting::Draft::default(),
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
        self.hdr_draft = lighting::Draft::default();
        self.environment_picker = assets::AssetPicker::default();
        self.particle_draft = particles::Draft::default();
        self.terrain_tools.leave_scene();
        self.selected = id;
        self.scene_tabs.remember(&self.selected);
        self.reload_inspector();
        self.refresh_entities(None);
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
    }

    fn apply_edit(&mut self, command: EditCommand) -> Result<()> {
        self.ensure_editing()?;
        let projection = self.projection();
        let visibility_materials = self.visibility_materials();
        let history = matches!(command, EditCommand::Undo {} | EditCommand::Redo {});
        let tracks_physics = history
            || matches!(
                &command,
                EditCommand::SetPhysicsCollider { scene, .. }
                    | EditCommand::SetPhysicsHinges { scene, .. }
                    | EditCommand::SetPhysicsConstraints { scene, .. }
                    if scene == &self.selected
            );
        let prior_physics = if tracks_physics {
            self.physics_preview_state()
        } else {
            None
        };
        let tracks_animation = history
            || matches!(
                &command,
                EditCommand::SetAnimationPlayback { scene, .. } if scene == &self.selected
            );
        let prior_animation = tracks_animation.then(|| self.animation_playback());
        let camera_edit = matches!(&command, EditCommand::SetSceneCameras { scene, .. } if scene == &self.selected);
        let prior_camera =
            (history || camera_edit).then(|| (self.editor_camera(), self.viewport_ascii_source()));
        let particle_edit = matches!(
            &command,
            EditCommand::SetParticleEmitter { scene, .. } if scene == &self.selected
        );
        let prior_terrain = history.then(|| self.terrain().cloned());
        let terrain_edit = matches!(
            &command,
            EditCommand::SetTerrain { scene, .. } | EditCommand::SculptTerrain { scene, .. }
                if scene == &self.selected
        );
        let prior_lighting = history.then(|| {
            (
                self.hdr().cloned(),
                self.local_lights().map(|lights| lights.to_vec()),
                self.shadow_cascades(),
                self.fog(),
                self.height_fog(),
                self.bloom(),
                self.grade(),
                self.ambient_occlusion(),
            )
        });
        let lighting_edit = matches!(
            &command,
            EditCommand::SetEntityHdr { scene, .. }
                | EditCommand::SetLocalLights { scene, .. } | EditCommand::SetFog { scene, .. }
                | EditCommand::SetShadowCascades { scene, .. }
                | EditCommand::SetHeightFog { scene, .. }
                | EditCommand::SetBloom { scene, .. }
                | EditCommand::SetGrade { scene, .. }
                | EditCommand::SetAmbientOcclusion { scene, .. }
                if scene == &self.selected
        );
        let ui_edit = ui_authoring::document_for_scene(&self.session, &self.selected)
            .is_some_and(|(active, _)| {
                history || matches!(&command, EditCommand::EditRuntimeUi { document, .. } if document == active)
            });
        let replaces_linked_content = matches!(
            command,
            EditCommand::DefinePrefab { .. }
                | EditCommand::ApplyPrefabOverrides { .. }
                | EditCommand::InstallRecipePackage { .. }
                | EditCommand::InstallRecipePackages { .. }
        );
        let before = if history || replaces_linked_content {
            scene_entities(&self.session, &self.selected).cloned()
        } else {
            None
        };
        let entity_edit = match &command {
            EditCommand::ConvertDemoGeometry { scene, .. }
            | EditCommand::CreateEntity { scene, .. }
            | EditCommand::DuplicateEntities { scene, .. }
            | EditCommand::PasteEntities { scene, .. }
            | EditCommand::DeleteEntity { scene, .. }
            | EditCommand::RenameEntity { scene, .. }
            | EditCommand::SetEntityTransform { scene, .. }
            | EditCommand::ReparentEntity { scene, .. }
            | EditCommand::SetEntityEditorState { scene, .. }
            | EditCommand::SetEntityVisual { scene, .. }
            | EditCommand::SetEntityProperty { scene, .. }
            | EditCommand::SetCharacter { scene, .. }
            | EditCommand::SetNavigation { scene, .. }
            | EditCommand::BakeNavigation { scene }
            | EditCommand::SetDuel { scene, .. }
            | EditCommand::InstantiatePrefab { scene, .. }
            | EditCommand::RevertPrefabOverrides { scene, .. }
            | EditCommand::DetachPrefab { scene, .. } => scene == &self.selected,
            EditCommand::ApplyRecipe { request } => request.scene == self.selected,
            EditCommand::RefreshRecipe { request } => request.scene == self.selected,
            _ => false,
        };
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
            EditCommand::CreateEntity { scene, entity } if scene == &self.selected => {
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
            EditCommand::CreateScene { id, .. } | EditCommand::CreateSkinnedScene { id, .. } => {
                Some(id.clone())
            }
            _ => None,
        };
        let ui_command = matches!(command, EditCommand::EditRuntimeUi { .. });
        let revision = self.session.revision();
        self.session.execute(command)?;
        if self.session.revision() != revision {
            self.clear_recipe_preview();
            self.recipe_packages.clear_preview();
        }
        if ui_command && self.session.revision() == revision {
            return Ok(());
        }
        if let Some(id) = created_scene {
            self.select(id);
            return Ok(());
        }
        let entity_history = (history || replaces_linked_content)
            && scene_entities(&self.session, &self.selected) != before.as_ref();
        if history {
            self.reconcile_scene_tabs();
            self.reload_inspector();
        }
        if entity_edit || entity_history {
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
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        } else if self.projection() != projection {
            self.restart_preview = Some(PreviewRestart::Reset);
        }
        if self.visibility_materials() != visibility_materials {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if ui_edit {
            self.invalidate_ui_authoring();
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if tracks_physics && prior_physics != self.physics_preview_state() {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if (particle_edit && self.session.revision() != revision)
            || prior_animation.is_some_and(|prior| prior != self.animation_playback())
        {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
        }
        if (terrain_edit && self.session.revision() != revision)
            || prior_terrain.is_some_and(|prior| prior.as_ref() != self.terrain())
        {
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
            if self.terrain().is_none() {
                self.terrain_tools.enabled = false;
            }
        }
        let lighting_history = prior_lighting.is_some_and(
            |(hdr, lights, shadows, fog, height_fog, bloom, grade, ao)| {
                hdr.as_ref() != self.hdr()
                    || lights.as_deref() != self.local_lights()
                    || shadows != self.shadow_cascades()
                    || fog != self.fog()
                    || height_fog != self.height_fog()
                    || bloom != self.bloom()
                    || grade != self.grade()
                    || ao != self.ambient_occlusion()
            },
        );
        if (lighting_edit && self.session.revision() != revision) || lighting_history {
            self.hdr_draft = lighting::Draft::default();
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
        self.status = format!("{} · edit applied", self.selected);
        Ok(())
    }

    fn physics_preview_state(&self) -> Option<PhysicsPreviewState> {
        let scene = lighting::scene(&self.session, &self.selected)?;
        let hinges = scene.physics_hinges()?;
        Some(PhysicsPreviewState {
            colliders: (0..hinges.body_count)
                .filter_map(|body| scene.physics_collider(body))
                .collect(),
            hinges: hinges.joints.to_vec(),
            constraints: scene.physics_constraints()?.constraints.to_vec(),
        })
    }

    fn invalidate_motion_history(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.reset_motion_history();
        }
    }

    fn update_preview(&mut self) {
        let changed = std::mem::take(&mut self.preview_pending);
        if !changed && self.temporal_refinement == 0 {
            return;
        }
        let mode = self.preview_motion_mode();
        let ascii = self.viewport_ascii_source();
        let camera = self
            .preview_scene_camera()
            .and_then(|view| zeph_render::EditorCamera::from_pose(view.pose).ok())
            .or_else(|| self.navigation.camera(&self.selected))
            .or_else(|| {
                self.camera_scene()
                    .filter(|scene| scene.cameras.play.is_some())
                    .map(zeph_render::EditorCamera::for_scene)
            });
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
        let capture_projection = self.construction_grid_requested();
        let logical_extent = self.preview_extent();
        let render_extent = self.preview_render_extent(logical_extent);
        let result = (|| {
            let state = self
                .render_state
                .as_ref()
                .context("eframe wgpu render state unavailable")?;
            let preview = match &mut self.preview {
                Some(preview) => {
                    preview.set_anti_aliasing(state, self.anti_aliasing)?;
                    preview
                }
                slot @ None => {
                    slot.insert(Preview::for_egui(state, self.anti_aliasing, render_extent)?)
                }
            };
            preview.set_extents(state, render_extent, logical_extent)?;
            preview.set_ascii_source(ascii)?;
            preview.set_motion_mode(mode);
            preview.prepare_sample(sample.map(|(id, _)| id));
            let project = self.session.project();
            if let Some(session) = &mut self.play.session {
                session.renderer.set_collider_debug(self.collider_view);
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
            }
            if project.scenes[index].is_lighting()
                && let Some(view) = self.lighting_preview
            {
                preview.set_lighting_view(view)?;
            }
            preview.set_ui_preview(ui_preview)?;
            preview.set_collider_view(self.collider_view);
            preview.capture_viewport_projection(capture_projection);
            if let Some(camera) = camera {
                preview.render_with_camera(project, index, Some(&camera))
            } else {
                preview.render(project, index)
            }
        })();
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
            if self.play.active() {
                self.fail_play();
            }
            self.error = Some(format!("Preview: {error:#}"));
        }
    }

    fn project_header(&self, ui: &mut egui::Ui, viewport_focused: bool) -> bool {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Zeph3D")
                    .size(theme::BRAND_SIZE)
                    .strong()
                    .color(ACCENT),
            );
            ui.separator();
            let title = &self.session.project().title;
            ui.add(
                egui::Label::new(
                    RichText::new(title)
                        .size(theme::PROJECT_TITLE_SIZE)
                        .strong(),
                )
                .truncate(),
            )
            .on_hover_text(title);
            if self.session.is_dirty() {
                ui.colored_label(theme::UNSAVED, "Unsaved");
            }
            if self.session.has_active_transaction() {
                ui.colored_label(theme::EDITING, "Editing");
            }
            match self.play.mode() {
                play::Mode::Playing => {
                    ui.colored_label(theme::PLAY, "Playing");
                }
                play::Mode::Paused => {
                    ui.colored_label(theme::PLAY, "Play paused");
                }
                play::Mode::Editing => {}
            }
            if viewport_focused || self.navigation.focused(ui.ctx()) {
                ui.colored_label(theme::FOCUS, "Focused viewport");
            }
            self.error.as_deref().is_some_and(|error| {
                ui.small_button(RichText::new("Error").color(ERROR))
                    .on_hover_text(error)
                    .clicked()
            })
        })
        .inner
    }

    fn hierarchy(&mut self, ui: &mut egui::Ui) {
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let result = match self.entities.browser(ui, &self.selected, scene) {
                Some(HierarchyAction::Edit(command)) => {
                    let reparenting =
                        matches!(command.as_ref(), EditCommand::ReparentEntity { .. });
                    self.execute(*command);
                    if reparenting && let Some(message) = &self.error {
                        EntityEditor::report_drop_error(ui, &self.selected, message.clone());
                    }
                    Ok(())
                }
                Some(HierarchyAction::Copy(entity)) => {
                    self.copy_branches_to_clipboard(ui.ctx(), Some(&[entity]))
                }
                Some(HierarchyAction::PasteAtRoot) => self.start_action(actions::PASTE, ui.ctx()),
                None => Ok(()),
            };
            if let Err(error) = result {
                self.error = Some(format!("{error:#}"));
            }
        } else {
            if self.can_convert_selected_demo() {
                ui.weak("This scene generates its objects. Convert it to edit them individually.");
                self.tool_action(ui, actions::CONVERT_DEMO_GEOMETRY, None);
            } else {
                ui.weak("This scene generates its objects during preview. Move, Rotate, and Scale act on authored entities.");
            }
        }
    }

    fn diagnostics(&mut self, ui: &mut egui::Ui) {
        if let Some(preview) = &self.preview
            && self.preview_ready
            && self.anti_aliasing != preview.anti_aliasing()
        {
            ui.colored_label(theme::WARNING, "MSAA 4× unavailable on this device");
        }
        self.profiler.show_console(
            ui,
            self.preview.as_ref().map(|preview| preview.adapter_name()),
        );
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
    document::install_copy(path, &session.manifest_json()?)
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
