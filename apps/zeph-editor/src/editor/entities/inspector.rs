use std::{path::Path, sync::Arc};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_editor::extensions::Registry;
use zeph_render::components::{ANIMATION_STATE_MACHINE_ID, BOX_COLLIDER_3D_ID, RIGID_BODY_3D_ID};
use zeph_render::editing::{EditCommand, EntityPropertyEdit, ReparentMode};
use zeph_render::{
    BEHAVIOR_STATE_MACHINE_ID, Entity, EntityScene, MaterialLibrary, PrefabProperty,
    PrefabPropertyLayer, Project,
};

use super::{DragUpdate, EntityEditor, InspectorEdit, InspectorMode, Tree};
use crate::editor::{
    assets::AssetBrowser,
    workbench_inspector::{
        inspector_identity, inspector_toolbar, matches_property_filter as matches_filter,
        property_row, property_section,
    },
};

mod behavior_machine;
mod components;
mod number_drag;
mod provenance;
mod remove_component;
#[cfg(test)]
mod tests;
mod transform;
mod trigger_connections;
mod visual;

use number_drag::NumberDrag;
use transform::AxisField;

const MIXED: &str = "—";
const RIGID_BODY_3D_LABEL: &str = "Rigid Body 3D";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum StateMachine {
    Gameplay,
    Animation,
}

impl StateMachine {
    pub(in crate::editor) fn label(self) -> &'static str {
        match self {
            Self::Gameplay => "Gameplay State Machine",
            Self::Animation => "Animation State Machine",
        }
    }

    fn component(self) -> &'static str {
        match self {
            Self::Gameplay => BEHAVIOR_STATE_MACHINE_ID,
            Self::Animation => ANIMATION_STATE_MACHINE_ID,
        }
    }
}

pub(in crate::editor) enum StateMachineTarget {
    Add,
    Existing,
}

pub(in crate::editor) enum RigidBody3dTarget {
    Add,
    Existing {
        shape_conflict: Option<&'static str>,
    },
}

#[derive(Default)]
pub(super) struct Inspector {
    filter: String,
    visual: visual::VisualInspector,
    components: components::ComponentInspector,
    add_component_query: Option<&'static str>,
    behavior: behavior_machine::Inspector,
    triggers: trigger_connections::Draft,
    drag: Option<NumberDrag>,
    block_drag_until_release: bool,
    primary_press_frame: Option<u64>,
    invalid_number: Option<AxisField>,
}

pub(in crate::editor) struct InspectorAssets<'a> {
    pub project: Option<&'a Project>,
    pub project_root: Option<&'a Path>,
    pub meshes: &'a Arc<[AssetId]>,
    pub textures: Option<&'a Arc<[AssetId]>>,
    pub previews: Option<&'a AssetBrowser>,
    pub scripts: Option<&'a Arc<[AssetId]>>,
    pub plugins: Option<&'a Arc<[AssetId]>>,
    pub script_details: Option<ScriptDetails<'a>>,
    pub materials: &'a MaterialLibrary,
    pub animation: Option<AnimationAssets<'a>>,
    pub extensions: Option<&'a Registry>,
}

pub(in crate::editor) struct ScriptDetails<'a> {
    pub assets: &'a AssetBrowser,
    pub luau_fault: Option<&'a str>,
    pub wasm_fault: Option<&'a str>,
}

pub(in crate::editor) struct AnimationAssets<'a> {
    pub catalog: &'a Arc<[AssetId]>,
    pub project: &'a Project,
    pub revision: u64,
    pub playing: bool,
}

struct SelectionView<'a> {
    scene: &'a str,
    entity_drag_scope: Arc<()>,
    authored: &'a EntityScene,
    tree: &'a Tree,
    active: &'a Entity,
    entities: Vec<&'a Entity>,
    layers: Vec<PrefabPropertyLayer<'a>>,
    linked: bool,
}

