use eframe::egui;
use zeph_render::{GameplayValue, Project, RuntimeUiMode, Scene};
use zeph_ui::Widget;

use crate::editor::workbench_inspector::property_row;

use super::inspector::WidgetInputs;

pub(super) fn controls(
    ui: &mut egui::Ui,
    project: &Project,
    scene: &Scene,
    widget: &mut Widget,
    inputs: &mut WidgetInputs<'_>,
) {
    let Widget::ItemList {
        rows,
        variable,
        selection,
        filter,
        show_icons,
    } = widget
    else {
        return;
    };
    let entities = (scene.runtime_ui_mode() != RuntimeUiMode::Inherit)
        .then(|| scene.entities())
        .flatten();
    let values = project.gameplay_variables_for(entities);
    variable_picker(
        ui,
        "Items variable",
        variable,
        values.iter().filter_map(|(name, value)| {
            matches!(value, GameplayValue::Items(_)).then_some(name.as_str())
        }),
    );
    variable_picker(
        ui,
        "Selected ID",
        selection,
        values.iter().filter_map(|(name, value)| {
            matches!(value, GameplayValue::Text(_)).then_some(name.as_str())
        }),
    );
    variable_picker(
        ui,
        "Filter variable",
        filter,
        values.iter().filter_map(|(name, value)| {
            matches!(value, GameplayValue::Text(_)).then_some(name.as_str())
        }),
    )
    .on_hover_text("Match part of each item label. An empty Text value shows all items.");
    property_row(ui, "Visible rows", |ui, _| {
        inputs.number(
            ui,
            egui::DragValue::new(rows).range(1..=zeph_ui::MAX_VISIBLE_ITEM_ROWS),
        );
    });
    property_row(ui, "Show item icons", |ui, row| {
        ui.checkbox(show_icons, "").labelled_by(row)
    })
    .on_hover_text("Show the optional textures assigned to individual items in the bound list.");
    if !values
        .values()
        .any(|value| matches!(value, GameplayValue::Items(_)))
    {
        ui.weak("Create an Item list in Project Settings → Game Variables or in Scene Settings.");
    }
}

fn variable_picker<'a>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<String>,
    choices: impl Iterator<Item = &'a str>,
) -> egui::Response {
    property_row(ui, label, |ui, row| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(value.as_deref().unwrap_or("Unbound"))
            .show_ui(ui, |ui| {
                if ui.selectable_label(value.is_none(), "Unbound").clicked() {
                    *value = None;
                }
                for name in choices {
                    if ui
                        .selectable_label(value.as_deref() == Some(name), name)
                        .clicked()
                    {
                        *value = Some(name.into());
                    }
                }
            })
            .response
            .labelled_by(row)
    })
}
