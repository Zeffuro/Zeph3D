use anyhow::{Context, Result};
use eframe::egui::{self, Pos2};

use super::{
    Editor, IndexedPreviewUpdate, Preview, PreviewRestart, SelectionTarget, TransformTool, gizmo,
    viewport_input_available,
};

pub(super) struct Gesture {
    pub(super) target: SelectionTarget,
    pub(super) drag: gizmo::Drag,
    pub(super) last_pointer: Pos2,
    pub(super) preview: GesturePreview,
    #[cfg(windows)]
    cursor_clip: Option<crate::editor::navigation::cursor::VisibleClip>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GesturePreview {
    Rebuild,
    GuideOnly { indexed_move: bool },
    Resident,
    IndexedDeformation,
}

impl GesturePreview {
    pub(super) fn is_guide_only(self) -> bool {
        matches!(self, Self::GuideOnly { .. })
    }

    fn finishes_indexed_move(self) -> bool {
        matches!(
            self,
            Self::Resident | Self::GuideOnly { indexed_move: true }
        )
    }
}

impl Editor {
    fn draw_idle_transform_tool(
        &self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: gizmo::View,
    ) -> Option<gizmo::Overlay> {
        let target = self.viewport_tools.target.as_ref()?;
        let overlay = view.overlay(
            target.authored.pivot,
            target.authored.gizmo_basis(),
            target.settings.tool,
        )?;
        if overlay.draw(
            &ui.painter().with_clip_rect(view.rect),
            response.hover_pos(),
            None,
        ) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        Some(overlay)
    }

    pub(super) fn interact_with_tool(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: gizmo::View,
    ) -> Result<bool> {
        let Some(overlay) = self.draw_idle_transform_tool(ui, response, view) else {
            return Ok(false);
        };
        let target = self
            .viewport_tools
            .target
            .as_ref()
            .context("No transform target")?;
        let tool = target.settings.tool;
        let pivot = target.authored.pivot;
        let basis = target.authored.gizmo_basis();
        if response.drag_started_by(egui::PointerButton::Primary)
            && ui.input(viewport_input_available)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
            && overlay.hits(origin)
        {
            let drag = view
                .begin(pivot, basis, tool, origin)
                .context("The handle has no stable drag constraint from this view")?;
            self.session.begin_transaction()?;
            let preview = match self.begin_transform_preview(tool) {
                Ok(preview) => preview,
                Err(error) => {
                    self.session.cancel_transaction()?;
                    self.invalidate_transform_preview();
                    return Err(error);
                }
            };
            self.viewport_tools.gesture = Some(Gesture {
                #[cfg(windows)]
                cursor_clip: if ui.input(|input| input.pointer.primary_down()) {
                    self.confine_edit_cursor(ui, response)
                } else {
                    None
                },
                target: self.viewport_tools.target.take().expect("transform target"),
                drag,
                last_pointer: origin,
                preview,
            });
            self.update_gesture(ui, response, view)?;
            return Ok(true);
        }
        Ok(response
            .interact_pointer_pos()
            .is_some_and(|pointer| overlay.hits(pointer)))
    }

    pub(super) fn update_gesture(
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
        let (available, canceled, pointer, down) = ui.input(|input| {
            (
                viewport_input_available(input),
                input.key_pressed(egui::Key::Escape),
                input.pointer.interact_pos(),
                input.pointer.primary_down(),
            )
        });
        let released = response.drag_stopped_by(egui::PointerButton::Primary);
        if !available
            || canceled
            || !response.enabled()
            || ui.ctx().any_popup_open()
            || !ui
                .ctx()
                .memory(|memory| memory.allows_interaction(response.layer_id))
            || (!down && !released)
            || gesture.drag.view != view
            || gesture.target.scene != self.selected
            || !gesture.target.matches(&self.entities)
        {
            self.cancel_gesture();
            return Ok(());
        }
        #[cfg(windows)]
        if down && let Some(clip) = &mut gesture.cursor_clip {
            clip.refresh(ui.ctx());
        }
        if self.restart_preview.is_some() {
            gesture.preview = GesturePreview::Rebuild;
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
                {
                    #[cfg(all(test, feature = "profile-spans"))]
                    zeph_profile::scope!("Preview transform edit");
                    self.session.preview_transaction(commands)?;
                }
                gesture.drag.edit = Some(edit);
                match gesture.preview {
                    GesturePreview::Resident => {
                        self.viewport_tools.pending_indexed_update =
                            Some(IndexedPreviewUpdate::Move);
                        self.preview_pending = true;
                    }
                    GesturePreview::IndexedDeformation => {
                        self.viewport_tools.pending_indexed_update =
                            Some(IndexedPreviewUpdate::Deform { finish: false });
                        self.preview_pending = true;
                    }
                    GesturePreview::Rebuild => {
                        self.restart_preview
                            .get_or_insert(PreviewRestart::PreserveTick);
                        self.preview_pending = true;
                    }
                    GesturePreview::GuideOnly { .. } => (),
                }
            }
            gesture.last_pointer = pointer;
        }
        if released {
            #[cfg(all(test, feature = "profile-spans"))]
            zeph_profile::scope!("Complete viewport transform");
            let changed = {
                #[cfg(all(test, feature = "profile-spans"))]
                zeph_profile::scope!("Commit transform edit");
                self.session.commit_transaction()?
            };
            let gesture = self.viewport_tools.gesture.take().expect("active gesture");
            let tool = gesture.target.settings.tool;
            self.finish_transform_preview(
                gesture.preview,
                changed && gesture.preview.is_guide_only(),
            );
            if changed {
                self.transform_committed(tool);
            }
            self.refresh_transform_target()?;
            self.draw_idle_transform_tool(ui, response, view);
        }
        Ok(())
    }