impl<'a> SelectionView<'a> {
    fn new(
        scene: &'a str,
        authored: &'a EntityScene,
        active: &'a Entity,
        tree: &'a Tree,
        selected: &[String],
    ) -> Option<Self> {
        let entities = selected
            .iter()
            .map(|id| tree.entity(authored, id))
            .collect::<Option<Vec<_>>>()?;
        let layers = match entities.as_slice() {
            [entity] => vec![authored.prefab_property_layer(&entity.id)],
            _ => authored.prefab_property_layers(entities.iter().map(|entity| entity.id.as_str())),
        };
        Some(Self {
            scene,
            entity_drag_scope: Arc::clone(&tree.drag_scope),
            authored,
            tree,
            active,
            entities,
            layers,
            linked: authored.prefab_member(&active.id).is_some(),
        })
    }

    fn entity(&self, id: &str) -> Option<&'a Entity> {
        self.tree.entity(self.authored, id)
    }

    fn rigid_body_activation_conflict(&self, entity: &'a Entity) -> Option<&'static str> {
        let descendants = self
            .tree
            .descendants(&entity.id)
            .map(|index| &self.authored.entities[index]);
        self.authored
            .rigid_body_3d_activation_conflict(entity, |id| self.entity(id), descendants)
    }

    fn edit(&self, property: EntityPropertyEdit) -> EditCommand {
        EditCommand::SetEntityProperty {
            scene: self.scene.to_owned(),
            entities: self
                .entities
                .iter()
                .map(|entity| entity.id.clone())
                .collect(),
            property,
        }
    }

    fn is_mixed<T: PartialEq>(&self, get: impl Fn(&'a Entity) -> T) -> bool {
        let current = get(self.active);
        self.entities.iter().any(|entity| get(entity) != current)
    }
}

impl EntityEditor {
    pub(in crate::editor) fn drag_scope(&self) -> Arc<()> {
        Arc::clone(&self.tree.drag_scope)
    }

    pub(in crate::editor) fn discard_state_machine_drafts(&mut self) {
        self.inspector.visual.discard_animation_machine_draft();
        self.inspector.behavior = Default::default();
    }

    pub(in crate::editor) fn reveal_trigger_events(&mut self) {
        self.inspector.filter.clear();
        self.inspector.triggers.reveal();
    }

    pub(in crate::editor) fn state_machine_target(
        &self,
        machine: StateMachine,
        scene_id: &str,
        scene: &EntityScene,
        project: &Project,
    ) -> Result<StateMachineTarget, &'static str> {
        let selection_hint = match machine {
            StateMachine::Gameplay => "Select one entity in the Hierarchy.",
            StateMachine::Animation => {
                "Select one skinned visual or animated Sprite in the Hierarchy."
            }
        };
        let id = self
            .selected()
            .filter(|_| self.selection_count() == 1 && self.scene_id.as_deref() == Some(scene_id))
            .ok_or(selection_hint)?;
        let entity = self.tree.entity(scene, id).ok_or(selection_hint)?;
        if let Some(record) = entity.components.get(machine.component()) {
            return if record.descriptor().is_some() {
                Ok(StateMachineTarget::Existing)
            } else {
                Err("This entity already has an unavailable version of this component.")
            };
        }
        if machine == StateMachine::Animation {
            let selection = SelectionView::new(
                scene_id,
                scene,
                entity,
                &self.tree,
                &self.draft.as_ref().ok_or(selection_hint)?.selection,
            )
            .ok_or(selection_hint)?;
            visual::machine_start(&selection, Some(project))?;
        }
        Ok(StateMachineTarget::Add)
    }

    pub(in crate::editor) fn reveal_state_machine(&mut self, machine: StateMachine) {
        self.inspector.add_component_query = None;
        self.inspector.filter = machine.label().to_owned();
    }

    pub(in crate::editor) fn open_state_machine_picker(&mut self, machine: StateMachine) {
        self.inspector.filter.clear();
        self.inspector.add_component_query = Some(machine.label());
    }

    pub(in crate::editor) fn rigid_body_3d_target(
        &self,
        scene_id: &str,
        scene: &EntityScene,
    ) -> Result<RigidBody3dTarget, &'static str> {
        let selection_hint = "Select one prop in the Hierarchy, or add a Cube with Add root.";
        let id = self
            .selected()
            .filter(|_| self.selection_count() == 1 && self.scene_id.as_deref() == Some(scene_id))
            .ok_or(selection_hint)?;
        let entity = self.tree.entity(scene, id).ok_or(selection_hint)?;
        let draft = self.draft.as_ref().ok_or(selection_hint)?;
        let selection = SelectionView::new(scene_id, scene, entity, &self.tree, &draft.selection)
            .ok_or(selection_hint)?;
        let components = &entity.components;
        let shape_conflict = if components.has_box_collider_3d() {
            None
        } else if components.get(BOX_COLLIDER_3D_ID).is_some() {
            Some("This entity has an unavailable version of Box Collider 3D.")
        } else {
            components::add_conflict(&selection, BOX_COLLIDER_3D_ID)
                .or_else(|| selection.rigid_body_activation_conflict(entity))
        };
        if components.rigid_body_3d().is_some() {
            return Ok(RigidBody3dTarget::Existing { shape_conflict });
        }
        if components.get(RIGID_BODY_3D_ID).is_some() {
            return Err("This entity has an unavailable version of Rigid Body 3D.");
        }
        if let Some(reason) =
            components::add_conflict(&selection, RIGID_BODY_3D_ID).or(shape_conflict)
        {
            return Err(reason);
        }
        Ok(RigidBody3dTarget::Add)
    }

    pub(in crate::editor) fn open_rigid_body_3d_picker(&mut self) {
        self.inspector.filter.clear();
        self.inspector.add_component_query = Some(RIGID_BODY_3D_LABEL);
    }

    pub(in crate::editor) fn reveal_rigid_body_3d(&mut self) {
        self.inspector.add_component_query = None;
        self.inspector.filter = RIGID_BODY_3D_LABEL.to_owned();
    }

    pub(in crate::editor) fn behavior_graph_target<'a>(
        &self,
        scene: &'a EntityScene,
    ) -> Option<&'a Entity> {
        let id = self.selected().filter(|_| self.selection_count() == 1)?;
        let entity = self.tree.entity(scene, id)?;
        entity
            .components
            .get(BEHAVIOR_STATE_MACHINE_ID)
            .is_none_or(|record| record.descriptor().is_some())
            .then_some(entity)
    }

    pub(in crate::editor) fn assign_behavior_graph(
        &mut self,
        scene: &str,
        entity: &str,
        graph: AssetId,
    ) {
        self.inspector.filter.clear();
        self.inspector.behavior.assign_graph(scene, entity, graph);
    }

    pub fn inspector_header(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
        mode: InspectorMode,
        editable: bool,
        project: Option<&Project>,
    ) -> (bool, Option<EditCommand>) {
        self.ensure_scene(scene_id, scene);
        let Some(active) = self.selected().and_then(|id| self.tree.entity(scene, id)) else {
            return (false, None);
        };
        let count = self.selection_count();
        let summary = (count > 1).then(|| format!("{count} entities selected"));
        inspector_identity(
            ui,
            &active.name,
            &active.id,
            &active.id,
            summary.as_deref(),
            mode != InspectorMode::Idle,
        );
        use crate::editor::workbench_inspector::PropertyState;
        if count == 1
            && let Some(member) = scene.prefab_member(&active.id)
        {
            let overridden = scene.prefab_instances.iter().any(|instance| {
                instance.anchor == member.anchor && instance.overrides.contains_key(&member.source)
            });
            if overridden {
                PropertyState::Override.show(ui);
            } else {
                PropertyState::Inherited.show(ui);
            }
        } else {
            PropertyState::Authored.show(ui);
        }
        let editable = editable && mode == InspectorMode::Idle;
        let selected = self
            .draft
            .as_ref()
            .map_or(&[][..], |draft| draft.selection.as_slice());
        let button_width = components::add_button_width(ui)
            + remove_component::button_width(ui)
            + ui.spacing().item_spacing.x;
        let add_query = if !editable {
            self.inspector.add_component_query = None;
            None
        } else if ui.input(|input| input.focused) {
            self.inspector.add_component_query.take()
        } else {
            None
        };
        let edit = inspector_toolbar(
            ui,
            ("inspector-header", scene_id),
            &mut self.inspector.filter,
            editable,
            button_width,
            |ui| {
                let buttons = |ui: &mut egui::Ui| {
                    ui.push_id((&active.id, selected), |ui| {
                        let selection =
                            || SelectionView::new(scene_id, scene, active, &self.tree, selected);
                        let add = self
                            .inspector
                            .components
                            .picker(ui, editable, project, add_query, selection);
                        let remove = remove_component::show(ui, editable, project, selection);
                        add.or(remove)
                    })
                    .inner
                };
                if ui.available_width() >= button_width {
                    ui.horizontal(buttons).inner
                } else {
                    ui.vertical(buttons).inner
                }
            },
        );
        (true, edit)
    }

    pub fn shows_particle_emitter(&self) -> bool {
        matches_filter(
            &self.inspector.filter.trim().to_ascii_lowercase(),
            &[
                "particle emitter",
                "particles",
                "seed",
                "birth rate",
                "lifetime",
                "live limit",
                "velocity",
                "acceleration",
                "size",
                "color",
            ],
        )
    }

    pub fn searching_properties(&self) -> bool {
        !self.inspector.filter.trim().is_empty()
    }

    pub fn matches_property(&self, labels: &[&str]) -> bool {
        matches_filter(&self.inspector.filter.to_lowercase(), labels)
    }

    pub fn inspector(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
        assets: InspectorAssets<'_>,
        mode: InspectorMode,
    ) -> Option<InspectorEdit> {
        self.ensure_scene(scene_id, scene);
        let (focused, escape, held, pressed) = ui.input(|input| {
            let primary = egui::PointerButton::Primary;
            (
                input.focused,
                input.key_pressed(egui::Key::Escape),
                input.pointer.button_down(primary),
                input.pointer.button_pressed(primary),
            )
        });
        let frame = ui.ctx().cumulative_frame_nr();
        if !held || (pressed && self.inspector.primary_press_frame != Some(frame)) {
            self.inspector.block_drag_until_release = false;
        }
        if pressed {
            self.inspector.primary_press_frame = Some(frame);
        }
        if !focused || escape {
            self.inspector.cancel_drag();
            self.inspector.block_drag_until_release = held;
            self.inspector.invalid_number = None;
        }
        if escape {
            self.inspector.components.clear_invalid();
        }
        if mode == InspectorMode::ExternalPreview {
            self.inspector.cancel_drag();
        }
        let mode = if mode == InspectorMode::Idle
            && (!focused || escape || self.inspector.block_drag_until_release)
        {
            InspectorMode::DragPreview
        } else {
            mode
        };
        let previewing = mode != InspectorMode::Idle;
        let active = self.tree.entity(scene, self.selected()?)?;
        let draft = self.draft.as_mut()?;
        let selection = SelectionView::new(scene_id, scene, active, &self.tree, &draft.selection)?;
        let event = ui
            .push_id((scene_id, &active.id, &draft.selection), |ui| {
                let filter = self.inspector.filter.trim().to_lowercase();
                let editable = !previewing
                    && self.inspector.drag.is_none()
                    && !assets
                        .animation
                        .as_ref()
                        .is_some_and(|assets| assets.playing);
                let mut command =
                    components::physics_2d::movement_setup(ui, &filter, &selection, editable);
                command =
                    components::physics_3d::rigid_body_setup(ui, &filter, &selection, editable)
                        .or(command);

                if transform::matches_transform(&filter) {
                    let transform = section(ui, &filter, "Transform", |ui| {
                        self.inspector
                            .transform(ui, &filter, &selection, &draft.transform, mode)
                    });
                    command = transform.or(command);
                }
                if matches_filter(&filter, &["entity", "name", "parent", "delete"]) {
                    let identity = section(ui, &filter, "Entity", |ui| {
                        ui.add_enabled_ui(!previewing, |ui| {
                            identity(
                                ui,
                                &filter,
                                &selection,
                                &mut draft.name,
                                &self.tree,
                                previewing,
                            )
                        })
                        .inner
                        .map(InspectorEdit::Apply)
                    });
                    command = identity.or(command);
                }
                let visual_fields = visual::Fields::matching(&filter, &selection, &assets);
                if visual_fields.any() {
                    let visual = section(ui, &filter, "Visual", |ui| {
                        ui.add_enabled_ui(!previewing, |ui| {
                            self.inspector.visual.show(
                                ui,
                                &selection,
                                &assets,
                                visual_fields,
                                previewing,
                            )
                        })
                        .inner
                    });
                    command = visual.or(command);
                }
                let components = self
                    .inspector
                    .components
                    .show(
                        ui,
                        &filter,
                        &selection,
                        &assets,
                        mode,
                        &mut self.inspector.drag,
                    )
                    .or(command);
                let behavior = self
                    .inspector
                    .behavior
                    .show(ui, &selection, assets.project, &filter, previewing)
                    .or(components);
                let trigger_match = matches_filter(
                    &filter,
                    &[
                        "trigger",
                        "trigger events",
                        "box trigger 3d",
                        "membership",
                        "connections",
                        "entered",
                        "exited",
                        "interact",
                        "variable",
                        "action",
                    ],
                ) || (selection.active.components.box_trigger_3d().is_some()
                    && matches_filter(
                        &filter,
                        &["actor scope", "scene character controller only"],
                    ))
                    || (selection.active.components.bone_trigger_3d().is_some()
                        && matches_filter(&filter, &["bone trigger 3d", "joint"]));
                let triggers = trigger_match
                    .then(|| {
                        self.inspector.triggers.show(
                            ui,
                            &selection,
                            assets.project,
                            assets
                                .script_details
                                .as_ref()
                                .map(|details| details.assets)
                                .or(assets.previews),
                            &filter,
                            previewing,
                        )
                    })
                    .flatten();
                triggers.or(behavior)
            })
            .inner;
        if !matches!(
            event,
            Some(InspectorEdit::Drag {
                released: false,
                ..
            })
        ) {
            self.inspector.cancel_drag();
        }
        event
    }
}

