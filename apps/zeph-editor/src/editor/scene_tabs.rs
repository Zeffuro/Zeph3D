use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::Editor;

pub(super) struct SceneTabs {
    ids: Vec<String>,
    reveal_active: bool,
}

impl SceneTabs {
    pub(super) fn new(initial: &str) -> Self {
        Self {
            ids: vec![initial.to_owned()],
            reveal_active: true,
        }
    }

    pub(super) fn remember(&mut self, id: &str) {
        if !self.ids.iter().any(|open| open == id) {
            self.ids.push(id.to_owned());
        }
        self.reveal_active = true;
    }
}

impl Editor {
    pub(super) fn open_scene_tabs(&self) -> &[String] {
        &self.scene_tabs.ids
    }

    pub(super) fn reconcile_scene_tabs(&mut self) {
        let project = self.session.project();
        self.scene_tabs
            .ids
            .retain(|id| project.scene_index(Some(id)).is_ok());
        if project.scene_index(Some(&self.selected)).is_err() {
            let next = self.scene_tabs.ids.first().map_or_else(
                || self.session.inspect().default_scene.to_owned(),
                String::clone,
            );
            self.select(next);
        }
    }

    pub(super) fn close_scene_tab(&mut self, scene: &str) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let index = self
            .open_scene_tabs()
            .iter()
            .position(|id| id == scene)
            .with_context(|| format!("Scene tab {scene:?} is not open"))?;
        ensure!(self.open_scene_tabs().len() > 1, "Keep one scene tab open");
        if scene == self.selected {
            let tabs = self.open_scene_tabs();
            let next = tabs
                .get(index + 1)
                .unwrap_or_else(|| &tabs[index - 1])
                .clone();
            self.select(next);
        }
        self.scene_tabs.ids.remove(index);
        Ok(())
    }

    pub(super) fn scene_tab_bar(&mut self, ui: &mut egui::Ui) {
        let reveal_active = std::mem::take(&mut self.scene_tabs.reveal_active);
        let enabled = !self.play.active() && !self.session.has_active_transaction();
        let can_close = enabled && self.open_scene_tabs().len() > 1;
        let project = self.session.project();
        let mut select = None;
        let mut close = None;
        egui::ScrollArea::horizontal()
            .id_salt("scene-tabs")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for id in self.open_scene_tabs() {
                        let Ok(index) = project.scene_index(Some(id)) else {
                            continue;
                        };
                        let title = project.scenes[index].title.as_str();
                        let active = id == &self.selected;
                        let tab = ui.push_id(id, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                let response = ui
                                    .add_enabled(enabled, egui::Button::new(title).selected(active))
                                    .on_hover_text(id);
                                if !active && response.clicked() {
                                    select = Some(id.clone());
                                }
                                if ui
                                    .add_enabled(can_close, egui::Button::new("×").small())
                                    .on_hover_ui(|ui| {
                                        ui.label(format!("Close {title}"));
                                    })
                                    .clicked()
                                {
                                    close = Some(id.clone());
                                }
                            });
                        });
                        if active && reveal_active {
                            tab.response.scroll_to_me(None);
                        }
                    }
                });
            });
        if let Some(id) = close {
            if let Err(error) = self.close_scene_tab(&id) {
                self.error = Some(format!("{error:#}"));
            }
        } else if let Some(id) = select {
            self.select(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::{EditCommand, EditSession};

    use super::*;
    use crate::editor::play;

    fn editor(root: &Path) -> Result<Editor> {
        let session = EditSession::read_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"first",
                "scenes":[
                    {"id":"first","title":"First","background":[0,0,0],"geometry":{"type":"triangle"}},
                    {"id":"second","title":"Second","background":[0,0,0],"geometry":{"type":"triangle"}},
                    {"id":"third","title":"Third","background":[0,0,0],"geometry":{"type":"triangle"}}
                ]
            }"#
            .as_slice(),
        )?;
        Ok(Editor::from_session(session, root, None))
    }

    #[test]
    fn closes_active_tab_to_the_right_then_left_and_keeps_a_last_tab() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut editor = editor(root.path())?;
        for id in ["second", "third", "first", "missing"] {
            editor.select(id.to_owned());
        }
        assert_eq!(editor.selected, "first");
        assert_eq!(editor.open_scene_tabs(), ["first", "second", "third"]);

        assert!(editor.close_scene_tab("missing").is_err());
        editor.close_scene_tab("first")?;
        assert_eq!(editor.selected, "second");
        assert_eq!(editor.open_scene_tabs(), ["second", "third"]);

        editor.select("third".to_owned());
        editor.close_scene_tab("third")?;
        assert_eq!(editor.selected, "second");
        assert_eq!(editor.title, "Second");
        assert!(editor.close_scene_tab("second").is_err());
        assert_eq!(editor.open_scene_tabs(), ["second"]);
        Ok(())
    }

    #[test]
    fn closing_a_background_tab_waits_for_edits_and_play_and_preserves_focus() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut editor = editor(root.path())?;
        editor.select("second".to_owned());
        editor.session.begin_transaction()?;
        assert!(editor.close_scene_tab("first").is_err());
        assert!(editor.session.has_active_transaction());
        assert_eq!(editor.open_scene_tabs(), ["first", "second"]);

        editor.session.cancel_transaction()?;
        editor.change_play(play::Command::Start)?;
        assert!(editor.close_scene_tab("first").is_err());
        assert_eq!(editor.open_scene_tabs(), ["first", "second"]);

        editor.change_play(play::Command::Stop)?;
        editor.close_scene_tab("first")?;
        assert_eq!(editor.selected, "second");
        assert_eq!(editor.open_scene_tabs(), ["second"]);
        Ok(())
    }

    #[test]
    fn undo_of_open_scene_creation_reopens_default_when_no_tab_survives() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut editor = editor(root.path())?;
        editor.apply_edit(EditCommand::CreateScene {
            id: "created".into(),
            title: "Created".into(),
        })?;
        assert_eq!(editor.selected, "created");
        editor.close_scene_tab("first")?;
        assert_eq!(editor.open_scene_tabs(), ["created"]);

        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.selected, "first");
        assert_eq!(editor.open_scene_tabs(), ["first"]);
        Ok(())
    }
}