    pub(in crate::editor) fn invalidate_transform_preview(&mut self) {
        self.viewport_tools.pending_indexed_update = None;
        self.restart_preview = Some(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }

    fn finish_transform_preview(&mut self, preview: GesturePreview, refresh: bool) {
        if preview == GesturePreview::IndexedDeformation && self.restart_preview.is_none() {
            if refresh || self.viewport_tools.pending_indexed_update.is_some() {
                self.viewport_tools.pending_indexed_update =
                    Some(IndexedPreviewUpdate::Deform { finish: true });
                self.preview_pending = true;
            } else if let Some(renderer) =
                self.preview.as_mut().and_then(Preview::scene_renderer_mut)
            {
                renderer.end_indexed_deformation();
            }
            return;
        }
        if preview.finishes_indexed_move() && self.restart_preview.is_none() {
            let project = self.session.project();
            if self
                .preview
                .as_mut()
                .is_some_and(|preview| preview.update_indexed_translation(project, true).is_ok())
            {
                self.viewport_tools.pending_indexed_update = None;
                self.preview_pending |= refresh || preview == GesturePreview::Resident;
                return;
            }
        }
        if preview.finishes_indexed_move() || refresh {
            self.invalidate_transform_preview();
        }
    }

    fn begin_transform_preview(&mut self, tool: TransformTool) -> Result<GesturePreview> {
        if self.restart_preview.is_some() || self.selection_uses_bone_trigger() {
            return Ok(GesturePreview::Rebuild);
        }
        let guide_only = self.extensions.current().fast_indexed_drag();
        if tool == TransformTool::Select
            || (guide_only && tool != TransformTool::Move)
            || !self
                .active_scene_renderer()
                .is_some_and(zeph_render::SceneRenderer::uses_indexed_entities)
        {
            return Ok(if guide_only {
                GesturePreview::GuideOnly {
                    indexed_move: false,
                }
            } else {
                GesturePreview::Rebuild
            });
        }
        let target = self
            .viewport_tools
            .target
            .as_ref()
            .context("No transform target")?;
        let roots: Vec<_> = target.authored.root_ids().collect();
        let renderer = self
            .preview
            .as_mut()
            .and_then(Preview::scene_renderer_mut)
            .context("No scene preview")?;
        let project = self.session.project();
        if matches!(tool, TransformTool::Rotate | TransformTool::Scale) {
            return Ok(
                if renderer
                    .begin_indexed_deformation(project, &roots)
                    .unwrap_or(false)
                {
                    GesturePreview::IndexedDeformation
                } else {
                    GesturePreview::Rebuild
                },
            );
        }
        let initialized = renderer.begin_indexed_translation(project, &roots);
        if guide_only {
            Ok(GesturePreview::GuideOnly {
                indexed_move: initialized.unwrap_or(false),
            })
        } else if initialized? {
            Ok(GesturePreview::Resident)
        } else {
            Ok(GesturePreview::Rebuild)
        }
    }

    pub(super) fn transform_committed(&mut self, tool: TransformTool) {
        #[cfg(all(test, feature = "profile-spans"))]
        zeph_profile::scope!("Refresh transform selection");
        self.clear_recipe_preview();
        self.refresh_entities(None);
        self.status = format!("{} applied", tool.label());
        self.error = None;
    }

    pub(in crate::editor) fn cancel_viewport_gesture(&mut self) {
        let Some(gesture) = self.viewport_tools.gesture.take() else {
            return;
        };
        match self.session.cancel_transaction() {
            Ok(()) => {
                let unchanged =
                    gesture.preview.is_guide_only() && gesture.preview.finishes_indexed_move();
                let needs_refresh = gesture.drag.edit.is_some() && !unchanged;
                self.finish_transform_preview(gesture.preview, needs_refresh);
                self.refresh_entities(None);
                self.status = format!("{} canceled", gesture.target.settings.tool.label());
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }
}
