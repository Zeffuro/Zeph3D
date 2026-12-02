use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    AnimationCondition, AnimationGraphBinding, AnimationStateMachine, GameplayValue, Project,
    editing::{EditCommand, EntityPropertyEdit},
    valid_gameplay_name,
};

use super::{
    ConditionOptions, Controller, InspectorEdit, MachineDraft, SelectionView, inline_edit,
    property_row,
};
use crate::editor::{animation::DraggedAnimationGraph, scene_tabs::available_id};

const PREFIX: &str = "animation-graph/";

pub(super) struct SourceDraft {
    binding: Option<AnimationGraphBinding>,
    clip_alias: AliasDraft,
    variable_alias: AliasDraft,
    definition: Option<DefinitionDraft>,
    new_name: Option<String>,
}

impl SourceDraft {
    pub(super) fn new(binding: Option<&AnimationGraphBinding>) -> Self {
        Self {
            binding: binding.cloned(),
            clip_alias: AliasDraft::default(),
            variable_alias: AliasDraft::default(),
            definition: None,
            new_name: None,
        }
    }

    pub(super) fn has_binding(&self) -> bool {
        self.binding.is_some()
    }

    pub(super) fn choose_source(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
        clips: &[(usize, &str)],
    ) {
        let current = selection.active.components.animation_graph_binding();
        let selected = self.binding.as_ref().map(|binding| &binding.graph);
        let picked = property_row(ui, "Source", |ui, label| {
            let response = egui::ComboBox::from_id_salt("animation-source")
                .truncate()
                .selected_text(selected.map_or("Inline", graph_name))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(selected.is_none(), "Inline").clicked() {
                        return Some(None);
                    }
                    for id in project.animation_graphs().keys() {
                        if ui
                            .selectable_label(selected == Some(id), graph_name(id))
                            .clicked()
                        {
                            return Some(Some(id.clone()));
                        }
                    }
                    None
                });
            let drop_target = response
                .response
                .labelled_by(label)
                .on_hover_text("Choose an animation graph or drag one here from Assets.");
            if drop_target.enabled()
                && let Some(payload) = drop_target.dnd_hover_payload::<DraggedAnimationGraph>()
                && Arc::ptr_eq(&payload.scope, &selection.entity_drag_scope)
                && project.animation_graphs().contains_key(&payload.id)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
                ui.painter().rect_stroke(
                    drop_target.rect,
                    ui.visuals().widgets.active.corner_radius,
                    egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
                    egui::StrokeKind::Inside,
                );
                if drop_target
                    .dnd_release_payload::<DraggedAnimationGraph>()
                    .is_some()
                {
                    return Some(Some(payload.id.clone()));
                }
            }
            response.inner.flatten()
        });
        if let Some(picked) = picked
            && picked.as_ref() != selected
        {
            self.binding = picked.map(|id| {
                if let Some(binding) = current.filter(|binding| binding.graph == id) {
                    return binding.clone();
                }
                let graph = &project.animation_graphs()[&id];
                let clips = clip_slots(graph)
                    .into_iter()
                    .filter(|slot| clips.iter().any(|(_, name)| name == slot))
                    .map(|slot| (slot.to_owned(), slot.to_owned()))
                    .collect();
                AnimationGraphBinding {
                    graph: id,
                    clips,
                    variables: BTreeMap::new(),
                }
            });
            self.clip_alias = AliasDraft::default();
            self.variable_alias = AliasDraft::default();
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
        clips: &[(usize, &str)],
        options: &ConditionOptions<'_>,
    ) -> Option<InspectorEdit> {
        let current = selection.active.components.animation_graph_binding();
        let Some(binding) = &mut self.binding else {
            let resolved = project
                .animation_machine(selection.active)
                .and_then(|machine| machine.context("No shared graph is assigned"));
            show_error(ui, &resolved);
            ui.weak("Copy the currently assigned graph and its bindings into this entity.");
            return ui
                .add_enabled(resolved.is_ok(), egui::Button::new("Make inline copy"))
                .clicked()
                .then(|| inline_edit(selection, resolved.ok().map(|graph| graph.into_owned())));
        };
        let Some(graph) = project.animation_graphs().get(&binding.graph) else {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "The selected animation graph is missing.",
            );
            return None;
        };
        binding_fields(
            ui,
            graph,
            binding,
            clips,
            options.values,
            &mut self.clip_alias,
            &mut self.variable_alias,
        );
        let resolved = validate_binding(project, binding, clips, options);
        show_error(ui, &resolved);
        let sampling = match options.controller {
            Controller::TopDown2d(false)
                if selection
                    .authored
                    .animation_controller_applies(&selection.active.id) =>
            {
                Controller::Character(true)
            }
            controller => controller,
        };
        if let Some(warning) = sampling.binding_warning(&graph.transitions) {
            ui.weak(warning);
        }
        let changed = current != Some(&*binding);
        let (apply, revert, remove) = ui
            .horizontal_wrapped(|ui| {
                let apply = ui
                    .add_enabled(
                        changed && resolved.is_ok(),
                        egui::Button::new("Apply bindings"),
                    )
                    .clicked();
                let revert = ui
                    .add_enabled(changed, egui::Button::new("Revert bindings"))
                    .clicked();
                let remove = current.is_some() && ui.small_button("Remove state machine").clicked();
                (apply, revert, remove)
            })
            .inner;
        if apply || remove {
            let value = apply.then(|| Box::new(binding.clone()));
            return Some(InspectorEdit::Apply(
                selection.edit(EntityPropertyEdit::AnimationGraphBinding { value }),
            ));
        }
        if revert {
            self.binding = current.cloned();
            self.clip_alias = AliasDraft::default();
            self.variable_alias = AliasDraft::default();
            return None;
        }
        egui::CollapsingHeader::new("Shared graph definition")
            .show(ui, |ui| {
                let draft = self
                    .definition
                    .get_or_insert_with(|| DefinitionDraft::new(&binding.graph, graph));
                if draft.id != binding.graph {
                    *draft = DefinitionDraft::new(&binding.graph, graph);
                }
                draft.show(ui, graph, project, options)
            })
            .body_returned
            .flatten()
    }

    pub(super) fn share_inline(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
        ready: bool,
    ) -> Option<InspectorEdit> {
        egui::CollapsingHeader::new("Save as shared graph")
            .show(ui, |ui| {
                ui.weak("Create a project asset and assign it to this visual.");
                let name = self
                    .new_name
                    .get_or_insert_with(|| available_graph_name(project, &selection.active.name));
                let id = name_field(ui, project, name);
                if ui
                    .add_enabled(
                        ready && id.is_ok(),
                        egui::Button::new("Create shared graph"),
                    )
                    .on_disabled_hover_text("Apply pending state machine changes before sharing.")
                    .clicked()
                {
                    return Some(InspectorEdit::Apply(
                        EditCommand::ShareAnimationStateMachine {
                            scene: selection.scene.to_owned(),
                            entity: selection.active.id.clone(),
                            id: id.ok()?,
                        },
                    ));
                }
                None
            })
            .body_returned
            .flatten()
    }
}

