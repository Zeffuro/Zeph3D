use std::collections::HashMap;

use anyhow::{Context, Result};
use eframe::egui;
use zeph_render::{
    CameraDisplay, CameraMotion, CheckpointShotSettings, Scene, SceneCamera, SceneCameras,
    editing::EditCommand,
};
use zeph_rhi::ascii::Source;

use super::{Editor, navigation::CameraCommand, scene_tabs::available_id};

pub(super) const SET_SCENE_CAMERAS: &str = "set_scene_cameras";

mod lens;
mod motion;
mod placed;
pub(super) use placed::name as camera_name;

#[derive(Default)]
pub(super) struct Settings {
    pub open: bool,
    name: String,
    error: Option<String>,
    shot: Option<ShotDraft>,
    lens_camera: Option<String>,
    motion_camera: Option<String>,
    scrub: HashMap<String, HashMap<String, f64>>,
}

enum Change {
    Capture,
    Update(String),
    Lens(String, lens::Lens),
    Motion(String, Option<CameraMotion>),
    LookThrough(Option<String>),
    Detach(String),
    SetPlay(Option<String>),
    SetCheckpointShot(Option<CheckpointShotSettings>),
    SetScriptedShots(bool),
    Remove(String),
}

struct ShotDraft {
    scene: String,
    baseline: CheckpointShotSettings,
    edited: CheckpointShotSettings,
}

