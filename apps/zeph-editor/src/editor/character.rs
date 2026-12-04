use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    AbilityConfig, CameraObstruction, CameraRigConfig, CharacterCollider, CharacterSettings,
    CheckpointTarget, Entity, EntityScene, EntityVisual, MovementBasis, PlatformMotion, Project,
    RootMotionSettings, Targeting, TrialContactSettings, TrialDelivery, TrialSettings,
    TrialTargetSettings, components::MotorShape3d, editing::EditCommand,
};

use super::{
    Editor, physics_colliders::edit_layer_selection, scene_entities,
    workbench_inspector::property_row,
};

pub(super) mod capsule_fit;
mod controller;
mod foot_placement;
mod locomotion;
pub(in crate::editor) mod model_facing;
mod visual_picker;

pub(in crate::editor) use controller::motor_shape_picker;

pub(super) const SET_CHARACTER: &str = "set_character";
pub(super) const MAKE_FINISH_MARKER: &str = "make_finish_marker";

pub(super) type Draft = super::lighting::Draft<CharacterSettings>;

pub(super) fn character_controller_unavailable(
    entity: &Entity,
    selection_count: usize,
) -> Option<&'static str> {
    if selection_count != 1 {
        return Some("Select one root entity.");
    }
    if entity.parent.is_some() {
        return Some(
            "Select a root entity. A Group placed at the feet can hold the character's visuals.",
        );
    }
    if entity.components.character_motor_3d().is_some() {
        return Some("Remove Character Motor 3D before assigning this root to player input.");
    }
    if entity.components.rigid_body_3d().is_some() {
        return Some("Use a separate root from Rigid Body 3D for the player.");
    }
    if entity.components.has_box_collider_3d() {
        return Some("Use a separate root from Box Collider 3D for the player.");
    }
    if entity.transform.scale != [1.0; 3] {
        return Some("Set the root's scale to 1 on all axes. Scale the visuals on a child entity.");
    }
    None
}

pub(super) fn character_controller_edit(
    scene: &str,
    authored: &EntityScene,
    entity: &Entity,
    selection_count: usize,
    project: Option<&Project>,
) -> Result<EditCommand, &'static str> {
    if let Some(reason) = character_controller_unavailable(entity, selection_count) {
        return Err(reason);
    }
    let mut character = default_character(entity.id.clone());
    if let Some(project) = project
        && let Ok(visuals) = authored.character_fit_visuals(&entity.id)
        && let [visual] = visuals.as_slice()
        && let Ok(fit) = capsule_fit::dimensions(
            project,
            scene,
            &entity.id,
            &visual.id,
            std::time::Duration::ZERO,
            character.motor.radius,
            character.motor.skin,
        )
    {
        character.feet_offset = fit.feet;
        character.motor.height = fit.height;
        character.motor.radius = fit.radius;
    }
    Ok(EditCommand::SetCharacter {
        scene: scene.to_owned(),
        character: Some(Box::new(character)),
    })
}

impl Editor {
    pub(super) fn editable_character_settings(&self) -> Option<CharacterSettings> {
        let scene = scene_entities(&self.session, &self.selected)?;
        if let Some(config) = &scene.character {
            return Some(config.clone());
        }
        let active = self.entities.selected();
        let actor = scene
            .entities
            .iter()
            .filter(|entity| entity.parent.is_none() && entity.transform.scale == [1.0; 3])
            .min_by_key(|entity| active != Some(entity.id.as_str()))?;
        Some(default_character(actor.id.clone()))
    }

    pub(super) fn inspecting_player(&self) -> bool {
        self.entities.selection_count() == 1
            && scene_entities(&self.session, &self.selected)
                .and_then(|scene| scene.character.as_ref())
                .is_some_and(|character| self.entities.selected() == Some(character.actor.as_str()))
    }

