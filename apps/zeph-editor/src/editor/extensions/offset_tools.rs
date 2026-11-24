use eframe::egui;
use zeph_editor::extensions::{ComponentWidgetContext, Contribution, ContributionRole};
use zeph_render::components::{ComponentFieldEdits, VISUAL_OFFSET_ID};

pub(super) const CONTRIBUTION: Contribution = Contribution {
    id: "showcase-tools/offset-tools",
    label: "Offset tools",
    role: ContributionRole::ComponentWidget {
        component: VISUAL_OFFSET_ID,
        schema_version: 1,
        draw,
    },
};

fn draw(ui: &mut egui::Ui, context: ComponentWidgetContext<'_>) -> Option<ComponentFieldEdits> {
    let fields = context.active.descriptor()?.fields;
    let [Some(x), Some(y), Some(z)] =
        ["x", "y", "z"].map(|id| fields.iter().find(|field| field.id == id))
    else {
        return None;
    };
    let axes = [x, y, z];
    let active = axes.map(|field| context.active.field(field));
    let can_reset = context
        .selected
        .iter()
        .any(|record| axes.iter().any(|field| record.has_authored_field(field.id)));
    let mixed = context.selected.iter().any(|record| {
        axes.iter()
            .zip(&active)
            .any(|(field, value)| record.field(field) != *value)
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(can_reset, egui::Button::new("Reset XYZ").small())
            .on_hover_text("Clear the three Visual Offset coordinates")
            .clicked()
        {
            return Some(axes.map(|field| (field.id.to_owned(), None)).into());
        }
        if context.selected.len() > 1
            && ui
                .add_enabled(mixed, egui::Button::new("Match active XYZ").small())
                .on_hover_text(
                    "Copy the active entity's Visual Offset coordinates to the selection",
                )
                .clicked()
        {
            return Some(
                axes.into_iter()
                    .zip(active)
                    .map(|(field, value)| {
                        let value = (value != field.default).then_some(value);
                        (field.id.to_owned(), value)
                    })
                    .collect(),
            );
        }
        None
    })
    .inner
}
