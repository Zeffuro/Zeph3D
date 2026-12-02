use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    BehaviorGraphBinding, BehaviorGraphSlots, BehaviorStateMachine, Project,
    editing::{EditCommand, EntityPropertyEdit},
};

use super::{
    Draft, InspectorEdit, Options, SelectionView, conditions::phase_label, inline_edit, motion,
    property_row, validate_on_actor,
};
use crate::editor::{animation::DraggedBehaviorGraph, scene_tabs::available_id};

mod migration;
mod slots;

const PREFIX: &str = "behavior-graph/";

#[derive(Default)]
pub(super) struct SourceDraft {
    source: Option<BehaviorGraphBinding>,
    binding: Option<BehaviorGraphBinding>,
    definition: Option<SharedDraft>,
    new_name: Option<String>,
}

struct SharedDraft {
    id: AssetId,
    definition: Draft,
    slots: slots::SlotDraft,
    migration: migration::MigrationDraft,
}

impl SharedDraft {
    fn new(id: AssetId, graph: BehaviorStateMachine) -> Self {
        Self {
            id,
            definition: Draft::new(graph),
            slots: slots::SlotDraft::default(),
            migration: migration::MigrationDraft::default(),
        }
    }
}

impl SourceDraft {
    pub(super) fn sync(&mut self, source: Option<&BehaviorGraphBinding>) {
        if self.source.as_ref() != source {
            self.source = source.cloned();
            self.revert();
        }
    }

    fn revert(&mut self) {
        self.binding.clone_from(&self.source);
        self.definition = None;
    }

    pub(super) fn has_binding(&self) -> bool {
        self.binding.is_some()
    }

