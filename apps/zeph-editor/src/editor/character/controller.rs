use std::ops::RangeInclusive;

use eframe::egui;
use zeph_render::{
    CharacterFacing, CharacterJumpSource, CharacterSettings, MovementBasis,
    components::MotorShape3d,
};

use super::{
    Editor, actor_root_picker, capsule_fit, foot_placement, locomotion, model_facing,
    movement_basis_name, rig, scene_entities,
};
use crate::editor::workbench_inspector::{property_number_text, property_row, property_section};

impl Editor {
    pub(in crate::editor) fn character_controller_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let Some(current) = &scene.character else {
            return;
        };
        if !self.entities.matches_property(&[
            "character controller",
            "motor",
            "actor root",
            "input map",
            "movement basis",
            "gameplay camera",
            "camera pivot",
            "perspective",
            "eye height offset",
            "target height offset",
            "pivot right offset",
            "pivot forward offset",
            "look sensitivity",
            "minimum pitch (rad)",
            "maximum pitch (rad)",
            "starting pitch (rad)",
            "starting yaw (rad)",
            "capture pointer",
            "hide body in first person",
            "distance",
            "shoulder offset",
            "follow damping",
            "avoid obstacles",
            "obstruction response",
            "collision radius",
            "return damping",
            "auto orbit speed",
            "obstruction mask",
            "forward",
            "facing",
            "smooth turn",
            "turn speed",
            "strafe",
            "visual yaw",
            model_facing::LABEL,
            "move speed",
            "jump",
            "jump source",
            "state machine",
            "jump speed",
            "capsule radius",
            "capsule height",
            "shape",
            "box",
            "width",
            "height",
            "depth",
            "feet offset",
            "fit capsule to visual",
            "terrain movement",
            "slope",
            "step height",
            "ground snap",
            "locomotion",
            "skinned visual",
            "idle clip",
            "walk clip",
            "jump clip",
            "fall clip",
            "foot placement",
            "pelvis joint",
            "left ankle",
            "right ankle",
        ]) {
            return;
        }
        let mut config = current.clone();
        let editable = !self.play.active()
            && self.inspector_mode() == crate::editor::entities::InspectorMode::Idle;
        let searching = self.entities.searching_properties();
        let mut fit_visual = None;
        let mut turn_model = None;
        ui.push_id((&self.selected, &current.actor), |ui| {
            property_section(ui, "Character Controller", true, searching, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.push_id(self.session.revision(), |ui| {
                        actor_root_picker(ui, scene, &mut config);
                        movement_basis(ui, &mut config);
                        facing(ui, &mut config);
                        property_row(ui, "Actor forward", |ui, label| {
                            ui.label("Local -Z").labelled_by(label).on_hover_text(
                                "The actor's authored rotation aims its forward axis. Adjust Visual Yaw on the model to align imported artwork.",
                            );
                        });
                        turn_model = model_facing::show(ui, &self.selected, scene, &config.actor);
                        motor_fields(ui, &mut config);
                    });
                    if config.motor.shape == MotorShape3d::Capsule {
                        fit_visual = capsule_fit::choose_visual(ui, scene, &config.actor);
                    }
                    Self::input_map_link(ui);
                    property_section(ui, "Gameplay Camera", false, searching, |ui| {
                        rig::camera_fields(ui, scene, self.session.project(), &mut config);
                    });
                    property_section(ui, "Terrain Movement", false, searching, |ui| {
                        ui.push_id(self.session.revision(), |ui| {
                            terrain_fields(ui, &mut config)
                        });
                    });
                    if config.locomotion.is_some()
                        || scene
                            .locomotion_visual_candidates(&config.actor)
                            .next()
                            .is_some()
                    {
                        property_section(
                            ui,
                            "Locomotion",
                            config.locomotion.is_none(),
                            searching,
                            |ui| {
                                ui.push_id(
                                    self.document.as_ref().map(|document| document.path()),
                                    |ui| {
                                        locomotion::show(
                                            ui,
                                            scene,
                                            self.session.project(),
                                            self.locomotion_draft_id(&config.actor),
                                            self.session.revision(),
                                            &mut config,
                                        );
                                    },
                                );
                            },
                        );
                    }
                    ui.push_id(
                        self.document.as_ref().map(|document| document.path()),
                        |ui| {
                            foot_placement::show(
                                ui,
                                scene,
                                self.session.project(),
                                self.session.revision(),
                                &mut config,
                                searching,
                            );
                        },
                    );
                });
            });
        });
        if let Some(visual) = fit_visual {
            match self.capsule_fit_dimensions(
                &config.actor,
                visual,
                config.motor.radius,
                config.motor.skin,
            ) {
                Ok(fit) => {
                    config.feet_offset = fit.feet;
                    config.motor.height = fit.height;
                    config.motor.radius = fit.radius;
                }
                Err(error) => {
                    self.error = Some(format!("Fit Capsule to Visual: {error:#}"));
                    return;
                }
            }
        }
        if editable && &config != current {
            let next_actor = (config.actor != current.actor).then(|| config.actor.clone());
            let revision = self.session.revision();
            self.apply_character_settings(ui.ctx(), config);
            if let Some(actor) = next_actor
                && self.session.revision() != revision
            {
                let _ = super::super::control::select_authored_entity(self, Some(&actor), false);
            }
        }
        if editable
            && let Some(commands) = turn_model
            && let Err(error) = self.apply_entity_edit_batch(commands, None)
        {
            self.error = Some(format!("Turn Model: {error:#}"));
        }
    }
}

