use std::sync::Arc;

use eframe::egui::{self, RichText};
use zeph_asset::AssetId;
use zeph_editor::extensions::Registry;
use zeph_render::editing::{EditCommand, EntityPropertyEdit, ReparentMode};
use zeph_render::{Entity, EntityScene, MaterialLibrary, Project};

use super::{ACCENT, DragUpdate, EntityEditor, InspectorEdit, InspectorMode, Tree};
use crate::editor::theme;

mod components;
mod number_drag;
#[cfg(test)]
mod tests;
mod transform;
mod visual;

use number_drag::NumberDrag;
use transform::AxisField;

const MIXED: &str = "—";

#[derive(Default)]
pub(super) struct Inspector {
    filter: String,
    visual: visual::VisualInspector,
    components: components::ComponentInspector,
    drag: Option<NumberDrag>,
    block_drag_until_release: bool,
    primary_press_frame: Option<u64>,
    invalid_number: Option<AxisField>,
}

pub(in crate::editor) struct InspectorAssets<'a> {
    pub meshes: &'a Arc<[AssetId]>,
    pub materials: &'a MaterialLibrary,
    pub animation: Option<AnimationAssets<'a>>,
    pub extensions: Option<&'a Registry>,
}

pub(in crate::editor) struct AnimationAssets<'a> {
    pub catalog: &'a Arc<[AssetId]>,
    pub project: &'a Project,
    pub revision: u64,
}

struct SelectionView<'a> {
    scene: &'a str,
    authored: &'a EntityScene,
    active: &'a Entity,
    entities: Vec<&'a Entity>,
    linked: bool,
}

