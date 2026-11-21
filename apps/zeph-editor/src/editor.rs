use std::{io::Write, path::Path};

use anyhow::{Context, Result};
use eframe::egui::{self, Color32, RichText};
use eframe::egui_wgpu;
use zeph_render::EntityScene;
use zeph_render::editing::{CameraProjection, EditCommand, EditSession};
use zeph_rhi::AntiAliasing;

use crate::preview::{Preview, SIZE};

mod entities;
mod layout;
mod workspace;

use entities::EntityEditor;
pub(super) use workspace::EditorApp;

const PANEL: Color32 = Color32::from_rgb(25, 30, 40);
const VIEWPORT: Color32 = Color32::from_rgb(14, 18, 26);
const ACCENT: Color32 = Color32::from_rgb(107, 215, 198);
const MUTED: Color32 = Color32::from_rgb(164, 178, 195);
const ERROR: Color32 = Color32::from_rgb(251, 161, 142);

pub(super) struct Editor {
    session: EditSession,
    selected: String,
    entities: EntityEditor,
    title: String,
    background: [f32; 3],
    save_path: String,
    status: String,
    error: Option<String>,
    render_state: Option<egui_wgpu::RenderState>,
    preview: Option<Preview>,
    preview_ready: bool,
    preview_pending: bool,
    anti_aliasing: AntiAliasing,
    restart_preview: Option<PreviewRestart>,
}

#[derive(Clone, Copy)]
enum PreviewRestart {
    Reset,
    PreserveTick,
}

impl Editor {
    pub fn new(context: &eframe::CreationContext<'_>, session: EditSession, root: &Path) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = PANEL;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = VIEWPORT;
        visuals.selection.bg_fill = Color32::from_rgb(36, 76, 80);
        visuals.selection.stroke.color = ACCENT;
        visuals.override_text_color = Some(Color32::from_rgb(228, 235, 243));
        context.egui_ctx.set_theme(egui::Theme::Dark);
        context.egui_ctx.set_visuals(visuals);
        let selected = session.inspect().default_scene.to_owned();
        let mut editor = Self {
            session,
            selected,
            entities: EntityEditor::default(),
            title: String::new(),
            background: [0.0; 3],
            save_path: root.join("project.edited.json").display().to_string(),
            status: String::from("Project loaded"),
            error: None,
            render_state: context.wgpu_render_state.clone(),
            preview: None,
            preview_ready: false,
            preview_pending: true,
            anti_aliasing: AntiAliasing::Off,
            restart_preview: Some(PreviewRestart::Reset),
        };
        editor.reload_inspector();
        editor.refresh_entities(None);
        editor
    }

    fn reload_inspector(&mut self) {
        if let Ok(scene) = self.session.inspect_scene(&self.selected) {
            self.title.clone_from(&scene.scene.title);
            self.background = scene.background();
        }
    }

    fn select(&mut self, id: String) {
        self.selected = id;
        self.reload_inspector();
        self.entities.clear_selection();
        self.refresh_entities(None);
        self.preview_ready = false;
        self.error = None;
        self.status = format!("Selected {}", self.selected);
        self.restart_preview = Some(PreviewRestart::Reset);
        self.preview_pending = true;
    }

    fn projection(&self) -> Option<CameraProjection> {
        self.session
            .inspect_scene(&self.selected)
            .ok()?
            .camera_projection()
    }

    fn refresh_entities(&mut self, preferred: Option<&str>) {
        self.entities
            .refresh(scene_entities(&self.session, &self.selected), preferred);
    }