    pub(super) fn finish_marker_unavailable(&self) -> Option<&'static str> {
        if self.document.is_none() {
            return Some("Open a project manifest first");
        }
        if self.entities.selection_count() != 1 {
            return Some("Select one entity for the finish marker");
        }
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return Some("Open an authored scene");
        };
        scene
            .scene
            .finish_marker_unavailable(self.entities.selected().unwrap_or_default())
    }

    pub(super) fn finish_marker_inspector_action(&mut self, ui: &mut egui::Ui) {
        if self.play.active()
            || self.inspector_mode() != super::entities::InspectorMode::Idle
            || self.finish_marker_unavailable().is_some()
        {
            return;
        }
        if ui.button("Make Finish Marker")
            .on_hover_text("Reaching the marker finishes the objective. Adds HUD feedback and a Restart button.")
            .clicked()
        {
            match self.invoke_action(MAKE_FINISH_MARKER, None) {
                Ok(()) => self.status = "Finish marker added. Press Play and move to it.".into(),
                Err(error) => self.error = Some(format!("Make Finish Marker: {error:#}")),
            }
        }
    }

    pub(super) fn character_collider_inspector_action(&mut self, ui: &mut egui::Ui) {
        if self.entities.selection_count() != 1 {
            return;
        }
        let Some((scene, id)) =
            scene_entities(&self.session, &self.selected).zip(self.entities.selected())
        else {
            return;
        };
        let Some(character) = &scene.character else {
            return;
        };
        if let Some(collider) = character
            .colliders
            .iter()
            .find(|collider| collider.entity == id)
        {
            ui.weak(if collider.trigger {
                "Character trigger"
            } else {
                "Character collider"
            })
            .on_hover_text("Edit in Scene Settings / Character / World colliders. Remove it from the Inspector toolbar.");
            return;
        }
        if self.play.active()
            || self.inspector_mode() != super::entities::InspectorMode::Idle
            || character.actor == id
            || character
                .checkpoints
                .iter()
                .any(|point| point.entity == id || point.spawn == id)
            || !scene.entities.iter().any(|entity| {
                entity.id == id
                    && entity.parent.is_none()
                    && !entity.components.has_box_collider_3d()
                    && matches!(entity.visual, Some(EntityVisual::Cube))
            })
        {
            return;
        }
        let layer = character
            .collision
            .motor
            .as_ref()
            .and_then(|layers| layers.first());
        let admits_collider = if character.collision.motor.is_none() {
            character.motor.collision_mask & 1 != 0
        } else {
            layer.is_some()
        };
        let response = ui.add_enabled(admits_collider, egui::Button::new("Add Character Collider"));
        let response = if admits_collider {
            response.on_hover_text(
                "Add a solid box for the Character Controller. The cube's scale sets its size.",
            )
        } else {
            response.on_disabled_hover_text(
                "Include a collision layer in Scene Settings → Character → Motor mask first.",
            )
        };
        if response.clicked() {
            let mut draft = character.clone();
            draft.colliders.push(CharacterCollider {
                entity: id.into(),
                membership: layer.map(|layer| vec![layer.clone()]),
                motion: None,
                trigger: false,
                connections: Vec::new(),
            });
            match self.apply_edit(EditCommand::SetCharacter {
                scene: self.selected.clone(),
                character: Some(Box::new(draft)),
            }) {
                Ok(()) => self.status = "Character collider added. Press Play to test it.".into(),
                Err(error) => self.error = Some(format!("Add Character Collider: {error:#}")),
            }
        }
    }

    pub(super) fn character_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let Some(current) = &scene.character else {
            return;
        };
        let draft = self
            .character_draft
            .value(&self.selected, self.session.revision(), || current.clone());
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let project = self.session.project();
        let selected_animation = self.assets.selected_animation();
        let mut apply = None;
        ui.collapsing("Character", |ui| {
            Self::input_map_link(ui);
            Self::collision_layer_settings_link(ui);
            if current.colliders.iter().any(|collider| collider.trigger)
                && let Some(snapshot) = self
                    .play
                    .session
                    .as_ref()
                    .and_then(|play| play.renderer.character_snapshot())
            {
                if snapshot.overlapping_triggers.is_empty() {
                    ui.weak("Outside all triggers");
                } else {
                    ui.label(format!(
                        "Overlapping {}",
                        snapshot.overlapping_triggers.join(", ")
                    ));
                }
            }
            if current.root_motion.is_some()
                && let Some(motion) = self
                    .play
                    .session
                    .as_ref()
                    .and_then(|play| play.renderer.character_snapshot())
                    .and_then(|snapshot| snapshot.root_motion)
            {
                let [x, z] = motion.requested_xz;
                ui.label(format!("Root motion phase {:.3} s", motion.phase_seconds));
                ui.label(format!("Requested XZ per tick [{x:.3}, {z:.3}]"));
                if let Some(heading) = motion.heading_degrees {
                    ui.label(format!("Character heading {heading:.2}°"));
                }
                if let Some(yaw) = motion.requested_yaw_degrees {
                    ui.label(format!("Requested yaw per tick {yaw:.2}°"));
                }
            }
            ui.add_enabled_ui(editable, |ui| {
                edit_settings(ui, scene, project, selected_animation, draft);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(draft != current, egui::Button::new("Apply character"))
                        .clicked()
                    {
                        apply = Some(draft.clone());
                    }
                    if ui
                        .add_enabled(draft != current, egui::Button::new("Revert"))
                        .clicked()
                    {
                        draft.clone_from(current);
                    }
                });
            });
        });
        if let Some(config) = apply {
            self.execute(EditCommand::SetCharacter {
                scene: self.selected.clone(),
                character: Some(Box::new(config)),
            });
        }
    }
}

