use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Pos2, Rect, RichText};
use zeph_render::{AuthoredPickFrame, EntityScene};
use zeph_rhi::AntiAliasing;

use super::{Editor, PreviewRestart, entities::EntityEditor, scene_entities, terrain::BrushMode};
use crate::preview::{MotionMode, Preview, SIZE};
use gesture::Gesture;
#[cfg(test)]
use gesture::GesturePreview;

mod asset_drop;
mod camera_monitor;
mod collider_2d;
mod gesture;
mod gizmo;
mod grid;
mod light_guide;
mod orientation;
mod overlap;
mod player_guide;
mod pointer_area;
mod resolution;
mod tool_icons;
mod transform;

pub(super) use resolution::{AdaptiveResolution, ResolutionMode, reduced_extent};
pub(super) use transform::{
    SnapSettings, TransformOperation, TransformPivot, TransformSettings, TransformSpace,
    TransformTool,
};

pub(super) fn viewport_input_available(input: &egui::InputState) -> bool {
    input.focused
        && input.viewport().minimized != Some(true)
        && !input.viewport().close_requested()
        && !input.events.contains(&egui::Event::WindowFocused(false))
}

#[derive(Clone, Copy)]
pub(super) enum IndexedPreviewUpdate {
    Move,
    Deform { finish: bool },
}

#[derive(Default)]
pub(super) struct Tools {
    settings: TransformSettings,
    target: Option<SelectionTarget>,
    gesture: Option<Gesture>,
    pub(super) pending_indexed_update: Option<IndexedPreviewUpdate>,
    pub(super) inspector_requested_by_pick: bool,
    overlap: Option<overlap::Selection>,
    asset_placement: asset_drop::Guide,
    model_placement_notice: Option<asset_drop::ModelPlacementNotice>,
    #[cfg(windows)]
    window: Option<isize>,
}

impl Tools {
    pub(super) fn use_transform_rebuild(&mut self) {
        if let Some(gesture) = &mut self.gesture {
            gesture.preview = gesture::GesturePreview::Rebuild;
        }
    }
}

struct SelectionTarget {
    scene: String,
    revision: u64,
    active: String,
    members: Vec<String>,
    settings: TransformSettings,
    authored: transform::Target,
}

impl SelectionTarget {
    fn matches(&self, entities: &EntityEditor) -> bool {
        entities.selected() == Some(self.active.as_str())
            && entities
                .selected_ids()
                .eq(self.members.iter().map(String::as_str))
    }
}

