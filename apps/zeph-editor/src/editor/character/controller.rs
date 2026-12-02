use std::ops::RangeInclusive;

use eframe::egui;
use zeph_render::{
    CharacterFacing, CharacterJumpSource, CharacterSettings, MovementBasis, editing::EditCommand,
};

use super::{Editor, capsule_fit, foot_placement, locomotion, movement_basis_name, scene_entities};
use crate::editor::workbench_inspector::{property_row, property_section};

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
            "movement basis",
            "camera",
            "forward",
            "facing",
            "move speed",
            "jump",
            "jump source",
            "state machine",
            "jump speed",
            "capsule radius",
            "capsule height",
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
        ui.push_id((&self.selected, &current.actor), |ui| {
            property_section(ui, "Character Controller", true, searching, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.push_id(self.session.revision(), |ui| {
                        movement_basis(ui, &mut config);
                        facing(ui, &mut config);
                        motor_fields(ui, &mut config);
                    });
                    fit_visual = capsule_fit::choose_visual(ui, scene, &config.actor);
                    property_section(ui, "Camera and forward", false, searching, |ui| {
                        ui.label("The automatic Play camera orbits this actor. For a fixed or following view, add a Camera from Add root in the Hierarchy and turn on Use for Play in its Inspector.");
                        ui.label("Cameras and characters face local -Z. Rotate an imported visual child to face the root's -Z.");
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
                        property_section(ui, "Locomotion", false, searching, |ui| {
                            ui.push_id(
                                self.document.as_ref().map(|document| document.path()),
                                |ui| {
                                    locomotion::show(
                                        ui,
                                        scene,
                                        self.session.project(),
                                        self.session.revision(),
                                        &mut config,
                                    );
                                },
                            );
                        });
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
            self.execute(EditCommand::SetCharacter {
                scene: self.selected.clone(),
                character: Some(Box::new(config)),
            });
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
            .on_hover_text(
                "World forward points along -Z. Actor heading follows the root's local -Z. Camera yaw follows the Play camera's horizontal direction. Change bindings in the Project Input Map.",
            );
    });
}

pub(super) fn facing(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    let label_for = |policy| match policy {
        CharacterFacing::Fixed => "Keep rotation",
        CharacterFacing::Movement => "Face movement",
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
                for policy in [CharacterFacing::Fixed, CharacterFacing::Movement] {
                    ui.selectable_value(&mut config.facing, Some(policy), label_for(policy));
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text(
                "Face the movement input or keep the actor rotation. For an imported model facing the wrong way, rotate its visual child to face the root's local -Z.",
            );
    });
}

fn motor_fields(ui: &mut egui::Ui, config: &mut CharacterSettings) {
    let motor = &mut config.motor;
    let min_height = 2.0 * motor.radius;
    let radius_range = motor.skin.next_up()..=(motor.height * 0.5);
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
    for (label, field, range, speed, hint) in [
        (
            "Capsule height",
            &mut motor.height,
            min_height..=f32::MAX,
            0.01,
            "Full capsule height, including its rounded ends.",
        ),
        (
            "Capsule radius",
            &mut motor.radius,
            radius_range,
            0.01,
            "The radius must exceed the collision skin and fit within half the height.",
        ),
        (
            "Feet offset",
            &mut config.feet_offset,
            -f32::MAX..=f32::MAX,
            0.01,
            "World Y offset from the entity origin to the bottom of the capsule.",
        ),
    ] {
        number_property(ui, label, field, range, speed, hint);
    }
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
            "Maximum distance the capsule follows the ground when descending.",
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

fn number_edit(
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
    let response = ui
        .add(
            egui::DragValue::new(&mut value)
                .speed(speed)
                .range(range)
                .clamp_existing_to_range(false)
                .update_while_editing(false)
                .custom_parser(|text| text.trim().parse::<f64>().ok().filter(|v| v.is_finite())),
        )
        .labelled_by(label)
        .on_hover_text(hint);
    let (cancelled, submitted) = ui.input(|input| {
        (
            !input.focused || input.key_pressed(egui::Key::Escape),
            input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Tab),
        )
    });
    let edit = if cancelled || !ui.is_enabled() {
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
