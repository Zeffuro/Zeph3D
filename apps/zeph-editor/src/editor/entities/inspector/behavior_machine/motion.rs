use eframe::egui;
use zeph_render::{
    BehaviorMotion, BehaviorMotorAction, MAX_BEHAVIOR_MOTION_OFFSET, MAX_BEHAVIOR_MOTION_SPEED,
};

use super::property_row;

const MOTOR_LABEL: &str = "Move with 2D body";
const MOTOR_3D_LABEL: &str = "Move with 3D motor";
const PLAYER_INPUT_LABEL: &str = "Player input";
pub(super) const MOTOR_REQUIREMENTS: &str = "To move with a 2D body, add or enable Character Body 2D, add Top-Down Movement, and use a Box or Circle Collider 2D with Sensor off on this entity.";
pub(super) const MOTOR_3D_REQUIREMENTS: &str =
    "Use the scene's Character Controller actor or add Character Motor 3D to this entity.";
pub(super) const PLAYER_INPUT_REQUIREMENTS: &str = "Player input requires Character Motor 3D, the scene's Character Controller actor, or a 2D body set up for Top-Down Movement.";

#[derive(Clone, Copy)]
pub(super) enum Motor {
    Planar(f32),
    Spatial(f32),
    CharacterController,
}

impl Motor {
    pub(super) fn supports_3d_motor(self) -> bool {
        matches!(self, Self::Spatial(_) | Self::CharacterController)
    }
}

pub(super) fn fields(ui: &mut egui::Ui, motion: &mut BehaviorMotion, motor: Option<Motor>) {
    let (name, offset, speed) = match *motion {
        BehaviorMotion::Hold => ("Hold", [1.0, 0.0, 0.0], 1.0),
        BehaviorMotion::PlayerInput => (PLAYER_INPUT_LABEL, [1.0, 0.0, 0.0], 1.0),
        BehaviorMotion::MoveTo { offset, speed } => ("Move to offset", offset, speed),
        BehaviorMotion::PingPong { offset, speed } => ("Ping-pong", offset, speed),
        BehaviorMotion::Motor2d { .. } => (MOTOR_LABEL, [1.0, 0.0, 0.0], 1.0),
        BehaviorMotion::Motor3d { .. } => (MOTOR_3D_LABEL, [1.0, 0.0, 0.0], 1.0),
    };
    let direction = match *motion {
        BehaviorMotion::Motor2d { direction } | BehaviorMotion::Motor3d { direction } => direction,
        _ => [1.0, 0.0],
    };
    property_row(ui, "Movement", |ui, label| {
        let response = egui::ComboBox::from_id_salt("motion")
            .selected_text(name)
            .show_ui(ui, |ui| {
                ui.selectable_value(motion, BehaviorMotion::Hold, "Hold");
                if motor.is_some() {
                    ui.selectable_value(motion, BehaviorMotion::PlayerInput, PLAYER_INPUT_LABEL);
                }
                match motor {
                    Some(Motor::Planar(_)) => {
                        ui.selectable_value(
                            motion,
                            BehaviorMotion::Motor2d { direction },
                            MOTOR_LABEL,
                        );
                    }
                    Some(Motor::Spatial(_) | Motor::CharacterController) => {
                        ui.selectable_value(
                            motion,
                            BehaviorMotion::Motor3d { direction },
                            MOTOR_3D_LABEL,
                        );
                    }
                    None => {
                        ui.selectable_value(
                            motion,
                            BehaviorMotion::MoveTo { offset, speed },
                            "Move to offset",
                        );
                        ui.selectable_value(
                            motion,
                            BehaviorMotion::PingPong { offset, speed },
                            "Ping-pong",
                        );
                    }
                }
            })
            .response
            .labelled_by(label);
        if motor.is_none() {
            response.on_hover_text(format!("{MOTOR_3D_REQUIREMENTS}\n{MOTOR_REQUIREMENTS}"));
        }
    });
    match motion {
        BehaviorMotion::Hold => {}
        BehaviorMotion::PlayerInput => {
            if matches!(motor, Some(Motor::Spatial(_))) {
                ui.weak("Move actions use world X and Z. Jump uses the Jump action when enabled on the motor.");
            } else if motor.is_some() {
                ui.weak("Uses the project's Move actions while this state is active.");
            } else {
                ui.colored_label(ui.visuals().error_fg_color, PLAYER_INPUT_REQUIREMENTS);
            }
        }
        BehaviorMotion::MoveTo { offset, speed } | BehaviorMotion::PingPong { offset, speed } => {
            offset_fields(ui, offset, speed);
        }
        BehaviorMotion::Motor2d { direction } => {
            direction_fields(ui, direction, motor, false);
        }
        BehaviorMotion::Motor3d { direction } => {
            direction_fields(ui, direction, motor, true);
        }
    }
}

