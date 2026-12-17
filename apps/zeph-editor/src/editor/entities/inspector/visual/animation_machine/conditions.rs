use std::collections::BTreeMap;

use eframe::egui;
use zeph_input::{Action, ActionMap, Context};
use zeph_render::{
    AnimationCondition, AnimationControllerSpeed, AnimationDirection, AnimationInputValue,
    AnimationSpeedComparison, AnimationTransition, GameplayValue,
};

use super::{inputs, property_row};
use crate::editor::gameplay_fields::value_field;

pub(super) struct ConditionOptions<'a> {
    pub(super) values: &'a BTreeMap<String, GameplayValue>,
    pub(super) input: &'a ActionMap,
    pub(super) controller: Controller,
}

#[derive(Clone, Copy)]
pub(super) enum Controller {
    Character(bool),
    TopDown2d(bool),
}

impl Controller {
    pub(super) fn is_sprite(self) -> bool {
        matches!(self, Self::TopDown2d(_))
    }

    fn applies(self) -> bool {
        match self {
            Self::Character(applies) | Self::TopDown2d(applies) => applies,
        }
    }

    fn supports(self, kind: Kind) -> bool {
        !self.is_sprite()
            || !matches!(
                kind,
                Kind::Grounded
                    | Kind::Airborne
                    | Kind::AirborneOutsideStep
                    | Kind::VerticalSpeed
                    | Kind::Direction
            )
    }

    pub(super) fn binding_warning(
        self,
        transitions: &[AnimationTransition],
    ) -> Option<&'static str> {
        let kinds = || {
            transitions
                .iter()
                .flat_map(|transition| std::iter::once(&transition.when).chain(&transition.also))
                .map(Kind::from_condition)
        };
        if kinds().any(|kind| !self.supports(kind)) {
            Some(
                "Grounded, airborne, direction, and vertical speed conditions need a 3D Character Controller.",
            )
        } else if !self.applies() && kinds().any(Kind::uses_controller) {
            Some(match self {
                Self::Character(_) => {
                    "Controller conditions need a Character Controller for this visual."
                }
                Self::TopDown2d(_) => {
                    "Movement speed needs Top-Down Movement on this sprite or a parent."
                }
            })
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pressed,
    Equals,
    InputEquals,
    Finished,
    Grounded,
    Airborne,
    AirborneOutsideStep,
    HorizontalSpeed,
    VerticalSpeed,
    Direction,
}

impl Kind {
    const ALL: [Self; 10] = [
        Self::Pressed,
        Self::Equals,
        Self::InputEquals,
        Self::Finished,
        Self::Grounded,
        Self::Airborne,
        Self::AirborneOutsideStep,
        Self::HorizontalSpeed,
        Self::VerticalSpeed,
        Self::Direction,
    ];

    fn from_condition(condition: &AnimationCondition) -> Self {
        match condition {
            AnimationCondition::Pressed { .. } => Self::Pressed,
            AnimationCondition::Equals { .. } => Self::Equals,
            AnimationCondition::InputEquals { .. } => Self::InputEquals,
            AnimationCondition::Finished => Self::Finished,
            AnimationCondition::ControllerGrounded { grounded: true } => Self::Grounded,
            AnimationCondition::ControllerGrounded { grounded: false } => Self::Airborne,
            AnimationCondition::ControllerAirborneOutsideStep => Self::AirborneOutsideStep,
            AnimationCondition::ControllerDirection { .. } => Self::Direction,
            AnimationCondition::ControllerSpeed { speed, .. } => match speed {
                AnimationControllerSpeed::Horizontal => Self::HorizontalSpeed,
                AnimationControllerSpeed::Vertical => Self::VerticalSpeed,
            },
        }
    }

    fn label(self, controller: Controller) -> &'static str {
        match self {
            Self::Pressed => "Action pressed",
            Self::Equals => "Variable equals",
            Self::InputEquals => "Transition input equals",
            Self::Finished => "Clip finished",
            Self::Grounded => "Controller grounded",
            Self::Airborne => "Controller airborne",
            Self::AirborneOutsideStep => "Airborne outside autostep",
            Self::HorizontalSpeed if controller.is_sprite() => "Movement speed",
            Self::HorizontalSpeed => "Horizontal speed",
            Self::VerticalSpeed => "Vertical speed",
            Self::Direction => "Movement direction",
        }
    }