impl Inspector {
    pub(super) fn clear_edit(&mut self) {
        self.visual.clear_edit();
        self.components = Default::default();
        self.add_component_query = None;
        self.behavior = Default::default();
        self.triggers = Default::default();
        self.cancel_drag();
        self.invalid_number = None;
    }

    pub(super) fn cancel_drag(&mut self) {
        self.block_drag_until_release |= self.drag.take().is_some();
    }
}

fn section<T>(
    ui: &mut egui::Ui,
    filter: &str,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui) -> Option<T>,
) -> Option<T> {
    property_section(ui, title, true, !filter.is_empty(), contents).flatten()
}

fn identity(
    ui: &mut egui::Ui,
    filter: &str,
    selection: &SelectionView<'_>,
    draft_name: &mut String,
    tree: &Tree,
    previewing: bool,
) -> Option<EditCommand> {
    let active = selection.active;
    let mut command = None;
    if matches_filter(filter, &["entity", "name"]) {
        let mixed = selection.is_mixed(|entity| &entity.name);
        let mut preview_name = if previewing && !mixed {
            active.name.clone()
        } else {
            String::new()
        };
        let name = if previewing {
            &mut preview_name
        } else {
            draft_name
        };
        let placeholder = if mixed { "Mixed values" } else { "" };
        let (rename, revert) = selection.prefab_row(
            ui,
            "Name",
            PrefabProperty::Name,
            "Restore the name inherited from the prefab.",
            !previewing,
            |ui, label| {
                ui.vertical(|ui| {
                    let response = ui
                        .add(egui::TextEdit::singleline(name).hint_text(placeholder))
                        .labelled_by(label);
                    let changed = if mixed {
                        !name.is_empty()
                    } else {
                        *name != active.name
                    };
                    let enter = response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    let rename = ui
                        .horizontal(|ui| {
                            let rename = ui
                                .add_enabled(changed, egui::Button::new("Rename"))
                                .clicked();
                            if ui
                                .add_enabled(changed, egui::Button::new("Discard"))
                                .clicked()
                            {
                                if mixed {
                                    name.clear();
                                } else {
                                    name.clone_from(&active.name);
                                }
                            }
                            rename
                        })
                        .inner;
                    (changed && (rename || enter)).then(|| {
                        selection.edit(EntityPropertyEdit::Name {
                            value: name.clone(),
                        })
                    })
                })
                .inner
            },
        );
        command = revert.or(rename);
    }
    if selection.entities.len() == 1 {
        let node = tree.index(&active.id)?;
        if matches_filter(filter, &["entity", "parent"]) {
            let parent = property_row(ui, "Parent", |ui, label| {
                let options = ui.add_enabled_ui(!selection.linked, |ui| {
                    choose_parent(ui, tree, node, active, label)
                });
                options.response.on_disabled_hover_text(
                    "Detach the prefab before reparenting a linked entity.",
                );
                options.inner
            });
            if let Some((parent, mode)) = parent {
                command = Some(EditCommand::ReparentEntity {
                    scene: selection.scene.to_owned(),
                    entity: active.id.clone(),
                    parent,
                    mode,
                });
            }
        }
        if matches_filter(filter, &["entity", "delete"]) {
            let delete = ui
                .add_enabled(
                    !selection.linked && !tree.has_children(node),
                    egui::Button::new("Delete entity"),
                )
                .on_disabled_hover_text(if selection.linked {
                    "Detach the prefab before deleting a linked entity."
                } else {
                    "Move or delete its children first"
                });
            let character = selection.authored.character.as_ref();
            let delete = if character.is_some_and(|config| config.actor == active.id) {
                delete.on_hover_text(
                    "Also removes the entity's Character Controller. Undo restores both.",
                )
            } else if character
                .is_some_and(|config| config.camera_pivot.as_deref() == Some(active.id.as_str()))
            {
                delete.on_hover_text(
                    "Keeps the current camera framing. Undo restores the pivot and its link.",
                )
            } else {
                delete
            };
            if delete.clicked() {
                command = Some(EditCommand::DeleteEntity {
                    scene: selection.scene.to_owned(),
                    entity: active.id.clone(),
                });
            }
        }
    }
    command
}

