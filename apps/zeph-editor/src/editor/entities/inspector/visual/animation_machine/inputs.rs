use eframe::egui;
use zeph_render::{
    ANIMATION_STATE_FIELD, AnimationCondition, AnimationInputValue, MAX_ANIMATION_INPUTS,
    valid_gameplay_name,
};

use super::{MachineDraft, property_row};

#[derive(Default)]
pub(super) struct NewInput {
    name: String,
    number: bool,
}

impl MachineDraft {
    pub(super) fn input_fields(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Transition inputs")
            .default_open(!self.graph.inputs.is_empty())
            .show(ui, |ui| self.edit_inputs(ui));
    }

    fn edit_inputs(&mut self, ui: &mut egui::Ui) {
        ui.weak("Scripts can set these inputs on individual animated entities.");
        let mut remove = None;
        for (name, value) in &mut self.graph.inputs {
            ui.push_id(name, |ui| {
                property_row(ui, name.as_str(), |ui, label| {
                    value_field(ui, label, value, "Default");
                });
                let used = self.graph.transitions.iter().any(|transition| {
                    std::iter::once(&transition.when)
                        .chain(&transition.also)
                        .any(|condition| {
                            matches!(condition, AnimationCondition::InputEquals { input, .. } if input == name)
                        })
                });
                if ui
                    .add_enabled(!used, egui::Button::new("Remove input"))
                    .on_disabled_hover_text("Change the transitions that use this input first.")
                    .clicked()
                {
                    remove = Some(name.clone());
                }
            });
        }
        if let Some(name) = remove {
            self.graph.inputs.remove(&name);
        }

        property_row(ui, "Input name", |ui, label| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_input.name)
                    .char_limit(64)
                    .hint_text("example: armed"),
            )
            .labelled_by(label);
        });
        property_row(ui, "Input type", |ui, label| {
            egui::ComboBox::from_id_salt("new-input-type")
                .selected_text(if self.new_input.number {
                    "Number"
                } else {
                    "Toggle"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_input.number, false, "Toggle");
                    ui.selectable_value(&mut self.new_input.number, true, "Number");
                })
                .response
                .labelled_by(label);
        });
        let name = self.new_input.name.trim();
        let hint = if self.graph.inputs.len() >= MAX_ANIMATION_INPUTS {
            "The graph has reached its input limit."
        } else if self.graph.inputs.contains_key(name) {
            "This input already exists."
        } else if name == ANIMATION_STATE_FIELD {
            "The name state is reserved for the current state."
        } else if !valid_gameplay_name(name.as_bytes()) {
            "Start with a lowercase letter. Use lowercase letters, digits, underscores or hyphens."
        } else {
            ""
        };
        if ui
            .add_enabled(hint.is_empty(), egui::Button::new("Add input"))
            .on_disabled_hover_text(hint)
            .clicked()
        {
            let value = if self.new_input.number {
                AnimationInputValue::Number(0.0)
            } else {
                AnimationInputValue::Toggle(false)
            };
            self.graph.inputs.insert(name.to_owned(), value);
            self.new_input.name.clear();
        }
    }
}

pub(super) fn value_field(
    ui: &mut egui::Ui,
    label: egui::Id,
    value: &mut AnimationInputValue,
    toggle_label: &str,
) {
    match value {
        AnimationInputValue::Toggle(on) => ui.checkbox(on, toggle_label).labelled_by(label),
        AnimationInputValue::Number(number) => ui
            .add(
                egui::DragValue::new(number)
                    .range(-f32::MAX..=f32::MAX)
                    .speed(0.05)
                    .update_while_editing(false),
            )
            .labelled_by(label),
    };
}
