use eframe::egui;
use zeph_render::{
    BehaviorCondition, BehaviorGraphSlots, BehaviorStateMachine, GameplayNumber, GameplayValue,
    valid_gameplay_name,
};

use super::property_row;

const STATE_OUTPUT_TYPE: &str = "State output writes the active state name and requires Text.";
const INTEGER_SLOT_TYPE: &str =
    "An integer comparison uses this slot. Change that condition before changing the slot type.";

pub(super) struct SlotDraft {
    staged: BehaviorGraphSlots,
    sensor_name: String,
    variable_name: String,
    new_type: GameplayValue,
}

impl Default for SlotDraft {
    fn default() -> Self {
        Self {
            staged: BehaviorGraphSlots::default(),
            sensor_name: String::new(),
            variable_name: String::new(),
            new_type: GameplayValue::Toggle(false),
        }
    }
}

impl SlotDraft {
    pub(super) fn changed(&self) -> bool {
        self.staged != BehaviorGraphSlots::default()
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        source: &BehaviorGraphSlots,
        graph: &mut BehaviorStateMachine,
    ) -> BehaviorGraphSlots {
        let mut choices = self.choices(source);
        egui::CollapsingHeader::new("Binding slots").show(ui, |ui| {
            ui.weak("Select a slot in the graph to require a binding. Removing its last use removes that requirement.");
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.sensor_name)
                        .hint_text("New sensor slot")
                        .desired_width(125.0),
                );
                let name = self.sensor_name.trim();
                let error = if choices.sensors.contains_key(name) {
                    Some("This sensor slot already exists.")
                } else if !valid_sensor_name(name) {
                    Some("Use 1 to 64 lowercase letters, digits, underscores or hyphens.")
                } else {
                    None
                };
                if add_slot_button(ui, "Add sensor slot", error) {
                    let name = name.to_owned();
                    self.staged.sensors.insert(name.clone(), Vec::new());
                    choices.sensors.insert(name, Vec::new());
                    self.sensor_name.clear();
                }
            });
            if !choices.sensors.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Sensor slots");
                    for name in choices.sensors.keys() {
                        ui.code(name);
                    }
                });
            }

            ui.horizontal_wrapped(|ui| {
                let label = ui.add(
                    egui::TextEdit::singleline(&mut self.variable_name)
                        .hint_text("New variable slot")
                        .desired_width(125.0),
                );
                let (response, chosen) = choose_type(ui, "new-variable-type", &self.new_type, None);
                response.labelled_by(label.id).on_hover_text("New variable slot type");
                if let Some(chosen) = chosen {
                    self.new_type = chosen;
                }
                let name = self.variable_name.trim();
                let error = if choices.variables.contains_key(name) {
                    Some("This variable slot already exists.")
                } else if !valid_variable_name(name) {
                    Some("Start with a lowercase letter. Use lowercase letters, digits, underscores or hyphens.")
                } else {
                    None
                };
                if add_slot_button(ui, "Add variable slot", error) {
                    let name = name.to_owned();
                    self.staged.variables.insert(name.clone(), self.new_type.clone());
                    choices.variables.insert(name, self.new_type.clone());
                    self.variable_name.clear();
                }
            });

            if !choices.variables.is_empty() {
                ui.weak("Changing a type resets its condition and entry-write values.");
            }
            for (name, value) in &mut choices.variables {
                let restriction = required_type(graph, name);
                let selected = property_row(ui, name, |ui, label| {
                    let (response, chosen) = choose_type(ui, "slot-type", value, restriction);
                    let response = response.labelled_by(label);
                    if let Some((_, reason)) = restriction {
                        response.on_hover_text(reason);
                    }
                    chosen
                });
                if let Some(chosen) = selected {
                    retype(graph, name, &chosen);
                    self.staged.variables.insert(name.clone(), chosen.clone());
                    *value = chosen;
                }
            }
        });
        choices
    }

    fn choices(&self, source: &BehaviorGraphSlots) -> BehaviorGraphSlots {
        let mut choices = source.clone();
        choices.sensors.extend(self.staged.sensors.clone());
        choices.variables.extend(self.staged.variables.clone());
        choices
    }
}