pub(super) fn movement_basis(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    let selected = match config.movement_basis {
        Some(basis) => egui::WidgetText::from(movement_basis_name(basis)),
        None => egui::WidgetText::from(format!(
            "Scene default ({})",
            movement_basis_name(config.resolved_movement_basis())
        )),
    };
    property_row(ui, "Movement basis", |ui, label| {
        egui::ComboBox::from_id_salt("character-movement-basis")
            .selected_text(selected)
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut config.movement_basis, None, "Scene default");
                for basis in [
                    MovementBasis::World,
                    MovementBasis::ActorHeading,
                    MovementBasis::CameraYaw,
                ] {
                    ui.selectable_value(
                        &mut config.movement_basis,
                        Some(basis),
                        movement_basis_name(basis),
                    );
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Choose world axes, the actor's heading, or the Play camera's heading.");
    });
}

pub(super) fn facing(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    let label_for = |policy| match policy {
        CharacterFacing::Fixed => "Keep rotation",
        CharacterFacing::Movement => "Face movement",
        CharacterFacing::SmoothMovement => "Turn smoothly",
        CharacterFacing::CameraYaw => "Strafe",
    };
    let selected = match config.facing {
        Some(policy) => egui::WidgetText::from(label_for(policy)),
        None => egui::WidgetText::from(format!(
            "Scene default ({})",
            label_for(config.resolved_facing())
        )),
    };
    property_row(ui, "Facing", |ui, label| {
        egui::ComboBox::from_id_salt("character-facing")
            .selected_text(selected)
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut config.facing, None, "Scene default");
                for (policy, hint) in [
                    (CharacterFacing::Fixed, "Keep the actor's original rotation."),
                    (CharacterFacing::Movement, "Turn immediately toward movement."),
                    (CharacterFacing::SmoothMovement, "Turn toward movement at the selected speed."),
                    (CharacterFacing::CameraYaw, "Face the Play camera's heading even while standing still. Use Camera yaw as the movement basis for camera-relative strafing."),
                ] {
                    ui.selectable_value(&mut config.facing, Some(policy), label_for(policy)).on_hover_text(hint);
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Choose how the actor turns during movement.");
    });
    if config.resolved_facing() == CharacterFacing::SmoothMovement {
        number_property(
            ui,
            "Turn speed (°/s)",
            &mut config.turn_speed_degrees_per_second,
            CharacterSettings::TURN_SPEED_RANGE,
            1.0,
            "Maximum turn in degrees per second. Movement responds immediately.",
        );
    }
}