fn default_character(actor: String) -> CharacterSettings {
    let mut character = CharacterSettings {
        actor,
        feet_offset: 0.0,
        motor: Default::default(),
        jump_source: Default::default(),
        collision: Default::default(),
        camera: CameraRigConfig {
            obstruction: CameraObstruction::RaiseCamera,
            ..Default::default()
        },
        movement_basis: None,
        facing: None,
        interaction: Default::default(),
        respawn: Default::default(),
        colliders: Vec::new(),
        checkpoints: Vec::new(),
        trial: None,
        root_motion: None,
        locomotion: None,
        foot_placement: None,
    };
    character.motor.jump_enabled = false;
    character
}

fn edit_settings(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    project: &Project,
    selected_animation: Option<&AssetId>,
    draft: &mut CharacterSettings,
) {
    actor_root_picker(ui, scene, draft);
    controller::movement_basis(ui, draft);
    controller::facing(ui, draft);
    ui.collapsing("Motor", |ui| {
        controller::motor_shape(ui, draft);
        let motor = &mut draft.motor;
        match &mut motor.shape {
            MotorShape3d::Capsule => {
                number(ui, "Capsule radius", &mut motor.radius);
                number(ui, "Capsule height", &mut motor.height);
            }
            MotorShape3d::Box { width, depth } => {
                number(ui, "Width (world X)", width);
                number(ui, "Height (world Y)", &mut motor.height);
                number(ui, "Depth (world Z)", depth);
            }
        }
        for (label, field) in [
            ("Move speed", &mut motor.speed),
            ("Gravity", &mut motor.gravity),
            ("Max slope (rad)", &mut motor.max_slope_angle),
            ("Step height", &mut motor.step_height),
            ("Min step width", &mut motor.step_min_width),
            ("Ground snap", &mut motor.ground_snap),
            ("Skin", &mut motor.skin),
        ] {
            number(ui, label, field);
        }
        controller::jump_fields(
            ui,
            &mut motor.jump_enabled,
            &mut draft.jump_source,
            &mut motor.jump_speed,
        );
        let named = draft.collision.motor.is_some();
        if !named && motor.collision_mask != u32::MAX {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Collision mask (0x{:08X})", motor.collision_mask));
                if ui.small_button("Use all layers").clicked() {
                    motor.collision_mask = u32::MAX;
                }
            });
        } else {
            edit_layer_selection(
                ui,
                "Collision mask",
                "Layer memberships the character motor tests for solid contact.",
                project.collision_layers(),
                &mut draft.collision.motor,
            );
            if named && draft.collision.motor.is_none() {
                motor.collision_mask = u32::MAX;
            }
        }
    });
    ui.collapsing("Root motion", |ui| {
        if draft.locomotion.is_some() {
            ui.weak("Disable Locomotion in the Character Controller Inspector to use root motion.");
        } else {
            root_motion_settings(
                ui,
                scene,
                &draft.actor,
                project,
                selected_animation,
                &mut draft.root_motion,
            );
        }
    });
    ui.collapsing("Camera rig", |ui| {
        camera_rig_fields(ui, &mut draft.camera, project, &mut draft.collision.camera);
    });
    ui.collapsing("Interaction and respawn", |ui| {
        number(ui, "Interaction range", &mut draft.interaction.range);
        let mut gated = draft.interaction.min_facing_dot.is_some();
        if ui.checkbox(&mut gated, "Require facing target").changed() {
            draft.interaction.min_facing_dot = gated.then_some(0.0);
        }
        if let Some(value) = &mut draft.interaction.min_facing_dot {
            number(ui, "Minimum facing dot", value);
        }
        number(ui, "Kill plane height", &mut draft.respawn.kill_plane);
        let mut remove = None;
        for (index, checkpoint) in draft.checkpoints.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                entity_choice(ui, "Target", scene, &mut checkpoint.entity);
                entity_choice(ui, "Spawn", scene, &mut checkpoint.spawn);
                if ui.small_button("Remove checkpoint").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            draft.checkpoints.remove(index);
        }
        if ui.button("Add checkpoint").clicked() {
            draft.checkpoints.push(CheckpointTarget {
                entity: String::new(),
                spawn: draft.actor.clone(),
            });
        }
    });
    ui.collapsing("World colliders", |ui| {
        let layers = project.collision_layers();
        if layers.is_empty() {
            ui.weak("Define named layers in Project Settings → Collision Layers.");
        }
        if scene.terrain.is_some() {
            edit_layer_selection(
                ui,
                "Terrain membership",
                "Layers the sculpted terrain collider belongs to.",
                layers,
                &mut draft.collision.terrain,
            );
        }
        edit_layer_selection(
            ui,
            "Trigger mask",
            "Layer memberships the character capsule tests for trigger overlap.",
            layers,
            &mut draft.collision.triggers,
        );
        let mut remove = None;
        for (index, collider) in draft.colliders.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                entity_choice(ui, "Box", scene, &mut collider.entity);
                edit_layer_selection(
                    ui,
                    "Membership",
                    "Layers this entity collider belongs to.",
                    layers,
                    &mut collider.membership,
                );
                ui.add_enabled(
                    collider.connections.is_empty(),
                    egui::Checkbox::new(&mut collider.trigger, "Trigger"),
                )
                .on_hover_text("Detect character overlap without blocking movement or the camera.")
                .on_disabled_hover_text(
                    "Remove event connections in the trigger's Inspector first.",
                );
                if collider.trigger {
                    ui.weak("Select this entity in the Hierarchy to edit its Trigger events.");
                }
                let mut moving = collider.motion.is_some();
                let motion_label = if collider.trigger {
                    "Moving trigger"
                } else {
                    "Moving platform"
                };
                if ui.checkbox(&mut moving, motion_label).changed() {
                    collider.motion = moving.then_some(PlatformMotion {
                        axis: [1.0, 0.0, 0.0],
                        amplitude: 1.0,
                        period_seconds: 4.0,
                    });
                }
                if let Some(motion) = &mut collider.motion {
                    number(ui, "Amplitude", &mut motion.amplitude);
                    number(ui, "Period (s)", &mut motion.period_seconds);
                    for (axis, coordinate) in ["Axis X", "Axis Y", "Axis Z"]
                        .into_iter()
                        .zip(&mut motion.axis)
                    {
                        number(ui, axis, coordinate);
                    }
                }
                if ui.small_button("Remove collider").clicked() {
                    remove = Some(index);
                }
                ui.separator();
            });
        }
        if let Some(index) = remove {
            draft.colliders.remove(index);
        }
        if ui.button("Add collider").clicked() {
            draft.colliders.push(CharacterCollider {
                entity: String::new(),
                membership: None,
                motion: None,
                trigger: false,
                connections: Vec::new(),
            });
        }
    });
    ui.collapsing("Ability trial", |ui| trial_settings(ui, scene, draft));
}

