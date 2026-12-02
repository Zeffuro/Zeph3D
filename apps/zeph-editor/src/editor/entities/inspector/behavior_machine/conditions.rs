use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use eframe::egui;
use zeph_input::{Action, ActionMap, Context};
use zeph_render::{
    BehaviorCondition as Condition, BehaviorGraphSlots, BehaviorStateMachine, BehaviorTransition,
    CharacterTriggerPhase as Phase, EntityScene, GameplayValue, MAX_BEHAVIOR_CONDITIONS,
};

use super::property_row;
use crate::editor::gameplay_fields::value_field;

pub(super) struct Options<'a> {
    scene: Option<&'a EntityScene>,
    sensors: Vec<Sensor<'a>>,
    pub(super) values: &'a BTreeMap<String, GameplayValue>,
    pub(super) input: &'a ActionMap,
    pointer_available: bool,
}

struct Sensor<'a> {
    id: &'a str,
    name: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sensor,
    Timer,
    Variable,
    Action,
    PointerOver,
    PointerOutside,
}

impl Kind {
    const ALL: [Self; 6] = [
        Self::Sensor,
        Self::Timer,
        Self::Variable,
        Self::Action,
        Self::PointerOver,
        Self::PointerOutside,
    ];

    fn of(condition: &Condition) -> Self {
        match condition {
            Condition::Trigger { .. } => Self::Sensor,
            Condition::AfterTicks { .. } => Self::Timer,
            Condition::Equals { .. } => Self::Variable,
            Condition::Pressed { .. } => Self::Action,
            Condition::PointerOverVisual => Self::PointerOver,
            Condition::PointerOutsideVisual => Self::PointerOutside,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sensor => "Sensor event",
            Self::Timer => "Elapsed ticks",
            Self::Variable => "Variable equals",
            Self::Action => "Action pressed",
            Self::PointerOver => "Pointer over this visual",
            Self::PointerOutside => "Pointer outside this visual",
        }
    }
}

impl<'a> Options<'a> {
    pub(super) fn is_shared(&self) -> bool {
        self.scene.is_none()
    }

    pub(super) fn new(
        scene: &'a EntityScene,
        values: &'a BTreeMap<String, GameplayValue>,
        input: &'a ActionMap,
        pointer_available: bool,
    ) -> Self {
        let character_triggers: BTreeSet<_> = scene
            .character
            .iter()
            .flat_map(|character| &character.colliders)
            .filter(|collider| collider.trigger)
            .map(|collider| collider.entity.as_str())
            .collect();
        let sensors = scene
            .entities
            .iter()
            .filter(|entity| {
                character_triggers.contains(entity.id.as_str())
                    || entity
                        .components
                        .collider_2d()
                        .is_some_and(|collider| collider.sensor)
            })
            .map(|entity| Sensor {
                id: &entity.id,
                name: &entity.name,
            })
            .collect();
        Self {
            scene: Some(scene),
            sensors,
            values,
            input,
            pointer_available,
        }
    }

    pub(super) fn shared(slots: &'a BehaviorGraphSlots, input: &'a ActionMap) -> Self {
        Self {
            scene: None,
            sensors: slots
                .sensors
                .keys()
                .map(|slot| Sensor {
                    id: slot,
                    name: slot,
                })
                .collect(),
            values: &slots.variables,
            input,
            pointer_available: true,
        }
    }

