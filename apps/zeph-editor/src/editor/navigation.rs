use std::collections::HashMap;

use anyhow::{Result, ensure};
use eframe::egui::{self, Event, Key, PointerButton, Pos2, Vec2};
use serde::Deserialize;
use serde_json::{Value, json};
use zeph_render::{EditorAxisView, EditorCamera, EditorProjection};

use super::{Editor, viewport::viewport_input_available};
use crate::preview::SIZE;

pub(super) mod axis_picker;
pub(super) mod cursor;
use cursor::CursorGrab;

const FLY_BOOST: f32 = 3.0;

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
    CenterOnOrigin,
    FrameSelection,
    FrameTerrain,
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
            PointerButton::Secondary if !alt => Some(Self::Fly),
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
    owner: egui::Id,
    last: Pos2,
    time: f64,
    grab: Option<CursorGrab>,
    flying: bool,
}

impl Capture {
    fn press(
        ui: &egui::Ui,
        response: &egui::Response,
        orbit_handle: bool,
    ) -> Option<(Self, usize)> {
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
                let kind = if orbit_handle {
                    (button == PointerButton::Primary).then_some(Gesture::Orbit)
                } else {
                    Gesture::for_press(button, modifiers.alt)
                }?;
                response.interact_rect.contains(pos).then_some((
                    Self {
                        kind,
                        owner: response.id,
                        last: pos,
                        time: input.time,
                        grab: None,
                        flying: false,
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
        let mut position = None;
        let mut relative = None;
        let release = input.events[first_motion..]
            .iter()
            .find_map(|event| match *event {
                Event::PointerMoved(pointer) => {
                    position = Some(pointer);
                    None
                }
                Event::MouseMoved(delta) if self.grab.is_some() => {
                    *relative.get_or_insert(Vec2::ZERO) += delta;
                    None
                }
                Event::PointerButton {
                    pos,
                    button: released,
                    pressed: false,
                    ..
                } if released == button => Some(pos),
                _ => None,
            });
        let held = release.is_none() && input.pointer.button_down(button);
        if release.is_none() && !held {
            return (None, false);
        }
        let absolute = release.or(position).map_or(Vec2::ZERO, |pointer| {
            pointer - std::mem::replace(&mut self.last, pointer)
        });
        let delta = relative.unwrap_or(absolute);
        let seconds = (input.time - self.time).clamp(0.0, 0.05) as f32;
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
                let direction = if held && accept_keys {
                    glam::Vec3::new(
                        axis(Key::D, Key::A),
                        axis(Key::E, Key::Q),
                        axis(Key::W, Key::S),
                    )
                    .clamp_length_max(1.0)
                } else {
                    glam::Vec3::ZERO
                };
                let was_flying = std::mem::replace(&mut self.flying, direction != glam::Vec3::ZERO);
                let boost = if input.modifiers.shift {
                    FLY_BOOST
                } else {
                    1.0
                };
                let movement = if was_flying {
                    direction * (speed * boost * seconds)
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

fn cancels_capture(input: &egui::InputState) -> bool {
    !viewport_input_available(input) || input.key_pressed(Key::Escape)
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

    pub fn captured_by(&self, id: egui::Id) -> bool {
        self.capture
            .as_ref()
            .is_some_and(|capture| capture.owner == id)
    }

    pub fn focused(&self, ctx: &egui::Context) -> bool {
        self.focus
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }
}

impl Editor {
    pub(super) fn editor_camera(&self) -> Option<EditorCamera> {
        let scene = self.camera_scene()?;
        if let Some(view) = self.preview_scene_camera()
            && let Ok(camera) = self.scrubbed_scene_camera(scene, view)
        {
            return Some(camera);
        }
        EditorCamera::supports_scene(scene).then(|| {
            self.navigation.camera(&self.selected).unwrap_or_else(|| {
                EditorCamera::for_scene_with_layers(
                    scene,
                    self.session.project().collision_layers(),
                )
            })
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
                        | CameraCommand::CenterOnOrigin
                        | CameraCommand::FrameSelection
                        | CameraCommand::FrameTerrain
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
                    CameraCommand::CenterOnOrigin => camera.center_on_origin(),
                    CameraCommand::FrameSelection => {
                        let ids: Vec<_> = self.entities.selected_ids().map(str::to_owned).collect();
                        camera.frame_selection(project, index, &ids, SIZE)?;
                    }
                    CameraCommand::FrameTerrain => {
                        let terrain = scene.entities().and_then(|scene| scene.terrain.as_ref());
                        camera.frame_terrain(
                            terrain.ok_or_else(|| {
                                anyhow::anyhow!("Add terrain to the active scene first")
                            })?,
                            self.preview_extent(),
                        )?;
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
                    ("Center on Origin", CameraCommand::CenterOnOrigin),
                    ("Perspective", CameraCommand::Perspective),
                    ("Orthographic", CameraCommand::Orthographic),
                    ("Reset camera", CameraCommand::Reset),
                ] {
                    if ui.button(label).clicked() {
                        self.choose_camera(action);
                    }
                }
                self.axis_view_menu(ui, "Axis views");
                if self.terrain().is_some() && ui.button("Frame terrain").clicked() {
                    self.choose_camera(CameraCommand::FrameTerrain);
                    ui.close();
                }
                ui.separator();
                ui.weak("Alt + drag to orbit. Middle drag to pan.");
                ui.weak("Right drag to look. Hold right mouse and use WASD, Q/E to fly.");
                ui.weak("Hold Shift to fly faster");
                ui.weak("Scroll to zoom. F to frame selection.");
                if ui.button("Camera settings…").clicked() {
                    self.camera_settings.open = true;
                    ui.close();
                }
            });
            self.axis_view_menu(ui, "Axes");
        });
    }

    fn axis_view_menu(&mut self, ui: &mut egui::Ui, label: &str) {
        ui.menu_button(label, |ui| {
            let active = self.editor_camera().and_then(EditorCamera::axis_view);
            if let Some(view) = axis_picker::show(ui, active) {
                self.choose_camera(CameraCommand::AxisView { view });
                ui.close();
            }
        });
    }

    pub(super) fn fly_speed(&self) -> f32 {
        self.navigation.speed
    }

    fn choose_camera(&mut self, action: CameraCommand) {
        if let Err(error) = self.navigate(action) {
            self.error = Some(format!("Camera: {error:#}"));
        }
    }

    pub(super) fn interact_navigation(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        self.interact_camera_pointer(ui, response, false)
    }

    pub(super) fn interact_orientation_orbit(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        self.interact_camera_pointer(ui, response, true)
    }

    fn interact_camera_pointer(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        orbit_handle: bool,
    ) -> Result<bool> {
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        if !orbit_handle {
            self.navigation.focus = Some(response.id);
        }
        if !self.scene_navigation_enabled()
            || !response.enabled()
            || ui.ctx().any_popup_open()
            || !ui
                .ctx()
                .memory(|memory| memory.allows_interaction(response.layer_id))
        {
            self.navigation.abandon_capture();
            return Ok(false);
        }
        #[cfg(windows)]
        if let Some(grab) = self
            .navigation
            .capture
            .as_mut()
            .and_then(|capture| capture.grab.as_mut())
        {
            grab.observe();
        }
        let capture = self.navigation.capture.take();
        if ui.input(cancels_capture) {
            return Ok(capture.is_some());
        }
        let project = self.session.project();
        let index = project.scene_index(Some(&self.selected))?;
        if !EditorCamera::supports_scene(&project.scenes[index]) {
            return Ok(false);
        }
        if let Some(capture) = &capture
            && (capture.owner != response.id || !response.has_focus())
        {
            return Ok(true);
        }
        let active = capture.map(|capture| (capture, 0)).or_else(|| {
            let pressed = Capture::press(ui, response, orbit_handle)?;
            response.request_focus();
            ui.ctx().request_repaint();
            Some(pressed)
        });
        if let Some((mut capture, first_motion)) = active {
            self.navigation.focus = Some(response.id);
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
            if command.is_some() || capture.flying {
                ui.ctx().request_repaint();
            }
            if let Some(command) = command {
                self.navigate(command)?;
            }
            if held {
                if capture.grab.is_none() {
                    capture.grab = Some(CursorGrab::start(
                        ui.ctx(),
                        response.interact_rect,
                        &mut capture.last,
                    ));
                    ui.ctx().request_repaint();
                }
                self.navigation.capture = Some(capture);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
            return Ok(true);
        }
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if !orbit_handle && scroll != 0.0 && response.contains_pointer() {
            self.navigate(CameraCommand::Dolly {
                steps: scroll / 80.0,
            })?;
            ui.ctx().request_repaint();
            return Ok(true);
        }
        Ok(false)
    }
}