fn root_motion_settings(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    actor: &str,
    project: &Project,
    selected_animation: Option<&AssetId>,
    settings: &mut Option<Box<RootMotionSettings>>,
) {
    let action = if settings.is_some() {
        "Use selected animation"
    } else {
        "Enable root motion from Assets"
    };
    if let Some(asset) = selected_animation {
        let different_source = settings
            .as_ref()
            .is_none_or(|motion| &motion.asset != asset);
        if ui
            .add_enabled(different_source, egui::Button::new(action))
            .on_hover_text(asset.as_str())
            .clicked()
        {
            if let Some(motion) = settings {
                motion.asset = asset.clone();
                motion.clip = 0;
                motion.joint = 0;
            } else {
                *settings = Some(Box::new(RootMotionSettings {
                    asset: asset.clone(),
                    avatar: None,
                    clip: 0,
                    joint: 0,
                    speed: 1.0,
                    scale: 1.0,
                    looping: true,
                    extract_yaw: false,
                }));
            }
        }
    } else {
        ui.weak("Select a cooked animation in Assets to choose the source.");
    }

    let Some(motion) = settings else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label("Source");
        ui.monospace(motion.asset.as_str());
    });
    let selected_avatar = motion.avatar.as_deref().map_or("None", |id| {
        scene
            .root_motion_avatar_candidates(actor)
            .find(|entity| entity.id == id)
            .map_or(id, |entity| &entity.name)
    });
    ui.label("Avatar entity");
    egui::ComboBox::from_id_salt("Avatar entity")
        .selected_text(selected_avatar)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut motion.avatar, None, "None");
            for entity in scene.root_motion_avatar_candidates(actor) {
                ui.selectable_value(&mut motion.avatar, Some(entity.id.clone()), &entity.name)
                    .on_hover_text(&entity.id);
            }
        });
    ui.weak("Indices start at zero. Local −Z is forward.");
    ui.horizontal_wrapped(|ui| {
        ui.label("Clip index");
        ui.add(egui::DragValue::new(&mut motion.clip));
        if let Some(name) = project
            .animation_asset(&motion.asset)
            .and_then(|asset| asset.clip_name(usize::from(motion.clip)))
        {
            ui.label(name);
        }
    });
    integer(ui, "Joint index", &mut motion.joint);
    for (label, value, range) in [
        ("Playback speed", &mut motion.speed, 0.1..=8.0),
        ("Distance scale", &mut motion.scale, 0.01..=16.0),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.add(egui::DragValue::new(value).speed(0.01).range(range));
        });
    }
    ui.checkbox(&mut motion.looping, "Loop clip");
    ui.checkbox(&mut motion.extract_yaw, "Extract root yaw")
        .on_hover_text("Movement input is relative to the character heading.");
    if ui.small_button("Disable root motion").clicked() {
        *settings = None;
    }
}

