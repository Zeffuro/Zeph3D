use anyhow::Result;
use eframe::egui;
use zeph_render::{
    CameraInterpolation, CameraKey, CameraMotion, CameraPath, CameraPose, CollisionLayer,
    EditorCamera, EditorProjection, Scene, SceneCamera,
};

use super::{Change, lens};
use crate::editor::Editor;

mod follow;
mod timeline;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Fixed,
    Follow,
    Path,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Fixed => "Fixed",
            Self::Follow => "Follow",
            Self::Path => "Path",
        }
    }

    fn authored(motion: Option<&CameraMotion>) -> Self {
        match motion {
            None => Self::Fixed,
            Some(CameraMotion::Follow(_)) => Self::Follow,
            Some(CameraMotion::Path(_)) => Self::Path,
        }
    }
}

#[derive(Default)]
pub(super) struct Response {
    pub change: Option<Change>,
    pub scrub: Option<f64>,
}

impl Editor {
    pub(in crate::editor) fn camera_scrub_seconds(&self, camera: &str) -> f64 {
        self.camera_settings
            .scrub
            .get(&self.selected)
            .and_then(|cameras| cameras.get(camera))
            .copied()
            .unwrap_or_default()
    }

    pub(in crate::editor) fn scrubbed_scene_camera(
        &self,
        scene: &Scene,
        view: &SceneCamera,
    ) -> Result<EditorCamera> {
        let seconds = self.camera_scrub_seconds(&view.id);
        if let Some(CameraMotion::Path(path)) = scene.cameras.motion(&view.id)
            && let Some(last) = path.keys.last()
            && seconds >= f64::from(last.time)
        {
            return EditorCamera::from_pose(last.pose);
        }
        view.preview_camera_with_layers(scene, seconds, self.session.project().collision_layers())
    }

    pub(super) fn scrub_scene_camera(&mut self, camera: String, seconds: f64) {
        let active = self
            .preview_scene_camera()
            .is_some_and(|view| view.id == camera);
        self.camera_settings
            .scrub
            .entry(self.selected.clone())
            .or_default()
            .insert(camera, seconds);
        self.preview_pending = true;
        if active {
            self.invalidate_motion_history();
        }
    }
}

pub(super) fn available(scene: &Scene, view: &SceneCamera) -> bool {
    scene.supports_authored_cameras()
        && (scene.entities().is_some() || scene.cameras.allows_path(scene, view))
}

pub(super) fn settings(
    ui: &mut egui::Ui,
    scene: &Scene,
    view: &SceneCamera,
    capture: Option<CameraPose>,
    seconds: f64,
    layers: &[CollisionLayer],
) -> Response {
    if !available(scene, view) {
        return Response::default();
    }
    let shot = scene.character().is_some();
    let path_available = scene.cameras.allows_path(scene, view);
    let current = scene.cameras.motion(&view.id);
    let authored = Mode::authored(current);
    let mode_id = ui.make_persistent_id("motion-mode");
    let draft_id = ui.make_persistent_id("follow-draft");
    let mut mode = ui
        .data(|data| data.get_temp::<(Mode, Mode)>(mode_id))
        .filter(|(original, draft)| {
            *original == authored && (*draft != Mode::Path || path_available)
        })
        .map_or(authored, |(_, draft)| draft);
    let previous_mode = mode;
    ui.horizontal_wrapped(|ui| {
        ui.label("Motion");
        egui::ComboBox::from_id_salt("camera-motion")
            .selected_text(mode.label())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut mode, Mode::Fixed, Mode::Fixed.label());
                if scene.entities().is_some() {
                    ui.selectable_value(&mut mode, Mode::Follow, Mode::Follow.label());
                }
                if path_available {
                    ui.selectable_value(&mut mode, Mode::Path, Mode::Path.label());
                }
            });
    });

    if mode != previous_mode {
        follow::discard(ui, draft_id);
    }
    ui.data_mut(|data| data.insert_temp(mode_id, (authored, mode)));
    let mut response = Response::default();
    let change = |motion| Change::Motion(view.id.clone(), motion);
    match (mode, current) {
        (Mode::Fixed, Some(_)) => response.change = Some(change(None)),
        (Mode::Fixed, None) => {}
        (Mode::Follow, current) => {
            let original = match current {
                Some(CameraMotion::Follow(follow)) => Some(follow),
                _ => None,
            };
            if let Some(follow) = follow::settings(ui, scene, view, draft_id, original, layers) {
                response.change = Some(change(Some(CameraMotion::Follow(follow))));
            }
        }
        (Mode::Path, Some(CameraMotion::Path(path))) => {
            let (path, scrub) = path_settings(ui, path, capture, seconds, shot);
            response.change = path.map(|path| change(Some(CameraMotion::Path(path))));
            response.scrub = scrub;
        }
        (Mode::Path, _) => {
            if ui.button("Create path").clicked() {
                let capture = capture
                    .filter(|pose| !shot || pose.projection == EditorProjection::Perspective);
                match capture.map_or_else(
                    || {
                        view.authored_camera_with_layers(scene, layers)
                            .map(EditorCamera::pose)
                    },
                    Ok,
                ) {
                    Ok(pose) => {
                        response.change = Some(change(Some(CameraMotion::Path(CameraPath {
                            keys: vec![CameraKey {
                                time: 0.0,
                                pose,
                                interpolation: CameraInterpolation::Linear,
                            }],
                            repeat: false,
                        }))));
                        response.scrub = Some(0.0);
                    }
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                    }
                }
            }
        }
    }
    response
}

