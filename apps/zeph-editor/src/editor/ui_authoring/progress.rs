use eframe::egui;
use zeph_render::{GameplayValue, Project, Scene};
use zeph_ui::{FillDirection, ProgressBar};

use super::inspector::WidgetInputs;
use crate::editor::workbench_inspector::property_row;

pub(super) fn controls(
    ui: &mut egui::Ui,
    project: &Project,
    scene: &Scene,
    bar: &mut ProgressBar,
    inputs: &mut WidgetInputs<'_>,
) {
    let project_default = project
        .default_runtime_ui_id()
        .is_some_and(|id| scene.runtime_ui_id() == Some(id));
    let entities = if project_default {
        None
    } else {
        scene.entities()
    };
    let variables = project.gameplay_variables_for(entities);
    property_row(ui, "Value", |ui, row| {
        egui::ComboBox::from_id_salt("progress-variable")
            .selected_text(bar.variable.as_deref().unwrap_or("Static"))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(bar.variable.is_none(), "Static")
                    .clicked()
                {
                    bar.variable = None;
                }
                for (name, value) in variables.iter() {
                    if matches!(value, GameplayValue::Integer(_) | GameplayValue::Number(_))
                        && ui
                            .selectable_label(bar.variable.as_ref() == Some(name), name)
                            .clicked()
                    {
                        bar.variable = Some(name.clone());
                    }
                }
            })
            .response
            .labelled_by(row)
            .on_hover_text(if project_default {
                "Project Default UI can use an Integer or Number from Project Settings."
            } else {
                "Bind to an Integer or Number from Scene Settings or Project Settings."
            });
    });
    let value_label = if bar.variable.is_some() {
        "Design preview"
    } else {
        "Static value"
    };
    for (label, field) in [
        ("Minimum", &mut bar.min),
        ("Maximum", &mut bar.max),
        (value_label, &mut bar.value),
    ] {
        property_row(ui, label, |ui, _| {
            inputs.number_f64(ui, egui::DragValue::new(field).speed(1.0));
        });
    }
    let directions = [
        (FillDirection::LeftToRight, "Left to right"),
        (FillDirection::RightToLeft, "Right to left"),
        (FillDirection::BottomToTop, "Bottom to top"),
        (FillDirection::TopToBottom, "Top to bottom"),
    ];
    let current = directions
        .iter()
        .find(|(value, _)| *value == bar.direction)
        .unwrap()
        .1;
    property_row(ui, "Direction", |ui, row| {
        egui::ComboBox::from_id_salt("progress-direction")
            .selected_text(current)
            .show_ui(ui, |ui| {
                for (value, label) in directions {
                    ui.selectable_value(&mut bar.direction, value, label);
                }
            })
            .response
            .labelled_by(row);
    });
    for (label, color) in [("Fill", &mut bar.fill), ("Track", &mut bar.track)] {
        property_row(ui, label, |ui, row| {
            let mut picked = *color;
            if ui
                .color_edit_button_rgb(&mut picked)
                .labelled_by(row)
                .changed()
            {
                *color = picked;
            }
        });
    }
}
