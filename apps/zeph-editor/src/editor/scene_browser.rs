use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
};

use eframe::egui;
use zeph_render::{
    Scene,
    editing::{EditCommand, EditSession},
};

use super::Editor;

pub(super) fn scene_caption(scene: &Scene, disambiguate: bool) -> Cow<'_, str> {
    if disambiguate {
        Cow::Owned(format!("{} ({})", scene.title, scene.id))
    } else {
        Cow::Borrowed(&scene.title)
    }
}

pub(super) fn scene_title_collides(scene: &Scene, scenes: &[Scene]) -> bool {
    scenes
        .iter()
        .any(|other| other.id != scene.id && other.title == scene.title)
}

#[derive(Default)]
pub(super) struct SceneBrowser {
    revision: Option<(u64, bool)>,
    indices: HashMap<String, usize>,
    search_text: Vec<String>,
    matches: Vec<usize>,
    query: String,
    folders: Vec<String>,
    folder: Option<String>,
    folder_edit: Option<FolderEdit>,
    focus_search: bool,
    previewing_metadata: bool,
}

struct FolderEdit {
    scene: String,
    title: String,
    path: String,
    focus: bool,
    error: Option<String>,
}

impl SceneBrowser {
    pub(super) fn sync(&mut self, session: &EditSession) {
        let revision = Some((session.revision(), session.has_active_transaction()));
        if self.revision == revision {
            return;
        }
        self.revision = revision;
        self.indices.clear();
        self.search_text.clear();
        let mut folders = BTreeSet::new();
        for (index, scene) in session.project().scenes.iter().enumerate() {
            self.indices.insert(scene.id.clone(), index);
            let folder = scene.editor_folder.as_deref().unwrap_or_default();
            if !folder.is_empty() {
                folders.insert(folder);
                folders.extend(folder.match_indices('/').map(|(index, _)| &folder[..index]));
            }
            self.search_text
                .push(format!("{} {} {folder}", scene.title, scene.id).to_lowercase());
        }
        self.folders = folders.into_iter().map(str::to_owned).collect();
        self.filter(session);
    }

    pub(super) fn index(&self, id: &str) -> Option<usize> {
        self.indices.get(id).copied()
    }

    pub(super) fn focus_search(&mut self) {
        self.focus_search = true;
    }

    pub(super) fn replace_metadata_preview(&mut self, includes_metadata: bool) {
        if self.previewing_metadata || includes_metadata {
            self.revision = None;
        }
        self.previewing_metadata = includes_metadata;
    }

    fn filter(&mut self, session: &EditSession) {
        let query = self.query.to_lowercase();
        self.matches.clear();
        let scenes = &session.project().scenes;
        let folder = self.folder.as_deref();
        self.matches.extend(
            self.search_text
                .iter()
                .enumerate()
                .filter(|(index, text)| {
                    let path = scenes[*index].editor_folder.as_deref().unwrap_or_default();
                    folder.is_none_or(|folder| {
                        path == folder
                            || (!folder.is_empty()
                                && path
                                    .strip_prefix(folder)
                                    .is_some_and(|tail| tail.starts_with('/')))
                    }) && query.split_whitespace().all(|term| text.contains(term))
                })
                .map(|(index, _)| index),
        );
    }

    fn show(&mut self, ui: &mut egui::Ui, session: &EditSession, active: &str) -> Option<String> {
        self.sync(session);
        let folder_changed = if self.folders.is_empty() && self.folder.is_none() {
            false
        } else {
            let mut next = self.folder.as_deref();
            let label = match next {
                None => "All scenes",
                Some("") => "Project root",
                Some(path) => path,
            };
            egui::ComboBox::from_id_salt("project-scene-folders")
                .selected_text(label)
                .truncate()
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut next, None, "All scenes");
                    ui.selectable_value(&mut next, Some(""), "Project root");
                    for folder in &self.folders {
                        ui.selectable_value(&mut next, Some(folder.as_str()), folder);
                    }
                });
            let changed = next != self.folder.as_deref();
            if changed {
                self.folder = next.map(str::to_owned);
            }
            changed
        };
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Search scenes")
                .desired_width(ui.available_width())
                .char_limit(256),
        );
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("project-scenes")
            .auto_shrink([false, false]);
        if search.changed() || folder_changed {
            self.filter(session);
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        if self.matches.is_empty() {
            ui.weak("No matching scenes");
            return None;
        }
        let mut selection =
            if search.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                self.matches.first().copied()
            } else {
                None
            };
        let scenes = &session.project().scenes;
        let row_height = ui.spacing().interact_size.y;
        scroll.show_rows(ui, row_height, self.matches.len(), |ui, rows| {
            for row in rows {
                let index = self.matches[row];
                let scene = &scenes[index];
                let response = ui.push_id(&scene.id, |ui| {
                    let response = ui
                        .add_sized(
                            [ui.available_width(), row_height],
                            egui::Button::selectable(scene.id == active, "")
                                .left_text(scene.title.as_str())
                                .truncate(),
                        )
                        .on_hover_ui(|ui| {
                            ui.strong(&scene.title);
                            if let Some(folder) = &scene.editor_folder {
                                ui.label(format!("Folder: {folder}"));
                            }
                            ui.weak(format!("Scene ID: {}", scene.id));
                        });
                    response.context_menu(|ui| {
                        if ui.button("Move to folder…").clicked() {
                            self.folder_edit = Some(FolderEdit {
                                scene: scene.id.clone(),
                                title: scene.title.clone(),
                                path: scene.editor_folder.clone().unwrap_or_default(),
                                focus: true,
                                error: None,
                            });
                            ui.close();
                        }
                    });
                    response
                });
                if response.inner.clicked() {
                    selection = Some(index);
                }
            }
        });
        selection.map(|index| scenes[index].id.clone())
    }
}

