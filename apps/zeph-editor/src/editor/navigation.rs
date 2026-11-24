use std::collections::HashMap;

use anyhow::{Result, ensure};
use eframe::egui::{self, Event, Key, PointerButton, Pos2};
use serde::Deserialize;
use serde_json::{Value, json};
use zeph_render::{EditorAxisView, EditorCamera, EditorProjection};

use super::Editor;
use crate::preview::SIZE;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum CameraCommand {
    Orbit { yaw: f32, pitch: f32 },
    Pan { delta: [f32; 2] },
    Dolly { steps: f32 },
    Fly { look: [f32; 2], movement: [f32; 3] },
    Perspective,
    Orthographic,
    AxisView { view: EditorAxisView },
    FrameSelection,
    Reset,
    SetSpeed { units_per_second: f32 },
    SelectSceneCamera { camera: Option<String> },
}

pub(super) struct Navigation {
    cameras: HashMap<String, EditorCamera>,
    pub(super) scene_cameras: HashMap<String, String>,
    capture: Option<Capture>,
    focus: Option<egui::Id>,
    speed: f32,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            cameras: HashMap::new(),
            scene_cameras: HashMap::new(),
            capture: None,
            focus: None,
            speed: 4.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gesture {
    Orbit,
    Pan,
    Fly,
}

impl Gesture {
    fn for_press(button: PointerButton, alt: bool) -> Option<Self> {
        match button {
            PointerButton::Primary if alt => Some(Self::Orbit),
            PointerButton::Middle => Some(Self::Pan),
            PointerButton::Secondary => Some(Self::Fly),
            _ => None,
        }
    }

    fn button(self) -> PointerButton {
        match self {
            Self::Orbit => PointerButton::Primary,
            Self::Pan => PointerButton::Middle,
            Self::Fly => PointerButton::Secondary,
        }
    }
}

struct Capture {
    kind: Gesture,
    last: Pos2,
    time: f64,
}

impl Capture {
    fn press(ui: &egui::Ui, response: &egui::Response) -> Option<(Self, usize)> {
        let (capture, first_motion) = ui.input(|input| {
            if !input.pointer.any_pressed() {
                return None;
            }
            input.events.iter().enumerate().find_map(|(index, event)| {
                let Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } = *event
                else {
                    return None;
                };
                let kind = Gesture::for_press(button, modifiers.alt)?;
                response.interact_rect.contains(pos).then_some((
                    Self {
                        kind,
                        last: pos,
                        time: input.time,
                    },
                    index + 1,
                ))
            })
        })?;
        (response.enabled() && ui.ctx().layer_id_at(capture.last) == Some(response.layer_id))
            .then_some((capture, first_motion))
    }

    fn sample(
        &mut self,
        input: &egui::InputState,
        first_motion: usize,
        accept_keys: bool,
        rect: egui::Rect,
        speed: f32,
    ) -> (Option<CameraCommand>, bool) {
        let button = self.kind.button();
        let release = input.events[first_motion..]
            .iter()
            .find_map(|event| match *event {
                Event::PointerButton {
                    pos,
                    button: released,
                    pressed: false,
                    ..
                } if released == button => Some(pos),
                _ => None,
            });
        let held = release.is_none() && input.pointer.button_down(button);
        let pointer = release.or_else(|| input.pointer.interact_pos().filter(|_| held));
        let Some(pointer) = pointer else {
            return (None, false);
        };
        let delta = pointer - self.last;
        let seconds = (input.time - self.time).clamp(0.0, 0.05) as f32;
        self.last = pointer;
        self.time = input.time;

        let command = match self.kind {
            Gesture::Orbit if delta != egui::Vec2::ZERO => Some(CameraCommand::Orbit {
                yaw: delta.x * -0.008,
                pitch: delta.y * -0.008,
            }),
            Gesture::Pan if delta != egui::Vec2::ZERO => Some(CameraCommand::Pan {
                delta: [
                    delta.x * SIZE.width as f32 / rect.width(),
                    delta.y * SIZE.height as f32 / rect.height(),
                ],
            }),
            Gesture::Fly => {
                let axis = |positive, negative| {
                    f32::from(u8::from(input.key_down(positive)))
                        - f32::from(u8::from(input.key_down(negative)))
                };
                let movement = if held && accept_keys {
                    glam::Vec3::new(
                        axis(Key::D, Key::A),
                        axis(Key::E, Key::Q),
                        axis(Key::W, Key::S),
                    )
                    .clamp_length_max(1.0)
                        * speed
                        * seconds
                } else {
                    glam::Vec3::ZERO
                };
                (delta != egui::Vec2::ZERO || movement != glam::Vec3::ZERO).then_some(
                    CameraCommand::Fly {
                        look: [delta.x * -0.005, delta.y * -0.005],
                        movement: movement.to_array(),
                    },
                )
            }
            _ => None,
        };
        (command, held)
    }
}

