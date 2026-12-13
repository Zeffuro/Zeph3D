use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::{
    Editor,
    actions::CREATE_SCENE,
    scene_browser::{scene_caption, scene_title_collides},
    theme,
};
use zeph_render::editing::EditCommand;

pub(super) struct SceneTabs {
    ids: Vec<String>,
    reveal_active: bool,
    new_scene: Option<NewScene>,
}

impl SceneTabs {
    pub(super) fn new(initial: &str) -> Self {
        Self {
            ids: vec![initial.to_owned()],
            reveal_active: true,
            new_scene: None,
        }
    }

    pub(super) fn remember(&mut self, id: &str) {
        if !self.ids.iter().any(|open| open == id) {
            self.ids.push(id.to_owned());
        }
        self.reveal_active = true;
    }
}

#[derive(Default)]
struct NewScene {
    name: String,
    xy: bool,
    focus: bool,
    error: Option<String>,
}

struct DraggedScene(String);

enum TabAction {
    Activate(String),
    Close(String),
    Move { id: String, index: usize },
}

impl Editor {
    pub(super) fn open_new_scene_dialog(&mut self) -> Result<()> {
        self.ensure_scene_navigation()?;
        let xy = self
            .camera_scene()
            .is_some_and(zeph_render::Scene::supports_physics_2d);
        self.scene_tabs.new_scene.get_or_insert_with(|| NewScene {
            xy,
            focus: true,
            ..Default::default()
        });
        Ok(())
    }