fn valid_sensor_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn valid_variable_name(name: &str) -> bool {
    valid_gameplay_name(name.strip_prefix("game/").unwrap_or(name).as_bytes())
}

fn add_slot_button(ui: &mut egui::Ui, label: &str, error: Option<&str>) -> bool {
    let response = ui.add_enabled(error.is_none(), egui::Button::new(label));
    if let Some(error) = error {
        return response.on_disabled_hover_text(error).clicked();
    }
    response.clicked()
}

fn choose_type(
    ui: &mut egui::Ui,
    id: &str,
    current: &GameplayValue,
    restriction: Option<(&str, &str)>,
) -> (egui::Response, Option<GameplayValue>) {
    let response = egui::ComboBox::from_id_salt(id)
        .selected_text(current.type_label())
        .show_ui(ui, |ui| {
            [
                GameplayValue::Toggle(false),
                GameplayValue::Integer(0),
                GameplayValue::Number(GameplayNumber::default()),
                GameplayValue::Text(String::new()),
                GameplayValue::Items(Default::default()),
            ]
            .into_iter()
            .find(|value| {
                let selected = value.type_label() == current.type_label();
                let allowed = restriction.is_none_or(|(kind, _)| kind == value.type_label());
                let mut response = ui.add_enabled(
                    allowed,
                    egui::Button::selectable(selected, value.type_label()),
                );
                if let Some((_, reason)) = restriction {
                    response = response.on_disabled_hover_text(reason);
                }
                response.clicked() && !selected
            })
        });
    (response.response, response.inner.flatten())
}

fn required_type(graph: &BehaviorStateMachine, name: &str) -> Option<(&'static str, &'static str)> {
    if graph.state_variable.as_deref() == Some(name) {
        return Some((
            GameplayValue::Text(String::new()).type_label(),
            STATE_OUTPUT_TYPE,
        ));
    }
    graph
        .transitions
        .iter()
        .flat_map(|edge| std::iter::once(&edge.when).chain(&edge.also))
        .any(|condition| {
            matches!(condition,
            BehaviorCondition::CompareInteger { variable, .. } if variable == name)
        })
        .then(|| (GameplayValue::Integer(0).type_label(), INTEGER_SLOT_TYPE))
}

fn retype(graph: &mut BehaviorStateMachine, name: &str, replacement: &GameplayValue) {
    for edge in &mut graph.transitions {
        for condition in std::iter::once(&mut edge.when).chain(&mut edge.also) {
            if let BehaviorCondition::Equals { variable, value } = condition
                && variable == name
            {
                value.clone_from(replacement);
            }
        }
    }
    for write in graph
        .states
        .iter_mut()
        .flat_map(|state| &mut state.on_enter)
    {
        if write.variable == name {
            write.value.clone_from(replacement);
        }
    }
}

#[cfg(test)]
mod tests {
    use zeph_render::{
        BehaviorState, BehaviorTransition, BehaviorWrite, CharacterTriggerPhase, IntegerComparison,
    };

    use super::*;

    #[test]
    fn staged_choices_require_bindings_only_when_used() -> anyhow::Result<()> {
        let mut graph = BehaviorStateMachine::default();
        let source = BehaviorGraphSlots::of(&graph)?;
        let mut draft = SlotDraft::default();
        draft.staged.sensors.insert("west-pad".into(), Vec::new());
        draft
            .staged
            .variables
            .insert("alert".into(), GameplayValue::Toggle(false));
        let choices = draft.choices(&source);
        assert!(choices.sensors.contains_key("west-pad"));
        assert!(choices.variables.contains_key("alert"));
        assert_eq!(BehaviorGraphSlots::of(&graph)?, source);

        graph.transitions.push(BehaviorTransition {
            from: graph.initial.clone(),
            to: graph.initial.clone(),
            when: BehaviorCondition::Trigger {
                entity: "west-pad".into(),
                phase: CharacterTriggerPhase::Entered,
            },
            also: vec![BehaviorCondition::Equals {
                variable: "alert".into(),
                value: choices.variables["alert"].clone(),
            }],
        });
        let required = BehaviorGraphSlots::of(&graph)?;
        assert_eq!(
            required.sensors["west-pad"],
            [CharacterTriggerPhase::Entered]
        );
        assert_eq!(required.variables["alert"], GameplayValue::Toggle(false));
        graph.transitions.clear();
        assert_eq!(BehaviorGraphSlots::of(&graph)?, source);
        Ok(())
    }