    fn uses_controller(self) -> bool {
        matches!(
            self,
            Self::Grounded
                | Self::Airborne
                | Self::AirborneOutsideStep
                | Self::HorizontalSpeed
                | Self::VerticalSpeed
                | Self::Direction
        )
    }
}

impl ConditionOptions<'_> {
    pub(super) fn pressed(&self) -> AnimationCondition {
        let action = self
            .input
            .named_actions
            .first()
            .map_or(Action::Interact, |name| Action::Named(*name));
        AnimationCondition::Pressed { action }
    }

    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        transition: &mut AnimationTransition,
        shared: bool,
        inputs: &BTreeMap<String, AnimationInputValue>,
    ) {
        ui.push_id("when", |ui| {
            self.fields(ui, "Condition", &mut transition.when, shared, inputs)
        });
        let also = &mut transition.also;
        let count = also.len();
        let mut edit = None;
        for (index, condition) in also.iter_mut().enumerate() {
            ui.push_id(("also", index), |ui| {
                self.fields(ui, "And", condition, shared, inputs);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(index > 0, egui::Button::new("Earlier condition"))
                        .clicked()
                    {
                        edit = Some((index, Some(index - 1)));
                    }
                    if ui
                        .add_enabled(index + 1 < count, egui::Button::new("Later condition"))
                        .clicked()
                    {
                        edit = Some((index, Some(index + 1)));
                    }
                    if ui.small_button("Remove condition").clicked() {
                        edit = Some((index, None));
                    }
                });
            });
        }
        match edit {
            Some((from, Some(to))) => also.swap(from, to),
            Some((index, None)) => {
                also.remove(index);
            }
            None => {}
        }
        if ui.small_button("Add AND condition").clicked() {
            let kind = match self.controller {
                Controller::Character(true) => Kind::Grounded,
                Controller::TopDown2d(true) => Kind::HorizontalSpeed,
                _ => Kind::Pressed,
            };
            if let Some(condition) = self.initial_condition(kind, shared, inputs) {
                also.push(condition);
            }
        }
        if !self.controller.applies()
            && std::iter::once(&transition.when)
                .chain(also.iter())
                .any(|condition| Kind::from_condition(condition).uses_controller())
        {
            ui.weak(match self.controller {
                Controller::Character(_) => {
                    "Controller conditions need a Character Controller for this visual."
                }
                Controller::TopDown2d(_) => {
                    "Movement speed needs Top-Down Movement on this sprite or a parent."
                }
            });
        }
    }

    fn disabled_reason(
        &self,
        kind: Kind,
        shared: bool,
        inputs: &BTreeMap<String, AnimationInputValue>,
    ) -> Option<&'static str> {
        if kind.uses_controller() && !self.controller.applies() {
            Some(match self.controller {
                Controller::Character(_) => {
                    "Available on the Character Controller actor and its children."
                }
                Controller::TopDown2d(_) => "Add Top-Down Movement to this sprite or a parent.",
            })
        } else if kind == Kind::Equals && !shared && self.values.is_empty() {
            Some("Add a gameplay variable in Scene Settings or Project Settings.")
        } else if kind == Kind::InputEquals && inputs.is_empty() {
            Some("Add a declaration under Transition inputs.")
        } else {
            None
        }
    }

    fn initial_condition(
        &self,
        kind: Kind,
        shared: bool,
        inputs: &BTreeMap<String, AnimationInputValue>,
    ) -> Option<AnimationCondition> {
        Some(match kind {
            Kind::Pressed => self.pressed(),
            Kind::Equals if shared => AnimationCondition::Equals {
                variable: "signal".into(),
                value: GameplayValue::Toggle(true),
            },
            Kind::Equals => {
                let (variable, value) = self.values.first_key_value()?;
                AnimationCondition::Equals {
                    variable: variable.clone(),
                    value: value.clone(),
                }
            }
            Kind::InputEquals => {
                let (input, &default) = inputs.first_key_value()?;
                AnimationCondition::InputEquals {
                    input: input.clone(),
                    value: input_operand(default),
                }
            }
            Kind::Finished => AnimationCondition::Finished,
            Kind::Grounded | Kind::Airborne => AnimationCondition::ControllerGrounded {
                grounded: kind == Kind::Grounded,
            },
            Kind::AirborneOutsideStep => AnimationCondition::ControllerAirborneOutsideStep,
            Kind::Direction => AnimationCondition::ControllerDirection {
                direction: AnimationDirection::Forward,
            },
            Kind::HorizontalSpeed | Kind::VerticalSpeed => AnimationCondition::ControllerSpeed {
                speed: if kind == Kind::HorizontalSpeed {
                    AnimationControllerSpeed::Horizontal
                } else {
                    AnimationControllerSpeed::Vertical
                },
                comparison: AnimationSpeedComparison::Above,
                meters_per_second: 0.0,
            },
        })
    }

    fn fields(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        condition: &mut AnimationCondition,
        shared: bool,
        inputs: &BTreeMap<String, AnimationInputValue>,
    ) {
        let current = Kind::from_condition(condition);
        property_row(ui, label, |ui, label| {
            egui::ComboBox::from_id_salt("condition")
                .truncate()
                .selected_text(current.label(self.controller))
                .show_ui(ui, |ui| {
                    for choice in Kind::ALL
                        .into_iter()
                        .filter(|&kind| self.controller.supports(kind))
                    {
                        let disabled = self.disabled_reason(choice, shared, inputs);
                        let response = ui
                            .add_enabled_ui(disabled.is_none(), |ui| {
                                ui.selectable_label(
                                    current == choice,
                                    choice.label(self.controller),
                                )
                            })
                            .inner;
                        if let Some(reason) = disabled {
                            response.on_disabled_hover_text(reason);
                        } else if response.clicked()
                            && current != choice
                            && let Some(initial) = self.initial_condition(choice, shared, inputs)
                        {
                            *condition = initial;
                        }
                    }
                })
                .response
                .labelled_by(label);
        });
        match condition {
            AnimationCondition::Pressed { action } => action_field(ui, action, self.input),
            AnimationCondition::Equals { variable, value } if shared => {
                slot_fields(ui, variable, value);
            }
            AnimationCondition::Equals { variable, value } => {
                variable_fields(ui, variable, value, self.values);
            }
            AnimationCondition::InputEquals { input, value } => {
                input_fields(ui, input, value, inputs);
            }
            AnimationCondition::ControllerSpeed {
                speed,
                comparison,
                meters_per_second,
            } => speed_fields(ui, *speed, comparison, meters_per_second, self.controller),
            AnimationCondition::ControllerAirborneOutsideStep => {
                ui.weak(
                    "Matches jumps and falls while ignoring brief contact loss during autostep.",
                );
            }
            AnimationCondition::ControllerDirection { direction } => {
                property_row(ui, "Direction", |ui, label| {
                    egui::ComboBox::from_id_salt("direction")
                        .truncate()
                        .selected_text(direction.label())
                        .show_ui(ui, |ui| {
                            for choice in AnimationDirection::ALL {
                                ui.selectable_value(direction, choice, choice.label());
                            }
                        })
                        .response
                        .labelled_by(label)
                        .on_hover_text(
                            "Actual travel relative to the actor's facing. Direction changes between loops keep the stride phase.",
                        );
                });
            }
            AnimationCondition::ControllerGrounded { .. } | AnimationCondition::Finished => {}
        }
    }
}