#[cfg(test)]
mod tests;

impl Navigation {
    pub fn camera(&self, scene: &str) -> Option<EditorCamera> {
        self.cameras.get(scene).copied()
    }

    pub fn abandon_capture(&mut self) {
        self.capture = None;
    }

    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    pub fn focused(&self, ctx: &egui::Context) -> bool {
        self.focus
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }
}

impl Editor {
    pub(super) fn editor_camera(&self) -> Option<EditorCamera> {
        if let Some(view) = self.preview_scene_camera() {
            return EditorCamera::from_pose(view.pose).ok();
        }
        let project = self.session.project();
        let scene = project
            .scenes
            .get(project.scene_index(Some(&self.selected)).ok()?)?;
        EditorCamera::supports_scene(scene).then(|| {
            self.navigation
                .camera(&self.selected)
                .unwrap_or_else(|| EditorCamera::for_scene(scene))
        })
    }

    pub(super) fn camera_state(&self) -> Option<Value> {
        let camera = self.editor_camera()?;
        Some(json!({
            "target": camera.target(),
            "eye": camera.eye(),
            "yaw": camera.yaw(),
            "pitch": camera.pitch(),
            "distance": camera.distance(),
            "axis_view": camera.axis_view(),
            "scene_camera": self.preview_scene_camera().map(|view| &view.id),
            "projection": match camera.projection() {
                EditorProjection::Perspective => "perspective",
                EditorProjection::Orthographic => "orthographic",
            },
            "units_per_second": self.navigation.speed,
        }))
    }