fn trial_settings(ui: &mut egui::Ui, scene: &EntityScene, draft: &mut CharacterSettings) {
    let mut enabled = draft.trial.is_some();
    if ui.checkbox(&mut enabled, "Enable ability trial").changed() {
        draft.trial = enabled.then(|| {
            Box::new(TrialSettings {
                ability: AbilityConfig {
                    targeting: Targeting::Ray { range: 8.0 },
                    damage: 25,
                    cooldown_ticks: 24,
                },
                delivery: TrialDelivery::Immediate,
                team: 1,
                health: 100,
                targets: Vec::new(),
            })
        });
    }
    let Some(trial) = &mut draft.trial else {
        return;
    };
    let ray = matches!(trial.ability.targeting, Targeting::Ray { .. });
    ui.horizontal_wrapped(|ui| {
        if ui.selectable_label(ray, "Ray").clicked() && !ray {
            trial.ability.targeting = Targeting::Ray { range: 8.0 };
        }
        if ui.selectable_label(!ray, "Burst").clicked() && ray {
            trial.ability.targeting = Targeting::Burst { radius: 2.5 };
            trial.delivery = TrialDelivery::Immediate;
        }
    });
    match &mut trial.ability.targeting {
        Targeting::Ray { range } => {
            number(ui, "Range", range);
            let mut traveling = matches!(trial.delivery, TrialDelivery::Projectile { .. });
            if ui.checkbox(&mut traveling, "Traveling pulse").changed() {
                trial.delivery = if traveling {
                    TrialDelivery::Projectile { speed: 9.0 }
                } else {
                    TrialDelivery::Immediate
                };
            }
            if let TrialDelivery::Projectile { speed } = &mut trial.delivery {
                number(ui, "Pulse speed (units/s)", speed);
            }
        }
        Targeting::Burst { radius } => number(ui, "Burst radius", radius),
    }
    integer(ui, "Ability damage", &mut trial.ability.damage);
    integer(ui, "Cooldown (ticks)", &mut trial.ability.cooldown_ticks);
    integer(ui, "Player team", &mut trial.team);
    integer(ui, "Player health", &mut trial.health);
    let mut remove = None;
    for (index, target) in trial.targets.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.separator();
            entity_choice(ui, "Target root", scene, &mut target.entity);
            integer(ui, "Team", &mut target.team);
            integer(ui, "Health", &mut target.health);
            number(ui, "Target radius", &mut target.radius);
            let mut contact = target.contact.is_some();
            if ui.checkbox(&mut contact, "Contact damage").changed() {
                target.contact = contact.then_some(TrialContactSettings {
                    damage: 15,
                    cooldown_ticks: 30,
                });
            }
            if let Some(contact) = &mut target.contact {
                integer(ui, "Damage", &mut contact.damage);
                integer(ui, "Cooldown (ticks)", &mut contact.cooldown_ticks);
            }
            if ui.small_button("Remove target").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        trial.targets.remove(index);
    }
    if ui.button("Add target").clicked() {
        trial.targets.push(TrialTargetSettings {
            entity: String::new(),
            team: if trial.team == 0 { 1 } else { 0 },
            health: 50,
            radius: 0.5,
            contact: None,
        });
    }
}