    pub(super) fn choose_source(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
    ) {
        let selected = self.binding.as_ref().map(|binding| &binding.graph);
        let choice = property_row(ui, "Source", |ui, label| {
            let response = egui::ComboBox::from_id_salt("behavior-source")
                .truncate()
                .selected_text(selected.map_or("Inline", graph_name))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(selected.is_none(), "Inline").clicked() {
                        return Some(None);
                    }
                    for id in project.behavior_graphs().keys() {
                        if ui
                            .selectable_label(selected == Some(id), graph_name(id))
                            .clicked()
                        {
                            return Some(Some(id.clone()));
                        }
                    }
                    None
                });
            let target = response
                .response
                .labelled_by(label)
                .on_hover_text("Choose a shared gameplay graph or drag one here from Assets.");
            if target.enabled()
                && let Some(payload) = target.dnd_hover_payload::<DraggedBehaviorGraph>()
                && Arc::ptr_eq(&payload.scope, &selection.entity_drag_scope)
                && project.behavior_graphs().contains_key(&payload.id)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
                ui.painter().rect_stroke(
                    target.rect,
                    ui.visuals().widgets.active.corner_radius,
                    egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
                    egui::StrokeKind::Inside,
                );
                if target
                    .dnd_release_payload::<DraggedBehaviorGraph>()
                    .is_some()
                {
                    return Some(Some(payload.id.clone()));
                }
            }
            response.inner.flatten()
        });
        if let Some(choice) = choice {
            self.pick(choice);
        }
    }

    pub(super) fn pick(&mut self, choice: Option<AssetId>) {
        if choice.as_ref() != self.binding.as_ref().map(|binding| &binding.graph) {
            self.binding = choice.map(|graph| {
                self.source
                    .as_ref()
                    .filter(|binding| binding.graph == graph)
                    .cloned()
                    .unwrap_or_else(|| BehaviorGraphBinding {
                        graph,
                        sensors: BTreeMap::new(),
                        variables: BTreeMap::new(),
                    })
            });
            self.definition = None;
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
        options: &Options<'_>,
        motor: Option<motion::Motor>,
    ) -> Option<InspectorEdit> {
        let Some(binding) = self.binding.as_mut() else {
            return self.detach(ui, selection, project, options, motor);
        };
        let graph = project.behavior_graphs().get(&binding.graph);
        let slots = graph
            .context("The selected gameplay graph is missing.")
            .and_then(BehaviorGraphSlots::of);
        if let Ok(slots) = &slots {
            binding_fields(ui, slots, binding, options);
        }
        let resolved = slots.and_then(|slots| {
            let graph = graph.context("The selected gameplay graph is missing.")?;
            let resolved = resolve_binding(graph, binding, options, motor)?;
            Ok((slots, resolved))
        });
        show_error(ui, &resolved);
        let changed = self.source.as_ref() != Some(&*binding);
        let (apply, revert, remove) = ui
            .horizontal_wrapped(|ui| {
                (
                    ui.add_enabled(
                        changed && resolved.is_ok(),
                        egui::Button::new("Apply bindings"),
                    )
                    .clicked(),
                    ui.add_enabled(changed, egui::Button::new("Revert bindings"))
                        .clicked(),
                    self.source.is_some()
                        && ui.small_button("Remove Gameplay State Machine").clicked(),
                )
            })
            .inner;
        if apply || remove {
            return Some(binding_edit(selection, apply.then(|| binding.clone())));
        }
        if revert {
            self.revert();
            return None;
        }
        let graph = graph?;
        let (slots, _) = resolved.ok()?;
        if self
            .source
            .as_ref()
            .is_none_or(|source| source.graph != binding.graph)
        {
            return None;
        }
        if changed {
            ui.weak("Apply or revert this actor’s bindings before editing the shared graph.");
            return None;
        }
        let id = &binding.graph;
        egui::CollapsingHeader::new("Shared graph definition")
            .show(ui, |ui| {
                let draft = self
                    .definition
                    .get_or_insert_with(|| SharedDraft::new(id.clone(), graph.clone()));
                if draft.id != *id || draft.definition.source != *graph {
                    *draft = SharedDraft::new(id.clone(), graph.clone());
                }
                definition_fields(ui, draft, &slots, project, options, motor)
            })
            .body_returned
            .flatten()
    }

    fn detach(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
        options: &Options<'_>,
        motor: Option<motion::Motor>,
    ) -> Option<InspectorEdit> {
        let binding = self.source.as_ref()?;
        let resolved = project
            .behavior_graphs()
            .get(&binding.graph)
            .context("The assigned gameplay graph is missing.")
            .and_then(|graph| resolve_binding(graph, binding, options, motor));
        show_error(ui, &resolved);
        let (copy, revert, remove) = ui
            .horizontal_wrapped(|ui| {
                (
                    ui.add_enabled(resolved.is_ok(), egui::Button::new("Make inline copy"))
                        .on_hover_text("Copy the assigned graph using this actor's bindings.")
                        .clicked(),
                    ui.button("Revert bindings").clicked(),
                    ui.small_button("Remove Gameplay State Machine").clicked(),
                )
            })
            .inner;
        if copy {
            return resolved
                .ok()
                .map(|graph| inline_edit(selection, Some(graph)));
        }
        if revert {
            self.revert();
        }
        remove.then(|| binding_edit(selection, None))
    }

    pub(super) fn share_inline(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        project: &Project,
        ready: bool,
    ) -> Option<InspectorEdit> {
        egui::CollapsingHeader::new("Save as shared gameplay graph")
            .show(ui, |ui| {
                let name = self.new_name.get_or_insert_with(|| {
                    let stem: String = selection.active.name.chars().take(80).collect();
                    available_id(&stem, "gameplay", |name| {
                        AssetId::parse(format!("{PREFIX}{name}"))
                            .map_or(true, |id| project.behavior_graphs().contains_key(&id))
                    })
                });
                property_row(ui, "Asset name", |ui, label| {
                    ui.text_edit_singleline(name).labelled_by(label);
                });
                let name = name.trim();
                let id = AssetId::parse(format!("{PREFIX}{name}")).and_then(|id| {
                    ensure!(
                        !project.behavior_graphs().contains_key(&id),
                        "A gameplay graph named {name:?} already exists."
                    );
                    Ok(id)
                });
                show_error(ui, &id);
                if ui
                    .add_enabled(
                        ready && id.is_ok(),
                        egui::Button::new("Create Shared Gameplay Graph"),
                    )
                    .on_disabled_hover_text("Apply pending gameplay state machine changes first.")
                    .clicked()
                {
                    return Some(InspectorEdit::Apply(EditCommand::ShareBehaviorGraph {
                        scene: selection.scene.to_owned(),
                        entity: selection.active.id.clone(),
                        id: id.ok()?,
                    }));
                }
                None
            })
            .body_returned
            .flatten()
    }
}

fn resolve_binding(
    graph: &BehaviorStateMachine,
    binding: &BehaviorGraphBinding,
    options: &Options<'_>,
    motor: Option<motion::Motor>,
) -> Result<BehaviorStateMachine> {
    let resolved = binding.resolve(graph)?;
    validate_on_actor(&resolved, options, motor)?;
    resolved.validate_actions(options.input)?;
    Ok(resolved)
}

fn binding_edit(
    selection: &SelectionView<'_>,
    value: Option<BehaviorGraphBinding>,
) -> InspectorEdit {
    InspectorEdit::Apply(selection.edit(EntityPropertyEdit::BehaviorGraphBinding {
        value: value.map(Box::new),
    }))
}

