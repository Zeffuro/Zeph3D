use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    sync::Arc,
};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_editor::extensions::{ComponentWidgetContext, Contribution, ContributionRole};
use zeph_render::BEHAVIOR_STATE_MACHINE_ID;
use zeph_render::components::{
    ANIMATION_STATE_MACHINE_ID, CHARACTER_MOTOR_3D_ID, ComponentDescriptor, ComponentField,
    ComponentFieldKind, ComponentRecord, ComponentValue, LUAU_SCRIPT_ID, MOVEMENT_TRAIL_ID,
    OUTLINE_ID, PROJECTED_DECAL_ID, SPRITE_ANIMATION_ID, WASM_SCRIPT_ID, descriptors,
};
use zeph_render::editing::{EditCommand, EntityPropertyEdit};
use zeph_render::script_properties::ScriptValue;
use zeph_render::{PrefabProperty, Project};

use crate::editor::{
    assets::{AssetBrowser, BrowserKind},
    character::model_facing,
    script_properties_ui::{self, Reference},
    workbench_inspector::{
        PropertyAction, PropertyRowOptions, PropertyRowOrigin, property_number_text,
        property_row_with,
    },
};

use super::number_drag::{self, DragSample, NumberDrag, NumberField};
use super::{
    InspectorAssets, InspectorEdit, InspectorMode, MIXED, SelectionView, matches_filter, section,
    trigger_connections,
};

fn has_visual_controls(type_id: &str) -> bool {
    matches!(
        type_id,
        ANIMATION_STATE_MACHINE_ID
            | SPRITE_ANIMATION_ID
            | zeph_render::components::PROJECT_SHADER_ID
    )
}

mod color_fields;
pub(super) mod physics_2d;
pub(super) mod physics_3d;
mod picker;
mod references;
mod script;

pub(super) use picker::add_button_width;
use references::{ReferencePicker, ReferenceSource};

#[derive(Default)]
pub(super) struct ComponentInspector {
    add_query: String,
    invalid: Option<(FieldKey, NumberError)>,
    finished_number: Option<FieldKey>,
    references: ReferencePicker,
    script_name: String,
    luau_properties: script_properties_ui::Inspector,
    rust_properties: script_properties_ui::Inspector,
    sensor_connections: trigger_connections::Draft,
}

type FieldKey = (&'static str, &'static str);

struct ComponentControls<'a> {
    project: Option<&'a Project>,
    project_root: Option<&'a std::path::Path>,
    mode: InspectorMode,
    drag: &'a mut Option<NumberDrag>,
    mesh_assets: &'a Arc<[AssetId]>,
    script_assets: Option<&'a Arc<[AssetId]>>,
    plugin_assets: Option<&'a Arc<[AssetId]>>,
    asset_browser: Option<&'a AssetBrowser>,
}

impl ComponentControls<'_> {
    fn idle(&self) -> bool {
        self.mode == InspectorMode::Idle && self.drag.is_none()
    }
}

struct NumberSettings {
    range: RangeInclusive<f32>,
    units: &'static str,
    label: egui::Id,
    help: Option<&'static str>,
    origin: Option<PropertyRowOrigin>,
    integer: bool,
}

enum NumberInput {
    Apply(f32),
    Drag(DragSample),
}

#[derive(Clone, Copy)]
enum NumberError {
    NotFinite,
    OutsideRange,
    NotInteger,
}

struct AttachedComponent<'a> {
    descriptor: &'static ComponentDescriptor,
    origin: Option<PropertyRowOrigin>,
    records: Vec<&'a ComponentRecord>,
    blocked: bool,
    show_all: bool,
    widget: Option<&'static Contribution>,
    script_source: Option<AssetId>,
    fault: Option<&'a str>,
    sensor_events: bool,
}

fn is_script(id: &str) -> bool {
    matches!(id, LUAU_SCRIPT_ID | WASM_SCRIPT_ID)
}