    fn execute(&mut self, command: EditCommand) {
        let projection = self.projection();
        let history = matches!(command, EditCommand::Undo {} | EditCommand::Redo {});
        let before = if history {
            scene_entities(&self.session, &self.selected).cloned()
        } else {
            None
        };
        let entity_edit = match &command {
            EditCommand::CreateEntity { scene, .. }
            | EditCommand::DeleteEntity { scene, .. }
            | EditCommand::RenameEntity { scene, .. }
            | EditCommand::SetEntityTransform { scene, .. }
            | EditCommand::ReparentEntity { scene, .. }
            | EditCommand::SetEntityVisual { scene, .. } => scene == &self.selected,
            _ => false,
        };
        let selection = match &command {
            EditCommand::CreateEntity { scene, entity } if scene == &self.selected => {
                Some(Some(entity.id.clone()))
            }
            EditCommand::DeleteEntity { scene, entity } if scene == &self.selected => {
                let parent = scene_entities(&self.session, scene)
                    .and_then(|data| {
                        data.entities
                            .iter()
                            .find(|candidate| candidate.id == *entity)
                    })
                    .and_then(|candidate| candidate.parent.clone());
                Some(parent)
            }
            _ => None,
        };
        match self.session.execute(command) {
            Ok(()) => {
                let entity_history =
                    history && scene_entities(&self.session, &self.selected) != before.as_ref();
                if history {
                    self.reload_inspector();
                }
                if entity_history || selection.is_some() {
                    self.refresh_entities(selection.as_ref().and_then(|id| id.as_deref()));
                }
                if entity_edit || entity_history {
                    self.restart_preview
                        .get_or_insert(PreviewRestart::PreserveTick);
                } else if self.projection() != projection {
                    self.restart_preview = Some(PreviewRestart::Reset);
                }
                self.preview_pending = true;
                self.error = None;
                self.status = format!("{} · edit applied", self.selected);
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn update_preview(&mut self) {
        if !std::mem::take(&mut self.preview_pending) {
            return;
        }
        let result = (|| {
            let state = self
                .render_state
                .as_ref()
                .context("eframe wgpu render state unavailable")?;
            let preview = match &mut self.preview {
                Some(preview) => {
                    preview.set_anti_aliasing(state, self.anti_aliasing)?;
                    preview
                }
                slot @ None => slot.insert(Preview::for_egui(state, self.anti_aliasing)?),
            };
            let project = self.session.project();
            let index = project.scene_index(Some(&self.selected))?;
            if let Some(restart) = self.restart_preview {
                match restart {
                    PreviewRestart::Reset => preview.select(project, index)?,
                    PreviewRestart::PreserveTick => preview.rebuild(project, index)?,
                }
                self.restart_preview = None;
            }
            preview.render(project, index)
        })();
        self.preview_ready = result.is_ok();
        if let Err(error) = result {
            self.error = Some(format!("Preview: {error:#}"));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, panels: impl FnOnce(&mut egui::Ui)) {
        let summary = self.session.inspect();
        let (undo, redo) = (summary.can_undo, summary.can_redo);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Zeph3D").size(21.0).strong().color(ACCENT));
            ui.separator();
            ui.label(RichText::new(summary.title).size(16.0).strong());
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(undo, egui::Button::new("Undo")).clicked() {
                self.execute(EditCommand::Undo {});
            }
            if ui.add_enabled(redo, egui::Button::new("Redo")).clicked() {
                self.execute(EditCommand::Redo {});
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.save_path)
                    .hint_text("Manifest destination")
                    .desired_width(325.0),
            );
            if ui.button("Save copy").clicked() {
                let path = Path::new(&self.save_path);
                match save_manifest(&self.session, path) {
                    Ok(()) => {
                        self.status = format!("Saved {}", path.display());
                        self.error = None;
                    }
                    Err(error) => self.error = Some(format!("Save: {error:#}")),
                }
            }
            ui.separator();
            panels(ui);
        });
    }

    fn hierarchy(&mut self, ui: &mut egui::Ui) {
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let command = self.entities.browser(ui, &self.selected, scene);
            if let Some(command) = command {
                self.execute(command);
            }
        } else {
            ui.label(RichText::new("This scene has no editable entities").color(MUTED));
        }
    }