    pub(super) fn show_new_scene_dialog(&mut self, ctx: &egui::Context) -> Option<bool> {
        let mut draft = self.scene_tabs.new_scene.take()?;
        let modal = egui::Modal::new(egui::Id::new("new-scene")).show(ctx, |ui| {
            ui.set_width(300.0);
            ui.heading("New scene");
            let label = ui.label("Name");
            let name = ui
                .add(
                    egui::TextEdit::singleline(&mut draft.name)
                        .hint_text("Untitled scene")
                        .desired_width(ui.available_width())
                        .char_limit(120),
                )
                .labelled_by(label.id);
            if std::mem::take(&mut draft.focus) {
                name.request_focus();
            }
            ui.horizontal(|ui| {
                ui.label("Scene type");
                ui.selectable_value(&mut draft.xy, false, "3D");
                ui.selectable_value(&mut draft.xy, true, "2D (XY)");
            });
            if let Some(error) = &draft.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    ui.close();
                    return false;
                }
                ui.button("Create scene").clicked()
                    || (name.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            })
            .inner
        });
        if modal.inner {
            let name = draft.name.trim();
            let title = if name.is_empty() {
                "Untitled Scene"
            } else {
                name
            }
            .to_owned();
            let project = self.session.project();
            let id = available_id(&title, "scene", |id| {
                project.scenes.iter().any(|scene| scene.id == id)
            });
            let command = if draft.xy {
                EditCommand::CreateScene2d { id, title }
            } else {
                EditCommand::CreateScene { id, title }
            };
            match self.invoke_action(CREATE_SCENE, Some(command)) {
                Ok(()) => return Some(true),
                Err(error) => draft.error = Some(format!("{error:#}")),
            }
        }
        if !modal.should_close() {
            self.scene_tabs.new_scene = Some(draft);
        }
        Some(false)
    }

    pub(super) fn open_scene_tabs(&self) -> &[String] {
        &self.scene_tabs.ids
    }

    pub(super) fn reconcile_scene_tabs(&mut self) {
        self.scene_browser.sync(&self.session);
        let catalog = &self.scene_browser;
        let project = self.session.project();
        self.scene_tabs.ids.retain(|id| catalog.index(id).is_some());
        self.ui_authoring.reconcile_scene_selections(&self.session);
        if catalog.index(&self.selected).is_none() {
            let next = self.scene_tabs.ids.first().map_or_else(
                || {
                    project.scenes[project.scene_index(None).expect("validated default scene")]
                        .id
                        .clone()
                },
                String::clone,
            );
            self.select(next);
        }
    }

    pub(super) fn scene_navigation_enabled(&self) -> bool {
        !self.play.active() && !self.session.has_active_transaction()
    }

    pub(super) fn ensure_scene_navigation(&self) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        Ok(())
    }

    pub(super) fn activate_scene_tab(&mut self, scene: String) -> Result<()> {
        self.ensure_scene_navigation()?;
        self.session.project().scene_index(Some(&scene))?;
        if scene != self.selected {
            self.ui_authoring.ensure_widget_input_finished()?;
        }
        self.select(scene);
        Ok(())
    }

    pub(super) fn cycle_scene_tab(&mut self, forward: bool) -> Result<()> {
        let current = self.open_tab_index(&self.selected)?;
        let count = self.open_scene_tabs().len();
        let step = if forward { 1 } else { count - 1 };
        let target = self.open_scene_tabs()[(current + step) % count].clone();
        self.activate_scene_tab(target)
    }

    fn open_tab_index(&self, scene: &str) -> Result<usize> {
        self.open_scene_tabs()
            .iter()
            .position(|id| id == scene)
            .with_context(|| format!("Scene tab {scene:?} is not open"))
    }

    pub(super) fn move_scene_tab(&mut self, scene: &str, index: usize) -> Result<()> {
        self.ensure_scene_navigation()?;
        let from = self.open_tab_index(scene)?;
        ensure!(
            index < self.open_scene_tabs().len(),
            "Scene tab index is out of range"
        );
        if from != index {
            let id = self.scene_tabs.ids.remove(from);
            self.scene_tabs.ids.insert(index, id);
            self.scene_tabs.reveal_active |= scene == self.selected;
        }
        Ok(())
    }

    pub(super) fn close_scene_tab(&mut self, scene: &str) -> Result<()> {
        self.ensure_scene_navigation()?;
        let index = self.open_tab_index(scene)?;
        ensure!(self.open_scene_tabs().len() > 1, "Keep one scene tab open");
        if scene == self.selected {
            let tabs = self.open_scene_tabs();
            let next = tabs
                .get(index + 1)
                .unwrap_or_else(|| &tabs[index - 1])
                .clone();
            self.activate_scene_tab(next)?;
        }
        self.scene_tabs.ids.remove(index);
        self.ui_authoring.forget_scene(scene);
        Ok(())
    }

    pub(super) fn scene_tab_bar(&mut self, ui: &mut egui::Ui) {
        self.scene_browser.sync(&self.session);
        let reveal_active = std::mem::take(&mut self.scene_tabs.reveal_active);
        let enabled = self.scene_navigation_enabled();
        let can_close = enabled && self.open_scene_tabs().len() > 1;
        let scenes = &self.session.project().scenes;
        let tabs = self.open_scene_tabs();
        let mut new_scene = false;
        let mut action = None;
        ui.horizontal(|ui| {
            new_scene = ui
                .add_enabled(enabled, egui::Button::new("+").frame(false))
                .on_hover_text("New scene")
                .clicked();
            ui.add_enabled_ui(enabled && tabs.len() > 1, |ui| {
                ui.menu_button("…", |ui| {
                    ui.set_max_width(260.0);
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .show(ui, |ui| {
                            for id in tabs {
                                let Some(index) = self.scene_browser.index(id) else {
                                    continue;
                                };
                                let scene = &scenes[index];
                                let disambiguate = scene_title_collides(scene, scenes);
                                let caption = scene_caption(scene, disambiguate);
                                let active = id == &self.selected;
                                let row = egui::UiBuilder::new()
                                    .id(ui.make_persistent_id(("open-scene", id)));
                                let response = ui
                                    .scope_builder(row, |ui| {
                                        let width = ui.available_width()
                                            - 2.0 * ui.spacing().button_padding.x;
                                        let visible = tab_caption(
                                            ui,
                                            caption.as_ref(),
                                            disambiguate.then_some(id.as_str()),
                                            width,
                                        );
                                        ui.add(egui::Button::selectable(active, visible).truncate())
                                    })
                                    .inner;
                                ui.ctx().accesskit_node_builder(response.id, |node| {
                                    node.set_label(caption.as_ref());
                                });
                                let hover = if disambiguate { caption.as_ref() } else { id };
                                if response.on_hover_text(hover).clicked() {
                                    if !active {
                                        action = Some(TabAction::Activate(id.clone()));
                                    }
                                    ui.close();
                                }
                            }
                        });
                })
                .response
                .on_hover_text("All open scene tabs. Scroll over the tab strip to see more.");
            });
            ui.style_mut().always_scroll_the_only_direction = true;
            let tab_margin = egui::Margin::symmetric(5, 2);
            let trailing = if can_close {
                ui.spacing().interact_size.y
            } else {
                0.0
            };
            let label_width =
                (ui.available_width() - tab_margin.sum().x - trailing).clamp(0.0, 190.0);
            egui::ScrollArea::horizontal()
                .id_salt("scene-tabs")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        for (position, id) in tabs.iter().enumerate() {
                            let Some(index) = self.scene_browser.index(id) else {
                                continue;
                            };
                            let scene = &scenes[index];
                            let disambiguate = scene_title_collides(scene, scenes);
                            let caption = scene_caption(scene, disambiguate);
                            let active = id == &self.selected;
                            let tab_id = egui::UiBuilder::new()
                                .id(ui.make_persistent_id(("viewport-scene", id)));
                            let tab = ui.scope_builder(tab_id, |ui| {
                                egui::Frame::new()
                                    .fill(if active {
                                        ui.visuals().panel_fill
                                    } else {
                                        theme::chrome(ui)
                                    })
                                    .inner_margin(tab_margin)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 2.0;
                                            let response = ui
                                                .scope(|ui| {
                                                    ui.set_max_width(190.0);
                                                    let visible = tab_caption(
                                                        ui,
                                                        caption.as_ref(),
                                                        disambiguate.then_some(id.as_str()),
                                                        label_width,
                                                    );
                                                    let response = ui.add_enabled(
                                                        enabled,
                                                        egui::Button::new(visible)
                                                            .frame(false)
                                                            .truncate()
                                                            .sense(egui::Sense::click_and_drag()),
                                                    );
                                                    ui.ctx().accesskit_node_builder(
                                                        response.id,
                                                        |node| node.set_label(caption.as_ref()),
                                                    );
                                                    response.on_hover_ui(|ui| {
                                                        ui.strong(&scene.title);
                                                        ui.weak(format!("Scene ID: {id}"));
                                                    })
                                                })
                                                .inner;
                                            if !active && response.clicked() {
                                                action = Some(TabAction::Activate(id.clone()));
                                            }
                                            if can_close {
                                                if response.drag_started() {
                                                    response.dnd_set_drag_payload(DraggedScene(
                                                        id.clone(),
                                                    ));
                                                }
                                                if response.middle_clicked() {
                                                    action = Some(TabAction::Close(id.clone()));
                                                }
                                                response.context_menu(|ui| {
                                                    for (label, destination) in [
                                                        ("Move left", position.checked_sub(1)),
                                                        (
                                                            "Move right",
                                                            (position + 1 < tabs.len())
                                                                .then_some(position + 1),
                                                        ),
                                                    ] {
                                                        if ui
                                                            .add_enabled(
                                                                destination.is_some(),
                                                                egui::Button::new(label),
                                                            )
                                                            .clicked()
                                                            && let Some(index) = destination
                                                        {
                                                            action = Some(TabAction::Move {
                                                                id: id.clone(),
                                                                index,
                                                            });
                                                            ui.close();
                                                        }
                                                    }
                                                });
                                                let close = ui.add(
                                                    egui::Button::new("×").frame(false).small(),
                                                );
                                                let close_caption = format!("Close {caption}");
                                                ui.ctx().accesskit_node_builder(close.id, |node| {
                                                    node.set_label(close_caption.as_str());
                                                });
                                                if close.on_hover_text(close_caption).clicked() {
                                                    action = Some(TabAction::Close(id.clone()));
                                                }
                                            }
                                        })
                                        .response
                                    })
                            });
                            let rect = tab.response.rect;
                            if ui.is_rect_visible(rect) {
                                let stroke = if active {
                                    egui::Stroke::new(2.0, theme::accent(ui))
                                } else {
                                    ui.visuals().widgets.noninteractive.bg_stroke
                                };
                                ui.painter().line_segment(
                                    [rect.left_bottom(), rect.right_bottom()],
                                    stroke,
                                );
                            }
                            if enabled
                                && let Some(pointer) = ui.ctx().pointer_hover_pos()
                                && let Some(payload) =
                                    tab.inner.response.dnd_hover_payload::<DraggedScene>()
                                && payload.0 != *id
                            {
                                let after = pointer.x > rect.center().x;
                                let edge = if after { rect.right() } else { rect.left() };
                                ui.painter().vline(
                                    edge,
                                    rect.y_range(),
                                    egui::Stroke::new(2.0, theme::accent(ui)),
                                );
                                if let Some(payload) =
                                    tab.inner.response.dnd_release_payload::<DraggedScene>()
                                    && let Some(from) = tabs.iter().position(|id| id == &payload.0)
                                {
                                    let insertion = position + usize::from(after);
                                    let index = insertion - usize::from(from < insertion);
                                    action = Some(TabAction::Move {
                                        id: payload.0.clone(),
                                        index,
                                    });
                                }
                            }
                            if active && reveal_active {
                                tab.response.scroll_to_me(Some(egui::Align::Center));
                            }
                        }
                    });
                });
        });
        if new_scene && let Err(error) = self.open_new_scene_dialog() {
            self.error = Some(format!("{error:#}"));
        }
        let result = match action {
            Some(TabAction::Activate(_) | TabAction::Close(_))
                if !self.finish_ui_widget_input(ui.ctx()) =>
            {
                Ok(())
            }
            Some(TabAction::Activate(id)) => self.activate_scene_tab(id),
            Some(TabAction::Close(id)) => self.close_scene_tab(&id),
            Some(TabAction::Move { id, index }) => self.move_scene_tab(&id, index),
            None => Ok(()),
        };
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
        }
    }
}