fn matches_name(filter: &str, name: &str) -> bool {
    matches_filter(filter, &[name])
}

fn matches_type(filter: &str, descriptor: &ComponentDescriptor) -> bool {
    matches_filter(filter, &[descriptor.label, descriptor.id, "component"])
}

fn matches_field(filter: &str, descriptor: &ComponentDescriptor, field: &ComponentField) -> bool {
    let alias = match (descriptor.id, field.id) {
        (LUAU_SCRIPT_ID, "source") => "create edit open script",
        (WASM_SCRIPT_ID, "source") => "create edit open rust script build module",
        (CHARACTER_MOTOR_3D_ID, "height") => "capsule box",
        (OUTLINE_ID | MOVEMENT_TRAIL_ID, "red" | "green" | "blue") => {
            "color colour rgb hsv hsl hex"
        }
        _ => "",
    };
    matches_filter(
        filter,
        &[
            descriptor.label,
            descriptor.id,
            field.label,
            field.id,
            alias,
        ],
    )
}

impl ComponentInspector {
    pub(super) fn clear_invalid(&mut self) {
        self.invalid = None;
        self.luau_properties.clear_draft();
        self.rust_properties.clear_draft();
        self.sensor_connections = Default::default();
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        filter: &str,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
        mode: InspectorMode,
        drag: &mut Option<NumberDrag>,
    ) -> Option<InspectorEdit> {
        let mut controls = ComponentControls {
            project: assets.project,
            project_root: assets.project_root,
            mode,
            drag,
            mesh_assets: assets.meshes,
            script_assets: assets.scripts,
            plugin_assets: assets.plugins,
            asset_browser: assets.script_details.as_ref().map(|details| details.assets),
        };
        if selection.entities.len() != 1 || !physics_2d::is_sensor(selection.active) {
            self.sensor_connections = Default::default();
        }
        for (component, inspector) in [
            (LUAU_SCRIPT_ID, &mut self.luau_properties),
            (WASM_SCRIPT_ID, &mut self.rust_properties),
        ] {
            let source = script::declared_source(selection, component).ok().flatten();
            let context = assets.script_details.as_ref().zip(assets.project_root);
            if let Some(((details, root), source)) = context.zip(source.as_ref()) {
                inspector.refresh(root, source, details.assets);
                if !controls.idle() || !ui.is_enabled() {
                    inspector.clear_draft();
                }
            } else {
                inspector.clear();
            }
        }
        let mut command = None;
        for descriptor in descriptors().iter().filter(|descriptor| {
            !has_visual_controls(descriptor.id) && descriptor.id != BEHAVIOR_STATE_MACHINE_ID
        }) {
            let show_all = matches_type(filter, descriptor);
            let widget = assets
                .extensions
                .and_then(|registry| registry.component_widget(descriptor.id))
                .filter(|widget| show_all || matches_name(filter, widget.label));
            let field_match = descriptor
                .fields
                .iter()
                .any(|field| matches_field(filter, descriptor, field));
            let fault = assets
                .script_details
                .as_ref()
                .and_then(|details| match descriptor.id {
                    LUAU_SCRIPT_ID => details.luau_fault,
                    WASM_SCRIPT_ID => details.wasm_fault,
                    _ => None,
                });
            let script_properties_match = self
                .script_properties(descriptor.id)
                .zip(selection.active.components.get(descriptor.id))
                .is_some_and(|(inspector, record)| {
                    inspector.matches(record, selection.entities.len() == 1, |labels| {
                        matches_filter(filter, labels)
                    })
                })
                || (is_script(descriptor.id)
                    && matches_filter(filter, &[descriptor.label, "Script Properties"]));
            let sensor_events = physics_2d::matches_trigger_events(
                selection,
                descriptor.id,
                descriptor.label,
                filter,
            );
            let show_attached = show_all
                || field_match
                || (descriptor.id == CHARACTER_MOTOR_3D_ID
                    && (matches_name(filter, crate::editor::character::capsule_fit::LABEL)
                        || matches_filter(
                            filter,
                            &[model_facing::LABEL, "model facing visual yaw"],
                        )))
                || widget.is_some()
                || script_properties_match
                || sensor_events
                || (fault.is_some()
                    && matches_filter(filter, &[descriptor.label, "runtime error fault"]));
            if !show_attached {
                continue;
            }

            let mut attached = Vec::new();
            let mut blocked = false;
            for entity in &selection.entities {
                if let Some(record) = entity.components.get(descriptor.id) {
                    if record.descriptor().is_some() {
                        attached.push(record);
                    } else {
                        blocked = true;
                    }
                }
            }
            if attached.is_empty() {
                continue;
            }
            let component = AttachedComponent {
                descriptor,
                origin: selection
                    .origins(&PrefabProperty::Component {
                        component: descriptor.id.into(),
                    })
                    .row(),
                records: attached,
                blocked,
                show_all,
                widget,
                script_source: match descriptor.id {
                    LUAU_SCRIPT_ID | WASM_SCRIPT_ID
                        if descriptor.id == LUAU_SCRIPT_ID || cfg!(feature = "wasm") =>
                    {
                        script::source(selection, descriptor.id)
                    }
                    _ => None,
                },
                fault,
                sensor_events,
            };
            let edit = ui
                .push_id(descriptor.id, |ui| {
                    if is_script(descriptor.id) {
                        return script::section(
                            ui,
                            descriptor.label,
                            !filter.is_empty(),
                            component.fault,
                            |ui, header| {
                                if header {
                                    let rust = descriptor.id == WASM_SCRIPT_ID;
                                    script::actions(
                                        ui,
                                        &mut self.script_name,
                                        script::Actions {
                                            source: component
                                                .script_source
                                                .as_ref()
                                                .filter(|_| controls.project_root.is_some()),
                                            editable: controls.idle(),
                                            create: if rust {
                                                controls.plugin_assets.is_some()
                                            } else {
                                                controls.script_assets.is_some()
                                            },
                                            create_conflict: script::assignment_conflict(
                                                selection,
                                                descriptor.id,
                                            ),
                                            rust,
                                        },
                                    )
                                } else {
                                    self.attached(ui, filter, selection, &component, &mut controls)
                                }
                            },
                        );
                    }
                    section(ui, filter, descriptor.label, |ui| {
                        self.attached(ui, filter, selection, &component, &mut controls)
                    })
                })
                .inner;
            command = edit.or(command);
        }
        let removed: BTreeSet<_> = selection
            .layers
            .iter()
            .flat_map(|layer| layer.removed_components())
            .collect();
        for component in removed {
            let label = descriptors()
                .iter()
                .find(|schema| schema.id == component)
                .map_or(component, |schema| schema.label);
            if !matches_filter(filter, &["removed prefab component", label, component]) {
                continue;
            }
            if selection.entities.iter().any(|entity| {
                entity
                    .components
                    .get(component)
                    .is_some_and(|record| record.descriptor().is_some())
            }) {
                continue;
            }
            let (_, revert) = selection.prefab_row(
                ui,
                label,
                PrefabProperty::Component {
                    component: component.into(),
                },
                "Restore the removed component from the prefab.",
                controls.idle(),
                |ui, label| {
                    ui.label("Removed").labelled_by(label);
                },
            );
            command = revert.map(InspectorEdit::Apply).or(command);
        }
        unavailable(ui, filter, selection);
        command
    }