    fn project_browser(&mut self, ui: &mut egui::Ui) {
        let summary = self.session.inspect();
        let mut selection = None;
        ui.heading("Scenes");
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("project-browser")
            .show(ui, |ui| {
                for scene in &summary.scenes {
                    let response = ui
                        .add_sized(
                            [ui.available_width(), 25.0],
                            egui::Button::new(scene.title)
                                .truncate()
                                .selected(scene.id == self.selected),
                        )
                        .on_hover_text(scene.id);
                    if response.clicked() && scene.id != self.selected {
                        selection = Some(scene.id.to_owned());
                    }
                }
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(9.0);
                ui.heading("Assets");
                ui.add_space(6.0);
                for asset in &summary.assets {
                    ui.add(
                        egui::Label::new(RichText::new(asset.as_str()).monospace().color(MUTED))
                            .truncate(),
                    )
                    .on_hover_text(asset.as_str());
                }
            });
        if let Some(id) = selection {
            self.select(id);
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let command =
                self.entities
                    .inspector(ui, &self.selected, scene, self.session.mesh_assets());
            if let Some(command) = command {
                self.execute(command);
            }
            ui.separator();
            ui.heading("Scene");
        }
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return;
        };
        let title_changed = self.title != scene.scene.title;
        let background = scene.background();
        let projection = scene.camera_projection();
        let assets: Vec<_> = scene
            .assets
            .iter()
            .map(|asset| asset.as_str().to_owned())
            .collect();
        let project = self.session.project();
        let is_default = project
            .scene_index(None)
            .is_ok_and(|index| project.scenes[index].id == self.selected);
        ui.label(RichText::new(&self.selected).monospace().color(ACCENT));
        ui.add_space(10.0);
        ui.label("Scene title");
        ui.text_edit_singleline(&mut self.title);
        if ui
            .add_enabled(title_changed, egui::Button::new("Apply title"))
            .clicked()
        {
            self.execute(EditCommand::SetSceneTitle {
                scene: self.selected.clone(),
                title: self.title.clone(),
            });
        }
        ui.add_space(12.0);
        ui.label("Background · linear RGB");
        for (channel, label) in self.background.iter_mut().zip(["Red", "Green", "Blue"]) {
            ui.add(egui::Slider::new(channel, 0.0..=1.0).text(label));
        }
        if ui
            .add_enabled(
                self.background != background,
                egui::Button::new("Apply color"),
            )
            .clicked()
        {
            self.execute(EditCommand::SetSceneBackground {
                scene: self.selected.clone(),
                color: self.background,
            });
        }
        if let Some(projection) = projection {
            ui.add_space(12.0);
            ui.label("Camera projection");
            let mut selected = projection;
            egui::ComboBox::from_id_salt("projection")
                .selected_text(projection_name(selected))
                .show_ui(ui, |ui| {
                    for option in [CameraProjection::Perspective, CameraProjection::Isometric] {
                        ui.selectable_value(&mut selected, option, projection_name(option));
                    }
                });
            if selected != projection {
                self.execute(EditCommand::SetSceneProjection {
                    scene: self.selected.clone(),
                    projection: selected,
                });
            }
        }
        ui.add_space(12.0);
        let default_label = if is_default {
            "Default scene"
        } else {
            "Set as default scene"
        };
        if ui
            .add_enabled(!is_default, egui::Button::new(default_label))
            .clicked()
        {
            self.execute(EditCommand::SetDefaultScene {
                scene: self.selected.clone(),
            });
        }
        if !assets.is_empty() {
            ui.add_space(14.0);
            ui.separator();
            ui.label("Scene assets");
            for asset in assets {
                ui.add(egui::Label::new(RichText::new(&asset).monospace().color(MUTED)).truncate())
                    .on_hover_text(asset);
            }
        }
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        self.update_preview();
        ui.horizontal(|ui| {
            ui.heading("Viewport");
            let tick = self.preview.as_ref().map_or(0, Preview::tick);
            ui.label(
                RichText::new(format!("Tick {tick}"))
                    .monospace()
                    .color(MUTED),
            );
            if ui
                .add_enabled(self.preview_ready, egui::Button::new("Step"))
                .clicked()
                && let Some(preview) = &mut self.preview
            {
                match preview.step() {
                    Ok(()) => self.preview_pending = true,
                    Err(error) => self.error = Some(format!("{error:#}")),
                }
            }
            let reset_label = if self.preview_ready { "Reset" } else { "Retry" };
            if ui.button(reset_label).clicked() {
                self.restart_preview = Some(PreviewRestart::Reset);
                self.preview_pending = true;
                self.error = None;
            }
            let previous_aa = self.anti_aliasing;
            egui::ComboBox::from_id_salt("viewport-anti-aliasing")
                .selected_text(match self.anti_aliasing {
                    AntiAliasing::Off => "AA Off",
                    AntiAliasing::Msaa4x => "MSAA 4×",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.anti_aliasing, AntiAliasing::Off, "AA Off");
                    ui.selectable_value(&mut self.anti_aliasing, AntiAliasing::Msaa4x, "MSAA 4×");
                });
            if self.anti_aliasing != previous_aa {
                self.preview_pending = true;
                self.error = None;
            }
        });
        ui.add_space(6.0);
        ui.centered_and_justified(|ui| {
            if let Some(preview) = self.preview.as_ref().filter(|_| self.preview_ready) {
                let available = ui.available_size();
                let size = egui::vec2(SIZE.width as f32, SIZE.height as f32);
                let scale = (available.x / size.x).min(available.y / size.y).max(0.0);
                ui.image((preview.texture_id(), size * scale));
            } else {
                ui.label(RichText::new("Scene preview unavailable").color(MUTED));
            }
        });
    }

    fn diagnostics(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Diagnostics").strong());
            ui.separator();
            if let Some(preview) = &self.preview {
                ui.label(RichText::new(preview.adapter_name()).color(MUTED));
                if self.preview_ready && self.anti_aliasing != preview.anti_aliasing() {
                    ui.label(RichText::new("MSAA 4× unavailable on this device").color(MUTED));
                }
            }
        });
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(ERROR));
        } else {
            ui.label(RichText::new(&self.status).color(MUTED));
        }
    }
}

fn scene_entities<'a>(session: &'a EditSession, id: &str) -> Option<&'a EntityScene> {
    let project = session.project();
    let index = project.scene_index(Some(id)).ok()?;
    project.scenes[index].entities()
}

fn projection_name(projection: CameraProjection) -> &'static str {
    match projection {
        CameraProjection::Perspective => "Perspective",
        CameraProjection::Isometric => "Isometric",
    }
}

fn save_manifest(session: &EditSession, path: &Path) -> Result<()> {
    let bytes = session.manifest_json()?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .with_context(|| format!("install manifest {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_copy_preserves_an_existing_manifest() -> Result<()> {
        let mut session = EditSession::read_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"triangle",
                "scenes":[{"id":"triangle","title":"Triangle","background":[0,0,0],"geometry":{"type":"triangle"}}]
            }"#
            .as_slice(),
        )?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("project.json");
        save_manifest(&session, &path)?;
        session.execute(EditCommand::SetProjectTitle {
            title: "Another title".into(),
        })?;
        assert!(save_manifest(&session, &path).is_err());
        assert_eq!(
            EditSession::load(directory.path())?.project().title,
            "Project"
        );
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }
}
