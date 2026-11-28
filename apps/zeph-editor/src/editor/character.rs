use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    AbilityConfig, CharacterCollider, CharacterSettings, CheckpointTarget, EntityScene,
    MovementBasis, PlatformMotion, Project, RootMotionSettings, Targeting, TrialContactSettings,
    TrialDelivery, TrialSettings, TrialTargetSettings, editing::EditCommand,
};

use super::{Editor, physics_colliders::edit_layer_selection, scene_entities};

pub(super) const SET_CHARACTER: &str = "set_character";

pub(super) type Draft = super::lighting::Draft<CharacterSettings>;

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
        Some(CharacterSettings {
            actor: actor.id.clone(),
            motor: Default::default(),
            collision: Default::default(),
            camera: Default::default(),
            movement_basis: None,
            interaction: Default::default(),
            respawn: Default::default(),
            colliders: Vec::new(),
            checkpoints: Vec::new(),
            trial: None,
            root_motion: None,
        })
    }

    pub(super) fn character_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let Some(current) = &scene.character else {
            return;
        };
        ui.weak("Movement bindings are in Project → Input Map.");
        let draft = self
            .character_draft
            .value(&self.selected, self.session.revision(), || current.clone());
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let project = self.session.project();
        let selected_animation = self.assets.selected_animation();
        let mut apply = None;
        ui.collapsing("Character", |ui| {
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

fn edit_settings(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    project: &Project,
    selected_animation: Option<&AssetId>,
    draft: &mut CharacterSettings,
) {
    if entity_choice(ui, "Actor root", scene, &mut draft.actor)
        && let Some(motion) = &mut draft.root_motion
    {
        motion.avatar = None;
    }
    let selected = match draft.movement_basis {
        Some(basis) => egui::WidgetText::from(movement_basis_name(basis)),
        None => egui::WidgetText::from(format!(
            "Scene default ({})",
            movement_basis_name(draft.resolved_movement_basis())
        )),
    };
    ui.label("Movement basis");
    egui::ComboBox::from_id_salt("character-movement-basis")
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut draft.movement_basis, None, "Scene default");
            for basis in [
                MovementBasis::World,
                MovementBasis::ActorHeading,
                MovementBasis::CameraYaw,
            ] {
                ui.selectable_value(
                    &mut draft.movement_basis,
                    Some(basis),
                    movement_basis_name(basis),
                );
            }
        });
    ui.collapsing("Motor", |ui| {
        let motor = &mut draft.motor;
        for (label, field) in [
            ("Capsule radius", &mut motor.radius),
            ("Capsule height", &mut motor.height),
            ("Move speed", &mut motor.speed),
            ("Jump speed", &mut motor.jump_speed),
            ("Gravity", &mut motor.gravity),
            ("Max slope (rad)", &mut motor.max_slope_angle),
            ("Step height", &mut motor.step_height),
            ("Min step width", &mut motor.step_min_width),
            ("Ground snap", &mut motor.ground_snap),
            ("Skin", &mut motor.skin),
        ] {
            number(ui, label, field);
        }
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
                "Layer memberships the character capsule tests for solid contact.",
                project.collision_layers(),
                &mut draft.collision.motor,
            );
            if named && draft.collision.motor.is_none() {
                motor.collision_mask = u32::MAX;
            }
        }
    });
    ui.collapsing("Root motion", |ui| {
        root_motion_settings(
            ui,
            scene,
            &draft.actor,
            project,
            selected_animation,
            &mut draft.root_motion,
        );
    });
    ui.collapsing("Camera rig", |ui| {
        let camera = &mut draft.camera;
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
        edit_layer_selection(
            ui,
            "Obstruction mask",
            "Layer memberships that can push the camera closer to the actor.",
            project.collision_layers(),
            &mut draft.collision.camera,
        );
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
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value));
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
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).speed(0.01));
    });
}

fn entity_choice(ui: &mut egui::Ui, label: &str, scene: &EntityScene, value: &mut String) -> bool {
    let selected = scene.entities.iter().find(|entity| entity.id == *value);
    ui.label(label);
    egui::ComboBox::from_id_salt(label)
        .selected_text(selected.map_or("Select root", |entity| &entity.name))
        .show_ui(ui, |ui| {
            let mut changed = false;
            for entity in scene
                .entities
                .iter()
                .filter(|entity| entity.parent.is_none())
            {
                changed |= ui
                    .selectable_value(value, entity.id.clone(), &entity.name)
                    .on_hover_text(&entity.id)
                    .changed();
            }
            changed
        })
        .inner
        .unwrap_or_default()
}