impl Editor {
    #[cfg(windows)]
    pub(super) fn set_viewport_window(&mut self, frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        self.viewport_tools.window = frame.window_handle().ok().and_then(|handle| {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                Some(handle.hwnd.get())
            } else {
                None
            }
        });
    }

    #[cfg(windows)]
    pub(super) fn confine_edit_cursor(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Option<super::navigation::cursor::VisibleClip> {
        super::navigation::cursor::VisibleClip::start(
            self.viewport_tools.window?,
            response.interact_rect,
            ui.pixels_per_point(),
        )
    }

    pub(super) fn has_gesture(&self) -> bool {
        self.viewport_tools.gesture.is_some()
            || self.inspector_drag
            || self.terrain_tools.capturing()
    }

    pub(super) fn set_move_tool(&mut self, enabled: bool, local: bool) -> Result<()> {
        self.set_transform_settings(TransformSettings {
            tool: if enabled {
                TransformTool::Move
            } else {
                TransformTool::Select
            },
            space: if local {
                TransformSpace::Local
            } else {
                TransformSpace::World
            },
            ..self.transform_settings()
        })
    }

    pub(super) fn transform_settings(&self) -> TransformSettings {
        self.viewport_tools.settings
    }

    pub(super) fn set_transform_settings(&mut self, settings: TransformSettings) -> Result<()> {
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        settings.validate()?;
        self.terrain_tools.enabled = false;
        self.viewport_tools.settings = settings;
        Ok(())
    }

    pub(super) fn transform_tools_enabled(&self) -> bool {
        !self.play.active()
            && !self.session.has_active_transaction()
            && !self.terrain_tools.capturing()
            && !self.showing_recipe_preview()
            && self.runtime_ui_preview().is_none()
            && scene_entities(&self.session, &self.selected).is_some()
    }

    pub(super) fn apply_selection_transform(
        &mut self,
        operation: TransformOperation,
    ) -> Result<bool> {
        self.apply_entity_transform(None, operation)
    }

    pub(super) fn apply_entity_transform(
        &mut self,
        entity: Option<&str>,
        operation: TransformOperation,
    ) -> Result<bool> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "An edit transaction is active"
        );
        let target = if let Some(id) = entity {
            self.transform_target(id.to_owned(), vec![id.to_owned()])?
        } else {
            self.selection_target()?
        };
        let edit = target.authored.prepare(operation, target.settings.snap)?;
        let commands = target.authored.commands(&target.scene, edit)?;
        self.session.begin_transaction()?;
        if let Err(error) = self.session.preview_transaction(commands) {
            self.session.cancel_transaction()?;
            return Err(error);
        }
        let changed = self.session.commit_transaction()?;
        if changed {
            self.invalidate_transform_preview();
            self.transform_committed(operation.tool());
        }
        Ok(changed)
    }

    pub(super) fn step_preview(&mut self) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        ensure!(self.preview_ready, "Stepping requires the live viewport");
        self.preview.as_mut().context("No scene preview")?.step()?;
        self.preview_pending = true;
        Ok(())
    }

    pub(super) fn reset_preview(&mut self) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        self.restart_preview = Some(PreviewRestart::Reset);
        self.preview_pending = true;
        self.error = None;
        Ok(())
    }

    pub(super) fn set_motion_vectors(&mut self, enabled: bool) {
        if self.motion_vectors != enabled {
            self.motion_vectors = enabled;
            self.update_motion_mode();
        }
    }

    pub(super) fn set_temporal_aa(&mut self, enabled: bool) {
        if self.temporal_aa != enabled {
            self.temporal_aa = enabled;
            self.update_motion_mode();
        }
    }

    pub(super) fn preview_motion_mode(&self) -> Option<MotionMode> {
        if self.viewport_ascii_source().is_some() {
            None
        } else if self.motion_vectors {
            Some(MotionMode::Vectors)
        } else {
            (self.temporal_aa && !self.lightweight_preview_active()).then_some(MotionMode::Temporal)
        }
    }

    pub(super) fn active_scene_renderer(&self) -> Option<&zeph_render::SceneRenderer> {
        self.play
            .session
            .as_ref()
            .map(|session| &session.renderer)
            .or_else(|| self.preview.as_ref().and_then(Preview::scene_renderer))
    }

    pub(super) fn mesh_lod_reports(&self) -> impl Iterator<Item = zeph_render::MeshLodReport<'_>> {
        self.active_scene_renderer()
            .into_iter()
            .flat_map(zeph_render::SceneRenderer::mesh_lod_reports)
    }

    pub(super) fn update_motion_mode(&mut self) {
        let mode = self.preview_motion_mode();
        if let Some(preview) = &mut self.preview {
            preview.set_motion_mode(mode);
        }
        self.temporal_refinement = 0;
        self.preview_pending = true;
    }

    fn motion_status(&self) -> Option<&'static str> {
        if let Some(source) = self.viewport_ascii_source() {
            return Some(match source {
                zeph_rhi::ascii::Source::Color => "ASCII color",
                zeph_rhi::ascii::Source::Depth => "ASCII depth",
                zeph_rhi::ascii::Source::Contour => "ASCII contour",
            });
        }
        Some(match self.preview_motion_mode()? {
            MotionMode::Vectors => match self.preview.as_ref().and_then(Preview::motion_report) {
                Some(report) if report.continuous => "Motion vectors",
                Some(_) => "Motion vectors, history reset",
                None => "Motion vectors unavailable",
            },
            MotionMode::Temporal => match self.preview.as_ref().and_then(Preview::temporal_samples)
            {
                Some(_) if self.temporal_refinement > 0 => "Temporal AA, refining",
                Some(_) => "Temporal AA",
                None => "Temporal AA unavailable",
            },
        })
    }

    pub(super) fn viewport(&mut self, ui: &mut egui::Ui) {
        self.viewport_toolbar(ui);
        ui.add_space(6.0);
        self.update_viewport_resolution(ui);
        self.prepare_camera_monitor(ui);
        if self.preview_ready
            && self.entity_guide_requested()
            && self
                .preview
                .as_ref()
                .and_then(Preview::captured_viewport_projection)
                .is_none()
        {
            self.preview_pending = true;
        }
        let ready = self.preview_ready;
        let drag_in_progress =
            ready && (self.viewport_tools.gesture.is_some() || self.terrain_tools.sculpting());
        let particle_due = self.schedule_particle_preview(ui.ctx(), self.has_gesture());
        let early_update = !drag_in_progress
            && (self.preview_pending
                || self.temporal_refinement > 0
                || self.camera_monitor_due()
                || particle_due);
        if early_update {
            self.update_preview();
        }
        if self.runtime_ui_preview().is_some() {
            self.render_ui_design_canvas(ui);
            return;
        }
        let extent = self.preview_extent();
        let response = ui
            .centered_and_justified(|ui| {
                if let Some(preview) = self.preview.as_ref().filter(|_| self.preview_ready) {
                    let available = ui.available_size();
                    let size = egui::vec2(extent.width as f32, extent.height as f32);
                    let scale = (available.x / size.x).min(available.y / size.y).max(0.0);
                    let (rect, _) = ui.allocate_exact_size(size * scale, egui::Sense::hover());
                    egui::Image::new((preview.texture_id(), size * scale)).paint_at(ui, rect);
                    Some(ui.interact(
                        rect,
                        ui.make_persistent_id("scene-image"),
                        egui::Sense::click_and_drag(),
                    ))
                } else {
                    ui.weak("Scene preview unavailable");
                    None
                }
            })
            .inner;
        if let Some(response) = response.as_ref().filter(|_| !self.preview_pending) {
            self.draw_construction_grid(ui, response.rect);
        }
        if let Some(label) = self.motion_status()
            && let Some(response) = &response
        {
            ui.painter().with_clip_rect(response.rect).text(
                response.rect.left_top() + egui::vec2(8.0, 8.0),
                egui::Align2::LEFT_TOP,
                label,
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().text_color(),
            );
        }
        if let Some(response) = response.as_ref().filter(|_| !self.preview_pending) {
            self.draw_camera_guide(ui, response.rect);
            self.draw_light_guide(ui, response.rect);
            self.draw_character_guide(ui, response.rect);
            self.draw_collider_2d(ui, response.rect);
            self.draw_pointer_area(ui, response.rect);
            self.draw_bone_trigger(ui, response.rect);
        }
        let orientation_owns_pointer = response
            .as_ref()
            .is_some_and(|response| self.viewport_orientation(ui, response));
        let monitor_owns_pointer = response
            .as_ref()
            .is_some_and(|response| self.show_camera_monitor(ui, response));
        if let Some(response) = &response {
            self.draw_model_import_status(ui, response.rect);
        }
        if !(orientation_owns_pointer || monitor_owns_pointer) {
            if let Some(response) = response.filter(|_| {
                drag_in_progress
                    || self.navigation.capturing()
                    || self.game_camera_dragging()
                    || !self.preview_pending
            }) {
                if let Err(error) = self.interact_in_viewport(ui, &response) {
                    self.cancel_gesture();
                    self.cancel_ui_canvas_drag();
                    self.cancel_game_camera_drag();
                    self.error = Some(format!("Viewport: {error:#}"));
                }
            } else {
                self.cancel_gesture();
                self.cancel_ui_canvas_drag();
                self.navigation.abandon_capture();
                self.cancel_game_camera_drag();
            }
        }
        if drag_in_progress
            || (!early_update
                && (self.viewport_tools.gesture.is_some() || self.terrain_tools.sculpting()))
        {
            self.update_preview();
        }
        if self.preview_ready != ready {
            ui.ctx().request_repaint();
        }
        self.schedule_camera_monitor(ui);
    }

    fn viewport_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            if self.ui_canvas_toolbar(ui) {
                return;
            }
            if let Some(session) = &self.play.session {
                ui.heading(&self.session.project().scenes[session.scene].title);
                ui.label(
                    RichText::new(format!("Play tick {}", session.tick))
                        .monospace()
                        .color(super::theme::play(ui)),
                );
                let paused = self.play.mode() == super::play::Mode::Paused;
                self.tool_action(
                    ui,
                    super::actions::PLAY_PAUSE,
                    Some(if paused { "Resume" } else { "Pause" }),
                );
                self.tool_action(ui, super::actions::PLAY_STEP, Some("Step"));
                self.tool_action(ui, super::actions::PLAY_STOP, Some("Stop"));
                self.play_audio_toolbar(ui);
                self.viewport_display_control(ui);
                if !paused
                    && self
                        .play
                        .session
                        .as_ref()
                        .is_some_and(|play| play.input.is_some())
                    && !self.game_input_captured(ui.ctx())
                {
                    ui.weak("Click the game view to control it.");
                }
                if paused {
                    self.tool_action(
                        ui,
                        super::actions::APPLY_PLAY_POSITIONS,
                        Some("Apply Positions"),
                    );
                }
                return;
            }
            ui.heading("Viewport");
            self.construction_grid_toggle(ui);
            let tick = self.preview.as_ref().map_or(0, Preview::tick);
            ui.label(
                RichText::new(format!("Tick {tick}"))
                    .monospace()
                    .color(ui.visuals().weak_text_color()),
            );
            if self.showing_recipe_preview() {
                ui.label("Recipe preview");
                if ui.button("Apply").clicked()
                    && let Err(error) = self.apply_recipe_preview()
                {
                    self.error = Some(format!("Recipe: {error:#}"));
                }
                if ui.button("Cancel").clicked() {
                    self.clear_recipe_preview();
                }
                return;
            }
            let editing = self.session.has_active_transaction();
            ui.add_enabled_ui(!editing, |ui| self.viewport_camera_controls(ui));
            self.camera_monitor_toggle(ui);
            ui.add_enabled_ui(self.transform_tools_enabled(), |ui| {
                self.transform_controls(ui);
            });
            if ui
                .add_enabled(self.preview_ready && !editing, egui::Button::new("Step"))
                .clicked()
                && let Err(error) = self.step_preview()
            {
                self.error = Some(format!("{error:#}"));
            }
            let reset_label = if self.preview_ready { "Reset" } else { "Retry" };
            if ui
                .add_enabled(!editing, egui::Button::new(reset_label))
                .clicked()
                && let Err(error) = self.reset_preview()
            {
                self.error = Some(format!("{error:#}"));
            }
            let mut selected_aa = self.anti_aliasing;
            let mut temporal = self.temporal_aa;
            ui.add_enabled_ui(!editing, |ui| {
                egui::ComboBox::from_id_salt("viewport-anti-aliasing")
                    .selected_text(if self.lightweight_preview_active() {
                        "AA Off (reduced preview)"
                    } else if temporal && self.viewport_ascii_source().is_some() {
                        "TAA (paused)"
                    } else if temporal {
                        "TAA"
                    } else {
                        anti_aliasing_label(selected_aa)
                    })
                    .show_ui(ui, |ui| {
                        for mode in AntiAliasing::SPATIAL {
                            if ui
                                .selectable_label(
                                    !temporal && selected_aa == mode,
                                    anti_aliasing_label(mode),
                                )
                                .clicked()
                            {
                                selected_aa = mode;
                                temporal = false;
                                ui.close();
                            }
                        }
                        if ui.selectable_label(temporal, "Temporal AA").clicked() {
                            temporal = true;
                            ui.close();
                        }
                    });
            });
            if self.anti_aliasing != selected_aa
                && let Err(error) = self.set_workspace_aa(selected_aa)
            {
                self.error = Some(format!("{error:#}"));
            } else {
                self.set_temporal_aa(temporal);
            }
            ui.add_enabled_ui(!editing, |ui| self.viewport_preview_options(ui));
            self.tool_action(ui, super::actions::PLAY_START, None);
            if let Some(lod) = self
                .mesh_lod_reports()
                .find(|lod| lod.entity == self.entities.selected())
            {
                ui.label(format!("LOD {}, {} triangles", lod.level, lod.triangles))
                    .on_hover_text(format!("Full detail uses {} triangles", lod.base_triangles));
            }
        });
    }

    fn viewport_preview_options(&mut self, ui: &mut egui::Ui) {
        let preferences = self.extensions.current();
        let mut lightweight = preferences.lightweight_preview;
        let mut fast_drag = preferences.fast_indexed_drag();
        let mut placement = !preferences.hide_asset_drop_preview;
        ui.menu_button("Preview", |ui| {
            ui.label("Viewport quality");
            let scene = ui.radio_value(&mut lightweight, false, "Scene quality");
            let reduced = ui.radio_value(&mut lightweight, true, "Reduced resolution")
                .on_hover_text("Use a smaller render target and skip anti-aliasing while editing");
            ui.separator();
            let drag = ui.checkbox(&mut fast_drag, "Guide-only dragging")
                .on_hover_text("Update the guide and Inspector during Move, Rotate, and Scale. Apply the scene view on release.");
            let marker = ui.checkbox(&mut placement, "Asset placement preview");
            if (scene.changed() || reduced.changed() || drag.changed() || marker.changed())
                && let Err(error) = self.set_workspace_preview_options(lightweight, fast_drag, placement)
            {
                self.error = Some(format!("Viewport preferences: {error:#}"));
            }
        });
    }

    fn transform_controls(&mut self, ui: &mut egui::Ui) {
        let current = self.transform_settings();
        let mut settings = current;
        let brush = self.terrain_tools.enabled;
        let sculpt = brush && self.terrain_tools.mode == BrushMode::Sculpt;
        let paint = brush && self.terrain_tools.mode == BrushMode::Paint;
        let mut clicked_transform = false;
        for tool in [
            TransformTool::Select,
            TransformTool::Move,
            TransformTool::Rotate,
            TransformTool::Scale,
        ] {
            let shortcut = self.keymap.shortcut(tool.action());
            if tool_icons::button(ui, tool, !brush && settings.tool == tool, shortcut).clicked() {
                settings.tool = tool;
                clicked_transform = true;
            }
        }
        if self.terrain().is_some() {
            if tool_icons::sculpt_button(ui, sculpt).clicked() {
                if let Err(error) = self.set_terrain_brush(!sculpt, None, None) {
                    self.error = Some(format!("{error:#}"));
                }
                return;
            }
            if ui
                .selectable_label(paint, "Paint terrain")
                .on_hover_text("Paint a terrain layer. Shift+drag erases paint.")
                .clicked()
            {
                if let Err(error) = self.set_terrain_paint(!paint) {
                    self.error = Some(format!("{error:#}"));
                }
                return;
            }
        } else if self
            .camera_scene()
            .is_some_and(|scene| !scene.supports_physics_2d())
            && ui.button("Add terrain").clicked()
        {
            if let Err(error) = self.add_terrain(true) {
                self.error = Some(format!("Add terrain: {error:#}"));
            }
            return;
        }
        if brush && !clicked_transform {
            self.brush_controls(ui);
            return;
        }
        if settings.tool != TransformTool::Select {
            ui.selectable_value(&mut settings.space, TransformSpace::World, "World");
            ui.selectable_value(&mut settings.space, TransformSpace::Local, "Local");
            if settings.tool == TransformTool::Scale
                && settings.space == TransformSpace::World
                && self
                    .viewport_tools
                    .gesture
                    .as_ref()
                    .map(|gesture| &gesture.target)
                    .or(self.viewport_tools.target.as_ref())
                    .is_some_and(|target| {
                        target.scene == self.selected
                            && target.settings == settings
                            && target.matches(&self.entities)
                            && target.authored.uses_local_scale_gizmo()
                    })
            {
                ui.label("Local scale axes")
                    .on_hover_text("Scaling on world axes would shear the selected object");
            }
            egui::ComboBox::from_id_salt("transform-pivot")
                .selected_text(match settings.pivot {
                    TransformPivot::Active => "Active pivot",
                    TransformPivot::Median => "Median pivot",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut settings.pivot,
                        TransformPivot::Active,
                        "Active entity",
                    );
                    ui.selectable_value(
                        &mut settings.pivot,
                        TransformPivot::Median,
                        "Median of selected roots",
                    );
                });
            ui.menu_button(
                if settings.snap.enabled {
                    "Snap on"
                } else {
                    "Snap off"
                },
                |ui| {
                    snap_controls(ui, &mut settings.snap);
                },
            );
        }
        if (settings != current || sculpt && clicked_transform)
            && let Err(error) = self.set_transform_settings(settings)
        {
            self.error = Some(format!("{error:#}"));
        }
    }

    fn interact_in_viewport(&mut self, ui: &mut egui::Ui, response: &egui::Response) -> Result<()> {
        let rect = response.rect;
        if self.play.active() {
            return self.game_view_input(ui, response);
        }
        if self.showing_recipe_preview() {
            self.interact_navigation(ui, response)?;
            return Ok(());
        }
        if self.terrain_tools.capturing() {
            if self.terrain_brush_available(ui, response) {
                self.interact_terrain_brush(ui, response)?;
            }
            return Ok(());
        }
        if self.interact_model_file_drop(ui, response)?
            || self.interact_prefab_drop(ui, response)?
            || self.interact_asset_drop(ui, response)?
            || self.interact_navigation(ui, response)?
        {
            return Ok(());
        }
        if self.interact_overlapping_selection(ui, response) {
            return Ok(());
        }
        let view = self
            .preview
            .as_ref()
            .and_then(Preview::authored_pick_frame)
            .map(|frame| gizmo::View::new(rect, frame.view().clip_from_world()));
        if self.viewport_tools.gesture.is_some() {
            if let Some(view) = view {
                self.update_gesture(ui, response, view)?;
                if let Some(gesture) = &self.viewport_tools.gesture {
                    if let Some(overlay) = view.overlay(
                        gesture.drag.display_pivot(),
                        gesture.target.authored.gizmo_basis(),
                        gesture.target.settings.tool,
                    ) {
                        let painter = ui.painter().with_clip_rect(rect);
                        if gesture.preview.is_guide_only()
                            && let Some(origin) = view.overlay(
                                gesture.target.authored.pivot,
                                gesture.target.authored.gizmo_basis(),
                                gesture.target.settings.tool,
                            )
                        {
                            overlay.draw_pending_move(&painter, &origin, super::theme::accent(ui));
                        }
                        overlay.draw(&painter, None, Some(&gesture.drag));
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
            } else {
                self.cancel_gesture();
            }
            return Ok(());
        }
        if self.session.has_active_transaction() {
            return Ok(());
        }
        if self.terrain_tools.enabled {
            if self.terrain_brush_available(ui, response) {
                self.interact_terrain_brush(ui, response)?;
            }
            return Ok(());
        }

        let tool = self.transform_settings().tool;
        if let Some(view) = view
            && tool != TransformTool::Select
            && self.entities.selected().is_some()
            && self.bone_trigger_selection_sampled()
            && !self
                .entities
                .selected_ids()
                .any(|id| self.entities.is_hidden(id))
        {
            self.refresh_transform_target()?;
            if self.interact_with_tool(ui, response, view)? {
                return Ok(());
            }
        }
        if response.clicked_by(egui::PointerButton::Primary)
            && let Some(pointer) = response.interact_pointer_pos()
            && let Some(cursor) = render_pixel(rect, pointer)
        {
            self.select_from_viewport(cursor, ui.input(|input| input.modifiers.command));
        }
        Ok(())
    }

    fn select_from_viewport(&mut self, cursor: [f64; 2], additive: bool) {
        let Some(frame) = self.preview.as_ref().and_then(Preview::authored_pick_frame) else {
            return;
        };
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let hit = pick_authored_entity(&frame, scene, cursor);
        self.select_viewport_entity(hit.map(str::to_owned).as_deref(), additive);
    }

    fn select_viewport_entity(&mut self, hit: Option<&str>, additive: bool) {
        if hit.is_none() && additive {
            return;
        }
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        if self
            .entities
            .select_entity(&self.selected, scene, hit, additive)
        {
            self.viewport_tools.inspector_requested_by_pick =
                hit.is_some() && self.entities.selected().is_some();
            self.status =
                hit.map_or_else(|| "Selection cleared".into(), |id| format!("Selected {id}"));
            self.error = None;
        }
    }

    fn refresh_transform_target(&mut self) -> Result<()> {
        let settings = self.transform_settings();
        if self.selection_uses_bone_trigger()
            || self.viewport_tools.target.as_ref().is_none_or(|target| {
                target.scene != self.selected
                    || target.revision != self.session.revision()
                    || target.settings != settings
                    || !target.matches(&self.entities)
            })
        {
            self.viewport_tools.target = Some(self.selection_target()?);
        }
        Ok(())
    }

    fn selection_target(&self) -> Result<SelectionTarget> {
        let active = self
            .entities
            .selected()
            .context("No active entity")?
            .to_owned();
        let members: Vec<_> = self.entities.selected_ids().map(str::to_owned).collect();
        self.transform_target(active, members)
    }

    fn transform_target(&self, active: String, members: Vec<String>) -> Result<SelectionTarget> {
        let scene = scene_entities(&self.session, &self.selected)
            .context("The scene has no authored entities")?;
        ensure!(
            !members.iter().any(|id| scene.editor_state(id).locked),
            "Transform target is locked"
        );
        ensure!(
            !members.iter().any(|id| self.entities.is_hidden(id)),
            "Show the entities before using the transform tool"
        );
        let settings = self.transform_settings();
        let renderer = (!self.preview_pending && self.restart_preview.is_none())
            .then(|| self.preview.as_ref().and_then(Preview::scene_renderer))
            .flatten();
        let authored =
            transform::Target::with_attachments(scene, &active, &members, settings, |id| {
                renderer?.bone_trigger_transform(id)
            })?;
        Ok(SelectionTarget {
            scene: self.selected.clone(),
            revision: self.session.revision(),
            active,
            members,
            settings,
            authored,
        })
    }
}

pub(super) fn pick_authored_entity<'a>(
    frame: &AuthoredPickFrame<'a>,
    scene: &EntityScene,
    cursor: [f64; 2],
) -> Option<&'a str> {
    frame.pick_if(cursor, |id| !scene.editor_state(id).locked)
}