pub(in crate::editor) fn motor_shape_picker(
    ui: &mut egui::Ui,
    current: Option<bool>,
) -> (Option<bool>, egui::Response) {
    let response = egui::ComboBox::from_id_salt("motor-shape")
        .selected_text(match current {
            Some(false) => "Capsule",
            Some(true) => "Box",
            None => "Mixed values",
        })
        .show_ui(ui, |ui| {
            let mut choice = None;
            for (label, value) in [("Capsule", false), ("Box", true)] {
                let selected = current == Some(value);
                if ui.selectable_label(selected, label).clicked() && !selected {
                    choice = Some(value);
                }
            }
            choice
        });
    (response.inner.flatten(), response.response)
}

pub(super) fn motor_shape(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    let motor = &mut config.motor;
    property_row(ui, "Shape", |ui, label| {
        let (choice, response) = motor_shape_picker(ui, Some(motor.shape != MotorShape3d::Capsule));
        response.labelled_by(label).on_hover_text(
            "A box stays upright and aligned to the world axes as the visual turns.",
        );
        if let Some(box_shape) = choice {
            motor.shape = if box_shape {
                let diameter = 2.0 * motor.radius;
                MotorShape3d::Box {
                    width: diameter,
                    depth: diameter,
                }
            } else {
                motor.radius = motor
                    .radius
                    .max(motor.skin.next_up())
                    .min(motor.height * 0.5);
                MotorShape3d::Capsule
            };
        }
    });
}

fn motor_fields(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    motor_shape(ui, config);
    let motor = &mut config.motor;
    number_property(
        ui,
        "Move speed",
        &mut motor.speed,
        0.0..=f32::MAX,
        0.05,
        "Ground speed in units per second. A root motion clip can drive movement instead.",
    );
    jump_fields(
        ui,
        &mut motor.jump_enabled,
        &mut config.jump_source,
        &mut motor.jump_speed,
    );
    match &mut motor.shape {
        MotorShape3d::Capsule => {
            number_property(
                ui,
                "Capsule height",
                &mut motor.height,
                2.0 * motor.radius..=f32::MAX,
                0.01,
                "Full capsule height, including its rounded ends.",
            );
            number_property(
                ui,
                "Capsule radius",
                &mut motor.radius,
                motor.skin.next_up()..=(motor.height * 0.5),
                0.01,
                "The radius must exceed the collision skin and fit within half the height.",
            );
        }
        MotorShape3d::Box { width, depth } => {
            let range = (2.0 * motor.skin).next_up()..=f32::MAX;
            for (label, field, hint) in [
                ("Width", width, "Full box width along world X."),
                (
                    "Height",
                    &mut motor.height,
                    "Full box height along world Y.",
                ),
                ("Depth", depth, "Full box depth along world Z."),
            ] {
                number_property(ui, label, field, range.clone(), 0.01, hint);
            }
        }
    }
    number_property(
        ui,
        "Feet offset",
        &mut config.feet_offset,
        -f32::MAX..=f32::MAX,
        0.01,
        "World Y offset from the entity origin to the bottom of the collision shape.",
    );
}

pub(super) fn jump_fields(
    ui: &mut egui::Ui,
    enabled: &mut bool,
    source: &mut CharacterJumpSource,
    speed: &mut f32,
) {
    property_row(ui, "Jump", |ui, label| {
        ui.checkbox(enabled, "Enabled")
            .labelled_by(label)
            .on_hover_text("Allow the selected jump source to request a grounded jump.");
    });
    if *enabled {
        property_row(ui, "Jump source", |ui, label| {
            egui::ComboBox::from_id_salt("jump-source")
                .selected_text(match source {
                    CharacterJumpSource::Input => "Input",
                    CharacterJumpSource::StateMachine => "State Machine",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(source, CharacterJumpSource::Input, "Input")
                        .on_hover_text("Use the project's Jump action.");
                    ui.selectable_value(source, CharacterJumpSource::StateMachine, "State Machine")
                        .on_hover_text(
                            "Use a Jump on entry from this actor's Gameplay State Machine.",
                        );
                })
                .response
                .labelled_by(label);
        });
        if *source == CharacterJumpSource::StateMachine {
            ui.weak("Set Motor action on entry to Jump in this actor's Gameplay State Machine.");
        }
        number_property(
            ui,
            "Jump speed",
            speed,
            0.0..=f32::MAX,
            0.05,
            "Upward speed in units per second at the start of a jump.",
        );
    }
}