    fn attached(
        &mut self,
        ui: &mut egui::Ui,
        filter: &str,
        selection: &SelectionView<'_>,
        component: &AttachedComponent<'_>,
        controls: &mut ComponentControls<'_>,
    ) -> Option<InspectorEdit> {
        let descriptor = component.descriptor;
        if let Some(revert) = selection.prefab_component_row(ui, descriptor.id, controls.idle()) {
            return Some(InspectorEdit::Apply(revert));
        }
        let unavailable = "An unavailable version uses this component ID.";
        let partial = component.records.len() != selection.entities.len();
        if partial {
            let conflict = add_conflict(selection, descriptor.id);
            ui.label(format!(
                "Attached to {} of {} selected entities",
                component.records.len(),
                selection.entities.len()
            ));
            if ui
                .add_enabled(
                    controls.idle() && !component.blocked && conflict.is_none(),
                    egui::Button::new("Add to Selection"),
                )
                .on_disabled_hover_text(conflict.unwrap_or(unavailable))
                .clicked()
            {
                return Some(InspectorEdit::Apply(presence_edit(
                    selection,
                    descriptor.id,
                    true,
                )));
            }
        }
        if is_script(descriptor.id)
            && (component.show_all
                || matches_filter(filter, &[descriptor.label, "Script Properties"]))
            && let Err(reason) = script::declared_source(selection, descriptor.id)
        {
            ui.weak(reason);
        }
        if partial {
            return None;
        }
        let motor_shapes =
            (descriptor.id == CHARACTER_MOTOR_3D_ID).then(|| physics_3d::motor_shapes(selection));
        if motor_shapes.is_some()
            && selection.entities.len() == 1
            && !component.blocked
            && (component.show_all
                || matches_filter(filter, &[model_facing::LABEL, "model facing visual yaw"]))
            && let Some(commands) = ui
                .add_enabled_ui(controls.idle(), |ui| {
                    model_facing::show(
                        ui,
                        selection.scene,
                        selection.authored,
                        &selection.active.id,
                    )
                })
                .inner
        {
            return Some(InspectorEdit::ApplyVisuals(commands));
        }
        if motor_shapes.is_some_and(|(capsule, _)| capsule)
            && selection.entities.len() == 1
            && !component.blocked
            && (component.show_all
                || matches_filter(
                    filter,
                    &[
                        "capsule",
                        "feet offset",
                        crate::editor::character::capsule_fit::LABEL,
                    ],
                ))
            && let Some(visual) = ui
                .add_enabled_ui(controls.idle(), |ui| {
                    crate::editor::character::capsule_fit::choose_visual(
                        ui,
                        selection.authored,
                        &selection.active.id,
                    )
                })
                .inner
        {
            return Some(InspectorEdit::FitMotorCapsule {
                actor: selection.active.id.clone(),
                visual: visual.to_owned(),
            });
        }
        if component.show_all
            && selection.entities.len() == 1
            && let Some(hint) = physics_2d::hint(selection.active, descriptor.id)
                .or_else(|| physics_3d::hint(selection.active, descriptor.id))
                .or_else(|| {
                    (descriptor.id == zeph_render::components::OUTLINE_ID).then(|| match &selection
                        .active
                        .visual
                    {
                        Some(zeph_render::EntityVisual::Sprite { .. }) => {
                            "Width is measured in source texels."
                        }
                        Some(zeph_render::EntityVisual::Skinned { asset, .. }) => controls
                            .project
                            .and_then(|project| project.skinned_outline_unavailable(asset))
                            .unwrap_or("Width follows the animated model's scale."),
                        _ => "Mesh width follows object scale. Use a closed opaque mesh.",
                    })
                })
        {
            ui.weak(hint);
        }
        if let Some(fault) = component.fault {
            ui.add(
                egui::Label::new(egui::RichText::new(fault).color(ui.visuals().error_fg_color))
                    .truncate(),
            )
            .on_hover_text(fault)
            .on_disabled_hover_text(fault);
        }
        let mut edit = component.widget.and_then(|widget| {
            let ContributionRole::ComponentWidget {
                schema_version,
                draw,
                ..
            } = widget.role
            else {
                return None;
            };
            if component
                .records
                .iter()
                .any(|record| record.version() != schema_version)
            {
                return None;
            }
            let active = selection.active.components.get(descriptor.id)?;
            let idle = controls.idle();
            let fields = ui
                .push_id(widget.id, |ui| {
                    ui.add_enabled_ui(idle, |ui| {
                        draw(
                            ui,
                            ComponentWidgetContext {
                                active,
                                selected: &component.records,
                            },
                        )
                    })
                    .inner
                })
                .inner;
            fields.filter(|_| idle).map(|fields| {
                InspectorEdit::Apply(selection.edit(EntityPropertyEdit::ComponentFields {
                    component: descriptor.id.to_owned(),
                    fields,
                }))
            })
        });
        for field in descriptor.fields {
            if let Some((capsule, box_shape)) = motor_shapes
                && match field.id {
                    "radius" => !capsule,
                    "width" | "depth" => !box_shape,
                    _ => false,
                }
            {
                continue;
            }
            if matches!(descriptor.id, OUTLINE_ID | MOVEMENT_TRAIL_ID)
                && matches!(field.id, "red" | "green" | "blue")
            {
                if field.id == "red"
                    && (component.show_all
                        || descriptor.fields.iter().any(|f| {
                            matches!(f.id, "red" | "green" | "blue")
                                && matches_field(filter, descriptor, f)
                        }))
                {
                    edit = color_fields::show(ui, selection, component, controls.idle()).or(edit);
                }
                continue;
            }
            if descriptor.id == zeph_render::components::OUTLINE_ID
                && field.id == "pixelated"
                && selection.entities.iter().any(|entity| {
                    matches!(
                        entity.visual,
                        Some(
                            zeph_render::EntityVisual::Cube
                                | zeph_render::EntityVisual::Mesh { .. }
                                | zeph_render::EntityVisual::Skinned { .. }
                        )
                    )
                })
            {
                continue;
            }
            if (component.show_all || matches_field(filter, descriptor, field))
                && component.records.iter().all(|record| {
                    record
                        .field_descriptor(field.id)
                        .is_some_and(|versioned| versioned.kind == field.kind)
                })
            {
                let value = ui
                    .push_id(field.id, |ui| {
                        self.field(ui, component, field, selection, controls)
                    })
                    .inner;
                edit = value.or(edit);
            }
        }
        if component.sensor_events {
            edit = physics_2d::trigger_events(
                &mut self.sensor_connections,
                ui,
                selection,
                controls.project,
                controls.asset_browser,
                filter,
                controls.idle(),
            )
            .or(edit);
        }
        let inspector = match descriptor.id {
            LUAU_SCRIPT_ID => Some(&mut self.luau_properties),
            WASM_SCRIPT_ID => Some(&mut self.rust_properties),
            _ => None,
        };
        if let Some(inspector) = inspector
            && let Some(record) = selection.active.components.get(descriptor.id)
            && let Some((property, value)) = inspector.show(
                ui,
                script_properties_ui::Records {
                    active: record,
                    selected: &component.records,
                },
                controls.idle(),
                component.origin,
                |labels| component.show_all || matches_filter(filter, labels),
                |ui, reference, label, mixed| match reference {
                    Reference::Entity(active) => self
                        .references
                        .script_entity(ui, selection, (active, mixed), label)
                        .map(ScriptValue::Entity),
                    Reference::Asset(kind, active) => self
                        .references
                        .script_asset(
                            ui,
                            controls.asset_browser?,
                            controls.project_root,
                            kind,
                            (active, mixed),
                            label,
                        )
                        .map(ScriptValue::Asset),
                    Reference::Prefab(active) => self
                        .references
                        .script_prefab(
                            ui,
                            controls.project?.prefabs(),
                            controls.project_root,
                            (active, mixed),
                            label,
                        )
                        .map(ScriptValue::Prefab),
                },
            )
        {
            edit = Some(InspectorEdit::Apply(selection.edit(
                EntityPropertyEdit::Component {
                    component: descriptor.id.to_owned(),
                    property,
                    value,
                },
            )));
        }
        edit
    }