fn input_fields(
    ui: &mut egui::Ui,
    input: &mut String,
    value: &mut AnimationInputValue,
    inputs: &BTreeMap<String, AnimationInputValue>,
) {
    property_row(ui, "Input", |ui, label| {
        egui::ComboBox::from_id_salt("transition-input")
            .truncate()
            .selected_text(input.as_str())
            .show_ui(ui, |ui| {
                for (choice, default) in inputs {
                    if ui
                        .selectable_label(
                            input == choice,
                            format!("{choice} ({})", default.type_label()),
                        )
                        .clicked()
                        && input != choice
                    {
                        input.clone_from(choice);
                        *value = input_operand(*default);
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    property_row(ui, "Value", |ui, label| {
        inputs::value_field(ui, label, value, "On");
    });
}

fn input_operand(default: AnimationInputValue) -> AnimationInputValue {
    match default {
        AnimationInputValue::Toggle(value) => AnimationInputValue::Toggle(!value),
        AnimationInputValue::Number(_) => default,
    }
}

fn slot_fields(ui: &mut egui::Ui, variable: &mut String, value: &mut GameplayValue) {
    property_row(ui, "Variable slot", |ui, label| {
        ui.text_edit_singleline(variable).labelled_by(label);
    });
    property_row(ui, "Type", |ui, label| {
        egui::ComboBox::from_id_salt("slot-type")
            .selected_text(value.type_label())
            .show_ui(ui, |ui| {
                for choice in [
                    GameplayValue::Toggle(false),
                    GameplayValue::Integer(0),
                    GameplayValue::Number(Default::default()),
                    GameplayValue::Text(String::new()),
                    GameplayValue::Items(Default::default()),
                ] {
                    if ui
                        .selectable_label(
                            value.type_label() == choice.type_label(),
                            choice.type_label(),
                        )
                        .clicked()
                        && value.type_label() != choice.type_label()
                    {
                        *value = choice;
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    property_row(ui, "Value", |ui, label| {
        value_field(ui, value).labelled_by(label);
    });
}

fn action_field(ui: &mut egui::Ui, action: &mut Action, input: &ActionMap) {
    property_row(ui, "Action", |ui, label| {
        egui::ComboBox::from_id_salt("action")
            .truncate()
            .selected_text(action.name())
            .show_ui(ui, |ui| {
                for choice in input
                    .named_actions
                    .iter()
                    .copied()
                    .map(Action::Named)
                    .chain(Action::ALL)
                {
                    ui.selectable_value(action, choice, choice.name());
                }
            })
            .response
            .labelled_by(label);
    });
    if !input
        .bindings
        .iter()
        .any(|binding| binding.context == Context::Gameplay && binding.action == *action)
    {
        ui.weak("Bind this action in the Gameplay context of the Input Map.");
    }
}

fn variable_fields(
    ui: &mut egui::Ui,
    variable: &mut String,
    value: &mut GameplayValue,
    values: &BTreeMap<String, GameplayValue>,
) {
    property_row(ui, "Variable", |ui, label| {
        egui::ComboBox::from_id_salt("variable")
            .truncate()
            .selected_text(variable.as_str())
            .show_ui(ui, |ui| {
                for (choice, initial) in values {
                    if ui
                        .selectable_label(
                            variable.as_str() == choice,
                            format!("{choice} ({})", initial.type_label()),
                        )
                        .clicked()
                        && variable.as_str() != choice
                    {
                        variable.clone_from(choice);
                        *value = initial.clone();
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    property_row(ui, "Value", |ui, label| {
        value_field(ui, value).labelled_by(label)
    });
}

fn speed_fields(
    ui: &mut egui::Ui,
    speed: AnimationControllerSpeed,
    comparison: &mut AnimationSpeedComparison,
    meters_per_second: &mut f32,
    controller: Controller,
) {
    use AnimationSpeedComparison::{Above, AtOrBelow};
    property_row(ui, "Comparison", |ui, label| {
        egui::ComboBox::from_id_salt("comparison")
            .truncate()
            .selected_text(match comparison {
                Above => "Above",
                AtOrBelow => "At or below",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(comparison, Above, "Above");
                ui.selectable_value(comparison, AtOrBelow, "At or below");
            })
            .response
            .labelled_by(label);
    });
    let (min, description) = match speed {
        AnimationControllerSpeed::Horizontal if controller.is_sprite() => {
            (0.0, "Speed along the scene's 2D plane.")
        }
        AnimationControllerSpeed::Horizontal => (0.0, "Speed along the ground."),
        AnimationControllerSpeed::Vertical => (-f32::MAX, "Positive upward, negative downward."),
    };
    property_row(ui, "Threshold", |ui, label| {
        ui.add(
            egui::DragValue::new(meters_per_second)
                .range(min..=f32::MAX)
                .speed(0.05)
                .suffix(" m/s"),
        )
        .labelled_by(label)
        .on_hover_text(description);
    });
}