fn binding_fields(
    ui: &mut egui::Ui,
    graph: &AnimationStateMachine,
    binding: &mut AnimationGraphBinding,
    clips: &[(usize, &str)],
    values: &BTreeMap<String, GameplayValue>,
    clip_alias: &mut AliasDraft,
    variable_alias: &mut AliasDraft,
) {
    let slots = clip_slots(graph);
    ui.strong("Clip bindings");
    for &slot in &slots {
        let selected = binding.clips.get(slot).map(String::as_str);
        let chosen = ui.push_id(("clip", slot), |ui| {
            choose_target(ui, slot, selected, clips.iter().map(|(_, name)| *name))
        });
        if let Some(choice) = chosen.inner {
            binding.clips.insert(slot.to_owned(), choice);
        }
    }
    let variables = variable_slots(graph);
    if !variables.is_empty() {
        ui.strong("Variable bindings");
    }
    for (slot, operand) in &variables {
        let selected = binding
            .variables
            .get(*slot)
            .map(String::as_str)
            .or_else(|| {
                values
                    .get(*slot)
                    .filter(|value| value.type_label() == operand.type_label())
                    .map(|_| *slot)
            });
        let choices = values
            .iter()
            .filter(|(_, value)| value.type_label() == operand.type_label())
            .map(|(name, _)| name.as_str());
        let label = format!("{slot} ({})", operand.type_label());
        let chosen = ui.push_id(("variable", *slot), |ui| {
            choose_target(ui, &label, selected, choices)
        });
        if let Some(choice) = chosen.inner {
            if choice == *slot {
                binding.variables.remove(*slot);
            } else {
                binding.variables.insert((*slot).to_owned(), choice);
            }
        }
    }
    egui::CollapsingHeader::new("Bindings for future slots").show(ui, |ui| {
        ui.weak("Set these bindings before adding matching slots to the shared graph.");
        clip_alias.show(
            ui,
            "Clip aliases",
            &mut binding.clips,
            |name| slots.contains(name),
            &clips.iter().map(|(_, name)| *name).collect::<Vec<_>>(),
            |name| {
                !name.trim().is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
            },
        );
        variable_alias.show(
            ui,
            "Variable aliases",
            &mut binding.variables,
            |name| variables.contains_key(name),
            &values.keys().map(String::as_str).collect::<Vec<_>>(),
            |name| valid_gameplay_name(name.strip_prefix("game/").unwrap_or(name).as_bytes()),
        );
    });
}

