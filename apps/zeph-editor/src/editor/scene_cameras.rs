use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::{CameraDisplay, Scene, SceneCamera, SceneCameras, editing::EditCommand};
use zeph_rhi::ascii::Source;

use super::{Editor, navigation::CameraCommand, scene_tabs::available_id, theme};

pub(super) const SET_SCENE_CAMERAS: &str = "set_scene_cameras";

#[derive(Default)]
pub(super) struct Settings {
    pub open: bool,
    name: String,
    error: Option<String>,
}

enum Change {
    Capture,
    Update(String),
    SetPlay(Option<String>),
    Remove(String),
}

impl Editor {
    pub(super) fn camera_scene(&self) -> Option<&Scene> {
        let project = self.session.project();
        project
            .scenes
            .get(project.scene_index(Some(&self.selected)).ok()?)
    }

    pub(super) fn preview_scene_camera(&self) -> Option<&SceneCamera> {
        let id = self.navigation.scene_cameras.get(&self.selected)?;
        self.camera_scene()?.cameras.find(id)
    }

    pub(super) fn select_scene_camera(&mut self, camera: Option<String>) -> Result<()> {
        let selected = self.preview_scene_camera().map(|view| view.id.as_str());
        if selected == camera.as_deref() {
            return Ok(());
        }
        if let Some(id) = camera {
            ensure!(
                self.camera_scene()
                    .and_then(|scene| scene.cameras.find(&id))
                    .is_some(),
                "Unknown scene camera {id:?}"
            );
            self.navigation
                .scene_cameras
                .insert(self.selected.clone(), id);
        } else {
            self.navigation.scene_cameras.remove(&self.selected);
        }
        self.invalidate_motion_history();
        self.update_motion_mode();
        Ok(())
    }

    pub(super) fn viewport_ascii_source(&self) -> Option<Source> {
        if !self.play.active()
            && let Some(view) = self.preview_scene_camera()
        {
            return display_source(view.display);
        }
        self.ascii_source
    }

    pub(super) fn set_ascii_source(&mut self, source: Option<Source>) -> Result<()> {
        if !self.play.active()
            && let Some(view) = self.preview_scene_camera()
        {
            if display_source(view.display) == source {
                return Ok(());
            }
            let id = view.id.as_str();
            let mut cameras = self
                .camera_scene()
                .expect("selected camera scene")
                .cameras
                .clone();
            cameras
                .views
                .iter_mut()
                .find(|view| view.id == id)
                .expect("selected camera")
                .display = source_display(source);
            return self.edit_scene_cameras(cameras);
        }
        if self.ascii_source != source {
            self.ascii_source = source;
            self.update_motion_mode();
        }
        Ok(())
    }