fn terrain_fields(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    let motor = &mut config.motor;
    let slope = motor.max_slope_angle.to_degrees();
    let mut degrees = slope;
    number_property(
        ui,
        "Max slope (°)",
        &mut degrees,
        0.0..=90.0_f32.next_down(),
        0.5,
        "Largest incline that supports the character.",
    );
    if degrees != slope {
        motor.max_slope_angle = degrees
            .to_radians()
            .min(std::f32::consts::FRAC_PI_2.next_down());
    }
    for (title, value, hint) in [
        (
            "Step height",
            &mut motor.step_height,
            "Maximum automatic rise. Set to zero to disable stepping.",
        ),
        (
            "Ground snap",
            &mut motor.ground_snap,
            "Maximum distance the collision shape follows the ground when descending.",
        ),
    ] {
        number_property(ui, title, value, 0.0..=f32::MAX, 0.01, hint);
    }
}

fn number_property(
    ui: &mut egui::Ui,
    title: &str,
    field: &mut f32,
    range: RangeInclusive<f32>,
    speed: f64,
    hint: &str,
) {
    property_row(ui, title, |ui, label| {
        if let Some(value) = number_edit(ui, label, *field, range, speed, hint).1 {
            *field = value;
        }
    });
}

#[derive(Clone, Copy, Default)]
struct NumberDraft {
    frame: u64,
    value: f32,
}