pub(super) fn anti_aliasing_label(mode: AntiAliasing) -> &'static str {
    match mode {
        AntiAliasing::Off => "AA Off",
        AntiAliasing::Msaa4x => "MSAA 4×",
        AntiAliasing::Fxaa => "FXAA",
        AntiAliasing::Taa => "TAA",
    }
}

fn snap_controls(ui: &mut egui::Ui, snap: &mut SnapSettings) {
    ui.checkbox(&mut snap.enabled, "Enable snapping");
    for (label, value, suffix) in [
        ("Move grid", &mut snap.translation, " units"),
        ("Angle step", &mut snap.rotation_degrees, "°"),
        ("Scale step", &mut snap.scale, "×"),
    ] {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(
                egui::DragValue::new(value)
                    .speed(0.02)
                    .range(f32::from_bits(1)..=f32::MAX)
                    .suffix(suffix),
            );
        });
    }
}

pub(super) fn render_pixel(rect: Rect, pointer: Pos2) -> Option<[f64; 2]> {
    if rect.width() <= 0.0
        || rect.height() <= 0.0
        || !rect.contains(pointer)
        || pointer.x >= rect.max.x
        || pointer.y >= rect.max.y
    {
        return None;
    }
    Some([
        f64::from(pointer.x - rect.min.x) / f64::from(rect.width()) * f64::from(SIZE.width),
        f64::from(pointer.y - rect.min.y) / f64::from(rect.height()) * f64::from(SIZE.height),
    ])
}

#[cfg(test)]
mod tests;
