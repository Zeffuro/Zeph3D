use std::{cell::Cell, sync::Arc};

use eframe::egui::{self, RichText};
use zeph_asset::AssetId;
use zeph_editor::extensions::Registry;
use zeph_render::editing::{
    EditCommand, EntityAxis, EntityPropertyEdit, EntityTransformField, PropertyUnits, ReparentMode,
};
use zeph_render::{Entity, EntityScene, EntityTransform, MaterialLibrary, Project};

use super::{ACCENT, DragUpdate, EntityEditor, InspectorEdit, InspectorMode, Tree};

mod components;
mod number_drag;
mod visual;

use number_drag::{NumberDrag, NumberField};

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

#[derive(Clone, Copy, PartialEq, Eq)]
struct AxisField {
    property: EntityTransformField,
    axis: EntityAxis,
}

struct SelectionView<'a> {
    scene: &'a str,
    authored: &'a EntityScene,
    active: &'a Entity,
    entities: Vec<&'a Entity>,
    linked: bool,
}

impl<'a> SelectionView<'a> {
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
        let entities = draft
            .selection
            .iter()
            .map(|id| self.tree.entity(scene, id))
            .collect::<Option<_>>()?;
        let selection = SelectionView {
            scene: scene_id,
            authored: scene,
            active,
            entities,
            linked: scene.prefab_member(&active.id).is_some(),
        };
        let event = ui
            .push_id((scene_id, &active.id, &draft.selection), |ui| {
                let mut command = None;
                if selection.entities.len() == 1 {
                    ui.label(RichText::new(&active.id).monospace().color(ACCENT));
                } else {
                    ui.label(format!("{} entities selected", selection.entities.len()))
                        .on_hover_text(&active.id);
                }
                ui.add_enabled(
                    !previewing,
                    egui::TextEdit::singleline(&mut self.inspector.filter)
                        .hint_text("Filter components"),
                );
                let filter = self.inspector.filter.trim().to_ascii_lowercase();

                if matches_filter(&filter, &["entity", "name", "parent", "delete"]) {
                    command = section(ui, "Entity", |ui| {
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
                if matches_filter(&filter, &["transform", "translation", "rotation", "scale"]) {
                    let transform = section(ui, "Transform", |ui| {
                        self.inspector
                            .transform(ui, &filter, &selection, &draft.transform, mode)
                    });
                    command = transform.or(command);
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

    fn transform(
        &mut self,
        ui: &mut egui::Ui,
        filter: &str,
        selection: &SelectionView<'_>,
        draft: &EntityTransform,
        mode: InspectorMode,
    ) -> Option<InspectorEdit> {
        let mut command = None;
        for property in EntityTransformField::ALL {
            let metadata = property.metadata();
            if !matches_filter(filter, &["transform", &metadata.label.to_ascii_lowercase()]) {
                continue;
            }
            let speed = match metadata.units {
                PropertyUnits::SceneUnits => 0.05,
                PropertyUnits::Degrees => 1.0,
                PropertyUnits::Multiplier => 0.01,
            };
            if metadata.units == PropertyUnits::Degrees {
                ui.label(format!("{} (degrees)", metadata.label));
            } else {
                ui.label(metadata.label);
            }
            for axis in EntityAxis::ALL {
                let field = AxisField { property, axis };
                let edit = ui
                    .push_id((metadata.id, axis.label()), |ui| {
                        self.number(ui, field, speed, selection, draft, mode)
                    })
                    .inner;
                command = edit.or(command);
            }
        }
        command
    }

    fn number(
        &mut self,
        ui: &mut egui::Ui,
        field: AxisField,
        speed: f64,
        selection: &SelectionView<'_>,
        draft: &EntityTransform,
        mode: InspectorMode,
    ) -> Option<InspectorEdit> {
        let current = field.value(&selection.active.transform);
        let mixed = selection.is_mixed(|entity| field.value(&entity.transform).to_bits());
        if mode == InspectorMode::ExternalPreview {
            ui.horizontal(|ui| {
                ui.label(field.axis.label());
                if mixed {
                    ui.label(MIXED)
                        .on_hover_text(format!("Mixed values · active entity {current}"));
                } else {
                    let value = ui
                        .style()
                        .number_formatter
                        .format(f64::from(current), 0..=6);
                    ui.label(value);
                }
            });
            return None;
        }
        let key = NumberField::Transform(field);
        let editing = self.drag.filter(|drag| drag.field == key);
        let original = field.value(draft);
        let idle = mode == InspectorMode::Idle && self.drag.is_none();
        let mut value = editing.map_or(if idle { original } else { current }, |drag| drag.value);
        let parsed = Cell::new(None);
        let default = field.value(&EntityTransform::default());
        let show_mixed = mixed && editing.is_none() && original.to_bits() == current.to_bits();
        let formatter = ui.style().number_formatter.clone();
        let (response, reset) = ui
            .horizontal(|ui| {
                ui.label(field.axis.label());
                let response = ui.add_enabled(
                    idle || editing.is_some(),
                    egui::DragValue::new(&mut value)
                        .speed(speed)
                        .update_while_editing(false)
                        .custom_formatter(|value, precision| {
                            if show_mixed && value as f32 == current {
                                MIXED.to_owned()
                            } else {
                                formatter.format(value, precision)
                            }
                        })
                        .custom_parser(|text| {
                            let text = text.trim();
                            if text == MIXED {
                                return None;
                            }
                            let number = text.parse::<f32>().ok().filter(|value| value.is_finite());
                            parsed.set(Some(number));
                            number.map(f64::from)
                        }),
                );
                let response = if show_mixed {
                    response.on_hover_text(format!("Mixed values · active entity {current}"))
                } else {
                    response
                };
                let reset = ui
                    .add_enabled(
                        idle && (mixed || original.to_bits() != default.to_bits()),
                        egui::Button::new("Default").small(),
                    )
                    .on_hover_text(format!("Reset {} to {default}", field.axis.label()))
                    .clicked();
                (response, reset)
            })
            .inner;

        let property = |value| EntityPropertyEdit::Transform {
            property: field.property,
            axis: field.axis,
            value,
        };
        if let Some(sample) = number_drag::sample(
            &mut self.drag,
            key,
            original,
            ui,
            &response,
            speed,
            -f32::MAX..=f32::MAX,
        ) {
            if self.invalid_number == Some(field) {
                self.invalid_number = None;
            }
            return Some(sample.edit(property));
        }
        if !idle || response.dragged() || response.drag_stopped() {
            return None;
        }

        let submit = ui.input(|input| {
            input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Tab)
        });
        let new_value = if reset {
            Some(default)
        } else if submit && response.lost_focus() {
            if parsed.get() == Some(None) {
                self.invalid_number = Some(field);
            }
            parsed.get().flatten()
        } else if parsed.get().is_none() && value.to_bits() != original.to_bits() {
            Some(value)
        } else {
            None
        };
        if new_value.is_some() && self.invalid_number == Some(field) {
            self.invalid_number = None;
        }
        if self.invalid_number == Some(field) {
            ui.colored_label(ui.visuals().error_fg_color, "Enter a finite number");
        }
        new_value.map(|value| InspectorEdit::Apply(selection.edit(property(value))))
    }
}

impl AxisField {
    fn value(self, transform: &EntityTransform) -> f32 {
        self.property.values(transform)[self.axis.index()]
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