    pub(super) fn viewport_camera_controls(&mut self, ui: &mut egui::Ui) {
        let mut action = None;
        let mut open_settings = false;
        if let Some(scene) = self
            .camera_scene()
            .filter(|scene| zeph_render::EditorCamera::supports_scene(scene))
        {
            let selected = self.preview_scene_camera();
            egui::ComboBox::from_id_salt("viewport-camera")
                .selected_text(selected.map_or("Editor camera", |view| view.name.as_str()))
                .width(112.0)
                .truncate()
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(selected.is_none(), "Editor camera")
                        .clicked()
                    {
                        action = Some(None);
                    }
                    for view in &scene.cameras.views {
                        if ui
                            .selectable_label(selected == Some(view), &view.name)
                            .clicked()
                        {
                            action = Some(Some(view.id.clone()));
                        }
                    }
                    ui.separator();
                    if ui.button("Camera settings…").clicked() {
                        open_settings = true;
                        ui.close();
                    }
                })
                .response
                .on_hover_text("Choose an editor or saved scene camera");
        }
        self.camera_settings.open |= open_settings;
        if let Some(camera) = action
            && let Err(error) = self.navigate(CameraCommand::SelectSceneCamera { camera })
        {
            self.error = Some(format!("Camera: {error:#}"));
        }
        self.viewport_display_control(ui);
    }

    pub(super) fn viewport_display_control(&mut self, ui: &mut egui::Ui) {
        let before = self.viewport_ascii_source();
        let mut source = before;
        egui::ComboBox::from_id_salt("viewport-display")
            .selected_text(display_label(before))
            .width(85.0)
            .show_ui(ui, |ui| {
                for option in [None, Some(Source::Color), Some(Source::Depth)] {
                    ui.selectable_value(&mut source, option, display_label(option));
                }
            })
            .response
            .on_hover_text("Camera display. ASCII pauses Temporal AA and motion vectors.");
        if source != before
            && let Err(error) = self.set_ascii_source(source)
        {
            self.error = Some(format!("Camera display: {error:#}"));
        }
    }

    pub(super) fn show_camera_settings(&mut self, ctx: &egui::Context) -> bool {
        if !self.camera_settings.open {
            return false;
        }
        let mut state = std::mem::take(&mut self.camera_settings);
        let mut speed = self.fly_speed();
        let mut change = None;
        let mut close = false;
        let dialog = egui::Modal::new(egui::Id::new("scene-camera-settings")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Camera settings");
            ui.horizontal(|ui| {
                let label = ui.label("Fly speed");
                ui.add(
                    egui::DragValue::new(&mut speed)
                        .range(0.05..=10_000.0)
                        .speed(0.15)
                        .suffix(" units/s"),
                )
                .labelled_by(label.id);
            });
            if let Some(scene) = self
                .camera_scene()
                .filter(|scene| scene.supports_authored_cameras())
            {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.name)
                            .hint_text("Camera name")
                            .desired_width(170.0)
                            .char_limit(64),
                    );
                    if ui
                        .add_enabled(
                            !state.name.trim().is_empty()
                                && scene.cameras.views.len() < SceneCameras::MAX_VIEWS,
                            egui::Button::new("Save current view"),
                        )
                        .clicked()
                    {
                        change = Some(Change::Capture);
                    }
                });
                if scene.cameras.play.is_some() && ui.button("Use automatic Play camera").clicked()
                {
                    change = Some(Change::SetPlay(None));
                }
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for view in &scene.cameras.views {
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(&view.name);
                                ui.weak(display_label(display_source(view.display)));
                                if ui
                                    .button("Update pose")
                                    .on_hover_text("Copy the current viewport pose to this camera")
                                    .clicked()
                                {
                                    change = Some(Change::Update(view.id.clone()));
                                }
                                let active =
                                    scene.cameras.play.as_deref() == Some(view.id.as_str());
                                if ui
                                    .add_enabled(
                                        !active,
                                        egui::Button::new(if active {
                                            "Play camera"
                                        } else {
                                            "Set for Play"
                                        }),
                                    )
                                    .clicked()
                                {
                                    change = Some(Change::SetPlay(Some(view.id.clone())));
                                }
                                if ui.button("Remove").clicked() {
                                    change = Some(Change::Remove(view.id.clone()));
                                }
                            });
                        }
                    });
            } else {
                ui.weak("Save cameras in a 3D scene with a static camera.");
            }
            if let Some(error) = &state.error {
                ui.colored_label(theme::ERROR, error);
            }
            close = ui.button("Done").clicked();
        });
        if speed != self.fly_speed()
            && let Err(error) = self.navigate(CameraCommand::SetSpeed {
                units_per_second: speed,
            })
        {
            state.error = Some(format!("{error:#}"));
        }
        if let Some(change) = change {
            match self.apply_camera_settings(change, &state.name) {
                Ok(()) => {
                    state.name.clear();
                    state.error = None;
                }
                Err(error) => state.error = Some(format!("{error:#}")),
            }
        }
        if !close && !dialog.should_close() {
            self.camera_settings = state;
        }
        true
    }

    fn apply_camera_settings(&mut self, change: Change, name: &str) -> Result<()> {
        let mut cameras = self
            .camera_scene()
            .context("No scene is open")?
            .cameras
            .clone();
        let mut preview = None;
        match change {
            Change::Capture => {
                let name = name.trim().to_owned();
                let id = available_id(&name, "camera", |id| cameras.find(id).is_some());
                let pose = self
                    .editor_camera()
                    .context("This scene has no viewport camera")?
                    .pose();
                cameras.views.push(SceneCamera {
                    id: id.clone(),
                    name,
                    pose,
                    display: source_display(self.viewport_ascii_source()),
                });
                preview = Some(id);
            }
            Change::Update(id) => {
                let pose = self
                    .editor_camera()
                    .context("This scene has no viewport camera")?
                    .pose();
                cameras
                    .views
                    .iter_mut()
                    .find(|view| view.id == id)
                    .context("Camera was removed")?
                    .pose = pose;
            }
            Change::SetPlay(camera) => cameras.play = camera,
            Change::Remove(id) => {
                cameras.views.retain(|view| view.id != id);
                if cameras.play.as_deref() == Some(id.as_str()) {
                    cameras.play = None;
                }
            }
        }
        self.edit_scene_cameras(cameras)?;
        if let Some(id) = preview {
            self.select_scene_camera(Some(id))?;
        }
        Ok(())
    }

    fn edit_scene_cameras(&mut self, cameras: SceneCameras) -> Result<()> {
        self.invoke_action(
            SET_SCENE_CAMERAS,
            Some(EditCommand::SetSceneCameras {
                scene: self.selected.clone(),
                cameras,
            }),
        )
    }
}

fn display_source(display: CameraDisplay) -> Option<Source> {
    match display {
        CameraDisplay::Scene => None,
        CameraDisplay::AsciiColor => Some(Source::Color),
        CameraDisplay::AsciiDepth => Some(Source::Depth),
    }
}

fn source_display(source: Option<Source>) -> CameraDisplay {
    match source {
        None => CameraDisplay::Scene,
        Some(Source::Color) => CameraDisplay::AsciiColor,
        Some(Source::Depth) => CameraDisplay::AsciiDepth,
    }
}

fn display_label(source: Option<Source>) -> &'static str {
    match source {
        None => "Scene color",
        Some(Source::Color) => "ASCII color",
        Some(Source::Depth) => "ASCII depth",
    }
}
