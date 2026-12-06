use eframe::egui;

use super::{EditorApp, Panel, documents, help, main_menu, tool_windows};
use crate::editor::actions::{
    APPLY_PLAY_POSITIONS, COPY, CREATE_SCENE, DUPLICATE, FIND, FIND_IN_FILES, FRAME_SELECTION,
    MIGRATE_COMPONENTS, OPEN_LAST_PLAYED_SCENE, PASTE, PLAY_MUTE_AUDIO, PLAY_PAUSE, PLAY_START,
    PLAY_STEP, PLAY_STOP, REDO, RENAME, RESTORE_DRAFT, SAVE, SAVE_ALL, SAVE_COPY,
    SEARCH_EVERYWHERE, UNDO, WRITE_DRAFT,
};
use crate::editor::character::rig::{FIRST_PERSON_RIG, THIRD_PERSON_RIG};
use crate::editor::goal::ADD_GOAL;
use crate::editor::recovery::SHOW_RECOVERY;

impl EditorApp {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            main_menu(ui, "File", |ui| self.file_menu(ui));
            main_menu(ui, "Edit", |ui| self.edit_menu(ui));
            main_menu(ui, "View", |ui| self.view_menu(ui));
            main_menu(ui, "Scene", |ui| self.scene_menu(ui));
            main_menu(ui, "Add", |ui| self.add_menu(ui));
            main_menu(ui, "Project", |ui| self.project_menu(ui));
            main_menu(ui, "Play", |ui| self.play_menu(ui));
            main_menu(ui, "Window", |ui| self.window_menu(ui));
            main_menu(ui, "Help", |ui| {
                if ui
                    .add(egui::Button::new("Find a workflow").shortcut_text("F1"))
                    .clicked()
                {
                    self.open_help(ui.ctx());
                    ui.close();
                }
                ui.separator();
                if ui
                    .hyperlink_to("Documentation", help::DOCUMENTATION_URL)
                    .clicked()
                {
                    ui.close();
                }
                if ui.hyperlink_to("GitHub", help::GITHUB_URL).clicked() {
                    ui.close();
                }
            });
        });
    }

    fn file_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("New Project…").clicked() {
            self.start_document_dialog(documents::Operation::New);
            ui.close();
        }
        if ui.button("Open Project…").clicked() {
            self.start_document_dialog(documents::Operation::Open);
            ui.close();
        }
        self.recent_projects_menu(ui);
        if ui.button("Close Project").clicked() {
            self.start_close_project();
            ui.close();
        }
        ui.separator();
        self.editor.action_button(ui, SAVE);
        self.editor.action_button(ui, SAVE_ALL);
        if ui.button("Save As…").clicked() {
            self.start_document_dialog(documents::Operation::SaveAs);
            ui.close();
        }
        self.editor.action_button(ui, SAVE_COPY);
        ui.separator();
        self.editor.action_button(ui, SHOW_RECOVERY);
        self.editor.action_button(ui, WRITE_DRAFT);
        self.editor.action_button(ui, RESTORE_DRAFT);
    }

    fn edit_menu(&mut self, ui: &mut egui::Ui) {
        self.editor.action_button(ui, UNDO);
        self.editor.action_button(ui, REDO);
        self.tool_menu_item(ui, Panel::EditHistory, Panel::EditHistory.label());
        ui.separator();
        for action in [COPY, PASTE, RENAME, DUPLICATE] {
            self.editor.action_button(ui, action);
        }
        ui.separator();
        self.editor.action_button(ui, SEARCH_EVERYWHERE);
        self.editor.action_button(ui, FIND_IN_FILES);
        self.editor.action_button(ui, FIND);
        if ui.button("Keyboard shortcuts").clicked() {
            if let Err(error) = self.open_shortcut_preferences() {
                self.editor.error = Some(format!("Open keyboard shortcuts: {error:#}"));
            }
            ui.close();
        }
        self.tool_menu_item(ui, Panel::Preferences, "Editor Preferences");
    }

    pub(super) fn open_shortcut_preferences(&mut self) -> anyhow::Result<()> {
        self.open_tool(Panel::Preferences)?;
        self.editor.show_shortcut_preferences();
        Ok(())
    }

    fn view_menu(&mut self, ui: &mut egui::Ui) {
        if ui
            .selectable_label(self.viewport_focused, "Focus viewport")
            .clicked()
        {
            self.viewport_focused = !self.viewport_focused;
        }
        self.editor.action_button(ui, FRAME_SELECTION);
        self.editor.navigation_menu(ui);
        ui.separator();
        let mut grid = self.editor.extensions.current().construction_grid;
        if ui
            .checkbox(&mut grid, "Construction grid")
            .on_hover_text("Show world axes and the move snap grid in Edit")
            .changed()
            && let Err(error) = self.editor.set_workspace_construction_grid(grid)
        {
            self.editor.error = Some(format!("Construction grid: {error:#}"));
        }
        let mut show_ui = !self.editor.scene_ui_hidden();
        if ui
            .add_enabled(
                self.editor.can_hide_scene_ui(),
                egui::Checkbox::new(&mut show_ui, "Show UI in Scene"),
            )
            .on_hover_text(
                "Controls the viewport for this scene. Play and exports use the authored UI.",
            )
            .changed()
            && let Err(error) = self.editor.set_scene_ui_hidden(!show_ui)
        {
            self.editor.error = Some(format!("{error:#}"));
        }
        let mut motion_vectors = self.editor.motion_vectors;
        if ui
            .checkbox(&mut motion_vectors, "Motion vectors")
            .on_hover_text(
                "Gray is stationary. Red and green show signed motion. Magenta marks rejected history.",
            )
            .changed()
        {
            self.editor.set_motion_vectors(motion_vectors);
        }
    }

    fn scene_menu(&mut self, ui: &mut egui::Ui) {
        self.editor.action_button(ui, CREATE_SCENE);
        if ui
            .add_enabled(
                self.editor.scene_navigation_enabled(),
                egui::Button::new("Open scene…"),
            )
            .clicked()
        {
            match self.layout.activate_panel(Panel::Project) {
                Ok(()) => self.editor.scene_browser.focus_search(),
                Err(error) => self.editor.error = Some(format!("Open Scenes: {error:#}")),
            }
            self.viewport_focused = false;
            ui.close();
        }
        ui.separator();
        self.tool_menu_item(ui, Panel::SceneSettings, "Scene Settings");
        if ui
            .add_enabled(
                self.editor.scene_navigation_enabled(),
                egui::Button::new("Runtime UI editor"),
            )
            .clicked()
        {
            if let Err(error) = self.open_runtime_ui_tool(None) {
                self.editor.error = Some(format!("Open runtime UI editor: {error:#}"));
            }
            ui.close();
        }
    }

    fn project_menu(&mut self, ui: &mut egui::Ui) {
        self.tool_menu_item(ui, Panel::ProjectSettings, "Project Settings");
        if ui.button("Input Map").clicked() {
            if let Err(error) = self.open_tool(Panel::ProjectSettings) {
                self.editor.error = Some(format!("Open Input Map: {error:#}"));
            } else {
                self.editor.show_project_input_map();
            }
            self.viewport_focused = false;
            ui.close();
        }
        ui.separator();
        ui.menu_button("Source Control", |ui| {
            for panel in [Panel::SourceControl, Panel::GitHistory, Panel::GitDiff] {
                self.tool_menu_item(ui, panel, panel.label());
            }
        });
        self.editor.action_button(ui, MIGRATE_COMPONENTS);
        self.tool_menu_item(ui, Panel::Export, "Export project…");
    }

    fn add_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Gameplay", |ui| {
            self.editor.action_button(ui, FIRST_PERSON_RIG);
            self.editor.action_button(ui, THIRD_PERSON_RIG);
            self.editor.action_button(ui, ADD_GOAL);
        });
    }

    fn play_menu(&mut self, ui: &mut egui::Ui) {
        for action in [PLAY_START, PLAY_PAUSE, PLAY_STEP, PLAY_STOP] {
            self.editor.action_button(ui, action);
        }
        self.editor.follow_live_scene_checkbox(ui);
        self.editor.action_button(ui, OPEN_LAST_PLAYED_SCENE);
        self.editor.tool_action(ui, PLAY_MUTE_AUDIO, None);
        ui.separator();
        self.editor.action_button(ui, APPLY_PLAY_POSITIONS);
        ui.menu_button("External Run", |ui| self.scene_run_menu(ui));
    }

    fn window_menu(&mut self, ui: &mut egui::Ui) {
        for panel in [Panel::ScriptEditor, Panel::Profiler] {
            self.tool_menu_item(ui, panel, panel.label());
        }
        ui.menu_button("Panels", |ui| {
            for panel in Panel::ALL {
                if self.ensure_panel_available(panel).is_err()
                    || panel == Panel::RuntimeUi
                    || tool_windows::PANELS.contains(&panel)
                {
                    continue;
                }
                let visible = self.layout.panel_visible(panel);
                if ui.selectable_label(visible, panel.label()).clicked()
                    && let Err(error) = self.set_panel_visible(panel, !visible)
                {
                    self.editor.error = Some(format!("{}: {error:#}", panel.label()));
                }
            }
        });
        if self.editor.extensions.dock_panels().next().is_some() {
            ui.menu_button("Plugin Panels", |ui| {
                let panels: Vec<_> = self
                    .editor
                    .extensions
                    .dock_panels()
                    .map(|(id, label)| (id, label.to_owned()))
                    .collect();
                for (id, label) in panels {
                    self.tool_menu_item(ui, Panel::Plugin(id), &label);
                }
            });
        }
        ui.separator();
        if ui.button("Restore default layout").clicked() {
            self.close_tool_windows();
            self.layout.reset();
            self.viewport_focused = false;
            ui.close();
        }
        if ui.button("Save layout").clicked() {
            self.save_layout();
            ui.close();
        }
    }

    fn tool_menu_item(&mut self, ui: &mut egui::Ui, panel: Panel, label: &str) {
        if self.ensure_panel_available(panel).is_ok() && ui.button(label).clicked() {
            if let Err(error) = self.open_tool(panel) {
                self.editor.error = Some(format!("Open {}: {error:#}", panel.label()));
            }
            self.viewport_focused = false;
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Editor;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
    use zeph_render::editing::EditSession;

    #[test]
    fn menubar_opens_the_two_settings_windows_from_distinct_menus() -> anyhow::Result<()> {
        let session = EditSession::read_manifest(
            &br#"{
                "version":1,"title":"Menus","default_scene":"main",
                "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
            }"#[..],
        )?;
        let root = tempfile::tempdir()?;
        let editor = Editor::from_session(session, root.path(), None);
        let mut app = EditorApp::from_editor(editor, root.path(), None);
        let ctx = egui::Context::default();
        let frame = |app: &mut EditorApp, events| {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480.0, 360.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.menu_bar(ui);
                },
            )
        };
        let click = |app: &mut EditorApp, output: &egui::FullOutput, label| {
            let pos = menu_item(output, label).unwrap_or_else(|| panic!("missing {label}"));
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(app, vec![Event::PointerMoved(pos), button(true)]);
            frame(app, vec![button(false)]);
            frame(app, vec![])
        };

        let mut output = frame(&mut app, vec![]);
        assert!(menu_item(&output, "Tools").is_none());
        for (root, panel) in [
            ("Edit", Panel::Preferences),
            ("Project", Panel::ProjectSettings),
        ] {
            output = click(&mut app, &output, root);
            output = click(&mut app, &output, panel.label());
            assert!(app.tool_windows.contains(panel));
            assert!(menu_item(&output, panel.label()).is_none());
        }
        output = click(&mut app, &output, "Edit");
        output = click(&mut app, &output, Panel::EditHistory.label());
        assert!(app.layout.panel_active(Panel::EditHistory));
        output = click(&mut app, &output, "Edit");
        click(&mut app, &output, "Keyboard shortcuts");
        assert!(app.tool_windows.contains(Panel::Preferences));
        let output = ctx.run_ui(RawInput::default(), |ui| app.editor.preferences_panel(ui));
        assert!(menu_item(&output, "Filter commands or shortcuts").is_some());
        Ok(())
    }

    fn menu_item(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
    }
}
