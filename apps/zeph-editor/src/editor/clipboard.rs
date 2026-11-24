use anyhow::{Result, ensure};
use eframe::egui;
use zeph_render::{EntityClipboard, editing::EditCommand};

use super::{
    Editor,
    actions::{COPY, PASTE},
};

pub(super) struct PasteRequest {
    frame: u64,
    scene: String,
}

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
        self.copy_branches_to_clipboard(ctx, None)
    }

    pub(super) fn copy_branches_to_clipboard(
        &mut self,
        ctx: &egui::Context,
        entities: Option<&[String]>,
    ) -> Result<()> {
        ctx.copy_text(self.copy_entities(None, entities)?.to_text()?);
        self.status = "Copied entity branches".into();
        self.error = None;
        Ok(())
    }

    pub(super) fn request_entity_paste(&mut self, ctx: &egui::Context) {
        self.entity_paste = Some(PasteRequest {
            frame: ctx.cumulative_frame_nr(),
            scene: self.selected.clone(),
        });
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
            Some(egui::Event::Paste(text)) => self.paste_from_clipboard(ctx, &text),
            _ => return false,
        };
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
        }
        ctx.request_repaint();
        true
    }

    fn paste_from_clipboard(&mut self, ctx: &egui::Context, text: &str) -> Result<()> {
        let frame = ctx.cumulative_frame_nr();
        let request = self.entity_paste.take_if(|request| request.frame < frame);
        if let Some(request) = request.filter(|request| request.frame == frame.saturating_sub(1)) {
            ensure!(
                request.scene == self.selected,
                "The scene changed before paste"
            );
        }
        let clipboard = EntityClipboard::from_text(text)?;
        self.invoke_action(
            PASTE,
            Some(EditCommand::PasteEntities {
                scene: self.selected.clone(),
                parent: None,
                clipboard: Box::new(clipboard),
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::EditSession;

    use super::*;

    #[test]
    fn requested_paste_cannot_move_to_the_tab_selected_before_delivery() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[
                {"id":"workshop","title":"Workshop","background":[0,0,0],
                    "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube"}]}},
                {"id":"other","title":"Other","background":[0,0,0],
                    "geometry":{"type":"entities","entities":[]}}
            ]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let payload = editor.copy_entities(None, None)?.to_text()?;
        let context = egui::Context::default();
        let _ = context.run_ui(egui::RawInput::default(), |ui| {
            editor.request_entity_paste(ui.ctx());
        });
        editor.activate_scene_tab("other".into())?;
        let paste = |editor: &mut Editor| {
            let _ = context.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Paste(payload.clone())],
                    ..Default::default()
                },
                |ui| assert!(editor.handle_entity_clipboard(ui.ctx())),
            );
        };
        paste(&mut editor);
        assert_eq!(
            editor.error.as_deref(),
            Some("The scene changed before paste")
        );
        assert!(!editor.session.is_dirty());
        paste(&mut editor);
        assert!(editor.session.is_dirty(), "{:?}", editor.error);
        assert_eq!(editor.entities.selected(), Some("cube"));
        Ok(())
    }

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
