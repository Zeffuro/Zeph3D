use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_input::ActionMap;
use zeph_render::{
    BEHAVIOR_STATE_MACHINE_ID, BehaviorCondition, BehaviorMotion, BehaviorState,
    BehaviorStateMachine, BehaviorTransition, BehaviorWrite, GameplayValue,
    MAX_BEHAVIOR_ENTRY_WRITES, MAX_BEHAVIOR_STATES, MAX_BEHAVIOR_TRANSITIONS, Project,
    editing::EntityPropertyEdit,
};

use super::{
    InspectorEdit, SelectionView, matches_filter, property_row, section, trigger_connections,
};

mod conditions;
mod motion;
mod shared;
#[cfg(test)]
mod tests;

use conditions::{Options, typed_value_fields};

const TITLE: &str = "Gameplay State Machine";

#[derive(Default)]
pub(super) struct Inspector {
    target: Option<(String, String)>,
    draft: Option<Draft>,
    shared: shared::SourceDraft,
    requested_graph: Option<AssetId>,
}

impl Inspector {
    pub(super) fn assign_graph(&mut self, scene: &str, entity: &str, graph: AssetId) {
        self.track_target(scene, entity);
        self.requested_graph = Some(graph);
    }

    fn track_target(&mut self, scene: &str, entity: &str) {
        if self
            .target
            .as_ref()
            .map(|(scene, entity)| (scene.as_str(), entity.as_str()))
            != Some((scene, entity))
        {
            *self = Self {
                target: Some((scene.into(), entity.into())),
                ..Self::default()
            };
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: Option<&Project>,
        filter: &str,
        previewing: bool,
    ) -> Option<InspectorEdit> {
        let components = &selection.active.components;
        let inline = components.behavior_state_machine();
        let binding = components.behavior_graph_binding();
        if selection.entities.len() != 1 {
            *self = Self::default();
            return None;
        }
        self.track_target(selection.scene, &selection.active.id);
        if self.draft.as_ref().map(|draft| &draft.source) != inline {
            self.draft = inline.cloned().map(Draft::new);
            self.shared = shared::SourceDraft::default();
        }
        self.shared.sync(binding);
        let requested = self.requested_graph.take().filter(|id| {
            !previewing && project.is_some_and(|project| project.behavior_graphs().contains_key(id))
        });
        let reveal = requested.is_some();
        if let Some(id) = requested {
            self.shared.pick(Some(id));
        }
        if inline.is_none() && binding.is_none() && !self.shared.has_binding() {
            return None;
        }
        if !matches_filter(
            filter,
            &[
                TITLE,
                BEHAVIOR_STATE_MACHINE_ID,
                "component",
                "state name",
                "starting state",
                "movement",
                "move with 2d body",
                "move with 3d motor",
                "player input",
                "direction",
                "top-down movement",
                "motor action on entry",
                "jump",
                "offset",
                "speed",
                "state output",
                "entry writes",
                "variable",
                "transition",
                "condition",
                "integer less than",
                "integer at most",
                "integer at least",
                "integer greater than",
                "sensor",
                "timer",
                "input",
                "source",
                "shared graph",
                "binding",
                "remove component",
            ],
        ) {
            return None;
        }
        let motor = selection
            .authored
            .character
            .as_ref()
            .filter(|settings| settings.actor == selection.active.id)
            .map(|_| motion::Motor::CharacterController)
            .or_else(|| {
                components
                    .character_motor_3d()
                    .map(|settings| motion::Motor::Spatial(settings.motor.speed))
            })
            .or_else(|| {
                selection
                    .active
                    .behavior_motor_2d_speed()
                    .map(motion::Motor::Planar)
            });
        let controls = |ui: &mut egui::Ui| {
            if let Some(revert) =
                selection.prefab_component_row(ui, BEHAVIOR_STATE_MACHINE_ID, !previewing)
            {
                return Some(InspectorEdit::Apply(revert));
            }
            let values = trigger_connections::gameplay_values(selection, project);
            let default_input = project.is_none().then(ActionMap::default);
            let input = project.map(Project::input_map).or(default_input.as_ref())?;
            let options = Options::new(
                selection.authored,
                &values,
                input,
                selection.authored.visual_resolver()(selection.active).is_some()
                    || components.pointer_area().is_some(),
                components.world_selection_order().is_some(),
            );
            ui.add_enabled_ui(!previewing, |ui| {
                if let Some(project) = project {
                    self.shared.choose_source(ui, selection, project);
                    if self.shared.has_binding() || binding.is_some() {
                        return self.shared.show(ui, selection, project, &options, motor);
                    }
                }
                let draft = self.draft.as_mut()?;
                if let Some(change) = draft.controls(ui, &options, motor) {
                    return Some(inline_edit(selection, Some(change)));
                }
                self.shared
                    .share_inline(ui, selection, project?, !draft.changed())
            })
            .inner
        };
        if reveal {
            let response = egui::CollapsingHeader::new(TITLE)
                .open(Some(true))
                .show(ui, controls);
            response
                .header_response
                .scroll_to_me(Some(egui::Align::TOP));
            response.body_returned.flatten()
        } else {
            section(ui, filter, TITLE, controls)
        }
    }
}

fn inline_edit(
    selection: &SelectionView<'_>,
    value: Option<BehaviorStateMachine>,
) -> InspectorEdit {
    InspectorEdit::Apply(selection.edit(EntityPropertyEdit::BehaviorStateMachine {
        value: value.map(Box::new),
    }))
}

fn validate_on_actor(
    graph: &BehaviorStateMachine,
    options: &Options<'_>,
    motor: Option<motion::Motor>,
) -> Result<()> {
    ensure!(
        matches!(motor, Some(motion::Motor::Planar(_))) || !graph.uses_motor_2d(),
        "{}",
        motion::MOTOR_REQUIREMENTS
    );
    ensure!(
        motor.is_some_and(motion::Motor::supports_3d_motor) || !graph.uses_motor_3d(),
        "{}",
        motion::MOTOR_3D_REQUIREMENTS
    );
    ensure!(
        motor.is_some() || !graph.uses_player_input(),
        "{}",
        motion::PLAYER_INPUT_REQUIREMENTS
    );
    ensure!(
        motor.is_some_and(motion::Motor::supports_3d_motor) || !graph.uses_motor_action(),
        "A motor action on entry requires the scene's Character Controller actor or Character Motor 3D on this entity."
    );
    graph.validate_values(options.values)?;
    options.validate_sensors(graph)
}

struct Draft {
    source: BehaviorStateMachine,
    graph: BehaviorStateMachine,
    names: Vec<String>,
}

impl Draft {
    fn new(source: BehaviorStateMachine) -> Self {
        let names = source
            .states
            .iter()
            .map(|state| state.name.clone())
            .collect();
        Self {
            graph: source.clone(),
            source,
            names,
        }
    }