fn validate_binding(
    project: &Project,
    binding: &AnimationGraphBinding,
    clips: &[(usize, &str)],
    options: &ConditionOptions<'_>,
) -> Result<()> {
    let resolved = project.resolve_animation_graph(binding)?;
    for state in &resolved.states {
        ensure!(
            clips.iter().any(|(_, name)| *name == state.clip),
            "State {:?} needs a clip available on this visual (currently {:?}).",
            state.name,
            state.clip
        );
    }
    ensure!(
        !options.controller.is_sprite()
            || resolved
                .transitions
                .iter()
                .all(|transition| transition.blend_seconds == 0.0),
        "Sprite transitions require zero crossfade."
    );
    resolved.validate_actions(options.input)?;
    resolved.validate_values(options.values)
}

fn clip_slots(graph: &AnimationStateMachine) -> BTreeSet<&str> {
    graph
        .states
        .iter()
        .map(|state| state.clip.as_str())
        .collect()
}

fn variable_slots(graph: &AnimationStateMachine) -> BTreeMap<&str, &GameplayValue> {
    graph
        .transitions
        .iter()
        .flat_map(|transition| std::iter::once(&transition.when).chain(&transition.also))
        .filter_map(|condition| match condition {
            AnimationCondition::Equals { variable, value } => Some((variable.as_str(), value)),
            _ => None,
        })
        .collect()
}

fn choose_target<'a>(
    ui: &mut egui::Ui,
    name: &str,
    selected: Option<&str>,
    choices: impl Iterator<Item = &'a str>,
) -> Option<String> {
    property_row(ui, name, |ui, label| {
        let choice = egui::ComboBox::from_id_salt("target")
            .truncate()
            .selected_text(selected.unwrap_or("Choose…"))
            .show_ui(ui, |ui| {
                let mut picked = None;
                let mut choices = choices.peekable();
                if choices.peek().is_none() {
                    ui.weak("No compatible choices");
                }
                for choice in choices {
                    if ui
                        .selectable_label(selected == Some(choice), choice)
                        .clicked()
                    {
                        picked = Some(choice.to_owned());
                    }
                }
                picked
            });
        choice.response.labelled_by(label);
        choice.inner.flatten()
    })
}

#[derive(Default)]
struct AliasDraft {
    slot: String,
    target: Option<String>,
}