fn tab_caption<'a>(
    ui: &egui::Ui,
    caption: &'a str,
    fallback: Option<&'a str>,
    width: f32,
) -> &'a str {
    if let Some(fallback) = fallback {
        let galley = egui::WidgetText::from(caption).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            width.max(0.0),
            egui::TextStyle::Button,
        );
        if galley.elided {
            return fallback;
        }
    }
    caption
}

pub(super) fn available_id(title: &str, fallback: &str, exists: impl Fn(&str) -> bool) -> String {
    let stem = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let stem = if stem.is_empty() { fallback } else { &stem };
    if !exists(stem) {
        return stem.to_owned();
    }
    (2..)
        .map(|number| format!("{stem}-{number}"))
        .find(|id| !exists(id))
        .expect("a project has finitely many IDs")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::{EditCommand, EditSession};

    use super::*;
    use crate::editor::play;

    mod identity;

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
    fn moving_tabs_preserves_the_active_dirty_document_and_close_order() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut editor = editor(root.path())?;
        editor.activate_scene_tab("second".into())?;
        editor.activate_scene_tab("third".into())?;
        editor.apply_edit(EditCommand::SetSceneTitle {
            scene: "third".into(),
            title: "Unsaved".into(),
        })?;
        let revision = editor.session.revision();

        editor.move_scene_tab("third", 0)?;
        assert_eq!(editor.open_scene_tabs(), ["third", "first", "second"]);
        assert_eq!(editor.selected, "third");
        editor.cycle_scene_tab(false)?;
        assert_eq!(editor.selected, "second");
        editor.cycle_scene_tab(true)?;
        assert_eq!(editor.selected, "third");
        assert!(editor.move_scene_tab("third", 3).is_err());
        assert!(editor.move_scene_tab("missing", 0).is_err());
        editor.session.begin_transaction()?;
        assert!(editor.move_scene_tab("third", 1).is_err());
        editor.session.cancel_transaction()?;
        editor.close_scene_tab("third")?;
        assert_eq!(editor.selected, "first");
        assert_eq!(editor.session.revision(), revision);
        assert!(editor.session.is_dirty());
        assert!(editor.session.can_undo());
        editor.activate_scene_tab("third".into())?;
        assert_eq!(editor.title, "Unsaved");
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

    #[test]
    fn mixed_2d_and_3d_scene_creation_preserves_projection_through_history_and_reopen() -> Result<()>
    {
        let root = tempfile::tempdir()?;
        let mut editor = editor(root.path())?;
        editor.apply_edit(EditCommand::CreateScene {
            id: "world".into(),
            title: "World".into(),
        })?;
        editor.apply_edit(EditCommand::SetEntityHdr {
            scene: "world".into(),
            hdr: Some(Box::new(zeph_render::HdrSettings::default())),
        })?;
        let command = serde_json::from_value(serde_json::json!({
            "command":"create_scene_2d","id":"map","title":"Map"
        }))?;
        editor.apply_edit(command)?;
        assert_eq!(editor.selected, "map");
        assert!(editor.camera_scene().unwrap().supports_physics_2d());
        assert!(editor.camera_scene().unwrap().hdr().is_none());

        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.selected, "first");
        assert!(editor.session.project().scene_index(Some("map")).is_err());
        editor.apply_edit(EditCommand::Redo {})?;
        editor.activate_scene_tab("map".into())?;
        assert!(editor.camera_scene().unwrap().supports_physics_2d());

        let saved = editor.session.manifest_json()?;
        let opened = EditSession::read_manifest(saved.as_slice())?;
        let view = opened.inspect_scene("map")?;
        assert_eq!(
            view.camera_projection(),
            Some(zeph_render::editing::CameraProjection::Orthographic)
        );
        assert!(view.scene.entities().unwrap().entities.is_empty());
        let world = opened.inspect_scene("world")?;
        assert_eq!(
            world.camera_projection(),
            Some(zeph_render::editing::CameraProjection::Perspective)
        );
        assert!(world.scene.hdr().is_some());
        Ok(())
    }
}
