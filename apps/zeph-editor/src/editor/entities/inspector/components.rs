use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    sync::Arc,
};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_editor::extensions::{ComponentWidgetContext, Contribution, ContributionRole};
use zeph_render::components::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord, ComponentValue,
    descriptors,
};
use zeph_render::editing::{EditCommand, EntityPropertyEdit};

use super::number_drag::{self, DragSample, NumberDrag, NumberField};
use super::{InspectorAssets, InspectorEdit, InspectorMode, MIXED, SelectionView, section};

mod references;

use references::{ReferencePicker, ReferenceSource};

#[derive(Default)]
pub(super) struct ComponentInspector {
    invalid: Option<(FieldKey, NumberError)>,
    references: ReferencePicker,
}

type FieldKey = (&'static str, &'static str);

struct ComponentControls<'a> {
    mode: InspectorMode,
    drag: &'a mut Option<NumberDrag>,
    mesh_assets: &'a Arc<[AssetId]>,
}

impl ComponentControls<'_> {
    fn idle(&self) -> bool {
        self.mode == InspectorMode::Idle && self.drag.is_none()
    }
}

struct NumberSettings {
    range: RangeInclusive<f32>,
    units: &'static str,
}

enum NumberInput {
    Apply(f32),
    Drag(DragSample),
}

#[derive(Clone, Copy)]
enum NumberError {
    NotFinite,
    OutsideRange,
}

struct AttachedComponent<'a> {
    descriptor: &'static ComponentDescriptor,
    records: Vec<&'a ComponentRecord>,
    blocked: bool,
    show_all: bool,
    widget: Option<&'static Contribution>,
}

fn matches_name(filter: &str, name: &str) -> bool {
    filter.is_empty() || name.to_ascii_lowercase().contains(filter)
}

fn matches_type(filter: &str, descriptor: &ComponentDescriptor) -> bool {
    matches_name(filter, descriptor.label) || matches_name(filter, descriptor.id)
}

fn matches_field(filter: &str, field: &ComponentField) -> bool {
    matches_name(filter, field.label) || matches_name(filter, field.id)
}