    pub(super) fn compatible_sensors<'b>(
        &'b self,
        phases: &'b [Phase],
    ) -> impl Iterator<Item = (&'a str, &'a str)> + 'b {
        self.sensors
            .iter()
            .filter(move |sensor| {
                phases
                    .iter()
                    .all(|phase| self.sensor_phase_available(sensor.id, *phase))
            })
            .map(|sensor| (sensor.id, sensor.name))
    }

    pub(super) fn validate_sensors(&self, graph: &BehaviorStateMachine) -> Result<()> {
        let scene = self
            .scene
            .context("Choose sensors from the selected scene.")?;
        for condition in graph
            .transitions
            .iter()
            .flat_map(|edge| std::iter::once(&edge.when).chain(&edge.also))
        {
            if let Condition::Trigger { entity, phase } = condition {
                ensure!(
                    scene.behavior_trigger_available(entity, *phase),
                    "Choose a placed sensor that supports {} for {entity:?}.",
                    phase_label(*phase)
                );
            }
        }
        Ok(())
    }

    pub(super) fn fields(&self, ui: &mut egui::Ui, edge: &mut BehaviorTransition) {
        ui.push_id("when", |ui| self.condition(ui, "Condition", &mut edge.when));
        let mut remove = None;
        for (index, condition) in edge.also.iter_mut().enumerate() {
            ui.push_id(("and", index), |ui| {
                self.condition(ui, "And", condition);
                if ui.small_button("Remove condition").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            edge.also.remove(index);
        }
        if ui
            .add_enabled(
                edge.also.len() < MAX_BEHAVIOR_CONDITIONS - 1,
                egui::Button::new("Add AND condition").small(),
            )
            .clicked()
        {
            edge.also.push(Condition::AfterTicks { ticks: 1 });
        }
    }

    fn condition(&self, ui: &mut egui::Ui, title: &str, condition: &mut Condition) {
        let current = Kind::of(condition);
        property_row(ui, title, |ui, label| {
            egui::ComboBox::from_id_salt("kind")
                .truncate()
                .selected_text(current.label())
                .show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        let unavailable = match kind {
                            Kind::Sensor if self.sensors.is_empty() => Some(if self.scene.is_some() {
                                "Place a Character trigger or 2D sensor in this scene."
                            } else {
                                "This graph has no sensor slots."
                            }),
                            Kind::Variable if self.values.is_empty() => Some(if self.scene.is_some() {
                                "Declare a gameplay variable in Scene Settings or Project Settings."
                            } else {
                                "This graph has no variable slots."
                            }),
                            Kind::PointerOver | Kind::PointerOutside if !self.pointer_available => {
                                Some("Give this entity a visual first.")
                            }
                            _ => None,
                        };
                        let response = ui.add_enabled(unavailable.is_none(), egui::Button::selectable(current == kind, kind.label()));
                        if let Some(reason) = unavailable {
                            response.on_disabled_hover_text(reason);
                        } else if response.clicked() && current != kind && let Some(value) = self.default_condition(kind) {
                            *condition = value;
                        }
                    }
                }).response.labelled_by(label);
        });
        match condition {
            Condition::Trigger { entity, phase } => self.sensor_fields(ui, entity, phase),
            Condition::AfterTicks { ticks } => property_row(ui, "Ticks", |ui, label| {
                ui.add(egui::DragValue::new(ticks).range(1..=u32::MAX))
                    .labelled_by(label)
                    .on_hover_text(
                        "Time spent in the current state, measured in fixed gameplay ticks.",
                    );
            }),
            Condition::Equals { variable, value } => {
                typed_value_fields(ui, variable, value, self.values)
            }
            Condition::Pressed { action } => action_field(ui, action, self.input),
            Condition::PointerOverVisual | Condition::PointerOutsideVisual => {}
        }
    }

    fn default_condition(&self, kind: Kind) -> Option<Condition> {
        Some(match kind {
            Kind::Sensor => Condition::Trigger {
                entity: self.sensors.first()?.id.into(),
                phase: Phase::Entered,
            },
            Kind::Timer => Condition::AfterTicks { ticks: 60 },
            Kind::Variable => {
                let (name, value) = self.values.first_key_value()?;
                Condition::Equals {
                    variable: name.clone(),
                    value: value.clone(),
                }
            }
            Kind::Action => Condition::Pressed {
                action: self
                    .input
                    .named_actions
                    .first()
                    .map_or(Action::Interact, |name| Action::Named(*name)),
            },
            Kind::PointerOver => Condition::PointerOverVisual,
            Kind::PointerOutside => Condition::PointerOutsideVisual,
        })
    }

    fn sensor_fields(&self, ui: &mut egui::Ui, entity: &mut String, phase: &mut Phase) {
        let current_name = self
            .sensors
            .iter()
            .find(|sensor| sensor.id == entity.as_str())
            .map_or(entity.as_str(), |sensor| sensor.name);
        let sensor_label = if self.scene.is_some() {
            "Sensor"
        } else {
            "Sensor slot"
        };
        let chosen = property_row(ui, sensor_label, |ui, label| {
            let response = egui::ComboBox::from_id_salt("sensor")
                .truncate()
                .selected_text(current_name)
                .show_ui(ui, |ui| {
                    let mut chosen = None;
                    for sensor in &self.sensors {
                        if ui
                            .selectable_label(entity.as_str() == sensor.id, sensor.name)
                            .on_hover_text(sensor.id)
                            .clicked()
                        {
                            chosen = Some(sensor.id);
                        }
                    }
                    chosen
                });
            response.response.labelled_by(label);
            response.inner.flatten()
        });
        if let Some(chosen) = chosen {
            entity.clear();
            entity.push_str(chosen);
            if !self.sensor_phase_available(chosen, *phase) {
                *phase = Phase::Entered;
            }
        }
        property_row(ui, "Event", |ui, label| {
            egui::ComboBox::from_id_salt("phase")
                .selected_text(phase_label(*phase))
                .show_ui(ui, |ui| {
                    for choice in [Phase::Entered, Phase::Exited, Phase::Interacted] {
                        if self.sensor_phase_available(entity, choice) {
                            ui.selectable_value(phase, choice, phase_label(choice));
                        }
                    }
                })
                .response
                .labelled_by(label);
        });
    }

    fn sensor_phase_available(&self, id: &str, phase: Phase) -> bool {
        self.scene
            .is_none_or(|scene| scene.behavior_trigger_available(id, phase))
    }
}

pub(super) fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Entered => "On enter",
        Phase::Exited => "On exit",
        Phase::Interacted => "On interact",
    }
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

pub(super) fn typed_value_fields(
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
                        value.clone_from(initial);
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
