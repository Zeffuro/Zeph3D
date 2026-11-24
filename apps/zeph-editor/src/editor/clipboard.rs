use anyhow::{Result, ensure};
use eframe::egui;
use zeph_render::{EntityClipboard, editing::EditCommand};

use super::{
    Editor,
    actions::{COPY, PASTE},
};

pub(super) fn shortcut(action: &str) -> Option<egui::KeyboardShortcut> {
    let key = match action {
        COPY => egui::Key::C,
        PASTE => egui::Key::V,
        _ => return None,
    };
    Some(egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, key))
}

impl Editor {
    pub(super) fn copy_entities(
        &self,
        scene: Option<&str>,
        ids: Option<&[String]>,
    ) -> Result<EntityClipboard> {
        self.ensure_editing()?;
        let scene = scene.unwrap_or(&self.selected);
        if let Some(ids) = ids {
            return self.session.copy_entities(scene, ids);
        }
        ensure!(
            scene == self.selected,
            "Specify entities to copy from another scene"
        );
        let selection: Vec<_> = self.entities.selected_ids().map(str::to_owned).collect();
        self.session.copy_entities(scene, &selection)
    }

    pub(super) fn copy_to_clipboard(&mut self, ctx: &egui::Context) -> Result<()> {
        ctx.copy_text(self.copy_entities(None, None)?.to_text()?);
        self.status = "Copied entity branches".into();
        self.error = None;
        Ok(())
    }

    pub(super) fn request_entity_paste(&self, ctx: &egui::Context) {
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        ctx.request_repaint();
    }

    pub(super) fn handle_entity_clipboard(&mut self, ctx: &egui::Context) -> bool {
        if self.play.active() {
            return false;
        }
        let command = ctx.input_mut(|input| {
            let index = input
                .events
                .iter()
                .position(|event| matches!(event, egui::Event::Copy | egui::Event::Paste(_)))?;
            Some(input.events.remove(index))
        });
        let result = match command {
            Some(egui::Event::Copy) => self.copy_to_clipboard(ctx),
            Some(egui::Event::Paste(text)) => {
                EntityClipboard::from_text(&text).and_then(|clipboard| {
                    self.invoke_action(
                        PASTE,
                        Some(EditCommand::PasteEntities {
                            scene: self.selected.clone(),
                            parent: None,
                            clipboard: Box::new(clipboard),
                        }),
                    )
                })
            }
            _ => return false,
        };
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
        }
        ctx.request_repaint();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::EditSession;

    use super::*;

    #[test]
    fn focused_text_keeps_its_paste_event_without_editing_the_scene() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube"}]}}]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let payload = editor.copy_entities(None, None)?.to_text()?;
        let context = egui::Context::default();
        let text_id = egui::Id::new("clipboard-test-text");
        let mut value = String::new();
        let _ = context.run_ui(egui::RawInput::default(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut value).id(text_id))
                .request_focus();
        });
        let _ = context.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Paste("ordinary text".into())],
                ..Default::default()
            },
            |ui| {
                ui.add(egui::TextEdit::singleline(&mut value).id(text_id));
                editor.handle_shortcut(ui.ctx());
            },
        );
        assert_eq!(value, "ordinary text");
        assert!(!editor.session.is_dirty());
        assert!(editor.error.is_none());

        context.memory_mut(|memory| memory.surrender_focus(text_id));
        let _ = context.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Paste(payload)],
                ..Default::default()
            },
            |ui| editor.handle_shortcut(ui.ctx()),
        );
        assert!(editor.session.is_dirty(), "{:?}", editor.error);
        assert_eq!(editor.entities.selected(), Some("cube-copy"));
        Ok(())
    }
}