fn binding_fields(
    ui: &mut egui::Ui,
    slots: &BehaviorGraphSlots,
    binding: &mut BehaviorGraphBinding,
    options: &Options<'_>,
) {
    if !slots.sensors.is_empty() {
        ui.strong("Sensor bindings");
    }
    for (slot, phases) in &slots.sensors {
        let events = phases
            .iter()
            .copied()
            .map(phase_label)
            .collect::<Vec<_>>()
            .join(", ");
        let field = format!("{slot} ({events})");
        let choices = options.compatible_sensors(phases);
        ui.push_id(("sensor-binding", slot), |ui| {
            choose_target(ui, &field, slot, &mut binding.sensors, choices);
        });
    }
    if !slots.variables.is_empty() {
        ui.strong("Variable bindings");
    }
    for (slot, expected) in &slots.variables {
        let field = format!("{slot} ({})", expected.type_label());
        let choices = options
            .values
            .iter()
            .filter(|(_, value)| value.type_label() == expected.type_label())
            .map(|(name, _)| (name.as_str(), name.as_str()));
        ui.push_id(("variable-binding", slot), |ui| {
            choose_target(ui, &field, slot, &mut binding.variables, choices);
        });
    }
}

fn choose_target<'a>(
    ui: &mut egui::Ui,
    field: &str,
    slot: &str,
    targets: &mut BTreeMap<String, String>,
    choices: impl Iterator<Item = (&'a str, &'a str)>,
) {
    let choices: Vec<_> = choices.collect();
    let selected = targets.get(slot).map(String::as_str);
    let name = selected.map_or("Choose…", |id| {
        choices
            .iter()
            .find_map(|&(target, name)| (target == id).then_some(name))
            .unwrap_or(id)
    });
    let choice = property_row(ui, field, |ui, label| {
        let response = egui::ComboBox::from_id_salt("target")
            .truncate()
            .selected_text(name)
            .show_ui(ui, |ui| {
                if choices.is_empty() {
                    ui.weak("No compatible targets");
                }
                for (id, name) in choices {
                    if ui
                        .selectable_label(selected == Some(id), name)
                        .on_hover_text(id)
                        .clicked()
                    {
                        return Some(id);
                    }
                }
                None
            });
        response.response.labelled_by(label);
        response.inner.flatten()
    });
    if let Some(choice) = choice {
        targets.insert(slot.to_owned(), choice.to_owned());
    }
}

fn definition_fields(
    ui: &mut egui::Ui,
    draft: &mut SharedDraft,
    source_slots: &BehaviorGraphSlots,
    project: &Project,
    actor: &Options<'_>,
    motor: Option<motion::Motor>,
) -> Option<InspectorEdit> {
    ui.weak("Changes apply to every entity that uses this graph.");
    let slots = draft
        .slots
        .show(ui, source_slots, &mut draft.definition.graph);
    let options = Options::shared(&slots, actor.input);
    let changed = draft.definition.changed();
    let definition = changed.then(|| -> Result<_> {
        let definition = draft.definition.definition(options.input)?;
        let required = BehaviorGraphSlots::of(&definition)?;
        Ok((definition, required))
    });
    if let Some(definition) = &definition {
        show_error(ui, definition);
    }
    let command = match definition {
        Some(Ok((graph, required))) if migration::slots_changed(source_slots, &required) => draft
            .migration
            .show(ui, project, &draft.id, &graph, &required),
        Some(Ok((graph, _))) => {
            draft.migration = migration::MigrationDraft::default();
            Some(EditCommand::SetBehaviorGraph {
                id: draft.id.clone(),
                graph: Box::new(graph),
            })
        }
        _ => None,
    };
    let (apply, revert) = ui
        .horizontal_wrapped(|ui| {
            (
                ui.add_enabled(command.is_some(), egui::Button::new("Apply shared graph"))
                    .clicked(),
                ui.add_enabled(
                    changed || draft.slots.changed(),
                    egui::Button::new("Revert graph changes"),
                )
                .clicked(),
            )
        })
        .inner;
    if apply {
        return command.map(InspectorEdit::Apply);
    }
    if revert {
        *draft = SharedDraft::new(draft.id.clone(), draft.definition.source.clone());
        return None;
    }
    draft.definition.fields(ui, &options, motor);
    None
}

fn graph_name(id: &AssetId) -> &str {
    id.as_str().strip_prefix(PREFIX).unwrap_or(id.as_str())
}

fn show_error<T>(ui: &mut egui::Ui, result: &Result<T>) {
    if let Err(error) = result {
        ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
    }
}
