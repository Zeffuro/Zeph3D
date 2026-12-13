use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
};

use eframe::egui;
use zeph_render::{
    Scene,
    editing::{EditCommand, EditSession},
};

use super::{Editor, actions::CREATE_SCENE, theme, workbench_inspector::inspector_button_width};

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

    fn filters(
        &mut self,
        ui: &mut egui::Ui,
        compact: bool,
        search_id: egui::Id,
    ) -> (bool, egui::Response) {
        let folder_changed = if self.folders.is_empty() && self.folder.is_none() {
            false
        } else {
            let mut next = self.folder.as_deref();
            let label = match next {
                None => "All scenes",
                Some("") => "Project root",
                Some(path) => path,
            };
            let choices = |ui: &mut egui::Ui| {
                ui.selectable_value(&mut next, None, "All scenes");
                ui.selectable_value(&mut next, Some(""), "Project root");
                for folder in &self.folders {
                    ui.selectable_value(&mut next, Some(folder.as_str()), folder);
                }
            };
            if compact {
                let menu = ui.menu_button("…", |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, choices);
                });
                ui.ctx().accesskit_node_builder(menu.response.id, |node| {
                    node.set_label("Scene folders");
                    node.set_description(label);
                });
                menu.response
                    .on_hover_text(format!("Scene folders: {label}"));
            } else {
                egui::ComboBox::from_id_salt("project-scene-folders")
                    .selected_text(label)
                    .truncate()
                    .show_ui(ui, choices);
            }
            let changed = next != self.folder.as_deref();
            if changed {
                self.folder = next.map(str::to_owned);
            }
            changed
        };
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .id(search_id)
                .hint_text(if compact { "Find" } else { "Search scenes" })
                .desired_width(ui.available_width())
                .char_limit(256),
        );
        let search = theme::accessible_text_edit(search, "Search scenes", &mut self.query, 256);
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        (folder_changed, search)
    }

    fn show_rows(
        &mut self,
        ui: &mut egui::Ui,
        session: &EditSession,
        active: &str,
        (folder_changed, search): (bool, egui::Response),
    ) -> Option<String> {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("project-scenes")
            .min_scrolled_height(0.0)
            .auto_shrink([false, false]);
        if search.changed() || folder_changed {
            self.filter(session);
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        if self.matches.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new("No matching scenes").weak()).truncate());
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
        self.scene_browser.sync(&self.session);
        let search_id = ui.make_persistent_id("scene-search");
        let title = "+ New scene";
        let width = inspector_button_width(ui, title)
            + self
                .action_shortcut_text(ui.ctx(), CREATE_SCENE)
                .map_or(0.0, |key| {
                    inspector_button_width(ui, &key) + ui.spacing().item_spacing.x
                });
        let row_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let filters = if ui.available_width() < width || ui.available_height() < 4.0 * row_height {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                self.toolbar_action(ui, CREATE_SCENE, "New scene", |ui, label| {
                    let button = ui.button("+");
                    ui.ctx()
                        .accesskit_node_builder(button.id, |node| node.set_label(label));
                    button
                });
                ui.add_enabled_ui(enabled, |ui| {
                    self.scene_browser.filters(ui, true, search_id)
                })
                .inner
            })
            .inner
        } else {
            self.tool_action(ui, CREATE_SCENE, Some(title));
            ui.add_enabled_ui(enabled, |ui| {
                self.scene_browser.filters(ui, false, search_id)
            })
            .inner
        };
        let selection = ui
            .add_enabled_ui(enabled, |ui| {
                self.scene_browser
                    .show_rows(ui, &self.session, &self.selected, filters)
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

    fn browser_editor(root: &std::path::Path) -> Result<Editor> {
        let session = EditSession::read_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"first",
                "scenes":[
                    {"id":"first","title":"First","background":[0,0,0],"geometry":{"type":"triangle"}},
                    {"id":"second","title":"Second","background":[0,0,0],"geometry":{"type":"triangle"}}
                ]
            }"#.as_slice(),
        )?;
        Ok(Editor::from_session(session, root, None))
    }

    fn draw(
        ctx: &egui::Context,
        editor: &mut Editor,
        size: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 360.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let pane = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), size);
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                    ui.shrink_clip_rect(pane);
                    editor.project_browser(ui);
                });
                editor.show_new_scene_dialog(ui.ctx());
            },
        )
    }

    fn press(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn scenes_toolbar_keeps_the_first_row_visible_and_searchable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut editor = browser_editor(root.path())?;
        editor.session.execute(EditCommand::SetSceneFolder {
            scene: "second".into(),
            folder: Some("Chapter 1".into()),
        })?;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let narrow = egui::vec2(74.0, 52.0);
        for size in [narrow, egui::vec2(110.0, 220.0), egui::vec2(320.0, 220.0)] {
            let frame = draw(&ctx, &mut editor, size, vec![]);
            let tree = frame.platform_output.accesskit_update.unwrap();
            let bounds = |label: &str| {
                let (_, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label().is_some_and(|s| s.trim().starts_with(label)))
                    .unwrap_or_else(|| panic!("Missing {label} at {size:?}"));
                let rect = node.bounds().unwrap();
                assert!(
                    rect.x0 >= 20.0
                        && rect.x1 <= f64::from(20.0 + size.x)
                        && rect.y0 >= 20.0
                        && rect.y1 <= f64::from(20.0 + size.y),
                    "{label} clipped at {size:?}: {rect:?}"
                );
                rect
            };
            let search = bounds("Search scenes");
            let first = bounds("First");
            assert!(search.y1 <= first.y0 && first.height() >= 16.0);
            if size.x < 120.0 {
                let create = bounds("New scene");
                let folders = bounds("Scene folders");
                assert!(create.x1 <= folders.x0 && folders.x1 <= search.x0);
            } else {
                assert!(bounds("+ New scene").y1 <= search.y0);
            }
        }
        editor.scene_browser.focus_search();
        draw(&ctx, &mut editor, narrow, vec![]);
        draw(
            &ctx,
            &mut editor,
            narrow,
            vec![egui::Event::Text("second".into())],
        );
        assert_eq!(editor.scene_browser.matches, [1]);
        draw(&ctx, &mut editor, narrow, vec![press(egui::Key::Enter)]);
        assert_eq!(editor.selected, "second");
        Ok(())
    }

    #[test]
    fn compact_scene_creation_opens_by_keyboard() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut editor = browser_editor(root.path())?;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let size = egui::vec2(74.0, 52.0);
        let frame = draw(&ctx, &mut editor, size, vec![]);
        let tree = frame.platform_output.accesskit_update.unwrap();
        let (create, _) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("New scene"))
            .unwrap();
        draw(&ctx, &mut editor, size, vec![press(egui::Key::Tab)]);
        assert_eq!(
            ctx.memory(|m| m.focused().map(|id| id.accesskit_id())),
            Some(*create)
        );
        draw(&ctx, &mut editor, size, vec![press(egui::Key::Enter)]);
        let opened = draw(&ctx, &mut editor, size, vec![]);
        assert!(
            opened
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Create scene"))
        );
        assert_eq!(editor.session.project().scenes.len(), 2);
        Ok(())
    }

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