    fn definition(&self, input: &ActionMap) -> Result<BehaviorStateMachine> {
        let names: BTreeMap<_, _> = self
            .graph
            .states
            .iter()
            .zip(&self.names)
            .map(|(state, name)| (state.name.as_str(), name))
            .collect();
        let rename = |key: &str| {
            names
                .get(key)
                .map_or_else(|| key.to_owned(), |name| (*name).clone())
        };
        let mut graph = self.graph.clone();
        graph.initial = rename(&graph.initial);
        for state in &mut graph.states {
            state.name = rename(&state.name);
        }
        for edge in &mut graph.transitions {
            edge.from = rename(&edge.from);
            edge.to = rename(&edge.to);
        }
        graph.validate()?;
        graph.validate_actions(input)?;
        Ok(graph)
    }

    fn changed(&self) -> bool {
        self.graph != self.source
            || self
                .graph
                .states
                .iter()
                .zip(&self.names)
                .any(|(state, name)| &state.name != name)
    }

    fn controls(
        &mut self,
        ui: &mut egui::Ui,
        options: &Options<'_>,
        motor: Option<motion::Motor>,
    ) -> Option<BehaviorStateMachine> {
        let changed = self.changed();
        let definition = changed.then(|| -> Result<_> {
            let graph = self.definition(options.input)?;
            validate_on_actor(&graph, options, motor)?;
            Ok(graph)
        });
        let buttons = ui
            .horizontal_wrapped(|ui| {
                let apply = ui
                    .add_enabled(
                        definition.as_ref().is_some_and(Result::is_ok),
                        egui::Button::new("Apply behavior machine"),
                    )
                    .clicked();
                let revert = ui
                    .add_enabled(changed, egui::Button::new("Revert behavior changes"))
                    .clicked();
                (apply, revert)
            })
            .inner;
        if buttons.0 {
            return definition.and_then(Result::ok);
        }
        if buttons.1 {
            *self = Self::new(self.source.clone());
        } else if let Some(Err(error)) = definition {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
        self.fields(ui, options, motor);
        None
    }

    fn fields(&mut self, ui: &mut egui::Ui, options: &Options<'_>, motor: Option<motion::Motor>) {
        choose_state(
            ui,
            "Starting state",
            &mut self.graph.initial,
            &self.graph.states,
            &self.names,
        );
        output_field(ui, &mut self.graph.state_variable, options.values);

        self.states(ui, options, motor);
        ui.separator();
        self.transitions(ui, options);
    }

    fn states(&mut self, ui: &mut egui::Ui, options: &Options<'_>, motor: Option<motion::Motor>) {
        let takes_motor_input = match motor {
            Some(motion::Motor::Planar(_)) => self.graph.uses_motor_2d(),
            Some(motion::Motor::CharacterController) => self.graph.uses_motor_3d(),
            _ => false,
        };
        if motor.is_some() && !takes_motor_input && !self.graph.uses_player_input() {
            ui.weak("This actor keeps its usual movement until the graph has a Player input or motor movement state. Then Hold stops planar movement.");
        }
        let show_motor_actions =
            options.is_shared() || motor.is_some_and(motion::Motor::supports_3d_motor);
        let multiple = self.names.len() > 1;
        let mut remove = None;
        for (index, (state, name)) in self
            .graph
            .states
            .iter_mut()
            .zip(&mut self.names)
            .enumerate()
        {
            let header = if name.trim().is_empty() {
                "Unnamed state"
            } else {
                name.as_str()
            };
            egui::CollapsingHeader::new(header)
                .id_salt(("behavior-state", &state.name))
                .default_open(index == 0)
                .show(ui, |ui| {
                    property_row(ui, "State name", |ui, label| {
                        ui.text_edit_singleline(name).labelled_by(label);
                    });
                    motion::fields(ui, &mut state.motion, motor);
                    if show_motor_actions || state.motor_action_on_enter.is_some() {
                        motion::entry_action(ui, &mut state.motor_action_on_enter, motor);
                    }
                    entry_writes(
                        ui,
                        &mut state.on_enter,
                        self.graph.state_variable.as_deref(),
                        options.values,
                    );
                    if ui
                        .add_enabled(multiple, egui::Button::new("Remove state").small())
                        .on_hover_text("Remove this state and its transitions.")
                        .clicked()
                    {
                        remove = Some(index);
                    }
                });
        }
        if let Some(index) = remove {
            let state = self.graph.states.remove(index);
            self.names.remove(index);
            self.graph
                .transitions
                .retain(|edge| edge.from != state.name && edge.to != state.name);
            if self.graph.initial == state.name {
                self.graph.initial.clone_from(&self.graph.states[0].name);
            }
        }
        if ui
            .add_enabled(
                self.names.len() < MAX_BEHAVIOR_STATES,
                egui::Button::new("Add state"),
            )
            .clicked()
        {
            let name = (1..)
                .map(|number| format!("State {number}"))
                .find(|name| {
                    !self.names.contains(name)
                        && !self.graph.states.iter().any(|state| &state.name == name)
                })
                .expect("finite behavior states");
            self.names.push(name.clone());
            self.graph.states.push(BehaviorState {
                name,
                motion: BehaviorMotion::Hold,
                motor_action_on_enter: None,
                on_enter: Vec::new(),
            });
        }
    }

    fn transitions(&mut self, ui: &mut egui::Ui, options: &Options<'_>) {
        let count = self.graph.transitions.len();
        let mut edit = None;
        if count > 1 {
            ui.weak("The first matching transition from the active state wins.");
        }
        for (index, edge) in self.graph.transitions.iter_mut().enumerate() {
            let from = state_name(&edge.from, &self.graph.states, &self.names);
            let to = state_name(&edge.to, &self.graph.states, &self.names);
            let response = egui::CollapsingHeader::new(format!("{from} to {to}"))
                .id_salt(("behavior-transition", index))
                .default_open(index == 0)
                .show(ui, |ui| {
                    choose_state(ui, "From", &mut edge.from, &self.graph.states, &self.names);
                    choose_state(ui, "To", &mut edge.to, &self.graph.states, &self.names);
                    options.fields(ui, edge);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(index > 0, egui::Button::new("Earlier"))
                            .clicked()
                        {
                            edit = Some((index, Some(index - 1)));
                        }
                        if ui
                            .add_enabled(index + 1 < count, egui::Button::new("Later"))
                            .clicked()
                        {
                            edit = Some((index, Some(index + 1)));
                        }
                        if ui.small_button("Remove transition").clicked() {
                            edit = Some((index, None));
                        }
                    });
                });
            if let Some(summary) = conditions::summary(edge) {
                response.header_response.on_hover_text(summary);
            }
        }
        match edit {
            Some((from, Some(to))) => self.graph.transitions.swap(from, to),
            Some((index, None)) => {
                self.graph.transitions.remove(index);
            }
            None => {}
        }
        let destination = self
            .graph
            .states
            .iter()
            .find(|state| state.name != self.graph.initial);
        if ui
            .add_enabled(
                destination.is_some() && self.graph.transitions.len() < MAX_BEHAVIOR_TRANSITIONS,
                egui::Button::new("Add transition"),
            )
            .on_disabled_hover_text(if destination.is_none() {
                "Add a second state to create a transition."
            } else {
                "The machine is at its transition limit."
            })
            .clicked()
            && let Some(state) = destination
        {
            self.graph.transitions.push(BehaviorTransition {
                from: self.graph.initial.clone(),
                to: state.name.clone(),
                when: BehaviorCondition::AfterTicks { ticks: 60 },
                also: Vec::new(),
            });
        }
    }
}