impl ComponentInspector {
    pub(super) fn clear_invalid(&mut self) {
        self.invalid = None;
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
            mode,
            drag,
            mesh_assets: assets.meshes,
        };
        let mut command = None;
        let mut available = Vec::new();
        for descriptor in descriptors() {
            let show_all = matches_type(filter, descriptor) || matches_name(filter, "component");
            let widget = assets
                .extensions
                .and_then(|registry| registry.component_widget(descriptor.id))
                .filter(|widget| show_all || matches_name(filter, widget.label));
            let field_match = descriptor
                .fields
                .iter()
                .any(|field| matches_field(filter, field));
            let show_attached = show_all
                || field_match
                || widget.is_some()
                || matches_name(filter, "remove component");
            let show_available = show_all || field_match || matches_name(filter, "add component");
            if !show_attached && !show_available {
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
                if show_available && !blocked {
                    available.push(descriptor);
                }
                continue;
            }
            if show_attached || (show_available && attached.len() != selection.entities.len()) {
                let component = AttachedComponent {
                    descriptor,
                    records: attached,
                    blocked,
                    show_all,
                    widget,
                };
                let edit = ui
                    .push_id(descriptor.id, |ui| {
                        section(ui, descriptor.label, |ui| {
                            self.attached(ui, filter, selection, component, &mut controls)
                        })
                    })
                    .inner;
                command = edit.or(command);
            }
        }
        if !available.is_empty() {
            let edit = section(ui, "Add Component", |ui| {
                for descriptor in available {
                    if ui
                        .add_enabled(controls.idle(), egui::Button::new(descriptor.label))
                        .clicked()
                    {
                        return Some(InspectorEdit::Apply(presence_edit(
                            selection,
                            descriptor.id,
                            true,
                        )));
                    }
                }
                None
            });
            command = edit.or(command);
        }
        unavailable(ui, filter, selection, !controls.idle())
            .map(InspectorEdit::Apply)
            .or(command)
    }

    fn attached(
        &mut self,
        ui: &mut egui::Ui,
        filter: &str,
        selection: &SelectionView<'_>,
        component: AttachedComponent<'_>,
        controls: &mut ComponentControls<'_>,
    ) -> Option<InspectorEdit> {
        let descriptor = component.descriptor;
        let unavailable = "An unavailable version uses this component ID.";
        let partial = component.records.len() != selection.entities.len();
        if partial {
            ui.label(format!(
                "Attached to {} of {} selected entities",
                component.records.len(),
                selection.entities.len()
            ));
            if ui
                .add_enabled(
                    controls.idle() && !component.blocked,
                    egui::Button::new("Add to Selection"),
                )
                .on_disabled_hover_text(unavailable)
                .clicked()
            {
                return Some(InspectorEdit::Apply(presence_edit(
                    selection,
                    descriptor.id,
                    true,
                )));
            }
        }
        if ui
            .add_enabled(
                controls.idle() && !component.blocked,
                egui::Button::new("Remove Component").small(),
            )
            .on_disabled_hover_text(unavailable)
            .clicked()
        {
            return Some(InspectorEdit::Apply(presence_edit(
                selection,
                descriptor.id,
                false,
            )));
        }
        if partial {
            return None;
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
            if component.show_all || matches_field(filter, field) {
                let value = ui
                    .push_id(field.id, |ui| {
                        self.field(ui, &component, field, selection, controls)
                    })
                    .inner;
                edit = value.or(edit);
            }
        }
        edit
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
        let property = |value| EntityPropertyEdit::Component {
            component: descriptor.id.to_owned(),
            property: field.id.to_owned(),
            value,
        };
        let command = |value| selection.edit(property(value));
        let (edit, reset) = ui
            .horizontal_wrapped(|ui| {
                let edit = match (field.kind, current) {
                    (ComponentFieldKind::Bool, ComponentValue::Bool(current)) => {
                        let mut value = !mixed && current;
                        let checkbox = ui.add_enabled(
                            controls.idle(),
                            egui::Checkbox::new(&mut value, field.label).indeterminate(mixed),
                        );
                        let checkbox = if mixed {
                            checkbox.on_hover_text("Mixed values")
                        } else {
                            checkbox
                        };
                        (controls.idle() && checkbox.changed()).then(|| {
                            InspectorEdit::Apply(command(Some(ComponentValue::Bool(value))))
                        })
                    }
                    (
                        ComponentFieldKind::Number { min, max, units },
                        ComponentValue::Number(current),
                    ) => {
                        ui.label(field.label);
                        let settings = NumberSettings {
                            range: min..=max,
                            units,
                        };
                        self.number(ui, key, current, mixed, settings, controls)
                            .map(|input| match input {
                                NumberInput::Apply(value) => InspectorEdit::Apply(command(Some(
                                    ComponentValue::Number(value),
                                ))),
                                NumberInput::Drag(sample) => sample
                                    .edit(|value| property(Some(ComponentValue::Number(value)))),
                            })
                    }
                    (
                        kind @ (ComponentFieldKind::Asset { .. } | ComponentFieldKind::Entity),
                        current @ (ComponentValue::Unset | ComponentValue::Reference(_)),
                    ) => {
                        let source = match kind {
                            ComponentFieldKind::Asset { namespace } => ReferenceSource::Asset {
                                namespace,
                                meshes: controls.mesh_assets,
                            },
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
                        ui.label(field.label);
                        ui.add_enabled_ui(controls.idle(), |ui| {
                            self.references.choose(ui, label, active, source)
                        })
                        .inner
                        .map(|id| {
                            InspectorEdit::Apply(command(Some(ComponentValue::Reference(id))))
                        })
                    }
                    _ => None,
                };
                let reset = ui
                    .add_enabled(
                        controls.idle() && can_reset,
                        egui::Button::new("Default").small(),
                    )
                    .on_hover_text(format!("Reset {} to its default", field.label))
                    .clicked();
                (edit, reset)
            })
            .inner;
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
        let NumberSettings { range, units } = settings;
        let field = NumberField::Component(key.0, key.1);
        let editing = controls.drag.filter(|drag| drag.field == field);
        let idle = controls.idle();
        let mut value = editing.map_or(current, |drag| drag.value);
        let parsed = Cell::new(None);
        let show_mixed = mixed && editing.is_none();
        let formatter = ui.style().number_formatter.clone();
        let numeric_range = f64::from(*range.start())..=f64::from(*range.end());
        let mut widget = egui::DragValue::new(&mut value)
            .speed(0.05)
            .range(numeric_range.clone())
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
                    });
                parsed.set(Some(result));
                result.ok()
            });
        if !units.is_empty() {
            widget = widget.suffix(format!(" {units}"));
        }
        let response = ui.add_enabled(idle || editing.is_some(), widget);
        let response = if show_mixed {
            response.on_hover_text(format!("Mixed values · active value {current}"))
        } else {
            response
        };
        if let Some(sample) = number_drag::sample(
            controls.drag,
            field,
            current,
            ui,
            &response,
            0.05,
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

fn unavailable(
    ui: &mut egui::Ui,
    filter: &str,
    selection: &SelectionView<'_>,
    previewing: bool,
) -> Option<EditCommand> {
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
        return None;
    }
    section(ui, "Unavailable Components", |ui| {
        for (id, (versions, required)) in groups {
            let all_attached = selection
                .entities
                .iter()
                .all(|entity| entity.components.get(id).is_some());
            let remove = ui
                .horizontal_wrapped(|ui| {
                    ui.monospace(id);
                    for version in versions {
                        ui.label(format!("v{version}"));
                    }
                    if required {
                        ui.label("Required for Play and export");
                    }
                    ui.add_enabled(
                        !previewing && all_attached,
                        egui::Button::new("Remove Unavailable Component").small(),
                    )
                    .on_hover_text("Remove this component ID from every selected entity, including other versions.")
                    .on_disabled_hover_text("Select entities that all have this component ID.")
                    .clicked()
                })
                .inner;
            if remove {
                return Some(presence_edit(selection, id, false));
            }
        }
        None
    })
}
