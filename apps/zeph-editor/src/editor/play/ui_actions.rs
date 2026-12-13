use anyhow::{Context, Result};
use serde_json::{Value, json};
use zeph_render::{SaveSlotAction, SceneUiAction};
use zeph_ui::menu::Command as MenuCommand;

use super::{Editor, Session};

impl Session {
    pub(super) fn allow_scene_actions(&mut self) -> Result<()> {
        let Some(menu) = self.renderer.menu_mut() else {
            return Ok(());
        };
        let mut allowed = Vec::new();
        menu.ui().document().visit_host_actions(|_, layer, id| {
            if SceneUiAction::from_id(id.as_str()).is_some_and(|action| action.available_on(layer))
                || SaveSlotAction::from_id(id.as_str())
                    .is_some_and(|action| action.available_on(layer))
            {
                allowed.push(id.clone());
            }
            Ok(())
        })?;
        menu.allow_host_actions(allowed);
        Ok(())
    }
}

impl Editor {
    pub(super) fn handle_play_scene_action(&mut self) -> Result<bool> {
        let Some(session) = self.play.session.as_mut() else {
            return Ok(false);
        };
        let Some(menu) = session.renderer.menu_mut() else {
            return Ok(false);
        };
        self.play.audio.collect_cues(self.session.project(), menu);
        let current = menu.ui().layer();
        // Consume all scene actions for this input batch, including inactive-page actions.
        let mut next = None;
        for (source, id) in menu.drain_host_actions_matching(|id| {
            SceneUiAction::from_id(id.as_str()).is_some()
                || SaveSlotAction::from_id(id.as_str()).is_some()
        }) {
            if next.is_none()
                && (SceneUiAction::active(id.as_str(), source, current).is_some()
                    || SaveSlotAction::active(id.as_str(), source, current).is_some())
            {
                next = Some(id);
            }
        }
        if let Some(action) = next
            .as_ref()
            .and_then(|id| SaveSlotAction::from_id(id.as_str()))
        {
            let root = self
                .play
                .save_directory
                .as_deref()
                .context("Play save directory is unavailable")?;
            session
                .renderer
                .apply_save_slot(self.session.project(), root, action)?;
            self.status = match action {
                SaveSlotAction::Save(slot) => format!("Saved slot {slot}"),
                SaveSlotAction::Load(slot) => format!("Loaded slot {slot}"),
            };
            self.error = None;
            self.preview_pending = true;
            return Ok(false);
        }
        let Some(action) = next
            .as_ref()
            .and_then(|id| SceneUiAction::from_id(id.as_str()))
        else {
            return Ok(false);
        };
        let project = self.session.project();
        if let Some(index) = action.destination(project, session.renderer.scene_index())? {
            let status = format!("Playing {}", project.scenes[index].title);
            let mut next = Session::new(project, index, session.ui_test)?;
            next.renderer.continue_gameplay_from(&session.renderer);
            next.allow_scene_actions()?;
            next.paused = session.paused;
            next.view_focus = std::mem::take(&mut session.view_focus);
            self.install_play_session(next);
            self.status = status;
        } else {
            self.stop_play(true)?;
        }
        Ok(true)
    }

    pub(in crate::editor) fn runtime_ui_command(&mut self, command: MenuCommand) -> Result<Value> {
        let session = self
            .play
            .session
            .as_mut()
            .context("Start Play in a runtime UI scene")?;
        let dimensions = session.dimensions();
        let menu = session
            .renderer
            .menu_mut()
            .context("This scene has no runtime UI")?;
        menu.layout(dimensions, [0.0; 4])?;
        let was_paused = menu.is_paused();
        let handled = menu.command(command)?;
        if let Some(input) = &mut session.input {
            input.sync_menu(menu)?;
        }
        if was_paused != menu.is_paused() {
            session.clock = None;
            session.remainder = 0;
        }
        self.preview_pending = true;
        session.renderer.dispatch_gameplay_ui_actions()?;
        session.collect_menu_input();
        self.handle_play_scene_action()?;
        let state = self
            .play
            .session
            .as_ref()
            .and_then(|play| play.renderer.menu())
            .map(|menu| menu.snapshot());
        self.sync_play_audio();
        Ok(json!({"handled": handled, "state": state}))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use eframe::egui;
    use zeph_render::editing::EditSession;
    use zeph_ui::Layer;

    use super::*;
    use crate::editor::play::Command;
    use crate::preview::PreviewSettings;

    #[test]
    fn ui_test_focuses_the_game_view_once_for_keyboard_navigation() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut editor = Editor::from_session(EditSession::load(&path)?, &path, None);
        editor.select("title-screen".into());
        editor.set_ui_preview(Some(PreviewSettings {
            layer: Layer::Pause,
            ..PreviewSettings::default()
        }))?;
        editor.change_play(Command::StartUiTest)?;
        editor.use_synthetic_game_input();

        let ctx = egui::Context::default();
        let frame = |editor: &mut Editor, focus_outside, events| {
            let mut result = Ok(());
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let outside = ui.button("Editor control");
                    if focus_outside {
                        outside.request_focus();
                    }
                    editor.validate_game_input_capture(ui.ctx(), true);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(480.0, 300.0), egui::Sense::hover());
                    let view = editor.viewport_image_response(ui, rect);
                    result = editor
                        .drive_play(ui.ctx())
                        .and_then(|()| editor.game_view_input(ui, &view));
                },
            );
            result
        };
        frame(&mut editor, true, vec![])?;
        assert!(editor.game_input_captured(&ctx));
        frame(&mut editor, false, vec![])?;
        frame(
            &mut editor,
            false,
            vec![egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: Some(egui::Key::ArrowDown),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        )?;
        frame(&mut editor, false, vec![])?;
        assert_eq!(editor.inspect_runtime_ui()?["state"]["focus"], 5);

        frame(&mut editor, true, vec![])?;
        assert!(!editor.game_input_captured(&ctx));
        frame(&mut editor, false, vec![])?;
        assert!(!editor.game_input_captured(&ctx));
        Ok(())
    }
}
