use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Pos2, Rect, RichText};
use zeph_render::{AuthoredPickFrame, EntityScene, editing::EditCommand};
use zeph_rhi::AntiAliasing;

use super::{Editor, MUTED, PreviewRestart, entities::EntityEditor, scene_entities};
use crate::preview::{MotionMode, Preview, SIZE};

mod asset_drop;
mod gizmo;
mod grid;
mod resolution;
mod tool_icons;
mod transform;

pub(super) use resolution::{AdaptiveResolution, ResolutionMode};
pub(super) use transform::{
    SnapSettings, TransformOperation, TransformPivot, TransformSettings, TransformSpace,
    TransformTool,
};

#[derive(Default)]
pub(super) struct Tools {
    settings: TransformSettings,
    target: Option<SelectionTarget>,
    gesture: Option<Gesture>,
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

struct Gesture {
    target: SelectionTarget,
    drag: gizmo::Drag,
    last_pointer: Pos2,
}

impl Editor {
    pub(super) fn has_gesture(&self) -> bool {
        self.viewport_tools.gesture.is_some() || self.inspector_drag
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
            && !self.terrain_tools.enabled
            && !self.showing_recipe_preview()
            && scene_entities(&self.session, &self.selected).is_some()
    }

    pub(super) fn apply_selection_transform(
        &mut self,
        operation: TransformOperation,
    ) -> Result<bool> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "An edit transaction is active"
        );
        let target = self.selection_target()?;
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
            self.temporal_aa.then_some(MotionMode::Temporal)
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
            });
        }
        Some(match self.preview_motion_mode()? {
            MotionMode::Vectors => match self.preview.as_ref().and_then(Preview::motion_report) {
                Some(report) if report.continuous => "Motion vectors",
                Some(_) => "Motion vectors · history reset",
                None => "Motion vectors unavailable",
            },
            MotionMode::Temporal => match self.preview.as_ref().and_then(Preview::temporal_samples)
            {
                Some(_) if self.temporal_refinement > 0 => "Temporal AA · refining",
                Some(_) => "Temporal AA",
                None => "Temporal AA unavailable",
            },
        })
    }

    pub(super) fn viewport(&mut self, ui: &mut egui::Ui) {
        self.viewport_toolbar(ui);
        ui.add_space(6.0);
        self.update_viewport_resolution(ui);
        let ready = self.preview_ready;
        self.update_preview();
        if self.preview_ready != ready {
            ui.ctx().request_repaint();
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
                    ui.label(RichText::new("Scene preview unavailable").color(MUTED));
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
            self.draw_ui_guides(ui, response.rect);
        }
        if let Some(response) = response.filter(|_| !self.preview_pending) {
            if let Err(error) = self.interact_in_viewport(ui, &response) {
                self.cancel_gesture();
                self.error = Some(format!("Viewport: {error:#}"));
            }
        } else {
            self.cancel_gesture();
            self.navigation.abandon_capture();
        }
    }

    fn viewport_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("Viewport");
            if let Some(session) = &self.play.session {
                ui.label(
                    RichText::new(format!("Play tick {}", session.tick))
                        .monospace()
                        .color(super::theme::PLAY),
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
                if paused {
                    self.tool_action(
                        ui,
                        super::actions::APPLY_PLAY_POSITIONS,
                        Some("Apply Positions"),
                    );
                }
                return;
            }
            let tick = self.preview.as_ref().map_or(0, Preview::tick);
            ui.label(
                RichText::new(format!("Tick {tick}"))
                    .monospace()
                    .color(MUTED),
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
            ui.add_enabled_ui(self.transform_tools_enabled(), |ui| {
                self.transform_controls(ui);
            });
            self.terrain_brush_toggle(ui);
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
                    .selected_text(if temporal && self.viewport_ascii_source().is_some() {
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
            self.tool_action(ui, super::actions::PLAY_START, None);
            if let Some(lod) = self
                .mesh_lod_reports()
                .find(|lod| lod.entity == self.entities.selected())
            {
                ui.label(format!("LOD {} · {} triangles", lod.level, lod.triangles))
                    .on_hover_text(format!("Full detail uses {} triangles", lod.base_triangles));
            }
        });
    }

    fn transform_controls(&mut self, ui: &mut egui::Ui) {
        let current = self.transform_settings();
        let mut settings = current;
        for tool in [
            TransformTool::Select,
            TransformTool::Move,
            TransformTool::Rotate,
            TransformTool::Scale,
        ] {
            let shortcut = self.keymap.shortcut(tool.action());
            if tool_icons::button(ui, tool, settings.tool == tool, shortcut).clicked() {
                settings.tool = tool;
            }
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
        if settings != current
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
        if let Some(settings) = self.runtime_ui_preview() {
            if response.clicked()
                && let Some(point) = response.interact_pointer_pos()
            {
                let relative = (point - rect.min) / rect.size();
                let result = self.pick_ui_widget([
                    relative.x * settings.width as f32,
                    relative.y * settings.height as f32,
                ]);
                if let Err(error) = result {
                    self.error = Some(format!("Select widget: {error:#}"));
                }
            }
            return Ok(());
        }
        if self.interact_asset_drop(ui, response)? || self.interact_navigation(ui, response)? {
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
                        overlay.draw(
                            &ui.painter().with_clip_rect(rect),
                            None,
                            Some(&gesture.drag),
                        );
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
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if response.clicked_by(egui::PointerButton::Primary)
                && ui.input(|input| !input.modifiers.alt)
                && !ui.ctx().any_popup_open()
                && let Some(pointer) = response.interact_pointer_pos()
                && let Some(cursor) = render_pixel(rect, pointer)
                && let Some([x, _, z]) = self
                    .preview
                    .as_ref()
                    .and_then(|preview| preview.terrain_hit(cursor))
            {
                self.execute(EditCommand::SculptTerrain {
                    scene: self.selected.clone(),
                    brush: self.terrain_brush([x, z]),
                });
            }
            return Ok(());
        }

        let tool = self.transform_settings().tool;
        if let Some(view) = view
            && tool != TransformTool::Select
            && self.entities.selected().is_some()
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

    fn interact_with_tool(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: gizmo::View,
    ) -> Result<bool> {
        let target = self
            .viewport_tools
            .target
            .as_ref()
            .context("No transform target")?;
        let tool = target.settings.tool;
        let pivot = target.authored.pivot;
        let basis = target.authored.gizmo_basis();
        let Some(overlay) = view.overlay(pivot, basis, tool) else {
            return Ok(false);
        };
        let hover = response.hover_pos();
        if overlay.draw(&ui.painter().with_clip_rect(view.rect), hover, None) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
            && overlay.hits(origin)
        {
            let drag = view
                .begin(pivot, basis, tool, origin)
                .context("The handle has no stable drag constraint from this view")?;
            self.session.begin_transaction()?;
            self.viewport_tools.gesture = Some(Gesture {
                target: self.viewport_tools.target.take().expect("transform target"),
                drag,
                last_pointer: origin,
            });
            self.update_gesture(ui, response, view)?;
            return Ok(true);
        }
        Ok(response
            .interact_pointer_pos()
            .is_some_and(|pointer| overlay.hits(pointer)))
    }

    fn select_from_viewport(&mut self, cursor: [f64; 2], additive: bool) {
        let Some(frame) = self.preview.as_ref().and_then(Preview::authored_pick_frame) else {
            return;
        };
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let hit = pick_authored_entity(&frame, scene, cursor);
        if hit.is_none() && additive {
            return;
        }
        if self
            .entities
            .select_entity(&self.selected, scene, hit, additive)
        {
            self.status =
                hit.map_or_else(|| "Selection cleared".into(), |id| format!("Selected {id}"));
            self.error = None;
        }
    }

    fn refresh_transform_target(&mut self) -> Result<()> {
        let settings = self.transform_settings();
        if self.viewport_tools.target.as_ref().is_none_or(|target| {
            target.scene != self.selected
                || target.revision != self.session.revision()
                || target.settings != settings
                || !target.matches(&self.entities)
        }) {
            self.viewport_tools.target = Some(self.selection_target()?);
        }
        Ok(())
    }

    fn selection_target(&self) -> Result<SelectionTarget> {
        let scene = scene_entities(&self.session, &self.selected)
            .context("The scene has no authored entities")?;
        let active = self
            .entities
            .selected()
            .context("No active entity")?
            .to_owned();
        let members: Vec<_> = self.entities.selected_ids().map(str::to_owned).collect();
        ensure!(
            !members.iter().any(|id| self.entities.is_hidden(id)),
            "Show the selected entities before using the transform tool"
        );
        let settings = self.transform_settings();
        let authored = transform::Target::new(scene, &active, &members, settings)?;
        Ok(SelectionTarget {
            scene: self.selected.clone(),
            revision: self.session.revision(),
            active,
            members,
            settings,
            authored,
        })
    }

    fn update_gesture(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: gizmo::View,
    ) -> Result<()> {
        let gesture = self
            .viewport_tools
            .gesture
            .as_mut()
            .context("No transform gesture")?;
        let (focused, canceled, pointer, down) = ui.input(|input| {
            (
                input.focused,
                input.key_pressed(egui::Key::Escape),
                input.pointer.interact_pos(),
                input.pointer.primary_down(),
            )
        });
        let released = response.drag_stopped_by(egui::PointerButton::Primary);
        if !focused
            || canceled
            || (!down && !released)
            || gesture.drag.view != view
            || gesture.target.scene != self.selected
            || !gesture.target.matches(&self.entities)
        {
            self.cancel_gesture();
            return Ok(());
        }
        let pointer = pointer.context("Lost pointer capture")?;
        if pointer != gesture.last_pointer {
            let operation = gesture
                .drag
                .operation(pointer)
                .context("Pointer moved outside the drag constraint")?;
            let edit = gesture
                .target
                .authored
                .prepare_gizmo(operation, gesture.target.settings.snap)?;
            if gesture
                .drag
                .edit
                .map_or_else(|| !edit.is_identity(), |previous| edit != previous)
            {
                let commands = gesture
                    .target
                    .authored
                    .commands(&gesture.target.scene, edit)?;
                self.session.preview_transaction(commands)?;
                gesture.drag.edit = Some(edit);
                self.restart_preview = Some(PreviewRestart::PreserveTick);
                self.preview_pending = true;
            }
            gesture.last_pointer = pointer;
        }
        if released {
            let tool = gesture.target.settings.tool;
            let changed = self.session.commit_transaction()?;
            self.viewport_tools.gesture = None;
            if changed {
                self.transform_committed(tool);
            }
        }
        Ok(())
    }

    fn invalidate_transform_preview(&mut self) {
        self.restart_preview = Some(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }

    fn transform_committed(&mut self, tool: TransformTool) {
        self.clear_recipe_preview();
        self.refresh_entities(None);
        self.status = format!("{} applied", tool.label());
        self.error = None;
    }

    pub(super) fn cancel_viewport_gesture(&mut self) {
        let Some(gesture) = self.viewport_tools.gesture.take() else {
            return;
        };
        match self.session.cancel_transaction() {
            Ok(()) => {
                if gesture.drag.edit.is_some() {
                    self.invalidate_transform_preview();
                }
                self.refresh_entities(None);
                self.status = format!("{} canceled", gesture.target.settings.tool.label());
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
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

fn render_pixel(rect: Rect, pointer: Pos2) -> Option<[f64; 2]> {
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
