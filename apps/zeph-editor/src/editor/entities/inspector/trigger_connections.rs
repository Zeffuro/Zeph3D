use std::{borrow::Cow, collections::BTreeMap};

use eframe::egui;
use zeph_render::{
    CharacterTriggerPhase as Phase, GameplayValue, GameplayValueAction as Action,
    MAX_TRIGGER_CONNECTIONS, Project, TriggerConnection, editing::EditCommand,
    validate_trigger_connections,
};

use super::{InspectorEdit, SelectionView, property_row};
use crate::editor::{
    gameplay_fields::{action_value_field, action_value_label, choose_action, choose_variable},
    workbench_inspector::property_section,
};

#[derive(Default)]
pub(super) struct Draft {
    source: Vec<TriggerConnection>,
    connections: Vec<TriggerConnection>,
    reveal: bool,
}

impl Draft {
    pub(super) fn reveal(&mut self) {
        self.reveal = true;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: Option<&Project>,
        filter: &str,
        previewing: bool,
    ) -> Option<InspectorEdit> {
        if selection.entities.len() != 1 {
            return None;
        }
        let character = selection.authored.character.as_ref()?;
        let (index, collider) = character
            .colliders
            .iter()
            .enumerate()
            .find(|(_, collider)| collider.trigger && collider.entity == selection.active.id)?;
        if self.source != collider.connections {
            self.source.clone_from(&collider.connections);
            self.connections.clone_from(&collider.connections);
        }
        let values = match project {
            Some(project) => project.gameplay_variables_for(Some(selection.authored)),
            None => Cow::Borrowed(&selection.authored.gameplay_values),
        };
        let reveal = std::mem::take(&mut self.reveal);
        let controls = |ui: &mut egui::Ui| {
            ui.add_enabled_ui(!previewing, |ui| self.controls(ui, &values))
                .inner
        };
        let apply = if reveal {
            let response = egui::CollapsingHeader::new("Trigger events")
                .open(Some(true))
                .show(ui, controls);
            response
                .header_response
                .scroll_to_me(Some(egui::Align::TOP));
            response.body_returned
        } else {
            property_section(ui, "Trigger events", true, !filter.is_empty(), controls)
        };
        if apply != Some(true) {
            return None;
        }
        let mut character = character.clone();
        character.colliders[index]
            .connections
            .clone_from(&self.connections);
        Some(InspectorEdit::Apply(EditCommand::SetCharacter {
            scene: selection.scene.into(),
            character: Some(Box::new(character)),
        }))
    }

    fn controls(&mut self, ui: &mut egui::Ui, values: &BTreeMap<String, GameplayValue>) -> bool {
        if values.is_empty() {
            ui.weak("Add a variable in Scene Settings or Project Settings to connect it here.");
            return false;
        }
        let mut remove = None;
        for (index, connection) in self.connections.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                property_row(ui, "Event", |ui, _| {
                    ui.horizontal_wrapped(|ui| {
                        egui::ComboBox::from_id_salt("phase")
                            .selected_text(phase_label(connection.event))
                            .show_ui(ui, |ui| {
                                for phase in [Phase::Entered, Phase::Exited, Phase::Interacted] {
                                    ui.selectable_value(
                                        &mut connection.event,
                                        phase,
                                        phase_label(phase),
                                    );
                                }
                            });
                        if ui.small_button("Remove").clicked() {
                            remove = Some(index);
                        }
                    });
                });
                property_row(ui, "Variable", |ui, _| {
                    choose_variable(ui, values, &mut connection.variable, &mut connection.action);
                });
                if let Some(initial) = values.get(&connection.variable) {
                    edit_action(ui, &mut connection.action, initial);
                }
                property_row(ui, "Repeat", |ui, _| {
                    ui.checkbox(&mut connection.once, "Once per Play");
                });
                ui.separator();
            });
        }
        if let Some(index) = remove {
            self.connections.remove(index);
        }
        let next = [Phase::Entered, Phase::Exited, Phase::Interacted]
            .into_iter()
            .find_map(|event| {
                values
                    .iter()
                    .find(|(name, _)| {
                        !self
                            .connections
                            .iter()
                            .any(|row| row.event == event && &row.variable == *name)
                    })
                    .map(|(name, value)| TriggerConnection {
                        event,
                        variable: name.clone(),
                        action: Action::Set {
                            value: value.clone(),
                        },
                        once: false,
                    })
            });
        let changed = self.connections != self.source;
        let validation = changed
            .then(|| validate_trigger_connections(&self.connections, values).err())
            .flatten();
        let apply = ui
            .horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.connections.len() < MAX_TRIGGER_CONNECTIONS && next.is_some(),
                        egui::Button::new("Add connection"),
                    )
                    .clicked()
                    && let Some(connection) = next
                {
                    self.connections.push(connection);
                }
                if ui
                    .add_enabled(changed, egui::Button::new("Revert"))
                    .clicked()
                {
                    self.connections.clone_from(&self.source);
                }
                ui.add_enabled(
                    changed && validation.is_none(),
                    egui::Button::new("Apply connections"),
                )
                .clicked()
            })
            .inner;
        if let Some(error) = validation {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
        apply
    }
}

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Entered => "On enter",
        Phase::Exited => "On exit",
        Phase::Interacted => "On interact",
    }
}

fn edit_action(ui: &mut egui::Ui, action: &mut Action, initial: &GameplayValue) {
    property_row(ui, "Action", |ui, _| choose_action(ui, action, initial));
    let label = action_value_label(action);
    property_row(ui, label, |ui, _| action_value_field(ui, action));
}