fn shot_settings(
    ui: &mut egui::Ui,
    draft: &mut Option<ShotDraft>,
    scene: &Scene,
    authored: &CheckpointShotSettings,
) -> Option<Change> {
    if draft
        .as_ref()
        .is_none_or(|draft| draft.scene != scene.id || draft.baseline != *authored)
    {
        *draft = Some(ShotDraft {
            scene: scene.id.clone(),
            baseline: authored.clone(),
            edited: authored.clone(),
        });
    }
    let edited = &mut draft.as_mut().expect("checkpoint shot draft").edited;
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Checkpoint hold");
        ui.add(
            egui::DragValue::new(&mut edited.ticks)
                .range(1..=SceneCameras::MAX_SHOT_TICKS)
                .suffix(" ticks"),
        )
        .labelled_by(label.id);
        let label = ui.label("Ease back");
        ui.add(
            egui::DragValue::new(&mut edited.return_ticks)
                .range(0..=SceneCameras::MAX_SHOT_TICKS)
                .suffix(" ticks"),
        )
        .labelled_by(label.id)
        .on_hover_text(
            "Use 0 to cut back immediately. Interact again to start the eased return early.",
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut edited.face_target, "Face checkpoint");
        ui.add_enabled(
            *edited != *authored,
            egui::Button::new("Apply shot settings"),
        )
        .clicked()
        .then(|| Change::SetCheckpointShot(Some(edited.clone())))
    })
    .inner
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
            let scene = self.camera_scene().context("No scene is open")?;
            scene
                .cameras
                .find(&id)
                .with_context(|| format!("Unknown scene camera {id:?}"))?
                .authored_camera_with_layers(scene, self.session.project().collision_layers())?;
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
                .selected_text(selected.map_or("Editor camera", |view| placed::name(scene, view)))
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
                            .selectable_label(selected == Some(view), placed::name(scene, view))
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
                for option in [
                    None,
                    Some(Source::Color),
                    Some(Source::Depth),
                    Some(Source::Contour),
                ] {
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
        let capture = self.editor_camera().map(zeph_render::EditorCamera::pose);
        let mut state = std::mem::take(&mut self.camera_settings);
        let mut speed = self.fly_speed();
        let mut change = None;
        let mut scrub = None;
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
                let can_set_shot = scene
                    .character()
                    .is_some_and(|character| !character.checkpoints.is_empty());
                let shot = scene.cameras.checkpoint_shot_settings();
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
                if scene.supports_scripted_shots() {
                    let mut scripted = scene.cameras.scripted_shots();
                    let allowed = scene.cameras.play.is_none();
                    let checkbox = ui.add_enabled(
                        allowed && (scripted || scene.cameras.shot_views().next().is_some()),
                        egui::Checkbox::new(&mut scripted, "Allow Luau camera shots"),
                    );
                    let checkbox = if allowed {
                        checkbox.on_hover_text("Let scripts play saved perspective views or paths and return to the follow camera.")
                    } else {
                        checkbox.on_disabled_hover_text("Use the automatic Play camera to enable Story Shots.")
                    };
                    if checkbox.changed() {
                        change = Some(Change::SetScriptedShots(scripted));
                    }
                }
                if let Some(shot) = shot
                    && let Some(settings) = shot_settings(ui, &mut state.shot, scene, shot)
                {
                    change = Some(settings);
                }
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for view in &scene.cameras.views {
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(placed::name(scene, view));
                                if scene.cameras.scripted_shots()
                                    && scene.cameras.shot_views().any(|eligible| eligible.id == view.id)
                                {
                                    ui.monospace(&view.id).on_hover_text("Camera ID for Luau scripts");
                                }
                                ui.weak(display_label(display_source(view.display)));
                                if let Some(action) = camera_actions(
                                    ui,
                                    scene,
                                    view,
                                    self.preview_scene_camera() == Some(view),
                                ) {
                                    change = Some(action);
                                }
                                if ui
                                    .selectable_label(
                                        state.lens_camera.as_deref() == Some(view.id.as_str()),
                                        "Lens",
                                    )
                                    .clicked()
                                {
                                    state.lens_camera =
                                        if state.lens_camera.as_deref() == Some(view.id.as_str()) {
                                            None
                                        } else {
                                            Some(view.id.clone())
                                        };
                                }
                                if view.attached_to.is_none()
                                    && ui
                                        .button("Update pose")
                                        .on_hover_text(
                                            "Copy the current viewport pose to this camera",
                                        )
                                        .clicked()
                                {
                                    change = Some(Change::Update(view.id.clone()));
                                }
                                if motion::available(scene, view)
                                    && ui
                                        .selectable_label(
                                            state.motion_camera.as_deref()
                                                == Some(view.id.as_str()),
                                            "Motion",
                                        )
                                        .clicked()
                                {
                                    state.motion_camera = if state.motion_camera.as_deref()
                                        == Some(view.id.as_str())
                                    {
                                        None
                                    } else {
                                        Some(view.id.clone())
                                    };
                                }
                                if can_set_shot && shot.is_some_and(|shot| shot.camera == view.id) {
                                    if ui.button("Clear checkpoint shot").clicked() {
                                        change = Some(Change::SetCheckpointShot(None));
                                    }
                                } else if can_set_shot
                                    && ui
                                        .add_enabled(
                                            scene.cameras.play.is_none()
                                                && scene.cameras.shot_views().any(|shot| shot.id == view.id),
                                            egui::Button::new("Use for checkpoint shot"),
                                        )
                                        .on_disabled_hover_text(if scene.cameras.play.is_some() {
                                            "Use the automatic Play camera to enable Story Shots."
                                        } else {
                                            "Choose a saved perspective camera with Scene display and fixed or path motion."
                                        })
                                        .clicked()
                                {
                                    let mut settings =
                                        shot.cloned().unwrap_or(CheckpointShotSettings {
                                            camera: String::new(),
                                            ticks: 150,
                                            return_ticks: 0,
                                            face_target: false,
                                        });
                                    settings.camera = view.id.clone();
                                    change = Some(Change::SetCheckpointShot(Some(settings)));
                                }
                                if ui.button("Remove").clicked() {
                                    change = Some(Change::Remove(view.id.clone()));
                                }
                            });
                            if state.lens_camera.as_deref() == Some(view.id.as_str())
                                && let Some(lens) = ui
                                    .push_id(&view.id, |ui| lens::settings(ui, view.pose))
                                    .inner
                            {
                                change = Some(Change::Lens(view.id.clone(), lens));
                            }
                            if state.motion_camera.as_deref() == Some(view.id.as_str()) {
                                let seconds = state
                                    .scrub
                                    .get(&self.selected)
                                    .and_then(|cameras| cameras.get(&view.id))
                                    .copied()
                                    .unwrap_or_default();
                                let capture =
                                    capture.filter(|_| self.preview_scene_camera() != Some(view));
                                let response = ui
                                    .push_id((&self.selected, &view.id, "motion"), |ui| {
                                        motion::settings(
                                            ui,
                                            scene,
                                            view,
                                            capture,
                                            seconds,
                                            self.session.project().collision_layers(),
                                        )
                                    })
                                    .inner;
                                if response.change.is_some() {
                                    change = response.change;
                                }
                                scrub = response.scrub.map(|seconds| (view.id.clone(), seconds));
                            }
                        }
                    });
            } else {
                ui.weak("Save cameras in a static 3D scene or a character scene.");
            }
            if let Some(error) = &state.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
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
        self.camera_settings.scrub = std::mem::take(&mut state.scrub);
        if let Some(change) = change {
            match self.apply_camera_settings(change, &state.name) {
                Ok(()) => {
                    state.name.clear();
                    state.error = None;
                    state.shot = None;
                }
                Err(error) => {
                    state.error = Some(format!("{error:#}"));
                    scrub = None;
                }
            }
        }
        if let Some((id, seconds)) = scrub {
            self.scrub_scene_camera(id, seconds);
        }
        state.scrub = std::mem::take(&mut self.camera_settings.scrub);
        if !close && !dialog.should_close() {
            self.camera_settings = state;
        } else {
            self.camera_settings.scrub = state.scrub;
        }
        true
    }

    fn apply_camera_settings(&mut self, change: Change, name: &str) -> Result<()> {
        if let Change::LookThrough(camera) = change {
            return self.navigate(CameraCommand::SelectSceneCamera { camera });
        }
        let scene = self.camera_scene().context("No scene is open")?;
        let mut cameras = scene.cameras.clone();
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
                    attached_to: None,
                });
                preview = Some(id);
            }
            Change::Update(id) => {
                let camera = self
                    .editor_camera()
                    .context("This scene has no viewport camera")?;
                let view = cameras
                    .views
                    .iter_mut()
                    .find(|view| view.id == id)
                    .context("Camera was removed")?;
                if let Some(id) = &view.attached_to {
                    let entity = scene
                        .entities()
                        .and_then(|entities| {
                            entities.entities.iter().find(|entity| &entity.id == id)
                        })
                        .context("Camera entity was removed")?;
                    let transform = placed::transform_at_view(scene, entity, camera)?;
                    return self.apply_edit(EditCommand::SetEntityTransform {
                        scene: self.selected.clone(),
                        entity: id.clone(),
                        transform,
                    });
                }
                view.pose = camera.pose();
            }
            Change::Lens(id, lens) => {
                let view = cameras
                    .views
                    .iter_mut()
                    .find(|view| view.id == id)
                    .context("Camera was removed")?;
                lens.write_to(&mut view.pose);
            }
            Change::Motion(id, motion) => {
                cameras.set_motion(id, motion);
            }
            Change::Detach(id) => {
                let view = cameras
                    .views
                    .iter_mut()
                    .find(|view| view.id == id)
                    .context("Camera was removed")?;
                view.pose = view
                    .authored_camera_with_layers(scene, self.session.project().collision_layers())?
                    .pose();
                view.name = placed::name(scene, view).to_owned();
                view.attached_to = None;
            }
            Change::SetPlay(camera) => cameras.play = camera,
            Change::SetCheckpointShot(shot) => cameras.set_checkpoint_shot_settings(shot),
            Change::SetScriptedShots(enabled) => cameras.set_scripted_shots(enabled),
            Change::Remove(id) => {
                cameras.views.retain(|view| view.id != id);
                if cameras.play.as_deref() == Some(id.as_str()) {
                    cameras.play = None;
                }
                if cameras
                    .checkpoint_shot()
                    .is_some_and(|(camera, _)| camera == id)
                {
                    cameras.set_checkpoint_shot(None, 0);
                }
                cameras.set_motion(id, None);
            }
            Change::LookThrough(_) => unreachable!(),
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

