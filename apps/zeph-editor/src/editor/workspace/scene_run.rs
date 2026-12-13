use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::settings::GraphicsPreset;

use super::{EditorApp, Panel};
use crate::editor::actions::{RUN_CURRENT_SCENE, RUN_SPECIFIC_SCENE, SAVE};
use crate::editor::exporter::PlayBackend;

pub(in crate::editor) enum SceneRunAction {
    Current,
    Choose,
}

pub(super) enum SceneRunDialog {
    Choose { query: String, focus: bool },
    Save { scene: String },
}

impl EditorApp {
    pub(super) fn scene_run_menu(&mut self, ui: &mut egui::Ui) {
        let running = self.exporter.player_running();
        ui.add_enabled_ui(!running && !self.exporter.checking_package(), |ui| {
            if cfg!(all(windows, target_arch = "x86_64")) {
                ui.label("Standalone Play backend");
                ui.radio_value(
                    &mut self.exporter.source_backend,
                    PlayBackend::ProjectDefault,
                    "Project default",
                );
                ui.radio_value(
                    &mut self.exporter.source_backend,
                    PlayBackend::NativeVulkan,
                    "Native Vulkan",
                );
                ui.radio_value(
                    &mut self.exporter.source_backend,
                    PlayBackend::Direct3d12,
                    "Direct3D 12 (wgpu)",
                );
                ui.separator();
            }
            let preset_label = |preset: GraphicsPreset| match preset {
                GraphicsPreset::Project => "Use project graphics",
                _ => preset.label(),
            };
            ui.label("Graphics preset for this run");
            egui::ComboBox::from_id_salt("external-run-graphics")
                .selected_text(preset_label(self.exporter.source_preset))
                .show_ui(ui, |ui| {
                    for preset in GraphicsPreset::ALL {
                        ui.selectable_value(
                            &mut self.exporter.source_preset,
                            preset,
                            preset_label(preset),
                        );
                    }
                })
                .response
                .on_hover_text("Graphics preset for this standalone launch");
            ui.separator();
            self.editor.action_button(ui, RUN_CURRENT_SCENE);
            self.editor.action_button(ui, RUN_SPECIFIC_SCENE);
        });
        if running && ui.button("Stop standalone player").clicked() {
            self.exporter.stop_player();
            ui.close();
        }
        ui.separator();
        if ui.button("Open Project Settings").clicked() {
            if let Err(error) = self.open_tool(Panel::ProjectSettings) {
                self.editor.error = Some(format!("Open Project Settings: {error:#}"));
            }
            self.viewport_focused = false;
            ui.close();
        }
    }

    pub(super) fn dispatch_scene_run_action(&mut self, ctx: &egui::Context) {
        let Some(action) = self.editor.scene_run_action.take() else {
            return;
        };
        let result = match action {
            SceneRunAction::Current => self.prepare_scene_run(self.editor.selected.clone()),
            SceneRunAction::Choose => self.exporter.check_source_player().map(|()| {
                self.scene_run_dialog = Some(SceneRunDialog::Choose {
                    query: String::new(),
                    focus: true,
                });
            }),
        };
        self.report_scene_run(result);
        ctx.request_repaint();
    }

