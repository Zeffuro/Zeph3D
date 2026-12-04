use super::{
    AttachedComponent, ComponentValue, EntityPropertyEdit, InspectorEdit, SelectionView, egui,
};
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
    let fields = ui
        .horizontal(|ui| {
            ui.label(if mixed { "Color (mixed)" } else { "Color" });
            let entities = selection.entities.iter().map(|e| &e.id).collect::<Vec<_>>();
            let color = ui
                .push_id((selection.scene, entities, id), |ui| {
                    ui.add_enabled_ui(idle, |ui| crate::editor::color::pick(ui, original))
                        .inner
                })
                .inner;
            if ui
                .add_enabled(idle && authored, egui::Button::new("Default").small())
                .on_hover_text("Reset color")
                .clicked()
            {
                Some(CHANNELS.map(|key| (key.to_owned(), None)))
            } else {
                color.map(|rgb| {
                    std::array::from_fn(|i| {
                        (CHANNELS[i].to_owned(), Some(ComponentValue::Number(rgb[i])))
                    })
                })
            }
        })
        .inner?;
    Some(InspectorEdit::Apply(selection.edit(
        EntityPropertyEdit::ComponentFields {
            component: id.into(),
            fields: fields.into_iter().collect(),
        },
    )))
}
