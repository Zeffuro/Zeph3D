use super::{
    AttachedComponent, ComponentValue, EntityPropertyEdit, InspectorEdit, SelectionView, egui,
};
use crate::editor::workbench_inspector::{PropertyAction, PropertyRowOptions, property_row_with};
use zeph_render::components::ComponentRecord;

const CHANNELS: [&str; 3] = ["red", "green", "blue"];

fn rgb(record: &ComponentRecord) -> [f32; 3] {
    CHANNELS.map(|id| {
        let field = record.field_descriptor(id).expect("component color field");
        let ComponentValue::Number(value) = record.field(field) else {
            unreachable!("component color channel")
        };
        value
    })
}

pub(super) fn show(
    ui: &mut egui::Ui,
    selection: &SelectionView<'_>,
    component: &AttachedComponent<'_>,
    idle: bool,
) -> Option<InspectorEdit> {
    let id = component.descriptor.id;
    let active = selection.active.components.get(id)?;
    let original = rgb(active);
    let mixed = component.records.iter().any(|r| rgb(r) != original);
    let authored = component
        .records
        .iter()
        .any(|r| CHANNELS.iter().any(|c| r.has_authored_field(c)));
    let (color, reset) = property_row_with(
        ui,
        if mixed { "Color (mixed)" } else { "Color" },
        PropertyRowOptions {
            origin: component.origin,
            action: Some(PropertyAction {
                label: "Default",
                enabled: idle && authored,
                help: if !idle {
                    "Finish the current edit first"
                } else {
                    "Reset color channels to their defaults"
                },
            }),
            ..Default::default()
        },
        |ui, _| {
            let entities = selection.entities.iter().map(|e| &e.id).collect::<Vec<_>>();
            ui.push_id((selection.scene, entities, id), |ui| {
                ui.add_enabled_ui(idle, |ui| crate::editor::color::pick(ui, original))
                    .inner
            })
            .inner
        },
    );
    let fields = if reset {
        CHANNELS.map(|key| (key.to_owned(), None))
    } else {
        let rgb = color?;
        std::array::from_fn(|i| (CHANNELS[i].to_owned(), Some(ComponentValue::Number(rgb[i]))))
    };
    Some(InspectorEdit::Apply(selection.edit(
        EntityPropertyEdit::ComponentFields {
            component: id.into(),
            fields: fields.into_iter().collect(),
        },
    )))
}