impl Editor {
    pub(super) fn project_browser(&mut self, ui: &mut egui::Ui) -> bool {
        let enabled = self.scene_navigation_enabled();
        self.tool_action(ui, super::actions::CREATE_SCENE, Some("+ New scene"));
        let selection = ui
            .add_enabled_ui(enabled, |ui| {
                self.scene_browser.show(ui, &self.session, &self.selected)
            })
            .inner;
        self.show_scene_folder_dialog(ui.ctx());
        let Some(id) = selection.filter(|_| enabled) else {
            return false;
        };
        if id != self.selected
            && let Err(error) = self.activate_scene_tab(id)
        {
            self.error = Some(format!("{error:#}"));
            return false;
        }
        true
    }

    fn show_scene_folder_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.scene_browser.folder_edit.take() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::new("scene-folder")).show(ctx, |ui| {
            ui.set_width(300.0);
            ui.heading("Move to folder");
            ui.label(&draft.title);
            let field = ui.add(
                egui::TextEdit::singleline(&mut draft.path)
                    .hint_text("Chapter / Area")
                    .desired_width(300.0)
                    .char_limit(192),
            );
            if std::mem::take(&mut draft.focus) {
                field.request_focus();
            }
            ui.weak("Use / for subfolders. Leave blank for the project root.");
            if let Some(error) = &draft.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                let apply = ui.button("Move").clicked()
                    || (field.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
                apply
            })
            .inner
        });
        if modal.inner {
            let path = draft
                .path
                .split('/')
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("/");
            match self.invoke_action(
                "set_scene_folder",
                Some(EditCommand::SetSceneFolder {
                    scene: draft.scene.clone(),
                    folder: (!path.is_empty()).then_some(path),
                }),
            ) {
                Ok(()) => return,
                Err(error) => draft.error = Some(format!("{error:#}")),
            }
        }
        if !modal.should_close() {
            self.scene_browser.folder_edit = Some(draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use serde_json::json;

    #[test]
    fn scene_search_matches_titles_and_ids_across_document_edits() -> Result<()> {
        let scenes = (0..35)
            .map(|index| {
                json!({
                    "id": format!("level-{index:02}"),
                    "title": format!("Üpland Stage {index}"),
                    "background": [0, 0, 0],
                    "geometry": {"type": "triangle"}
                })
            })
            .collect::<Vec<_>>();
        let manifest = json!({
            "version": 1, "title": "Project", "default_scene": "level-00", "scenes": scenes
        });
        let mut session = EditSession::read_manifest(manifest.to_string().as_bytes())?;
        let mut browser = SceneBrowser {
            query: "ÜPLAND LEVEL-31".into(),
            ..SceneBrowser::default()
        };
        browser.sync(&session);
        assert_eq!(browser.matches, [31]);
        assert_eq!(browser.index("level-31"), Some(31));

        let rename = || EditCommand::SetSceneTitle {
            scene: "level-31".into(),
            title: "Test Clearing".into(),
        };
        session.begin_transaction()?;
        browser.replace_metadata_preview(true);
        session.preview_transaction([rename()])?;
        browser.sync(&session);
        assert!(browser.matches.is_empty());
        browser.replace_metadata_preview(false);
        session.preview_transaction([])?;
        browser.sync(&session);
        assert_eq!(browser.matches, [31]);
        browser.replace_metadata_preview(true);
        session.preview_transaction([rename()])?;
        browser.sync(&session);
        assert!(browser.matches.is_empty());
        session.cancel_transaction()?;
        browser.sync(&session);
        assert_eq!(browser.matches, [31]);

        session.execute(rename())?;
        browser.sync(&session);
        assert!(browser.matches.is_empty());
        session.execute(EditCommand::Undo {})?;
        browser.sync(&session);
        assert_eq!(browser.matches, [31]);

        session.execute(EditCommand::SetSceneFolder {
            scene: "level-31".into(),
            folder: Some("Chapter 2/Sublevel".into()),
        })?;
        browser.query = "chapter".into();
        browser.folder = Some("Chapter 2".into());
        browser.sync(&session);
        assert_eq!(browser.folders, ["Chapter 2", "Chapter 2/Sublevel"]);
        assert_eq!(browser.matches, [31]);
        session.execute(EditCommand::Undo {})?;
        browser.sync(&session);
        assert!(browser.matches.is_empty() && browser.folders.is_empty());
        Ok(())
    }
}