fn camera_actions(
    ui: &mut egui::Ui,
    scene: &Scene,
    view: &SceneCamera,
    looking: bool,
) -> Option<Change> {
    let look = ui.button(if looking {
        "Use editor camera"
    } else {
        "Look through"
    });
    let align = view.attached_to.is_some()
        && ui
            .add_enabled(!looking, egui::Button::new("Align to View"))
            .on_hover_text("Match the viewport position and aim, keeping the camera's lens")
            .clicked();
    let active = scene.cameras.play.as_deref() == Some(view.id.as_str());
    let blocker = scene.cameras.play_camera_blocker(scene, &view.id);
    let play = ui.add_enabled(
        active || blocker.is_none(),
        egui::Button::new(if active {
            "Use automatic Play camera"
        } else {
            "Use for Play"
        }),
    );
    let play = if let Some(reason) = blocker {
        play.on_disabled_hover_text(reason)
    } else {
        play.on_hover_text("Choose the view used when the game runs")
    };
    if look.clicked() {
        Some(Change::LookThrough((!looking).then(|| view.id.clone())))
    } else if align {
        Some(Change::Update(view.id.clone()))
    } else if play.clicked() {
        Some(Change::SetPlay((!active).then(|| view.id.clone())))
    } else {
        None
    }
}

pub(super) fn display_source(display: CameraDisplay) -> Option<Source> {
    match display {
        CameraDisplay::Scene => None,
        CameraDisplay::AsciiColor => Some(Source::Color),
        CameraDisplay::AsciiDepth => Some(Source::Depth),
        CameraDisplay::AsciiContour => Some(Source::Contour),
    }
}

fn source_display(source: Option<Source>) -> CameraDisplay {
    match source {
        None => CameraDisplay::Scene,
        Some(Source::Color) => CameraDisplay::AsciiColor,
        Some(Source::Depth) => CameraDisplay::AsciiDepth,
        Some(Source::Contour) => CameraDisplay::AsciiContour,
    }
}

fn display_label(source: Option<Source>) -> &'static str {
    match source {
        None => "Scene color",
        Some(Source::Color) => "ASCII color",
        Some(Source::Depth) => "ASCII depth",
        Some(Source::Contour) => "ASCII contour",
    }
}