fn time_field(ui: &mut egui::Ui, name: &str, time: &mut f32, max: f32) {
    super::super::workbench_inspector::property_row(ui, name, |ui, label| {
        ui.add(
            egui::DragValue::new(time)
                .range(0.0..=max)
                .speed(0.01)
                .suffix(" s"),
        )
        .labelled_by(label);
    });
}

#[derive(Clone, Copy)]
struct KeyDraft {
    index: usize,
    original: CameraKey,
    key: CameraKey,
}

fn path_settings(
    ui: &mut egui::Ui,
    path: &CameraPath,
    capture: Option<CameraPose>,
    seconds: f64,
    shot: bool,
) -> (Option<CameraPath>, Option<f64>) {
    let Some(last) = path.keys.last() else {
        return (None, None);
    };
    let mut change = None;
    let mut scrub = None;
    let key_id = ui.make_persistent_id("path-key");
    let selected = ui
        .data(|data| data.get_temp::<KeyDraft>(key_id))
        .filter(|draft| path.keys.get(draft.index) == Some(&draft.original));
    let mut selected_index = selected.map_or(0, |draft| draft.index);
    let mut repeat = path.repeat;
    let repeat_label = if shot {
        "Repeat during shot"
    } else {
        "Repeat in Play"
    };
    if ui.checkbox(&mut repeat, repeat_label).changed() {
        change = Some(CameraPath {
            repeat,
            ..path.clone()
        });
    }
    if last.time > 0.0 {
        let mut time = seconds.clamp(0.0, f64::from(last.time));
        if ui
            .add(egui::Slider::new(&mut time, 0.0..=f64::from(last.time)).text("Scrub (s)"))
            .changed()
        {
            scrub = Some(time);
        }
        if let Some(index) = timeline::select_key(ui, &path.keys, last.time, selected_index) {
            selected_index = index;
            scrub = Some(f64::from(path.keys[index].time));
        }
    }

    let capture_id = ui.make_persistent_id("capture-time");
    let mut capture_time = ui
        .data(|data| data.get_temp::<(f32, f32)>(capture_id))
        .filter(|(duration, _)| *duration == last.time)
        .map_or(
            (last.time + 1.0).min(CameraPath::MAX_SECONDS),
            |(_, time)| time,
        );
    time_field(
        ui,
        "Capture time",
        &mut capture_time,
        CameraPath::MAX_SECONDS,
    );
    ui.data_mut(|data| data.insert_temp(capture_id, (last.time, capture_time)));
    let capture_index = path.keys.partition_point(|key| key.time < capture_time);
    let replacing = path
        .keys
        .get(capture_index)
        .is_some_and(|key| key.time == capture_time);
    let invalid_projection =
        shot && capture.is_some_and(|pose| pose.projection != EditorProjection::Perspective);
    let capture_hint = if invalid_projection {
        "Switch the editor camera to perspective to capture a shot key."
    } else if capture.is_none() {
        "Switch to the editor camera to capture a new view."
    } else {
        "The path has reached its key limit."
    };
    if ui
        .add_enabled(
            !invalid_projection
                && capture.is_some()
                && (replacing || path.keys.len() < CameraPath::MAX_KEYS),
            egui::Button::new(if replacing {
                "Replace key from viewport"
            } else {
                "Capture viewport key"
            }),
        )
        .on_disabled_hover_text(capture_hint)
        .clicked()
        && let Some(pose) = capture
    {
        let mut candidate = path.clone();
        if replacing {
            candidate.keys[capture_index].pose = pose;
        } else {
            candidate.keys.insert(
                capture_index,
                CameraKey {
                    time: capture_time,
                    pose,
                    interpolation: CameraInterpolation::Linear,
                },
            );
        }
        // A newly captured projection change is a cut.
        let next = (capture_index + 1).min(candidate.keys.len() - 1);
        for index in capture_index.saturating_sub(1)..next {
            if candidate.keys[index].pose.projection != candidate.keys[index + 1].pose.projection {
                candidate.keys[index].interpolation = CameraInterpolation::Hold;
            }
        }
        change = Some(candidate);
        scrub = Some(f64::from(capture_time));
    }

    let key_text = |index: usize| format!("{} ({} s)", index + 1, path.keys[index].time);
    egui::ComboBox::from_id_salt("select-key")
        .selected_text(key_text(selected_index))
        .show_ui(ui, |ui| {
            for index in 0..path.keys.len() {
                ui.selectable_value(&mut selected_index, index, key_text(index));
            }
        });
    let original = path.keys[selected_index];
    if ui.small_button("Scrub to key").clicked() {
        scrub = Some(f64::from(original.time));
    }
    let mut key = selected
        .filter(|draft| draft.index == selected_index)
        .map_or(original, |draft| draft.key);
    ui.add_enabled_ui(selected_index > 0, |ui| {
        time_field(ui, "Key time", &mut key.time, CameraPath::MAX_SECONDS)
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Outgoing interpolation");
        for (interpolation, label) in [
            (CameraInterpolation::Hold, "Hold"),
            (CameraInterpolation::Linear, "Linear"),
            (CameraInterpolation::Smooth, "Smooth"),
        ] {
            ui.selectable_value(&mut key.interpolation, interpolation, label);
        }
    });
    if let Some(lens) = ui
        .push_id(selected_index, |ui| lens::settings(ui, key.pose))
        .inner
    {
        lens.write_to(&mut key.pose);
    }
    ui.data_mut(|data| {
        data.insert_temp(
            key_id,
            KeyDraft {
                index: selected_index,
                original,
                key,
            },
        )
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(key != original, egui::Button::new("Apply key"))
            .clicked()
        {
            let mut candidate = path.clone();
            candidate.keys[selected_index] = key;
            change = Some(candidate);
        }
        if ui
            .add_enabled(selected_index > 0, egui::Button::new("Remove key"))
            .clicked()
        {
            let mut candidate = path.clone();
            candidate.keys.remove(selected_index);
            change = Some(candidate);
        }
    });
    (change, scrub)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::{EditCommand, EditSession};

    use super::*;

    #[test]
    fn camera_path_authoring_scrubs_the_last_repeat_key_and_undo_restores_motion() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Camera edit","default_scene":"room",
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]}}]
        }"#;
        let session = EditSession::read_manifest(manifest.as_slice())?;
        let mut editor = Editor::from_session(session, Path::new("."), None);
        editor.apply_camera_settings(Change::Capture, "Shot")?;
        let view = editor.preview_scene_camera().unwrap().clone();
        let mut end = view.pose;
        end.target[0] += 5.0;
        let path = CameraPath {
            keys: vec![
                CameraKey {
                    time: 0.0,
                    pose: view.pose,
                    interpolation: CameraInterpolation::Linear,
                },
                CameraKey {
                    time: 1.0,
                    pose: end,
                    interpolation: CameraInterpolation::Linear,
                },
            ],
            repeat: true,
        };
        editor.apply_camera_settings(
            Change::Motion(view.id.clone(), Some(CameraMotion::Path(path.clone()))),
            "",
        )?;
        let authored = editor.session.manifest_json()?;
        editor.scrub_scene_camera(view.id.clone(), 1.0);
        let scene = editor.camera_scene().unwrap();
        assert_eq!(view.preview_camera(scene, 1.0)?.pose(), view.pose);
        assert_eq!(editor.scrubbed_scene_camera(scene, &view)?.pose(), end);
        assert_eq!(editor.session.manifest_json()?, authored);
        editor.apply_camera_settings(Change::Remove(view.id.clone()), "")?;
        assert!(
            editor
                .camera_scene()
                .unwrap()
                .cameras
                .motion(&view.id)
                .is_none()
        );
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(
            editor.camera_scene().unwrap().cameras.motion(&view.id),
            Some(&CameraMotion::Path(path))
        );
        Ok(())
    }
}