    pub(super) fn navigate(&mut self, command: CameraCommand) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let project = self.session.project();
        let index = project.scene_index(Some(&self.selected))?;
        let scene = &project.scenes[index];
        ensure!(
            EditorCamera::supports_scene(scene),
            "This scene has no navigable camera"
        );
        match command {
            CameraCommand::SelectSceneCamera { camera } => self.select_scene_camera(camera)?,
            CameraCommand::SetSpeed { units_per_second } => {
                ensure!(
                    (0.05..=10_000.0).contains(&units_per_second),
                    "Camera speed must be from 0.05 to 10000 units per second"
                );
                self.navigation.speed = units_per_second;
            }
            CameraCommand::Reset => {
                let named = self.navigation.scene_cameras.remove(&self.selected);
                if self.navigation.cameras.remove(&self.selected).is_some() || named.is_some() {
                    self.invalidate_motion_history();
                    self.update_motion_mode();
                }
            }
            command => {
                let cut = matches!(
                    command,
                    CameraCommand::Perspective
                        | CameraCommand::Orthographic
                        | CameraCommand::AxisView { .. }
                        | CameraCommand::FrameSelection
                );
                let mut camera = self.editor_camera().expect("navigable scene camera");
                let before = camera;
                match command {
                    CameraCommand::Orbit { yaw, pitch } => camera.orbit(yaw, pitch)?,
                    CameraCommand::Pan { delta } => camera.pan(delta, SIZE)?,
                    CameraCommand::Dolly { steps } => camera.dolly(steps)?,
                    CameraCommand::Fly { look, movement } => camera.fly(look, movement)?,
                    CameraCommand::Perspective => {
                        camera.set_projection(EditorProjection::Perspective)?
                    }
                    CameraCommand::Orthographic => {
                        camera.set_projection(EditorProjection::Orthographic)?
                    }
                    CameraCommand::AxisView { view } => camera.set_axis_view(view),
                    CameraCommand::FrameSelection => {
                        let ids: Vec<_> = self.entities.selected_ids().map(str::to_owned).collect();
                        camera.frame_selection(project, index, &ids, SIZE)?;
                    }
                    CameraCommand::Reset
                    | CameraCommand::SetSpeed { .. }
                    | CameraCommand::SelectSceneCamera { .. } => unreachable!(),
                }
                if camera != before {
                    self.navigation
                        .cameras
                        .insert(self.selected.clone(), camera);
                    let left_named = self
                        .navigation
                        .scene_cameras
                        .remove(&self.selected)
                        .is_some();
                    if cut || left_named {
                        self.invalidate_motion_history();
                    }
                    if left_named {
                        self.update_motion_mode();
                    }
                    self.preview_pending = true;
                }
            }
        }
        Ok(())
    }

    pub(super) fn navigation_menu(&mut self, ui: &mut egui::Ui) {
        let enabled = self.projection().is_some() && self.scene_navigation_enabled();
        ui.add_enabled_ui(enabled, |ui| {
            ui.menu_button("Camera", |ui| {
                for (label, action) in [
                    ("Frame selection", CameraCommand::FrameSelection),
                    ("Perspective", CameraCommand::Perspective),
                    ("Orthographic", CameraCommand::Orthographic),
                    ("Reset camera", CameraCommand::Reset),
                ] {
                    if ui.button(label).clicked() {
                        self.choose_camera(ui, action);
                    }
                }
                ui.menu_button("Axis views", |ui| {
                    use EditorAxisView::*;
                    let active = self.editor_camera().and_then(EditorCamera::axis_view);
                    for (label, view) in [
                        ("Front", Front),
                        ("Back", Back),
                        ("Left", Left),
                        ("Right", Right),
                        ("Top", Top),
                        ("Bottom", Bottom),
                    ] {
                        if ui.selectable_label(active == Some(view), label).clicked() {
                            self.choose_camera(ui, CameraCommand::AxisView { view });
                        }
                    }
                });
                ui.separator();
                ui.weak("Alt + drag to orbit · Middle drag to pan");
                ui.weak("Right drag to look · Hold right mouse and use WASD, Q/E to fly");
                ui.weak("Scroll to zoom · F to frame selection");
                if ui.button("Camera settings…").clicked() {
                    self.camera_settings.open = true;
                    ui.close();
                }
            });
        });
    }

    pub(super) fn fly_speed(&self) -> f32 {
        self.navigation.speed
    }

    fn choose_camera(&mut self, ui: &mut egui::Ui, action: CameraCommand) {
        if let Err(error) = self.navigate(action) {
            self.error = Some(format!("Camera: {error:#}"));
        }
        ui.close();
    }

    pub(super) fn interact_navigation(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        self.navigation.focus = Some(response.id);
        if self.session.has_active_transaction() || ui.ctx().any_popup_open() {
            self.navigation.abandon_capture();
            return Ok(false);
        }
        let project = self.session.project();
        let index = project.scene_index(Some(&self.selected))?;
        if !EditorCamera::supports_scene(&project.scenes[index]) {
            self.navigation.abandon_capture();
            return Ok(false);
        }
        let capture = self.navigation.capture.take();
        if ui.input(|input| !input.focused || input.key_pressed(Key::Escape)) {
            return Ok(capture.is_some());
        }
        let active = capture.map(|capture| (capture, 0)).or_else(|| {
            let pressed = Capture::press(ui, response)?;
            response.request_focus();
            ui.ctx().request_repaint();
            Some(pressed)
        });
        if let Some((mut capture, first_motion)) = active {
            let accept_keys = !ui.ctx().text_edit_focused();
            let (command, held) = ui.input(|input| {
                capture.sample(
                    input,
                    first_motion,
                    accept_keys,
                    response.rect,
                    self.navigation.speed,
                )
            });
            if let Some(command) = command {
                self.navigate(command)?;
                ui.ctx().request_repaint();
            }
            if held {
                self.navigation.capture = Some(capture);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            return Ok(true);
        }
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll != 0.0 && response.contains_pointer() {
            self.navigate(CameraCommand::Dolly {
                steps: scroll / 80.0,
            })?;
            ui.ctx().request_repaint();
            return Ok(true);
        }
        Ok(false)
    }
}