    fn script_properties(&self, component: &str) -> Option<&script_properties_ui::Inspector> {
        match component {
            LUAU_SCRIPT_ID => Some(&self.luau_properties),
            WASM_SCRIPT_ID => Some(&self.rust_properties),
            _ => None,
        }
    }

    fn field(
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
                    let mut value = !mixed && current;
                    let label_clicked = row_label.clicked();
                    if label_clicked {
                        value = !value;
                    }
                    let mut checkbox = ui
                        .add_enabled(
                            controls.idle() && toggle_conflict.is_none(),
                            egui::Checkbox::new(&mut value, "")
                                .indeterminate(mixed && !label_clicked),
                        )
                        .labelled_by(label_id);
                    if let Some(reason) = toggle_conflict {
                        checkbox = checkbox.on_disabled_hover_text(reason);
                    }
                    let checkbox = if mixed {
                        checkbox.on_hover_text("Mixed values")
                    } else {
                        checkbox
                    };
                    (controls.idle()
                        && toggle_conflict.is_none()
                        && (checkbox.changed() || label_clicked))
                        .then(|| InspectorEdit::Apply(command(Some(ComponentValue::Bool(value)))))
                }
                (
                    kind @ (ComponentFieldKind::Number { .. } | ComponentFieldKind::Integer { .. }),
                    ComponentValue::Number(current),
                ) => {
                    let (range, units, integer) = match kind {
                        ComponentFieldKind::Number { min, max, units } => (min..=max, units, false),
                        ComponentFieldKind::Integer { min, max } => {
                            (f32::from(min)..=f32::from(max), "", true)
                        }
                        _ => unreachable!(),
                    };
                    let settings = NumberSettings {
                        range,
                        units,
                        label: label_id,
                        help,
                        origin: component.origin,
                        integer,
                    };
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
        let (edit, reset) = property_row_with(
            ui,
            field.label,
            PropertyRowOptions {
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
            let message = match (error, field.kind) {
                (NumberError::OutsideRange, ComponentFieldKind::Number { min, max, .. }) => {
                    format!("Enter a number between {min} and {max}")
                }
                (NumberError::OutsideRange, ComponentFieldKind::Integer { min, max }) => {
                    format!("Enter a whole number between {min} and {max}")
                }
                (NumberError::NotInteger, _) => "Enter a whole number".to_owned(),
                _ => "Enter a finite number".to_owned(),
            };
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        None
    }

    fn number(
        &mut self,
        ui: &mut egui::Ui,
        key: FieldKey,
        current: f32,
        mixed: bool,
        settings: NumberSettings,
        controls: &mut ComponentControls<'_>,
    ) -> Option<NumberInput> {
        let NumberSettings {
            range,
            units,
            label,
            help,
            origin,
            integer,
        } = settings;
        let field = NumberField::Component(key.0, key.1);
        let editing = controls.drag.filter(|drag| drag.field == field);
        let idle = controls.idle();
        let mut value = editing.map_or(current, |drag| drag.value);
        if integer {
            value = value.round();
        }
        let parsed = Cell::new(None);
        let show_mixed = mixed && editing.is_none();
        let formatter = ui.style().number_formatter.clone();
        let speed = if integer { 1.0 } else { 0.05 };
        let numeric_range = f64::from(*range.start())..=f64::from(*range.end());
        let mut widget = egui::DragValue::new(&mut value)
            .speed(speed)
            .range(numeric_range.clone())
            .update_while_editing(false)
            .custom_formatter(|value, precision| {
                if show_mixed && value as f32 == current {
                    MIXED.to_owned()
                } else {
                    property_number_text(&formatter, value, precision, Some(&numeric_range))
                }
            })
            .custom_parser(|text| {
                let text = text.trim();
                if text == MIXED {
                    return None;
                }
                let result = text
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .ok_or(NumberError::NotFinite)
                    .and_then(|value| {
                        numeric_range
                            .contains(&value)
                            .then_some(value)
                            .ok_or(NumberError::OutsideRange)
                    })
                    .and_then(|value| {
                        (!integer || value.fract() == 0.0)
                            .then_some(value)
                            .ok_or(NumberError::NotInteger)
                    });
                parsed.set(Some(result));
                result.ok()
            });
        if !units.is_empty() {
            widget = widget.suffix(format!(" {units}"));
        }
        if integer {
            widget = widget.max_decimals(0);
        }
        let response = ui
            .add_enabled(idle || editing.is_some(), widget)
            .labelled_by(label);
        if help.is_some() || !units.is_empty() || origin.is_some() {
            ui.ctx().accesskit_node_builder(response.id, |node| {
                let unit_help = (!units.is_empty()).then(|| format!("Units: {units}."));
                let origin_help = origin.map(|origin| origin.label_and_help().1);
                let mut description = String::new();
                for part in [help, unit_help.as_deref(), origin_help]
                    .into_iter()
                    .flatten()
                {
                    if !description.is_empty() {
                        description.push(' ');
                    }
                    description.push_str(part);
                }
                node.set_description(description);
            });
        }
        let response = if show_mixed {
            response.on_hover_text(format!("Mixed values (active: {current})"))
        } else {
            response
        };
        // egui can report the same focus loss on two consecutive passes.
        if response.lost_focus() {
            let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
            if self.finished_number == Some(key) {
                return None;
            }
            if cancelled || parsed.get().is_some() {
                self.finished_number = Some(key);
            }
            if cancelled {
                return None;
            }
        } else if self.finished_number == Some(key) {
            self.finished_number = None;
        }
        if let Some(sample) = number_drag::sample(
            controls.drag,
            field,
            current,
            ui,
            &response,
            speed,
            range.clone(),
        ) {
            return Some(NumberInput::Drag(sample));
        }
        if !idle || response.dragged() || response.drag_stopped() {
            return None;
        }
        if let Some(result) = parsed.get() {
            return match result {
                Ok(value) => {
                    if self.invalid.is_some_and(|(invalid, _)| invalid == key) {
                        self.invalid = None;
                    }
                    let value = value as f32;
                    (mixed || value != current).then_some(NumberInput::Apply(value))
                }
                Err(error) => {
                    self.invalid = Some((key, error));
                    None
                }
            };
        }
        let value = value.clamp(*range.start(), *range.end());
        (value != current).then_some(NumberInput::Apply(value))
    }
}

fn presence_edit(selection: &SelectionView<'_>, id: &str, present: bool) -> EditCommand {
    selection.edit(EntityPropertyEdit::ComponentPresence {
        component: id.to_owned(),
        present,
    })
}

pub(super) fn add_conflict(selection: &SelectionView<'_>, id: &str) -> Option<&'static str> {
    physics_3d::add_conflict(selection, id)
        .or_else(|| physics_2d::add_conflict(selection, id))
        .or_else(|| script::add_conflict(selection, id))
}

fn unavailable(ui: &mut egui::Ui, filter: &str, selection: &SelectionView<'_>) {
    let mut groups = BTreeMap::<_, (BTreeSet<_>, bool)>::new();
    for record in selection
        .entities
        .iter()
        .flat_map(|entity| entity.components.iter())
        .filter(|record| record.descriptor().is_none())
    {
        if matches_name(filter, record.id()) || matches_name(filter, "unavailable components") {
            let (versions, required) = groups.entry(record.id()).or_default();
            versions.insert(record.version());
            *required |= record.required();
        }
    }
    if groups.is_empty() {
        return;
    }
    super::property_section(
        ui,
        "Unavailable Components",
        true,
        !filter.is_empty(),
        |ui| {
            for (id, (versions, required)) in groups {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(id);
                    for version in versions {
                        ui.label(format!("v{version}"));
                    }
                    if required {
                        ui.label("Required for Play and export");
                    }
                });
            }
        },
    );
}
