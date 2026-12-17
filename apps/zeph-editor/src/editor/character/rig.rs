use anyhow::{Context, Result};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    CameraObstruction, CameraPerspective, CameraRigConfig, CharacterFacing, CharacterSettings,
    EntityScene, EntityVisual, LocomotionSettings, MovementBasis, Project, editing::EditCommand,
};

use super::{character_controller_unavailable, controller, default_character, locomotion, number};
use crate::editor::{
    Editor,
    entities::Preset,
    physics_colliders::edit_layer_selection,
    scene_entities,
    workbench_inspector::{PropertyAction, PropertyRowOptions, property_row, property_row_with},
};

pub(in crate::editor) const FIRST_PERSON_RIG: &str = "add_first_person_rig";
pub(in crate::editor) const THIRD_PERSON_RIG: &str = "add_third_person_rig";
const CAMERA_PIVOT_NAME: &str = "Camera Pivot";

#[cfg(test)]
mod tests;

pub(super) fn perspective_label(perspective: CameraPerspective) -> &'static str {
    match perspective {
        CameraPerspective::FirstPerson => "First person",
        CameraPerspective::ThirdPerson => "Third person",
    }
}

fn pivot_picker(ui: &mut egui::Ui, scene: &EntityScene, actor: &str, pivot: &mut Option<String>) {
    let pivots = || {
        scene
            .entities
            .iter()
            .filter(|entity| entity.parent.as_deref() == Some(actor))
    };
    let title = pivots()
        .find(|entity| pivot.as_deref() == Some(entity.id.as_str()))
        .map_or("Actor origin", |entity| entity.name.as_str());
    property_row(ui, "Camera pivot", |ui, label| {
        egui::ComboBox::from_id_salt("character-camera-pivot")
            .selected_text(title)
            .show_ui(ui, |ui| {
                ui.selectable_value(pivot, None, "Actor origin");
                for entity in pivots() {
                    ui.selectable_value(pivot, Some(entity.id.clone()), &entity.name);
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text(
                "The height, right and forward offsets add to the selected pivot's position.",
            );
    });
}

fn first_person_body_picker(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    actor: &str,
    body: &mut Option<String>,
) {
    let title = body
        .as_ref()
        .and_then(|id| scene.entities.iter().find(|entity| &entity.id == id))
        .map_or("Show all", |entity| entity.name.as_str());
    property_row(ui, "Hide body in first person", |ui, label| {
        egui::ComboBox::from_id_salt("first-person-body")
            .selected_text(title)
            .show_ui(ui, |ui| {
                ui.selectable_value(body, None, "Show all");
                if let Ok(entities) = scene.character_branch(actor) {
                    for entity in entities {
                        ui.selectable_value(body, Some(entity.id.clone()), &entity.name);
                    }
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Hide this branch's visuals from the first-person camera during Play.");
    });
}

impl Editor {
    pub(in crate::editor) fn player_rig_unavailable(
        &self,
        actor: Option<&str>,
    ) -> Option<&'static str> {
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return Some("Open a 3D entity scene");
        };
        let scene = &project.scenes[index];
        let Some(entities) = scene.entities().filter(|_| !scene.supports_physics_2d()) else {
            return Some("Open a 3D entity scene");
        };
        if entities
            .character
            .as_ref()
            .is_some_and(|controller| Some(controller.actor.as_str()) != actor)
        {
            return Some("Use the existing character actor to change its rig");
        }
        let actor = actor?;
        let Some(entity) = entities.entities.iter().find(|entity| entity.id == actor) else {
            return Some("Select an authored actor");
        };
        if entities.editor_state(actor).locked {
            return Some("Unlock the actor first");
        }
        character_controller_unavailable(entity, self.entities.selection_count())
    }

    pub(in crate::editor) fn create_player_rig(
        &mut self,
        perspective: CameraPerspective,
        actor: Option<&str>,
    ) -> Result<()> {
        self.ensure_scene_navigation()?;
        if let Some(reason) = self.player_rig_unavailable(actor) {
            anyhow::bail!("{reason}");
        }
        let scene = self.selected.clone();
        let mut edits = Vec::new();
        let authored_scene = self.session.inspect_scene(&scene)?.scene;
        if authored_scene.cameras.play.is_some() {
            let mut cameras = authored_scene.cameras.clone();
            cameras.play = None;
            edits.push(EditCommand::SetSceneCameras {
                scene: scene.clone(),
                cameras,
            });
        }
        let prior = scene_entities(&self.session, &scene)
            .context("Open a 3D entity scene")?
            .character
            .clone();
        let fresh = prior.is_none();
        let mut controller = if let Some(actor) = actor {
            prior.unwrap_or_else(|| default_character(actor.to_owned()))
        } else {
            let mut root = self.entities.new_entity(None, &Preset::Empty)?;
            root.name = "Player".into();
            root.transform.translation[1] = 0.05;
            let id = root.id.clone();
            edits.push(EditCommand::CreateEntity {
                scene: scene.clone(),
                entity: root,
            });
            default_character(id)
        };
        if fresh {
            controller.motor.jump_enabled = true;
            if !self.use_existing_rig_body(&scene, &mut controller)? {
                edits.push(self.starter_player_body(&scene, &mut controller)?);
            }
            self.attach_camera_pivot(&scene, &mut controller, &mut edits)?;
            if perspective == CameraPerspective::FirstPerson {
                controller.camera.pitch = 0.0;
            }
            controller.movement_basis = Some(MovementBasis::CameraYaw);
            controller.facing = Some(CharacterFacing::Movement);
        }
        let actor = controller.actor.clone();
        controller.camera.look.perspective = perspective;
        edits.push(EditCommand::SetCharacter {
            scene,
            character: Some(Box::new(controller)),
        });
        self.apply_entity_edit_batch(edits, Some(&actor))
    }

    fn use_existing_rig_body(
        &self,
        scene: &str,
        controller: &mut CharacterSettings,
    ) -> Result<bool> {
        let world = scene_entities(&self.session, scene).context("Open a 3D entity scene")?;
        let mut visual_for = world.visual_resolver();
        let mut visuals = world
            .character_branch(&controller.actor)?
            .filter(|entity| visual_for(entity).is_some());
        let Some(visual) = visuals.next() else {
            return Ok(false);
        };
        let sole_visual = (visuals.next().is_none()).then_some(&visual.id);
        controller.locomotion =
            locomotion::rig_settings(world, self.session.project(), &controller.actor)
                .map(Box::new);
        controller.first_person_body = controller
            .locomotion
            .as_ref()
            .map(|locomotion| &locomotion.visual)
            .or(sole_visual)
            .cloned();
        Ok(true)
    }

    fn attach_camera_pivot(
        &mut self,
        scene: &str,
        controller: &mut CharacterSettings,
        edits: &mut Vec<EditCommand>,
    ) -> Result<()> {
        let world = scene_entities(&self.session, scene).context("Open a 3D entity scene")?;
        let mut pivots = world.entities.iter().filter(|entity| {
            entity.parent.as_deref() == Some(controller.actor.as_str())
                && entity.name == CAMERA_PIVOT_NAME
        });
        if let Some(pivot) = pivots.next() {
            if pivots.next().is_none()
                && pivot.visual.is_none()
                && pivot.components.is_empty()
                && pivot.transform.translation[1] >= 0.0
            {
                controller.camera_pivot = Some(pivot.id.clone());
                controller.camera.target_height = 0.0;
            }
            return Ok(());
        }
        let mut pivot = self
            .entities
            .new_entity(Some(controller.actor.clone()), &Preset::Empty)?;
        pivot.name = CAMERA_PIVOT_NAME.into();
        pivot.transform.translation = [0.0, 1.6, 0.0];
        controller.camera_pivot = Some(pivot.id.clone());
        controller.camera.target_height = 0.0;
        edits.push(EditCommand::CreateEntity {
            scene: scene.to_owned(),
            entity: pivot,
        });
        Ok(())
    }

    fn starter_player_body(
        &mut self,
        scene: &str,
        controller: &mut CharacterSettings,
    ) -> Result<EditCommand> {
        let root = self
            .document
            .as_ref()
            .context("Open a project manifest to add the starter player model")?
            .project_root_identity();
        let asset = self.assets.ensure_starter_player(root)?;
        let mut body = self
            .entities
            .new_entity(Some(controller.actor.clone()), &Preset::Empty)?;
        body.name = "Player Body".into();
        body.transform.translation = [0.0; 3];
        body.visual = Some(EntityVisual::Skinned {
            asset,
            playback: Default::default(),
            markers: Vec::new(),
        });
        controller.first_person_body = Some(body.id.clone());
        controller.locomotion = Some(Box::new(LocomotionSettings {
            visual: body.id.clone(),
            idle: "Idle".into(),
            walk: "Walk".into(),
            jump: Some("Jump".into()),
            fall: Some("Fall".into()),
            foot_placement: None,
        }));
        Ok(EditCommand::CreateEntity {
            scene: scene.to_owned(),
            entity: body,
        })
    }

    pub(in crate::editor) fn player_rig_inspector_action(&mut self, ui: &mut egui::Ui) {
        if !self.scene_navigation_enabled() || self.entities.selection_count() != 1 {
            return;
        }
        let Some(actor) = self.entities.selected().map(str::to_owned) else {
            return;
        };
        let Some(perspective) = ui
            .menu_button("Gameplay Rig", |ui| {
                let unavailable = self.player_rig_unavailable(Some(&actor));
                for (perspective, name) in [
                    (CameraPerspective::FirstPerson, "First Person Rig"),
                    (CameraPerspective::ThirdPerson, "Third Person Rig"),
                ] {
                    let response = ui.add_enabled(unavailable.is_none(), egui::Button::new(name));
                    if let Some(reason) = unavailable {
                        response.on_disabled_hover_text(reason);
                    } else if response
                        .on_hover_text(
                            "Use this rig's camera in Play. Saved camera views stay available.",
                        )
                        .clicked()
                    {
                        ui.close();
                        return Some(perspective);
                    }
                }
                None
            })
            .inner
            .flatten()
        else {
            return;
        };
        if let Err(error) = self.create_player_rig(perspective, Some(&actor)) {
            self.error = Some(format!("Gameplay rig: {error:#}"));
        }
    }
}

pub(super) fn camera_fields(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    project: &Project,
    character: &mut CharacterSettings,
) {
    let perspective = &mut character.camera.look.perspective;
    property_row(ui, "Perspective", |ui, label| {
        egui::ComboBox::from_id_salt("character-camera-perspective")
            .selected_text(perspective_label(*perspective))
            .show_ui(ui, |ui| {
                for mode in [
                    CameraPerspective::FirstPerson,
                    CameraPerspective::ThirdPerson,
                ] {
                    ui.selectable_value(perspective, mode, perspective_label(mode));
                }
            })
            .response
            .labelled_by(label);
    });
    let perspective = *perspective;
    let (mut camera, pivot) = character.authored_camera(perspective);
    let mut pivot = pivot.map(str::to_owned);
    ui.push_id(perspective_label(perspective), |ui| {
        pivot_picker(ui, scene, &character.actor, &mut pivot);
        let height_label = match perspective {
            CameraPerspective::FirstPerson => "Eye height offset",
            CameraPerspective::ThirdPerson => "Target height offset",
        };
        number(ui, height_label, &mut camera.target_height);
        let [right, forward] = &mut camera.look.pivot_offset;
        pivot_offset(
            ui, "Pivot right offset", right,
            "Positive values move right with the camera. Third person adds the shoulder offset separately.",
        );
        pivot_offset(
            ui, "Pivot forward offset", forward,
            "Positive values move forward with the camera, along -Z at zero yaw. Negative values move back.",
        );
        camera_look_fields(ui, &mut camera);
        match perspective {
            CameraPerspective::FirstPerson => {
                first_person_body_picker(
                    ui,
                    scene,
                    &character.actor,
                    &mut character.first_person_body,
                );
            }
            CameraPerspective::ThirdPerson => {
                third_person_camera_fields(
                    ui,
                    &mut camera,
                    project,
                    &mut character.collision.camera,
                );
            }
        }
    });
    if (camera, pivot.as_deref()) != character.authored_camera(perspective) {
        character.set_authored_camera(camera, pivot);
    }
}

fn pivot_offset(ui: &mut egui::Ui, title: &str, value: &mut f32, help: &str) {
    let options = PropertyRowOptions {
        help: Some(help),
        min_value_width: 80.0,
        action: Some(PropertyAction {
            label: "Reset",
            enabled: *value != 0.0,
            help: "Set this offset to zero for the current perspective.",
        }),
        ..Default::default()
    };
    let (edit, reset) = property_row_with(ui, title, options, |ui, label| {
        let (response, edit) =
            controller::number_edit(ui, label.id, *value, f32::MIN..=f32::MAX, 0.01, help);
        if response.gained_focus() && !ui.clip_rect().contains_rect(response.rect) {
            response.scroll_to_me(None);
        }
        edit
    });
    if reset {
        *value = 0.0;
    } else if let Some(edit) = edit {
        *value = edit;
    }
}

fn camera_look_fields(ui: &mut egui::Ui, camera: &mut CameraRigConfig) {
    number(ui, "Look sensitivity", &mut camera.look.sensitivity);
    number(ui, "Minimum pitch (rad)", &mut camera.look.pitch_limits[0]);
    number(ui, "Maximum pitch (rad)", &mut camera.look.pitch_limits[1]);
    number(ui, "Starting pitch (rad)", &mut camera.pitch);
    number(ui, "Starting yaw (rad)", &mut camera.yaw);
    if camera.look.perspective == CameraPerspective::FirstPerson {
        camera_checkbox(ui, "Interpolate walking in player", &mut camera.look.interpolate_movement)
            .on_hover_text("Blend position between physics updates. Adds up to one tick of movement delay. Mouse look stays direct.");
        camera_checkbox(ui, "Lock mouse in player", &mut camera.look.auto_capture)
            .on_hover_text("Hide and lock the mouse automatically during gameplay. Pause or switch windows to release it.");
        if camera.look.auto_capture {
            return;
        }
    }
    camera_checkbox(ui, "Capture pointer", &mut camera.look.capture_on_drag).on_hover_text(
        "Confine the gameplay pointer while you right-drag to look. Escape releases it.",
    );
}

fn third_person_camera_fields(
    ui: &mut egui::Ui,
    camera: &mut CameraRigConfig,
    project: &Project,
    layer_mask: &mut Option<Vec<AssetId>>,
) {
    number(ui, "Distance", &mut camera.distance);
    number(ui, "Shoulder offset", &mut camera.look.shoulder_offset);
    number(ui, "Follow damping", &mut camera.look.follow_damping);
    camera_checkbox(ui, "Avoid obstacles", &mut camera.look.avoid_obstacles);
    let response_name = |mode| match mode {
        CameraObstruction::PullIn => "Pull in",
        CameraObstruction::RaiseCamera => "Raise when close",
    };
    property_row(ui, "Obstruction response", |ui, label| {
        egui::ComboBox::from_id_salt("camera-obstruction-response")
            .selected_text(response_name(camera.obstruction))
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for mode in [CameraObstruction::PullIn, CameraObstruction::RaiseCamera] {
                    ui.selectable_value(&mut camera.obstruction, mode, response_name(mode));
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Try a higher angle when an obstacle brings the camera close.");
    });
    for (label, field) in [
        ("Collision radius", &mut camera.collision_radius),
        ("Return damping", &mut camera.return_damping),
    ] {
        number(ui, label, field);
    }
    property_row(ui, "Auto orbit speed", |ui, label| {
        ui.add(
            egui::DragValue::new(&mut camera.auto_orbit_degrees_per_second)
                .range(-360.0..=360.0)
                .speed(0.5)
                .suffix(" °/s"),
        )
        .labelled_by(label)
        .on_hover_text("Rotate around the actor during Play. Zero disables automatic rotation.");
    });
    edit_layer_selection(
        ui,
        "Obstruction mask",
        "Layers checked for camera obstruction.",
        project.collision_layers(),
        layer_mask,
    );
}

fn camera_checkbox(ui: &mut egui::Ui, name: &str, value: &mut bool) -> egui::Response {
    property_row(ui, name, |ui, label| {
        let response = ui.checkbox(value, "").labelled_by(label);
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(name);
        });
        response
    })
}