pub(super) fn number_edit(
    ui: &mut egui::Ui,
    label: egui::Id,
    original: f32,
    range: RangeInclusive<f32>,
    speed: f64,
    hint: &str,
) -> (egui::Response, Option<f32>) {
    let id = label.with("character-number");
    let frame = ui.ctx().cumulative_frame_nr();
    let draft = ui
        .data_mut(|data| data.remove_temp::<NumberDraft>(id))
        .filter(|draft| frame.saturating_sub(draft.frame) <= 1 && ui.is_enabled());
    let mut value = draft.map_or(original, |draft| draft.value);
    let formatter = ui.style().number_formatter.clone();
    let response = ui
        .add(
            egui::DragValue::new(&mut value)
                .speed(speed)
                .range(range)
                .clamp_existing_to_range(false)
                .update_while_editing(false)
                .custom_formatter(|value, precision| {
                    property_number_text(&formatter, value, precision, None)
                })
                .custom_parser(|text| text.trim().parse::<f64>().ok().filter(|v| v.is_finite())),
        )
        .labelled_by(label)
        .on_hover_text(hint);
    let (cancelled, submitted) = ui.input(|input| {
        (
            !input.focused || input.key_pressed(egui::Key::Escape),
            input.key_pressed(egui::Key::Enter)
                || input.key_pressed(egui::Key::Tab)
                || input.pointer.primary_clicked()
                || input.pointer.primary_pressed(),
        )
    });
    let edit = if cancelled || !ui.is_enabled() {
        // DragValue reparses its buffered text on the frame after focus leaves.
        ui.data_mut(|data| data.remove::<String>(response.id));
        response.surrender_focus();
        if response.dragged() || response.is_pointer_button_down_on() {
            ui.ctx().stop_dragging();
        }
        None
    } else if response.is_pointer_button_down_on() || response.dragged() {
        ui.data_mut(|data| data.insert_temp(id, NumberDraft { frame, value }));
        None
    } else {
        let committed = (response.drag_stopped() && draft.is_some())
            || (response.changed() && (!response.lost_focus() || submitted));
        (committed && value != original).then_some(value)
    };
    (response, edit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_source_is_editable_only_while_jump_is_enabled() {
        let context = egui::Context::default();
        context.all_styles_mut(|style| style.animation_time = 0.0);
        let mut enabled = false;
        let mut source = CharacterJumpSource::Input;
        let mut speed = 5.0;
        let mut draw = |events| {
            context.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| jump_fields(ui, &mut enabled, &mut source, &mut speed),
            )
        };
        fn text_position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
            fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                    _ => None,
                }
            }
            output
                .shapes
                .iter()
                .find_map(|shape| find(&shape.shape, label))
        }
        let click = |pos| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        };
        let output = draw(vec![]);
        assert!(text_position(&output, "Jump source").is_none());
        assert!(text_position(&output, "Jump speed").is_none());
        draw(click(text_position(&output, "Enabled").unwrap()));
        let output = draw(vec![]);
        assert!(text_position(&output, "Jump source").is_some());
        assert!(text_position(&output, "Jump speed").is_some());
        draw(click(text_position(&output, "Input").unwrap()));
        let output = draw(vec![]);
        draw(click(text_position(&output, "State Machine").unwrap()));
        let output = draw(vec![]);
        assert!(text_position(&output, "State Machine").is_some());
        draw(click(text_position(&output, "Enabled").unwrap()));
        assert!(text_position(&draw(vec![]), "Jump source").is_none());
        assert!(!enabled);
        assert_eq!(source, CharacterJumpSource::StateMachine);
    }

    #[test]
    fn character_number_discards_unfinished_text_on_escape_or_window_focus_loss() {
        for escape in [true, false] {
            let ctx = egui::Context::default();
            let draw = |focused, events| {
                let mut position = egui::Pos2::ZERO;
                let _ = ctx.run_ui(
                    egui::RawInput {
                        focused,
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let label = ui.label("Pivot right offset");
                        let (response, edit) =
                            number_edit(ui, label.id, 1.25, f32::MIN..=f32::MAX, 0.01, "");
                        position = response.rect.center();
                        assert_eq!(edit, None, "escape={escape}, focused={focused}");
                    },
                );
                position
            };
            let pos = draw(true, Vec::new());
            let click = |pos| {
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                vec![egui::Event::PointerMoved(pos), button(true), button(false)]
            };
            draw(true, click(pos));
            draw(true, Vec::new());
            assert!(ctx.memory(|m| m.focused().is_some()));
            draw(true, vec![egui::Event::Text("-4.5".into())]);
            if escape {
                draw(
                    true,
                    vec![egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            } else {
                draw(false, vec![egui::Event::WindowFocused(false)]);
            }
            assert!(ctx.memory(|m| m.focused().is_none()));
            draw(true, click(pos + egui::vec2(200.0, 0.0)));
            draw(true, Vec::new());
        }
    }

    #[test]
    fn character_number_commits_one_edit_on_release_and_cancels_on_escape() {
        let ctx = egui::Context::default();
        let draw = |events| {
            let mut position = egui::Pos2::ZERO;
            let mut edit = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let label = ui.label("Move speed");
                        let (response, proposed) =
                            number_edit(ui, label.id, 5.0, 0.0..=50.0, 0.05, "Speed");
                        position = response.rect.center();
                        edit = proposed.or(edit);
                    });
                },
            );
            (position, edit)
        };
        let (start, _) = draw(Vec::new());
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let start_drag = || {
            assert!(draw(vec![egui::Event::PointerMoved(start)]).1.is_none());
            assert!(draw(vec![button(start, true)]).1.is_none());
            for offset in [16.0, 32.0] {
                assert!(
                    draw(vec![egui::Event::PointerMoved(
                        start + egui::vec2(offset, 0.0)
                    )])
                    .1
                    .is_none()
                );
            }
        };
        let end = start + egui::vec2(32.0, 0.0);
        start_drag();
        assert!(
            draw(vec![button(end, false)])
                .1
                .is_some_and(|value| value > 5.0)
        );
        assert!(draw(Vec::new()).1.is_none());

        start_drag();
        assert!(
            draw(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }])
            .1
            .is_none()
        );
        let after_escape = end + egui::vec2(12.0, 0.0);
        assert!(
            draw(vec![egui::Event::PointerMoved(after_escape)])
                .1
                .is_none()
        );
        assert!(draw(vec![button(after_escape, false)]).1.is_none());
    }
}
