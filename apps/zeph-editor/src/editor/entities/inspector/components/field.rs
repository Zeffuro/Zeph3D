use eframe::egui;
use zeph_render::components::{
    CHARACTER_MOTOR_3D_ID, ComponentField, ComponentFieldKind, ComponentValue, LUAU_SCRIPT_ID,
    PROJECTED_DECAL_ID, WASM_SCRIPT_ID,
};
use zeph_render::editing::EntityPropertyEdit;

use crate::editor::{
    assets::BrowserKind,
    workbench_inspector::{
        PropertyAction, PropertyRowOptions, property_checkbox, property_row_with,
    },
};

use super::{
    AttachedComponent, ComponentControls, ComponentInspector, InspectorEdit, SelectionView,
    is_script,
    number::{self, NumberInput, NumberSettings},
    references::ReferenceSource,
    script,
};

impl ComponentInspector {
    pub(super) fn field(
        &mut self,
        ui: &mut egui::Ui,
        component: &AttachedComponent<'_>,
        field: &ComponentField,
        selection: &SelectionView<'_>,
        controls: &mut ComponentControls<'_>,
    ) -> Option<InspectorEdit> {
        let descriptor = component.descriptor;
        let key = (descriptor.id, field.id);
        let current = selection.active.components.get(descriptor.id)?.field(field);
        let mixed = component
            .records
            .iter()
            .any(|record| record.field(field) != current);
        let can_reset = component
            .records
            .iter()
            .any(|record| record.has_authored_field(field.id));
        let rust_script = cfg!(feature = "wasm") && key == (WASM_SCRIPT_ID, "source");
        let script_field = key == (LUAU_SCRIPT_ID, "source") || rust_script;
        let source_conflict = if field.id == "source" {
            script::assignment_conflict(selection, descriptor.id)
        } else {
            None
        };
        let enabling_conflict = if field.id == "enabled" {
            script::activation_conflict(selection, descriptor.id)
        } else {
            None
        };
        let toggle_conflict = if mixed || current == ComponentValue::Bool(false) {
            enabling_conflict
        } else {
            None
        };
        let property = |value| EntityPropertyEdit::Component {
            component: descriptor.id.to_owned(),
            property: field.id.to_owned(),
            value,
        };
        let command = |value| selection.edit(property(value));
        let reset_enabled = controls.idle() && can_reset && enabling_conflict.is_none();
        let reset_help = if let Some(reason) = enabling_conflict {
            reason.to_owned()
        } else if !can_reset {
            "Using the component default".into()
        } else if !controls.idle() {
            "Finish the current edit first".into()
        } else if component.origin.is_some() {
            format!("Set {} to its default in this component", field.label)
        } else {
            format!("Reset {} to its default", field.label)
        };
        let toggle_label = matches!(field.kind, ComponentFieldKind::Bool)
            && key != (CHARACTER_MOTOR_3D_ID, "box")
            && controls.idle()
            && toggle_conflict.is_none();
        let help = zeph_render::components::field_description(descriptor.id, field.id);
        let min_value_width = match &current {
            ComponentValue::Number(value) => number::field_width(ui, *value),
            _ => 0.0,
        };
        let value = |ui: &mut egui::Ui, row_label: egui::Response| {
            let label_id = row_label.id;
            match (field.kind, current) {
                (ComponentFieldKind::Bool, ComponentValue::Bool(current))
                    if key == (CHARACTER_MOTOR_3D_ID, "box") =>
                {
                    ui.add_enabled_ui(controls.idle(), |ui| {
                        let (choice, response) = crate::editor::character::motor_shape_picker(
                            ui,
                            (!mixed).then_some(current),
                        );
                        response.labelled_by(label_id);
                        choice
                    })
                    .inner
                    .map(|value| {
                        InspectorEdit::Apply(command(value.then_some(ComponentValue::Bool(true))))
                    })
                }
                (ComponentFieldKind::Bool, ComponentValue::Bool(current)) => {
                    let mut value = current;
                    let mut checkbox = property_checkbox(
                        ui,
                        &row_label,
                        field.label,
                        &mut value,
                        mixed,
                        controls.idle() && toggle_conflict.is_none(),
                    );
                    if let Some(reason) = toggle_conflict {
                        checkbox = checkbox.on_disabled_hover_text(reason);
                    }
                    let checkbox = if mixed {
                        checkbox.on_hover_text("Mixed values")
                    } else {
                        checkbox
                    };
                    (controls.idle() && toggle_conflict.is_none() && checkbox.changed())
                        .then(|| InspectorEdit::Apply(command(Some(ComponentValue::Bool(value)))))
                }
                (
                    kind @ (ComponentFieldKind::Number { .. } | ComponentFieldKind::Integer { .. }),
                    ComponentValue::Number(current),
                ) => {
                    let settings = NumberSettings::new(
                        kind,
                        label_id,
                        help,
                        component.origin,
                        (!reset_enabled).then_some(reset_help.as_str()),
                    );
                    let integer = settings.integer;
                    self.number(ui, key, current, mixed, settings, controls)
                        .map(|input| match input {
                            NumberInput::Apply(value) => {
                                InspectorEdit::Apply(command(Some(ComponentValue::Number(value))))
                            }
                            NumberInput::Drag(sample) => sample.edit(|value| {
                                let value = if integer { value.round() } else { value };
                                property(Some(ComponentValue::Number(value)))
                            }),
                        })
                }
                (
                    kind @ (ComponentFieldKind::Asset { .. } | ComponentFieldKind::Entity),
                    current @ (ComponentValue::Unset | ComponentValue::Reference(_)),
                ) => {
                    let source = match kind {
                        ComponentFieldKind::Asset { namespace: "mesh" } => {
                            ReferenceSource::Mesh(controls.mesh_assets)
                        }
                        ComponentFieldKind::Asset {
                            namespace: "texture",
                        } if key.0 == PROJECTED_DECAL_ID => controls.asset_browser.map_or(
                            ReferenceSource::UnavailableAsset,
                            |assets| {
                                ReferenceSource::Catalog(
                                    if matches!(key.1, "normal" | "orm") {
                                        assets.decal_data_textures()
                                    } else {
                                        assets.decal_textures()
                                    },
                                    BrowserKind::Texture,
                                )
                            },
                        ),
                        ComponentFieldKind::Asset {
                            namespace: "script",
                        } => controls
                            .script_assets
                            .map_or(ReferenceSource::UnavailableAsset, |ids| {
                                ReferenceSource::Catalog(ids, BrowserKind::Script)
                            }),
                        ComponentFieldKind::Asset {
                            namespace: "plugin",
                        } => controls
                            .plugin_assets
                            .map_or(ReferenceSource::UnavailableAsset, |ids| {
                                ReferenceSource::Catalog(ids, BrowserKind::Plugin)
                            }),
                        ComponentFieldKind::Asset { .. } => ReferenceSource::UnavailableAsset,
                        _ => ReferenceSource::Entity(selection),
                    };
                    let active = match &current {
                        ComponentValue::Reference(id) if !mixed => Some(id.as_str()),
                        _ => None,
                    };
                    let label = if mixed {
                        "Mixed values"
                    } else {
                        active.unwrap_or("Unset")
                    };
                    let editable = controls.idle();
                    let mut choose = |ui: &mut egui::Ui| {
                        let picker =
                            ui.add_enabled_ui(editable && source_conflict.is_none(), |ui| {
                                self.references.choose(
                                    ui,
                                    label,
                                    active,
                                    source,
                                    controls.project_root,
                                    Some(label_id),
                                )
                            });
                        if let Some(reason) = source_conflict {
                            picker.response.on_disabled_hover_text(reason);
                        }
                        picker.inner.map(|id| {
                            InspectorEdit::Apply(command(Some(ComponentValue::Reference(id))))
                        })
                    };
                    if script_field && let Some(id) = &component.script_source {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let edit = script::edit_button(
                                ui,
                                editable && controls.project_root.is_some(),
                                id,
                            );
                            let pick = ui
                                .with_layout(
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    choose,
                                )
                                .inner;
                            edit.or(pick)
                        })
                        .inner
                    } else {
                        choose(ui)
                    }
                }
                _ => None,
            }
        };
        let axis_property = (matches!(field.label, "X" | "Y" | "Z")
            && matches!(
                field.kind,
                ComponentFieldKind::Number { .. } | ComponentFieldKind::Integer { .. }
            ))
        .then_some(descriptor.label);
        let (edit, reset) = property_row_with(
            ui,
            field.label,
            PropertyRowOptions {
                min_value_width,
                axis_property,
                help,
                origin: component.origin,
                toggle_label,
                action: Some(PropertyAction {
                    label: if is_script(descriptor.id) {
                        "Reset"
                    } else {
                        "Default"
                    },
                    enabled: reset_enabled,
                    help: &reset_help,
                }),
            },
            value,
        );
        let edit =
            if script_field && selection.entities.len() == 1 && component.script_source.is_none() {
                let available = if rust_script {
                    controls.plugin_assets.is_some()
                } else {
                    controls.script_assets.is_some()
                };
                let action = script::create(
                    ui,
                    &mut self.script_name,
                    controls.idle() && available && source_conflict.is_none(),
                    rust_script,
                    source_conflict,
                )
                .map(|(name, create)| script::create_edit(name, create, rust_script));
                action.or(edit)
            } else {
                edit
            };
        if reset || edit.is_some() {
            if self.invalid.is_some_and(|(invalid, _)| invalid == key) {
                self.invalid = None;
            }
            return if reset {
                Some(InspectorEdit::Apply(command(None)))
            } else {
                edit
            };
        }
        if let Some((invalid, error)) = self.invalid
            && invalid == key
        {
            error.show(ui, field.kind);
        }
        None
    }
}