fn state_name<'a>(key: &str, states: &[BehaviorState], names: &'a [String]) -> &'a str {
    states
        .iter()
        .zip(names)
        .find(|(state, _)| state.name == key)
        .map_or("Unnamed state", |(_, name)| {
            if name.trim().is_empty() {
                "Unnamed state"
            } else {
                name.as_str()
            }
        })
}

fn choose_state(
    ui: &mut egui::Ui,
    title: &str,
    selected: &mut String,
    states: &[BehaviorState],
    names: &[String],
) {
    property_row(ui, title, |ui, label| {
        egui::ComboBox::from_id_salt("state")
            .truncate()
            .selected_text(state_name(selected, states, names))
            .show_ui(ui, |ui| {
                for (state, name) in states.iter().zip(names) {
                    if ui.selectable_label(*selected == state.name, name).clicked() {
                        selected.clone_from(&state.name);
                    }
                }
            })
            .response
            .labelled_by(label);
    });
}

fn output_field(
    ui: &mut egui::Ui,
    selected: &mut Option<String>,
    values: &BTreeMap<String, GameplayValue>,
) {
    property_row(ui, "State output", |ui, label| {
        egui::ComboBox::from_id_salt("state-output")
            .truncate()
            .selected_text(selected.as_deref().unwrap_or("None"))
            .show_ui(ui, |ui| {
                ui.selectable_value(selected, None, "None");
                for (name, value) in values {
                    if matches!(value, GameplayValue::Text(_))
                        && ui
                            .selectable_label(selected.as_ref() == Some(name), name)
                            .clicked()
                    {
                        *selected = Some(name.clone());
                    }
                }
            })
            .response
            .labelled_by(label)
            .on_hover_text("Write the active state name to a Text gameplay variable.");
    });
}

fn entry_writes(
    ui: &mut egui::Ui,
    writes: &mut Vec<BehaviorWrite>,
    state_output: Option<&str>,
    values: &BTreeMap<String, GameplayValue>,
) {
    let mut remove = None;
    for (index, write) in writes.iter_mut().enumerate() {
        ui.push_id(("entry-write", index), |ui| {
            typed_value_fields(ui, &mut write.variable, &mut write.value, values);
            if ui.small_button("Remove entry write").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        writes.remove(index);
    }
    let next = values.iter().find(|(name, _)| {
        state_output != Some(name.as_str()) && !writes.iter().any(|write| &write.variable == *name)
    });
    if ui
        .add_enabled(
            next.is_some() && writes.len() < MAX_BEHAVIOR_ENTRY_WRITES,
            egui::Button::new("Add entry write").small(),
        )
        .on_hover_text("Set a gameplay variable when this state begins.")
        .on_disabled_hover_text(
            "Declare an unused gameplay variable in Scene Settings or Project Settings.",
        )
        .clicked()
        && let Some((variable, value)) = next
    {
        writes.push(BehaviorWrite {
            variable: variable.clone(),
            value: value.clone(),
        });
    }
}