fn choose_parent(
    ui: &mut egui::Ui,
    tree: &Tree,
    node: usize,
    entity: &Entity,
    label: egui::Id,
) -> Option<(Option<String>, ReparentMode)> {
    let current = entity.parent.as_deref();
    let current_name = tree.parent(node).map_or("Root", |parent| tree.name(parent));
    let mut selected = current;
    egui::ComboBox::from_id_salt("parent")
        .selected_text(current_name)
        .truncate()
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut selected, None, "Root");
            for (candidate, id) in tree.ids().enumerate() {
                if !tree.in_subtree(candidate, node) {
                    ui.selectable_value(&mut selected, Some(id), tree.name(candidate))
                        .on_hover_text(id);
                }
            }
        })
        .response
        .labelled_by(label);
    let mode_id = ui.make_persistent_id("reparent-mode");
    let mut mode = ui
        .data(|data| data.get_temp::<ReparentMode>(mode_id))
        .unwrap_or(ReparentMode::KeepWorld);
    ui.horizontal_wrapped(|ui| {
        let world = ui
            .radio_value(&mut mode, ReparentMode::KeepWorld, "Keep World")
            .on_hover_text("Preserve the world transform when changing the parent.");
        let local = ui
            .radio_value(&mut mode, ReparentMode::KeepLocal, "Keep Local")
            .on_hover_text("Preserve the local transform when changing the parent.");
        if world.changed() || local.changed() {
            ui.data_mut(|data| data.insert_temp(mode_id, mode));
        }
    });
    (selected != current).then(|| (selected.map(str::to_owned), mode))
}
