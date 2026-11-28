use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    EntityClipboard,
    editing::{EditCommand, RuntimeUiEdit},
};
use zeph_ui::{Layer, WIDGET_BRANCH_CLIPBOARD_PREFIX, WidgetBranch, WidgetId};

use super::{
    Editor,
    actions::{COPY, PASTE},
};

pub(super) struct PasteRequest {
    frame: u64,
    scene: String,
    widget_destination: Option<(AssetId, Layer, Option<WidgetId>)>,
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
        if self.entities.selected().is_none()
            && let Some(selection) = self.selected_ui_widget()
        {
            return self.copy_widget_branch_to_clipboard(
                ctx,
                selection.document.clone(),
                selection.widget,
            );
        }
        self.copy_branches_to_clipboard(ctx, None)
    }

    pub(super) fn copy_widget_branch(
        &self,
        document: &AssetId,
        widget: WidgetId,
    ) -> Result<WidgetBranch> {
        self.ensure_editing()?;
        let document = self
            .session
            .project()
            .runtime_ui(document)
            .context("The UI document is unavailable")?;
        WidgetBranch::capture(document, widget)
    }

    pub(super) fn copy_widget_branch_to_clipboard(
        &mut self,
        ctx: &egui::Context,
        document: AssetId,
        widget: WidgetId,
    ) -> Result<()> {
        if !self.finish_ui_widget_input(ctx) {
            return Ok(());
        }
        ctx.copy_text(self.copy_widget_branch(&document, widget)?.to_text()?);
        self.status = "Copied widget branch".into();
        self.error = None;
        Ok(())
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
        self.request_paste(ctx, None);
    }

    pub(super) fn request_widget_paste(
        &mut self,
        ctx: &egui::Context,
        document: AssetId,
        page: Layer,
        parent: Option<WidgetId>,
    ) {
        self.request_paste(ctx, Some((document, page, parent)));
    }

    fn request_paste(
        &mut self,
        ctx: &egui::Context,
        widget_destination: Option<(AssetId, Layer, Option<WidgetId>)>,
    ) {
        self.entity_paste = Some(PasteRequest {
            frame: ctx.cumulative_frame_nr(),
            scene: self.selected.clone(),
            widget_destination,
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
        let request = request.filter(|request| request.frame == frame.saturating_sub(1));
        if let Some(request) = &request {
            ensure!(
                request.scene == self.selected,
                "The scene changed before paste"
            );
        }
        let widget_destination = request.and_then(|request| request.widget_destination);
        if widget_destination.is_some() || text.starts_with(WIDGET_BRANCH_CLIPBOARD_PREFIX) {
            let (document, page, parent) = widget_destination
                .or_else(|| self.widget_paste_destination())
                .context("Open UI Design before pasting a widget branch")?;
            let active_document =
                super::ui_authoring::document_for_scene(&self.session, &self.selected)
                    .map(|(id, _)| id)
                    .context("This scene has no Runtime UI")?;
            ensure!(
                active_document == &document,
                "The UI document changed before paste"
            );
            if !self.finish_ui_widget_input(ctx) {
                return Ok(());
            }
            let branch = Box::new(WidgetBranch::from_text(text)?);
            self.apply_ui_panel_edit(
                document,
                RuntimeUiEdit::PasteWidgetBranch {
                    branch,
                    page,
                    parent,
                },
            )?;
            Self::request_ui_inspector(ctx);
            return Ok(());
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
    fn widget_clipboard_targets_the_requested_document_and_container() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Widget Clipboard","default_scene":"first",
            "scenes":[
                {"id":"first","title":"First","background":[0,0,0],"geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube"}]},
                 "runtime_ui":{"document":"ui/first","font":"texture/ui-font"}},
                {"id":"second","title":"Second","background":[0,0,0],"geometry":{"type":"entities","entities":[]},
                 "runtime_ui":{"document":"ui/second","font":"texture/ui-font"}}
            ],
            "runtime_ui_overrides":{
                "ui/first":{"schema_version":3,"nodes":[{"id":7,"kind":{"type":"label"},"text":"Copied"}]},
                "ui/second":{"schema_version":3,"nodes":[{"id":8,"kind":{"type":"panel"}}]}
            }
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let first = AssetId::parse("ui/first")?;
        let second = AssetId::parse("ui/second")?;
        let payload = editor.copy_widget_branch(&first, 7)?.to_text()?;
        editor.activate_scene_tab("second".into())?;
        let context = egui::Context::default();
        let request = |editor: &mut Editor| {
            let _ = context.run_ui(egui::RawInput::default(), |ui| {
                editor.request_widget_paste(ui.ctx(), second.clone(), Layer::Hud, Some(8));
            });
        };
        let paste = |editor: &mut Editor| {
            let _ = context.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Paste(payload.clone())],
                    ..Default::default()
                },
                |ui| assert!(editor.handle_entity_clipboard(ui.ctx())),
            );
        };
        request(&mut editor);
        editor.activate_scene_tab("first".into())?;
        paste(&mut editor);
        assert!(editor.error.as_deref().unwrap().contains("scene changed"));
        assert_eq!(editor.session.revision(), 0);

        editor.activate_scene_tab("second".into())?;
        request(&mut editor);
        paste(&mut editor);
        let destination = editor.session.project().runtime_ui(&second).unwrap();
        assert_eq!(destination.nodes.len(), 2);
        assert_eq!(destination.nodes[1].parent, Some(8));
        assert_eq!(destination.nodes[1].text, "Copied");
        assert_eq!(editor.selected_ui_widget().unwrap().widget, 1);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(
            editor
                .session
                .project()
                .runtime_ui(&second)
                .unwrap()
                .nodes
                .len(),
            1
        );

        request(&mut editor);
        let _ = context.run_ui(egui::RawInput::default(), |_| {});
        editor.select_ui_widget(None)?;
        editor.set_ui_preview(Some(super::super::ui_authoring::PreviewSettings::default()))?;
        paste(&mut editor);
        let destination = editor.session.project().runtime_ui(&second).unwrap();
        assert_eq!(destination.nodes.len(), 2);
        assert_eq!(destination.nodes[1].parent, None);

        editor.activate_scene_tab("first".into())?;
        editor.select_ui_widget(Some(super::super::ui_authoring::WidgetSelection {
            document: first,
            widget: 7,
        }))?;
        editor.set_ui_preview(None)?;
        let scene = super::super::scene_entities(&editor.session, "first").unwrap();
        assert!(
            editor
                .entities
                .select_entity("first", scene, Some("cube"), false)
        );
        let frame = context.run_ui(egui::RawInput::default(), |ui| {
            editor.copy_to_clipboard(ui.ctx()).unwrap();
        });
        assert!(frame.platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if EntityClipboard::from_text(text).is_ok())
        }));
        Ok(())
    }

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
