use std::{borrow::Cow, collections::BTreeMap};

use eframe::egui;
use zeph_render::{
    CharacterTriggerPhase as Phase, GameplayValue, GameplayValueAction as Action,
    MAX_TRIGGER_CONNECTIONS, Project, TriggerConnection, editing::EditCommand,
    editing::EntityPropertyEdit, validate_trigger_connections,
};

use super::{InspectorEdit, SelectionView, property_row};
use crate::editor::{
    assets::AssetBrowser,
    gameplay_fields::{action_value_field, action_value_label, choose_action, choose_variable},
    physics_colliders::edit_layer_selection,
    workbench_inspector::property_section,
};

mod bone_joint;
mod bone_window;

#[derive(Default)]
pub(super) struct Draft {
    target: Option<(String, String)>,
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
        assets: Option<&AssetBrowser>,
        filter: &str,
        previewing: bool,
    ) -> Option<InspectorEdit> {
        if selection.entities.len() != 1 {
            return None;
        }
        let character = selection.authored.character.as_ref();
        let legacy = character.and_then(|character| {
            character
                .colliders
                .iter()
                .enumerate()
                .find(|(_, collider)| collider.trigger && collider.entity == selection.active.id)
        });
        let hierarchy = selection.active.components.box_trigger_3d();
        let bone = selection.active.components.bone_trigger_3d();
        let source = if let Some(trigger) = bone {
            &trigger.connections
        } else if let Some(trigger) = hierarchy {
            &trigger.connections
        } else {
            &legacy?.1.connections
        };
        self.sync(selection, source);
        let values = gameplay_values(selection, project);
        let reveal = std::mem::take(&mut self.reveal);
        let current_membership = bone
            .map(|trigger| &trigger.membership)
            .or_else(|| hierarchy.map(|trigger| &trigger.membership));
        let mut membership = current_membership.cloned().flatten();
        let mut scene_character_only =
            hierarchy.is_some_and(|trigger| trigger.scene_character_only);
        let mut joint = bone.and_then(|trigger| trigger.joint.clone());
        let mut window = bone.and_then(|trigger| trigger.window.clone());
        let skin = bone.and_then(|_| bone_joint::parent_skin(selection, project));
        let controls = |ui: &mut egui::Ui| {
            ui.add_enabled_ui(!previewing, |ui| {
                if bone.is_some() {
                    bone_joint::show(ui, skin, &mut joint);
                    bone_window::show(ui, skin, &mut window);
                }
                if hierarchy.is_some() {
                    property_row(ui, "Actor scope", |ui, label| {
                        egui::ComboBox::from_id_salt(label)
                            .width(ui.available_width())
                            .truncate()
                            .selected_text(if scene_character_only {
                                "Scene Character Controller only"
                            } else {
                                "Any matching actor"
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut scene_character_only,
                                    false,
                                    "Any matching actor",
                                );
                                ui.selectable_value(
                                    &mut scene_character_only,
                                    true,
                                    "Scene Character Controller only",
                                );
                            })
                            .response
                            .labelled_by(label);
                    });
                }
                if current_membership.is_some() {
                    edit_layer_selection(
                        ui,
                        "Membership",
                        "A scene Character Controller detects this trigger if its Trigger mask includes one of these layers.",
                        project.map_or(&[][..], Project::collision_layers),
                        &mut membership,
                    );
                }
                let phases: &[Phase] = if bone.is_none() && (character.is_some()
                    || source.iter().any(|connection| connection.event == Phase::Interacted))
                {
                    &[Phase::Entered, Phase::Exited, Phase::Interacted]
                } else {
                    &[Phase::Entered, Phase::Exited]
                };
                self.controls(ui, &values, phases, assets)
            })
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
        let connections = apply.flatten();
        if let Some(trigger) = bone {
            if joint == trigger.joint
                && window == trigger.window
                && membership == trigger.membership
                && connections.is_none()
            {
                return None;
            }
            return Some(InspectorEdit::Apply(selection.edit(
                EntityPropertyEdit::BoneTrigger3d {
                    value: Box::new(zeph_render::components::BoneTrigger3d {
                        joint,
                        window,
                        membership,
                        connections: connections.unwrap_or_else(|| trigger.connections.clone()),
                    }),
                },
            )));
        }
        if let Some(trigger) = hierarchy {
            if membership == trigger.membership
                && scene_character_only == trigger.scene_character_only
                && connections.is_none()
            {
                return None;
            }
            return Some(InspectorEdit::Apply(selection.edit(
                EntityPropertyEdit::BoxTrigger3d {
                    value: Box::new(zeph_render::components::BoxTrigger3d {
                        membership,
                        connections: connections.unwrap_or_else(|| trigger.connections.clone()),
                        scene_character_only,
                    }),
                },
            )));
        }
        let connections = connections?;
        let mut character = character?.clone();
        character.colliders[legacy?.0].connections = connections;
        Some(InspectorEdit::Apply(EditCommand::SetCharacter {
            scene: selection.scene.into(),
            character: Some(Box::new(character)),
        }))
    }

    pub(super) fn sync(&mut self, selection: &SelectionView<'_>, source: &[TriggerConnection]) {
        let target = (selection.scene, selection.active.id.as_str());
        if self
            .target
            .as_ref()
            .map(|(scene, entity)| (scene.as_str(), entity.as_str()))
            != Some(target)
            || self.source.as_slice() != source
        {
            self.target = Some((target.0.into(), target.1.into()));
            self.source = source.to_vec();
            self.connections.clone_from(&self.source);
        }
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut egui::Ui,
        values: &BTreeMap<String, GameplayValue>,
        phases: &[Phase],
        assets: Option<&AssetBrowser>,
    ) -> Option<Vec<TriggerConnection>> {
        if values.is_empty() {
            ui.weak("Add a variable in Scene Settings or Project Settings to connect it here.");
            return None;
        }
        let mut remove = None;
        for (index, connection) in self.connections.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                property_row(ui, "Event", |ui, label| {
                    ui.horizontal_wrapped(|ui| {
                        egui::ComboBox::from_id_salt("phase")
                            .selected_text(phase_label(connection.event))
                            .show_ui(ui, |ui| {
                                for &phase in phases {
                                    ui.selectable_value(
                                        &mut connection.event,
                                        phase,
                                        phase_label(phase),
                                    );
                                }
                            })
                            .response
                            .labelled_by(label);
                        if ui.small_button("Remove").clicked() {
                            remove = Some(index);
                        }
                    });
                });
                property_row(ui, "Variable", |ui, label| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    choose_variable(ui, values, &mut connection.variable, &mut connection.action)
                        .labelled_by(label)
                        .on_hover_text(connection.variable.as_str());
                });
                if let Some(initial) = values.get(&connection.variable) {
                    edit_action(ui, &mut connection.action, initial, assets);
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
        let next = phases.iter().copied().find_map(|event| {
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
                    character_2d_only: false,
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
        apply.then(|| self.connections.clone())
    }
}

pub(super) fn gameplay_values<'a>(
    selection: &SelectionView<'a>,
    project: Option<&'a Project>,
) -> Cow<'a, BTreeMap<String, GameplayValue>> {
    match project {
        Some(project) => project.gameplay_variables_for(Some(selection.authored)),
        None => Cow::Borrowed(&selection.authored.gameplay_values),
    }
}

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Entered => "On enter",
        Phase::Exited => "On exit",
        Phase::Interacted => "On interact",
    }
}

fn edit_action(
    ui: &mut egui::Ui,
    action: &mut Action,
    initial: &GameplayValue,
    assets: Option<&AssetBrowser>,
) {
    property_row(ui, "Action", |ui, label| {
        if let Some(response) = choose_action(ui, action, initial) {
            response.labelled_by(label);
        }
    });
    let label = action_value_label(action);
    property_row(ui, label, |ui, label| {
        action_value_field(ui, action, assets).labelled_by(label);
    });
}