pub(super) fn entry_action(
    ui: &mut egui::Ui,
    action: &mut Option<BehaviorMotorAction>,
    motor: Option<Motor>,
) {
    let guidance = match motor {
        Some(Motor::CharacterController) => {
            "Enable Jump and set Jump source to State Machine in Character Controller."
        }
        Some(Motor::Spatial(_)) => "Check Jump enabled in Character Motor 3D.",
        _ => {
            "For each actor using this graph, check Jump enabled in Character Motor 3D or enable Jump and select State Machine in Character Controller."
        }
    };
    property_row(ui, "Motor action on entry", |ui, label| {
        egui::ComboBox::from_id_salt("motor-action")
            .selected_text(match action {
                None => "No motor action",
                Some(BehaviorMotorAction::Jump) => "Jump",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(action, None, "No motor action");
                ui.selectable_value(action, Some(BehaviorMotorAction::Jump), "Jump");
            })
            .response
            .labelled_by(label)
            .on_hover_text(format!(
                "Jump makes one attempt on entry, including the starting state. The actor must be grounded. Movement settings still govern planar movement. {guidance}"
            ));
    });
    if action.is_some() {
        ui.weak(guidance);
    }
}

fn direction_fields(
    ui: &mut egui::Ui,
    direction: &mut [f32; 2],
    motor: Option<Motor>,
    spatial: bool,
) {
    property_row(ui, "World direction", |ui, label| {
        ui.horizontal_wrapped(|ui| {
            let secondary = if spatial { "Z " } else { "Y " };
            for (axis, value) in ["X ", secondary].into_iter().zip(direction) {
                ui.add(
                    egui::DragValue::new(value)
                        .range(-1.0..=1.0)
                        .speed(0.01)
                        .prefix(axis),
                )
                .labelled_by(label);
            }
        });
    });
    let movement = match (motor, spatial) {
        (Some(Motor::Planar(speed)), false) => Some(("Top-Down Movement", speed)),
        (Some(Motor::Spatial(speed)), true) => Some(("Character Motor 3D", speed)),
        (Some(Motor::CharacterController), true) => {
            ui.weak("Use a direction length up to 1. Speed follows the Character Controller or its assigned root motion. Hold stops planar movement.");
            return;
        }
        _ => None,
    };
    if let Some((label, speed)) = movement {
        ui.weak(format!(
            "Use a direction length up to 1. A length of 1 uses the full {label} speed ({speed} units/s). Hold stops movement."
        ));
    } else {
        let requirement = if spatial {
            MOTOR_3D_REQUIREMENTS
        } else {
            MOTOR_REQUIREMENTS
        };
        ui.colored_label(ui.visuals().error_fg_color, requirement);
    }
}

fn offset_fields(ui: &mut egui::Ui, offset: &mut [f32; 3], speed: &mut f32) {
    property_row(ui, "Offset", |ui, label| {
        ui.horizontal_wrapped(|ui| {
            for (axis, value) in ["X", "Y", "Z"].into_iter().zip(offset) {
                ui.add(
                    egui::DragValue::new(value)
                        .range(-MAX_BEHAVIOR_MOTION_OFFSET..=MAX_BEHAVIOR_MOTION_OFFSET)
                        .speed(0.05)
                        .prefix(format!("{axis} ")),
                )
                .labelled_by(label);
            }
        })
        .response
        .on_hover_text("Relative to this entity's authored local position.");
    });
    property_row(ui, "Speed", |ui, label| {
        ui.add(
            egui::DragValue::new(speed)
                .range(f32::MIN_POSITIVE..=MAX_BEHAVIOR_MOTION_SPEED)
                .speed(0.05)
                .suffix(" units/s"),
        )
        .labelled_by(label);
    });
}
