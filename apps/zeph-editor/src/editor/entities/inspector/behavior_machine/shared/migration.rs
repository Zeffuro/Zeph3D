use std::collections::BTreeMap;

use anyhow::{Context, Result};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    BehaviorGraphBinding, BehaviorGraphSlots, BehaviorStateMachine, Project,
    editing::{BehaviorGraphOwner, EditCommand},
};

use super::{Options, binding_fields, choose_target, phase_label, property_row};

type Bindings = BTreeMap<BehaviorGraphOwner, BehaviorGraphBinding>;

#[derive(Default)]
pub(super) struct MigrationDraft {
    source: Bindings,
    bindings: Bindings,
}

pub(super) fn slots_changed(before: &BehaviorGraphSlots, after: &BehaviorGraphSlots) -> bool {
    before.variables.len() != after.variables.len()
        || after.variables.iter().any(|(slot, expected)| {
            before
                .variables
                .get(slot)
                .is_none_or(|value| value.type_label() != expected.type_label())
        })
        || before.sensors.len() != after.sensors.len()
        || after.sensors.iter().any(|(slot, phases)| {
            before.sensors.get(slot).is_none_or(|existing| {
                existing.len() != phases.len()
                    || phases.iter().any(|phase| !existing.contains(phase))
            })
        })
}

impl MigrationDraft {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        id: &AssetId,
        graph: &BehaviorStateMachine,
        slots: &BehaviorGraphSlots,
    ) -> Option<EditCommand> {
        let current = project.behavior_graph_bindings(id);
        if self.source != current {
            self.bindings.clone_from(&current);
            self.source = current;
        }
        let mut complete = true;
        let mut migrated = Vec::with_capacity(self.bindings.len());
        ui.strong("Affected bindings");
        for (owner, binding) in &mut self.bindings {
            let result = if let BehaviorGraphOwner::PrefabEntity { prefab, .. } = owner {
                let ready = retained_bindings(binding, slots).resolve(graph).is_ok();
                owner_controls(ui, owner, project, ready, |ui| {
                    prefab_fields(ui, project, prefab, slots, binding)
                });
                retained_bindings(binding, slots).resolve(graph).map(|_| ())
            } else {
                scene_fields(ui, project, owner, graph, slots, binding)
            };
            if let Err(error) = result {
                complete = false;
                ui.weak(format!("{error:#}"));
            }
            migrated.push((owner.clone(), retained_bindings(binding, slots)));
        }
        complete.then(|| EditCommand::MigrateBehaviorGraph {
            id: id.clone(),
            graph: Box::new(graph.clone()),
            bindings: migrated,
        })
    }
}

fn retained_bindings(
    binding: &BehaviorGraphBinding,
    slots: &BehaviorGraphSlots,
) -> BehaviorGraphBinding {
    let mut result = binding.clone();
    result
        .sensors
        .retain(|slot, _| slots.sensors.contains_key(slot));
    result
        .variables
        .retain(|slot, _| slots.variables.contains_key(slot));
    result
}

fn scene_fields(
    ui: &mut egui::Ui,
    project: &Project,
    owner: &BehaviorGraphOwner,
    graph: &BehaviorStateMachine,
    slots: &BehaviorGraphSlots,
    binding: &mut BehaviorGraphBinding,
) -> Result<()> {
    let scene = owner_scene(owner).context("This binding needs a scene.")?;
    let scene = project.scenes[project.scene_index(Some(scene))?]
        .entities()
        .context("This binding needs a scene with Hierarchy entities.")?;
    let values = project.gameplay_variables_for(Some(scene));
    let options = Options::new(scene, &values, project.input_map(), false, false);
    let validate = |binding: &BehaviorGraphBinding| -> Result<()> {
        let graph = retained_bindings(binding, slots).resolve(graph)?;
        if matches!(owner, BehaviorGraphOwner::RecipeGenerated { .. }) {
            return Ok(());
        }
        graph.validate_values(&values)?;
        options.validate_sensors(&graph)
    };
    owner_controls(ui, owner, project, validate(binding).is_ok(), |ui| {
        binding_fields(ui, slots, binding, &options);
    });
    validate(binding)
}

fn prefab_fields(
    ui: &mut egui::Ui,
    project: &Project,
    prefab: &str,
    slots: &BehaviorGraphSlots,
    binding: &mut BehaviorGraphBinding,
) {
    for (slot, phases) in &slots.sensors {
        let choices = project.behavior_graph_prefab_sensors(prefab, phases);
        let required = phases
            .iter()
            .copied()
            .map(phase_label)
            .collect::<Vec<_>>()
            .join(", ");
        match choices {
            Ok(choices) => {
                ui.push_id(("sensor", slot), |ui| {
                    choose_target(
                        ui,
                        &format!("{slot} ({required})"),
                        slot,
                        &mut binding.sensors,
                        choices
                            .iter()
                            .map(|(id, name)| (id.as_str(), name.as_str())),
                    );
                });
            }
            Err(error) => {
                ui.weak(format!("{error:#}"));
            }
        }
    }
    for (slot, expected) in &slots.variables {
        ui.push_id(("variable", slot), |ui| {
            property_row(ui, &format!("{slot} ({})", expected.type_label()), |ui, label| {
                let target = binding.variables.entry(slot.clone()).or_default();
                ui.add(egui::TextEdit::singleline(target).hint_text("Gameplay variable name"))
                    .labelled_by(label)
                    .on_hover_text("Use the variable name in scenes that place this prefab, or a game/ variable.");
            });
        });
    }
}

fn owner_controls(
    ui: &mut egui::Ui,
    owner: &BehaviorGraphOwner,
    project: &Project,
    ready: bool,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let label = owner_label(owner, project);
    egui::CollapsingHeader::new(label)
        .id_salt(format!("{owner:?}"))
        .default_open(!ready)
        .show(ui, contents);
}

fn owner_scene(owner: &BehaviorGraphOwner) -> Option<&str> {
    match owner {
        BehaviorGraphOwner::SceneEntity { scene, .. }
        | BehaviorGraphOwner::SceneOverride { scene, .. }
        | BehaviorGraphOwner::RecipeGenerated { scene, .. } => Some(scene),
        BehaviorGraphOwner::PrefabEntity { .. } => None,
    }
}

fn owner_label(owner: &BehaviorGraphOwner, project: &Project) -> String {
    let scene = owner_scene(owner)
        .and_then(|id| project.scene_index(Some(id)).ok())
        .map(|index| &project.scenes[index]);
    let title = scene.map_or("", |scene| scene.title.as_str());
    match owner {
        BehaviorGraphOwner::SceneEntity { entity, .. } => {
            let name = scene
                .and_then(|scene| scene.entities())
                .and_then(|scene| scene.entities.iter().find(|row| row.id == *entity))
                .map_or(entity.as_str(), |row| row.name.as_str());
            format!("{title} / {name}")
        }
        BehaviorGraphOwner::SceneOverride { anchor, source, .. } => {
            format!("{title} / {anchor} / {source} (instance)")
        }
        BehaviorGraphOwner::RecipeGenerated { anchor, source, .. } => {
            format!("{title} / {anchor} / {source} (recipe)")
        }
        BehaviorGraphOwner::PrefabEntity { prefab, entity } => {
            format!("Prefab {prefab} / {entity}")
        }
    }
}