fn integer(ui: &mut egui::Ui, label: &str, value: &mut impl egui::emath::Numeric) {
    property_row(ui, label, |ui, label| {
        ui.add(egui::DragValue::new(value)).labelled_by(label);
    });
}

fn movement_basis_name(basis: MovementBasis) -> &'static str {
    match basis {
        MovementBasis::World => "World",
        MovementBasis::ActorHeading => "Actor heading",
        MovementBasis::CameraYaw => "Camera yaw",
    }
}

fn number(ui: &mut egui::Ui, label: &str, value: &mut f32) {
    property_row(ui, label, |ui, label| {
        ui.add(egui::DragValue::new(value).speed(0.01))
            .labelled_by(label);
    });
}

fn camera_rig_fields(
    ui: &mut egui::Ui,
    camera: &mut CameraRigConfig,
    project: &Project,
    layer_mask: &mut Option<Vec<AssetId>>,
) {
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
        ("Distance", &mut camera.distance),
        ("Target height", &mut camera.target_height),
        ("Pitch (rad)", &mut camera.pitch),
        ("Yaw (rad)", &mut camera.yaw),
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

fn actor_root_picker(ui: &mut egui::Ui, scene: &EntityScene, character: &mut CharacterSettings) {
    let can_change = character.locomotion.is_none() && character.foot_placement.is_none();
    let response = ui.add_enabled_ui(can_change, |ui| {
        entity_picker(ui, "Actor root", scene, &mut character.actor, |entity| {
            character_controller_unavailable(entity, 1).or_else(|| {
                scene
                    .editor_state(&entity.id)
                    .locked
                    .then_some("Entity is locked.")
            })
        })
    });
    response
        .response
        .on_disabled_hover_text("Disable Locomotion and Foot Placement before changing the actor.");
    if response.inner
        && let Some(motion) = &mut character.root_motion
    {
        motion.avatar = None;
    }
}

fn entity_choice(ui: &mut egui::Ui, label: &str, scene: &EntityScene, value: &mut String) -> bool {
    entity_picker(ui, label, scene, value, |_| None)
}

fn entity_picker(
    ui: &mut egui::Ui,
    label: &str,
    scene: &EntityScene,
    value: &mut String,
    unavailable: impl Fn(&Entity) -> Option<&'static str>,
) -> bool {
    let selected = scene.entities.iter().find(|entity| entity.id == *value);
    property_row(ui, label, |ui, label| {
        let response = egui::ComboBox::from_id_salt(label)
            .selected_text(selected.map_or("Select root", |entity| &entity.name))
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                let mut changed = false;
                for entity in scene
                    .entities
                    .iter()
                    .filter(|entity| entity.parent.is_none())
                {
                    let reason = unavailable(entity);
                    let option = ui.add_enabled(
                        reason.is_none(),
                        egui::Button::selectable(*value == entity.id, &entity.name),
                    );
                    if option.clicked() && *value != entity.id {
                        value.clone_from(&entity.id);
                        changed = true;
                    }
                    option
                        .on_hover_text(&entity.id)
                        .on_disabled_hover_text(reason.unwrap_or_default());
                }
                changed
            });
        response.response.labelled_by(label);
        response.inner.unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::EditSession;

    use super::*;
    use crate::editor::entities::Preset;

    #[test]
    fn character_controller_preserves_the_authored_hierarchy_and_play_camera() -> anyhow::Result<()>
    {
        let manifest = br#"{
            "version":1,"title":"Controller","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"actor","name":"Actor","transform":{"translation":[2,1,-1],"rotation_degrees":[0,35,0]}},
                    {"id":"body","name":"Body","parent":"actor","visual":{"type":"cube"},
                        "transform":{"translation":[0,1,0]}},
                    {"id":"scaled","name":"Scaled","transform":{"scale":[1,2,1]}},
                    {"id":"empty","name":"Empty"},
                    {"id":"props","name":"Props"},
                    {"id":"hat","name":"Hat","parent":"props","visual":{"type":"cube"}},
                    {"id":"body2","name":"Body 2","parent":"props","visual":{"type":"cube"}}
                ]}}]
        }"#;
        let session = EditSession::read_manifest(manifest.as_slice())?;
        let mut editor = Editor::from_session(session, Path::new("."), None);
        editor.create_entity_preset(Preset::Camera, None)?;
        let mut cameras = editor.camera_scene().unwrap().cameras.clone();
        cameras.play = Some(editor.selected_placed_camera().unwrap().id.clone());
        editor.apply_edit(EditCommand::SetSceneCameras {
            scene: "main".into(),
            cameras: cameras.clone(),
        })?;
        let before = editor.session.manifest_json()?;
        let authored = editor.camera_scene().unwrap().entities().unwrap().clone();
        let edit_for_selection = |editor: &Editor| {
            let id = editor.entities.selected().unwrap();
            let entity = authored
                .entities
                .iter()
                .find(|entity| entity.id == id)
                .unwrap();
            character_controller_edit(
                "main",
                &authored,
                entity,
                editor.entities.selection_count(),
                Some(editor.session.project()),
            )
        };
        for id in ["body", "scaled"] {
            assert!(
                editor
                    .entities
                    .select_entity("main", &authored, Some(id), false)
            );
            assert!(edit_for_selection(&editor).is_err());
        }
        for id in ["empty", "props"] {
            assert!(
                editor
                    .entities
                    .select_entity("main", &authored, Some(id), false)
            );
            let EditCommand::SetCharacter { character, .. } =
                edit_for_selection(&editor).map_err(anyhow::Error::msg)?
            else {
                panic!("expected controller creation");
            };
            assert_eq!(character.as_deref(), Some(&default_character(id.into())));
        }
        assert!(
            editor
                .entities
                .select_entity("main", &authored, Some("actor"), false)
        );
        let edit = edit_for_selection(&editor).map_err(anyhow::Error::msg)?;
        let (feet, height) = editor
            .session
            .project()
            .character_visual_fit_in_branch("main", "actor", "body")?;
        editor.invoke_action(SET_CHARACTER, Some(edit))?;

        let scene = editor.camera_scene().unwrap();
        let character = scene.entities().unwrap().character.as_ref().unwrap();
        assert!(!character.motor.jump_enabled);
        assert!(character.motor.jump_speed > 0.0);
        assert_eq!(character.camera.obstruction, CameraObstruction::RaiseCamera);
        assert_eq!(character.feet_offset, feet);
        assert_eq!(character.motor.height, height);
        let mut expected = authored;
        let mut fitted = default_character("actor".into());
        assert_ne!(fitted.motor.height, height);
        fitted.feet_offset = feet;
        fitted.motor.height = height;
        fitted.motor.radius = fitted.motor.radius.min(height * 0.5);
        expected.character = Some(fitted);
        assert_eq!(scene.entities(), Some(&expected));
        assert_eq!(scene.cameras, cameras);
        assert_eq!(editor.entities.selected(), Some("actor"));
        let after = editor.session.manifest_json()?;
        assert_eq!(
            EditSession::read_manifest(after.as_slice())?.manifest_json()?,
            after
        );
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, before);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(editor.session.manifest_json()?, after);
        Ok(())
    }

    #[test]
    fn saved_character_controller_jump_defaults_remain_compatible() -> anyhow::Result<()> {
        for (character, enabled) in [
            (r#"{"actor":"actor","colliders":[]}"#, true),
            (
                r#"{"actor":"actor","colliders":[],"motor":{"jump_speed":4}}"#,
                true,
            ),
            (
                r#"{"actor":"actor","colliders":[],"motor":{"jump_enabled":true}}"#,
                true,
            ),
            (
                r#"{"actor":"actor","colliders":[],"motor":{"jump_enabled":false}}"#,
                false,
            ),
        ] {
            let saved: CharacterSettings = serde_json::from_str(character)?;
            assert_eq!(saved.motor.jump_enabled, enabled, "{character}");
            let reopened: CharacterSettings =
                serde_json::from_value(serde_json::to_value(&saved)?)?;
            assert_eq!(reopened, saved);
        }
        Ok(())
    }
}
