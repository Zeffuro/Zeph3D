use std::collections::BTreeMap;

use eframe::egui;
use zeph_render::{
    GameplayNumber, GameplayNumberOperation as NumberOp, GameplayValue,
    GameplayValueAction as Action, MAX_GAMEPLAY_TEXT_BYTES,
};

use super::assets::AssetBrowser;

mod items;
mod variables;

pub(super) fn choose_variable(
    ui: &mut egui::Ui,
    choices: &BTreeMap<String, GameplayValue>,
    name: &mut String,
    action: &mut Action,
) -> egui::Response {
    egui::ComboBox::from_id_salt("gameplay-variable")
        .selected_text(name.as_str())
        .show_ui(ui, |ui| {
            for (choice, initial) in choices {
                if ui
                    .selectable_label(
                        *name == *choice,
                        format!("{choice} ({})", initial.type_label()),
                    )
                    .clicked()
                    && name.as_str() != choice
                {
                    name.clone_from(choice);
                    *action = Action::Set {
                        value: initial.clone(),
                    };
                }
            }
        })
        .response
}

pub(super) fn choose_action(
    ui: &mut egui::Ui,
    action: &mut Action,
    initial: &GameplayValue,
) -> Option<egui::Response> {
    let operations = match initial {
        GameplayValue::Integer(_) => [
            Action::AddInteger { amount: 1 },
            Action::SubtractInteger { amount: 1 },
            Action::MultiplyInteger { factor: 2 },
            Action::DivideInteger { divisor: 2 },
        ],
        GameplayValue::Number(_) => [
            (NumberOp::Add, GameplayNumber::ONE),
            (NumberOp::Subtract, GameplayNumber::ONE),
            (NumberOp::Multiply, GameplayNumber::TWO),
            (NumberOp::Divide, GameplayNumber::TWO),
        ]
        .map(|(operation, operand)| Action::Number { operation, operand }),
        _ => {
            ui.label("Set");
            return None;
        }
    };
    let response = egui::ComboBox::from_id_salt("gameplay-operation")
        .selected_text(operation_label(action))
        .show_ui(ui, |ui| {
            for choice in std::iter::once(Action::Set {
                value: initial.clone(),
            })
            .chain(operations)
            {
                let label = operation_label(&choice);
                let selected = operation_label(action) == label;
                if ui.selectable_label(selected, label).clicked() && !selected {
                    *action = choice;
                }
            }
        })
        .response;
    Some(response)
}

fn operation_label(action: &Action) -> &'static str {
    operation_labels(action).0
}

fn operation_labels(action: &Action) -> (&'static str, &'static str) {
    match action {
        Action::Set { .. } => ("Set", "Value"),
        Action::AddInteger { .. }
        | Action::Number {
            operation: NumberOp::Add,
            ..
        } => ("Add", "Amount"),
        Action::SubtractInteger { .. }
        | Action::Number {
            operation: NumberOp::Subtract,
            ..
        } => ("Subtract", "Amount"),
        Action::MultiplyInteger { .. }
        | Action::Number {
            operation: NumberOp::Multiply,
            ..
        } => ("Multiply", "Factor"),
        Action::DivideInteger { .. }
        | Action::Number {
            operation: NumberOp::Divide,
            ..
        } => ("Divide", "Divisor"),
    }
}

pub(super) fn action_value_label(action: &Action) -> &'static str {
    operation_labels(action).1
}

pub(super) fn action_value_field(
    ui: &mut egui::Ui,
    action: &mut Action,
    assets: Option<&AssetBrowser>,
) -> egui::Response {
    let response = match action {
        Action::Set { value } => value_field_with_assets(ui, value, assets),
        Action::AddInteger { amount }
        | Action::SubtractInteger { amount }
        | Action::MultiplyInteger { factor: amount }
        | Action::DivideInteger { divisor: amount } => {
            ui.add(egui::DragValue::new(amount).speed(1.0))
        }
        Action::Number { operand, .. } => number_field(ui, operand),
    };
    if matches!(action, Action::DivideInteger { divisor: 0 })
        || matches!(
            action,
            Action::Number { operation: NumberOp::Divide, operand } if operand.get() == 0.0
        )
    {
        ui.colored_label(ui.visuals().error_fg_color, "Divisor must be nonzero");
    }
    response
}

fn number_field(ui: &mut egui::Ui, number: &mut GameplayNumber) -> egui::Response {
    let mut value = number.get();
    let response = ui.add_sized(
        [86.0, ui.spacing().interact_size.y],
        egui::DragValue::new(&mut value).speed(0.1),
    );
    if response.changed()
        && let Ok(value) = GameplayNumber::try_from(value)
    {
        *number = value;
    }
    response
}

pub(super) fn value_field(ui: &mut egui::Ui, value: &mut GameplayValue) -> egui::Response {
    value_field_with_assets(ui, value, None)
}

fn value_field_with_assets(
    ui: &mut egui::Ui,
    value: &mut GameplayValue,
    assets: Option<&AssetBrowser>,
) -> egui::Response {
    match value {
        GameplayValue::Integer(value) => ui.add_sized(
            [86.0, ui.spacing().interact_size.y],
            egui::DragValue::new(value).speed(1.0),
        ),
        GameplayValue::Number(value) => number_field(ui, value),
        GameplayValue::Toggle(value) => ui.checkbox(value, "On"),
        GameplayValue::Text(value) => ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(140.0)
                .char_limit(MAX_GAMEPLAY_TEXT_BYTES)
                .hint_text("Text"),
        ),
        GameplayValue::Items(value) => items::field(ui, value, assets),
    }
}