    #[test]
    fn a_staged_integer_slot_requires_an_integer_binding_until_its_last_comparison_is_removed()
    -> anyhow::Result<()> {
        let mut graph = BehaviorStateMachine::default();
        let source = BehaviorGraphSlots::of(&graph)?;
        let mut draft = SlotDraft::default();
        draft
            .staged
            .variables
            .insert("score".into(), GameplayValue::Integer(0));
        let choices = draft.choices(&source);
        assert_eq!(choices.variables["score"], GameplayValue::Integer(0));
        assert_eq!(required_type(&graph, "score"), None);

        let comparison = BehaviorCondition::CompareInteger {
            variable: "score".into(),
            comparison: IntegerComparison::AtLeast,
            value: 2,
        };
        graph.transitions.push(BehaviorTransition {
            from: graph.initial.clone(),
            to: graph.initial.clone(),
            when: comparison.clone(),
            also: vec![comparison],
        });
        assert_eq!(
            required_type(&graph, "score"),
            Some(("Integer", INTEGER_SLOT_TYPE))
        );
        assert!(matches!(
            BehaviorGraphSlots::of(&graph)?.variables["score"],
            GameplayValue::Integer(_)
        ));

        graph.transitions[0].when = BehaviorCondition::AfterTicks { ticks: 1 };
        assert_eq!(
            required_type(&graph, "score"),
            Some(("Integer", INTEGER_SLOT_TYPE))
        );
        graph.transitions[0].also.clear();
        assert_eq!(required_type(&graph, "score"), None);
        assert_eq!(BehaviorGraphSlots::of(&graph)?, source);
        Ok(())
    }

    #[test]
    fn retyping_updates_primary_and_additional_equals_and_entry_writes() -> anyhow::Result<()> {
        let mut graph = BehaviorStateMachine::default();
        let entry = BehaviorWrite {
            variable: "alert".into(),
            value: GameplayValue::Toggle(true),
        };
        graph.states[0].on_enter.push(entry.clone());
        graph.states.push(BehaviorState {
            name: "Alert".into(),
            motion: Default::default(),
            motor_action_on_enter: None,
            on_enter: vec![entry],
        });
        let output = BehaviorCondition::Equals {
            variable: "output".into(),
            value: GameplayValue::Text("Alert".into()),
        };
        graph.state_variable = Some("output".into());
        graph.transitions.push(BehaviorTransition {
            from: graph.initial.clone(),
            to: "Alert".into(),
            when: BehaviorCondition::Equals {
                variable: "alert".into(),
                value: GameplayValue::Toggle(true),
            },
            also: vec![
                output.clone(),
                BehaviorCondition::Equals {
                    variable: "alert".into(),
                    value: GameplayValue::Toggle(false),
                },
            ],
        });
        let replacement = GameplayValue::Integer(0);
        retype(&mut graph, "alert", &replacement);
        let expected = BehaviorCondition::Equals {
            variable: "alert".into(),
            value: replacement.clone(),
        };
        assert_eq!(graph.transitions[0].when, expected);
        assert_eq!(graph.transitions[0].also, [output, expected]);
        for state in &graph.states {
            assert_eq!(state.on_enter[0].value, replacement);
        }
        assert_eq!(
            BehaviorGraphSlots::of(&graph)?.variables["alert"],
            replacement
        );
        Ok(())
    }
}