    pub(super) fn show_scene_run_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut dialog) = self.scene_run_dialog.take() else {
            return false;
        };
        let response = egui::Modal::new(egui::Id::new("editor-scene-run")).show(ctx, |ui| {
            ui.set_width(390.0);
            match &mut dialog {
                SceneRunDialog::Choose { query, focus } => {
                    ui.heading("Run specific scene externally");
                    let search = ui.add(
                        egui::TextEdit::singleline(query)
                            .hint_text("Search by scene title or ID")
                            .desired_width(f32::INFINITY),
                    );
                    if std::mem::take(focus) {
                        search.request_focus();
                    }
                    let query = query.to_lowercase();
                    let picked = egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .show(ui, |ui| {
                            let mut picked = None;
                            for scene in &self.editor.session.project().scenes {
                                let title = scene.title.to_lowercase();
                                if !title.contains(&query) && !scene.id.contains(&query) {
                                    continue;
                                }
                                if ui
                                    .button(format!("{} ({})", scene.title, scene.id))
                                    .clicked()
                                {
                                    picked = Some(scene.id.clone());
                                }
                            }
                            picked
                        })
                        .inner;
                    (picked, ui.button("Cancel").clicked())
                }
                SceneRunDialog::Save { scene } => {
                    ui.heading("Save project before running?");
                    ui.label("The standalone player opens the saved project.");
                    let (save, cancel) = ui
                        .horizontal(|ui| {
                            (
                                ui.button("Save and run").clicked(),
                                ui.button("Cancel").clicked(),
                            )
                        })
                        .inner;
                    (save.then(|| scene.clone()), cancel)
                }
            }
        });
        if let Some(scene) = response.inner.0 {
            let result = match dialog {
                SceneRunDialog::Choose { .. } => self.prepare_scene_run(scene),
                SceneRunDialog::Save { .. } => self.save_and_run_scene(scene),
            };
            self.report_scene_run(result);
            ctx.request_repaint();
        } else if !response.inner.1 && !response.should_close() {
            self.scene_run_dialog = Some(dialog);
        }
        true
    }

    fn prepare_scene_run(&mut self, scene: String) -> Result<()> {
        self.exporter.check_source_player()?;
        if self.editor.session.is_dirty() {
            self.scene_run_dialog = Some(SceneRunDialog::Save { scene });
            return Ok(());
        }
        self.run_saved_scene(scene)
    }

    fn save_and_run_scene(&mut self, scene: String) -> Result<()> {
        self.exporter.check_source_player()?;
        self.editor.session.project().scene_index(Some(&scene))?;
        if self.editor.session.is_dirty() {
            self.editor.invoke_action(SAVE, None)?;
        }
        self.run_saved_scene(scene)
    }

    fn run_saved_scene(&mut self, scene: String) -> Result<()> {
        ensure!(
            !self.editor.session.has_active_transaction() && !self.editor.session.is_dirty(),
            "Finish and save the current edit before running"
        );
        self.editor.session.project().scene_index(Some(&scene))?;
        let document = self
            .editor
            .document
            .as_ref()
            .context("No document is open")?;
        document
            .check_source()
            .context("Reopen the project before running it")?;
        let notice = self.exporter.launch_source(
            document.path(),
            scene.clone(),
            self.editor.session.project().nvidia(),
        )?;
        self.editor.status = notice.map_or_else(
            || format!("Started standalone player for {scene}"),
            |notice| format!("Started standalone player for {scene}. {notice}"),
        );
        self.editor.error = None;
        Ok(())
    }

    fn report_scene_run(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.editor.error = Some(format!("Run standalone: {error:#}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use zeph_render::editing::EditCommand;

    use super::*;
    use crate::editor::{Document, Editor};

    #[test]
    fn standalone_rejects_unsaved_and_externally_changed_documents() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let path = root.join("alternate.json");
        let saved = br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"item","name":"Item"}]}}]
        }"#;
        fs::write(&path, saved)?;
        let (document, session) = Document::load(&path)?;
        let mut editor = Editor::from_session(session, root, None);
        editor.document = Some(document);
        let mut app = EditorApp::from_editor(editor, root, None);

        app.editor.session.execute(EditCommand::SetProjectTitle {
            title: "Unsaved".into(),
        })?;
        let error = app.run_saved_scene("workshop".into()).unwrap_err();
        assert!(error.to_string().contains("save the current edit"));
        assert_eq!(fs::read(&path)?, saved);
        assert!(!app.exporter.player_running());

        app.editor.session.execute(EditCommand::Undo {})?;
        assert!(!app.editor.session.is_dirty());
        let mut changed = saved.to_vec();
        changed.push(b'\n');
        fs::write(&path, &changed)?;
        let error = app.run_saved_scene("workshop".into()).unwrap_err();
        assert!(error.to_string().contains("Reopen the project"));
        assert_eq!(fs::read(&path)?, changed);
        assert!(!app.exporter.player_running());
        Ok(())
    }
}