impl AliasDraft {
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        aliases: &mut BTreeMap<String, String>,
        required: impl Fn(&str) -> bool,
        choices: &[&str],
        valid_slot: impl Fn(&str) -> bool,
    ) {
        ui.push_id(title, |ui| {
            ui.label(title);
            let mut remove = None;
            for (slot, target) in aliases.iter_mut().filter(|(slot, _)| !required(slot)) {
                ui.push_id(("alias", slot.as_str()), |ui| {
                    if let Some(choice) =
                        choose_target(ui, slot, Some(target), choices.iter().copied())
                    {
                        *target = choice;
                    }
                    if ui.small_button("Remove alias").clicked() {
                        remove = Some(slot.clone());
                    }
                });
            }
            if let Some(slot) = remove {
                aliases.remove(&slot);
            }
            property_row(ui, "New slot", |ui, label| {
                ui.text_edit_singleline(&mut self.slot).labelled_by(label);
            });
            if let Some(choice) = choose_target(
                ui,
                "Target",
                self.target.as_deref(),
                choices.iter().copied(),
            ) {
                self.target = Some(choice);
            }
            let slot = self.slot.trim();
            let valid = valid_slot(slot) && !required(slot) && !aliases.contains_key(slot);
            if ui
                .add_enabled(
                    valid && self.target.is_some(),
                    egui::Button::new("Add alias"),
                )
                .on_disabled_hover_text("Enter a new slot name and choose its target.")
                .clicked()
                && let Some(target) = self.target.take()
            {
                aliases.insert(slot.to_owned(), target);
                self.slot.clear();
            }
        });
    }
}

struct DefinitionDraft {
    id: AssetId,
    machine: MachineDraft,
    copy_name: Option<String>,
}

impl DefinitionDraft {
    fn new(id: &AssetId, graph: &AnimationStateMachine) -> Self {
        Self {
            id: id.clone(),
            machine: MachineDraft::from(graph.clone()),
            copy_name: None,
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        source: &AnimationStateMachine,
        project: &Project,
        options: &ConditionOptions<'_>,
    ) -> Option<InspectorEdit> {
        ui.weak("Changes to this graph affect every entity that uses it.");
        let (apply, revert) =
            self.machine
                .status
                .buttons(ui, "Apply shared graph", "Revert graph changes");
        self.machine.fields(ui, None, options);
        if revert {
            self.machine = MachineDraft::from(source.clone());
            return None;
        }
        let definition = self
            .machine
            .definition_graph(options.input)
            .and_then(|graph| {
                let values = variable_slots(&graph)
                    .into_iter()
                    .map(|(slot, value)| (slot.to_owned(), value.clone()))
                    .collect();
                graph.validate_values(&values)?;
                Ok(graph)
            });
        let changed = self.machine.status.update(ui, source, &definition);
        if apply && changed {
            return definition.ok().map(|graph| {
                InspectorEdit::Apply(EditCommand::SetAnimationGraph {
                    id: self.id.clone(),
                    graph,
                })
            });
        }
        egui::CollapsingHeader::new("Save as new graph")
            .show(ui, |ui| {
                let name = self
                    .copy_name
                    .get_or_insert_with(|| available_graph_name(project, graph_name(&self.id)));
                let id = name_field(ui, project, name);
                if ui
                    .add_enabled(
                        id.is_ok() && definition.is_ok(),
                        egui::Button::new("Create graph copy"),
                    )
                    .clicked()
                {
                    return Some(InspectorEdit::Apply(EditCommand::SetAnimationGraph {
                        id: id.ok()?,
                        graph: definition.ok()?,
                    }));
                }
                None
            })
            .body_returned
            .flatten()
    }
}

fn graph_name(id: &AssetId) -> &str {
    id.as_str().strip_prefix(PREFIX).unwrap_or(id.as_str())
}

fn available_graph_name(project: &Project, name: &str) -> String {
    let stem: String = name.chars().take(80).collect();
    available_id(&stem, "animation", |name| {
        AssetId::parse(format!("{PREFIX}{name}"))
            .map_or(true, |id| project.animation_graphs().contains_key(&id))
    })
}

fn name_field(ui: &mut egui::Ui, project: &Project, name: &mut String) -> Result<AssetId> {
    property_row(ui, "Asset name", |ui, label| {
        ui.text_edit_singleline(name).labelled_by(label);
    });
    let name = name.trim().strip_prefix(PREFIX).unwrap_or(name.trim());
    let result = AssetId::parse(format!("{PREFIX}{name}")).and_then(|id| {
        ensure!(
            !project.animation_graphs().contains_key(&id),
            "An animation graph named {name:?} already exists."
        );
        Ok(id)
    });
    show_error(ui, &result);
    result
}

fn show_error<T>(ui: &mut egui::Ui, result: &Result<T>) {
    if let Err(error) = result {
        ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
    }
}