impl<'a> SelectionView<'a> {
    fn new(
        scene: &'a str,
        authored: &'a EntityScene,
        active: &'a Entity,
        tree: &Tree,
        selected: &[String],
    ) -> Option<Self> {
        Some(Self {
            scene,
            authored,
            active,
            entities: selected
                .iter()
                .map(|id| tree.entity(authored, id))
                .collect::<Option<_>>()?,
            linked: authored.prefab_member(&active.id).is_some(),
        })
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
    pub fn inspector_header(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
        mode: InspectorMode,
        editable: bool,
    ) -> (bool, Option<EditCommand>) {
        self.ensure_scene(scene_id, scene);
        let Some(active) = self.selected().and_then(|id| self.tree.entity(scene, id)) else {
            return (false, None);
        };
        let name = &active.name;
        ui.add(egui::Label::new(RichText::new(name).heading()).truncate())
            .on_hover_text(name);
        ui.horizontal(|ui| {
            let count = self.selection_count();
            if count > 1 {
                ui.weak(format!("{count} entities selected"))
                    .on_hover_text(&active.id);
            } else {
                ui.add(
                    egui::Label::new(RichText::new(&active.id).monospace().color(ACCENT))
                        .truncate(),
                )
                .on_hover_text(&active.id);
            }
            if mode != InspectorMode::Idle {
                ui.colored_label(theme::EDITING, "Preview");
            }
        });
        let editable = editable && mode == InspectorMode::Idle;
        let selected = self
            .draft
            .as_ref()
            .map_or(&[][..], |draft| draft.selection.as_slice());
        let available = ui.available_width();
        let mut bounds = ui.available_rect_before_wrap();
        let layout = if available >= 240.0 {
            bounds.set_height(ui.spacing().interact_size.y);
            egui::Layout::left_to_right(egui::Align::Center)
        } else {
            egui::Layout::top_down(egui::Align::Min)
        };
        let search_width = if layout.is_horizontal() {
            available - 116.0
        } else {
            available
        };
        let edit = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .id_salt(("inspector-header", scene_id))
                    .max_rect(bounds)
                    .layout(layout),
                |ui| {
                    ui.add_enabled(
                        editable,
                        egui::TextEdit::singleline(&mut self.inspector.filter)
                            .id_salt("inspector-search")
                            .hint_text("Search properties")
                            .desired_width(search_width),
                    );
                    ui.push_id((&active.id, selected), |ui| {
                        self.inspector.components.picker(ui, editable, || {
                            SelectionView::new(scene_id, scene, active, &self.tree, selected)
                        })
                    })
                    .inner
                },
            )
            .inner;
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
                let mut command = None;
                let filter = self.inspector.filter.trim().to_ascii_lowercase();

                if matches_filter(&filter, &["transform", "translation", "rotation", "scale"]) {
                    command = section(ui, "Transform", |ui| {
                        self.inspector
                            .transform(ui, &filter, &selection, &draft.transform, mode)
                    });
                }
                if matches_filter(&filter, &["entity", "name", "parent", "delete"]) {
                    let identity = section(ui, "Entity", |ui| {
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
                if matches_filter(
                    &filter,
                    &[
                        "visual",
                        "cube",
                        "mesh",
                        "asset",
                        "material",
                        "skinned",
                        "animation playback",
                        "clip",
                        "blend weight",
                        "speed",
                        "loop clips",
                        "animation markers",
                        "particle burst",
                    ],
                ) {
                    let visual = section(ui, "Visual", |ui| {
                        ui.add_enabled_ui(!previewing, |ui| {
                            self.inspector
                                .visual
                                .show(ui, &selection, &assets, previewing)
                        })
                        .inner
                    });
                    command = visual.or(command);
                }
                self.inspector
                    .components
                    .show(
                        ui,
                        &filter,
                        &selection,
                        &assets,
                        mode,
                        &mut self.inspector.drag,
                    )
                    .or(command)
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
        self.cancel_drag();
        self.invalid_number = None;
    }

    pub(super) fn cancel_drag(&mut self) {
        self.block_drag_until_release |= self.drag.take().is_some();
    }
}

fn matches_filter(filter: &str, labels: &[&str]) -> bool {
    labels.iter().any(|label| label.contains(filter))
}

fn section<T>(
    ui: &mut egui::Ui,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui) -> Option<T>,
) -> Option<T> {
    let response = egui::CollapsingHeader::new(title)
        .default_open(true)
        .show(ui, contents);
    if response.header_response.changed() {
        return None;
    }
    response.body_returned.flatten()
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
        ui.label("Name");
        let response = ui.add(egui::TextEdit::singleline(name).hint_text(placeholder));
        let changed = if mixed {
            !name.is_empty()
        } else {
            *name != active.name
        };
        let enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let rename = ui
            .horizontal(|ui| {
                let rename = ui
                    .add_enabled(changed, egui::Button::new("Rename"))
                    .clicked();
                if ui
                    .add_enabled(changed, egui::Button::new("Revert"))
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
        if changed && (rename || enter) {
            command = Some(selection.edit(EntityPropertyEdit::Name {
                value: name.clone(),
            }));
        }
    }
    if selection.entities.len() == 1 {
        let node = tree.index(&active.id)?;
        if matches_filter(filter, &["entity", "parent"]) {
            ui.label("Parent");
            let parent = ui.add_enabled_ui(!selection.linked, |ui| {
                choose_parent(ui, tree, node, active)
            });
            parent
                .response
                .on_disabled_hover_text("Detach the prefab before reparenting a linked entity.");
            if let Some((parent, mode)) = parent.inner {
                command = Some(EditCommand::ReparentEntity {
                    scene: selection.scene.to_owned(),
                    entity: active.id.clone(),
                    parent,
                    mode,
                });
            }
        }
        if matches_filter(filter, &["entity", "delete"])
            && ui
                .add_enabled(
                    !selection.linked && !tree.has_children(node),
                    egui::Button::new("Delete entity"),
                )
                .on_disabled_hover_text(if selection.linked {
                    "Detach the prefab before deleting a linked entity."
                } else {
                    "Move or delete its children first"
                })
                .clicked()
        {
            command = Some(EditCommand::DeleteEntity {
                scene: selection.scene.to_owned(),
                entity: active.id.clone(),
            });
        }
    }
    command
}

fn choose_parent(
    ui: &mut egui::Ui,
    tree: &Tree,
    node: usize,
    entity: &Entity,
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
        });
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
