use eframe::egui;
use zeph_render::{
    CameraCollisionSource, CameraFollow, CameraFollowCollision, CameraObstruction,
    CameraOffsetSpace, CollisionLayer, EditorProjection, Scene, SceneCamera,
};

use super::time_field;
use crate::editor::physics_colliders::edit_layer_selection;

#[derive(Clone)]
struct FollowDraft {
    original: Option<CameraFollow>,
    settings: CameraFollow,
}

pub(super) fn discard(ui: &mut egui::Ui, id: egui::Id) {
    ui.data_mut(|data| data.remove::<FollowDraft>(id));
}

pub(super) fn settings(
    ui: &mut egui::Ui,
    scene: &Scene,
    view: &SceneCamera,
    id: egui::Id,
    original: Option<&CameraFollow>,
    layers: &[CollisionLayer],
) -> Option<CameraFollow> {
    let scene_2d = scene.supports_physics_2d()
        && scene.character().is_none()
        && scene
            .entities()
            .is_some_and(|entities| entities.terrain.is_none());
    let baseline = original.cloned().unwrap_or_else(|| {
        if scene_2d && view.pose.projection == EditorProjection::Orthographic {
            CameraFollow {
                offset: [0.0, 0.0, view.pose.distance],
                ..Default::default()
            }
        } else {
            CameraFollow::default()
        }
    });
    let mut draft = ui
        .data(|data| data.get_temp::<FollowDraft>(id))
        .filter(|draft| draft.original.as_ref() == original)
        .map_or_else(|| baseline.clone(), |draft| draft.settings);
    let previous_target = draft.follow.clone();
    target_picker(ui, scene, view, "Follow target", &mut draft.follow);
    if draft.follow.is_none() {
        draft.collision = None;
    }
    target_picker(ui, scene, view, "Look At target", &mut draft.look_at);
    ui.add_enabled_ui(draft.follow.is_some(), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Offset space");
            ui.selectable_value(&mut draft.offset_space, CameraOffsetSpace::World, "World");
            ui.selectable_value(&mut draft.offset_space, CameraOffsetSpace::Target, "Target");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Offset");
            for (axis, value) in ["X", "Y", "Z"].into_iter().zip(&mut draft.offset) {
                ui.add(
                    egui::DragValue::new(value)
                        .prefix(format!("{axis} "))
                        .range(-1.0e12..=1.0e12)
                        .speed(0.1),
                );
            }
        });
        time_field(
            ui,
            "Position damping",
            &mut draft.position_damping,
            CameraFollow::MAX_DAMPING,
        );
        collision_settings(ui, &mut draft, layers, scene_2d);
    });
    ui.add_enabled_ui(draft.look_at.is_some(), |ui| {
        time_field(
            ui,
            "Aim damping",
            &mut draft.aim_damping,
            CameraFollow::MAX_DAMPING,
        );
    });
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Teleport distance");
        ui.add(
            egui::DragValue::new(&mut draft.teleport_distance)
                .range(0.0..=1.0e12)
                .speed(0.1),
        )
        .labelled_by(label.id);
    });
    let apply = ui
        .add_enabled(
            (draft.follow.is_some() || draft.look_at.is_some()) && original != Some(&draft),
            egui::Button::new("Apply follow"),
        )
        .clicked();
    if apply {
        discard(ui, id);
        if draft.collision.map(|collision| collision.source)
            != Some(CameraCollisionSource::SolidColliders)
        {
            draft.obstruction_mask = None;
        }
        return Some(draft);
    }

    let first_target =
        (baseline.follow.is_none() && draft.follow.is_some() && draft.follow != previous_target)
            .then(|| CameraFollow {
                follow: draft.follow.clone(),
                ..baseline
            });
    ui.data_mut(|data| {
        data.insert_temp(
            id,
            FollowDraft {
                original: first_target.as_ref().or(original).cloned(),
                settings: draft,
            },
        );
    });
    first_target
}

fn collision_settings(
    ui: &mut egui::Ui,
    follow: &mut CameraFollow,
    layers: &[CollisionLayer],
    scene_2d: bool,
) {
    let mut enabled = follow.collision.is_some();
    if ui
        .checkbox(&mut enabled, "Camera collision")
        .on_hover_text(if scene_2d {
            "Use Add Component → Camera Obstacle on blocking entities."
        } else {
            "Pull the camera in when a blocker crosses the probe."
        })
        .changed()
    {
        follow.collision = enabled.then(|| CameraFollowCollision {
            source: if scene_2d {
                CameraCollisionSource::CameraObstacles
            } else {
                CameraCollisionSource::SolidColliders
            },
            ..Default::default()
        });
    }
    if let Some(collision) = &mut follow.collision {
        if !scene_2d {
            ui.horizontal_wrapped(|ui| {
                ui.label("Collision source");
                ui.selectable_value(
                    &mut collision.source,
                    CameraCollisionSource::SolidColliders,
                    "Solid colliders",
                )
                .on_hover_text("Use solid boxes and sculpted terrain.");
                ui.selectable_value(
                    &mut collision.source,
                    CameraCollisionSource::CameraObstacles,
                    "Camera obstacles",
                )
                .on_hover_text("Use boxes added with Add Component → Camera Obstacle.");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Obstruction response");
                ui.selectable_value(
                    &mut collision.obstruction,
                    CameraObstruction::PullIn,
                    "Pull in",
                );
                ui.selectable_value(
                    &mut collision.obstruction,
                    CameraObstruction::RaiseCamera,
                    "Raise when close",
                )
                .on_hover_text("Try a higher clear view when an obstacle brings the camera close.");
            });
        }
        if collision.source == CameraCollisionSource::SolidColliders {
            edit_layer_selection(
                ui,
                "Obstruction mask",
                "Layers of solid colliders that can block this camera.",
                layers,
                &mut follow.obstruction_mask,
            );
        }
        for (name, value, range) in [
            ("Probe radius", &mut collision.radius, 0.01..=10.0),
            ("Pivot height", &mut collision.pivot_height, -100.0..=100.0),
        ] {
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(name);
                ui.add(egui::DragValue::new(value).range(range).speed(0.01))
                    .labelled_by(label.id);
            });
        }
        time_field(
            ui,
            "Recovery damping",
            &mut collision.recovery_damping,
            CameraFollow::MAX_DAMPING,
        );
    }
}

fn target_picker(
    ui: &mut egui::Ui,
    scene: &Scene,
    view: &SceneCamera,
    label: &str,
    target: &mut Option<String>,
) {
    let Some(entities) = scene.entities() else {
        return;
    };
    let selected = target
        .as_ref()
        .and_then(|id| entities.entities.iter().find(|entity| &entity.id == id));
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label)
            .selected_text(selected.map_or("None", |entity| entity.name.as_str()))
            .show_ui(ui, |ui| {
                ui.selectable_value(target, None, "None");
                for entity in &entities.entities {
                    if view.attached_to.as_ref() == Some(&entity.id) {
                        continue;
                    }
                    if ui
                        .selectable_label(
                            target.as_ref() == Some(&entity.id),
                            format!("{} ({})", entity.name, entity.id),
                        )
                        .clicked()
                    {
                        *target = Some(entity.id.clone());
                    }
                }
            });
    });
}
