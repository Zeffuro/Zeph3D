use eframe::egui;
use zeph_input::ActionName;
use zeph_render::{WorldSelectionSettings, editing::EditCommand};

use super::Editor;

#[derive(Clone, Copy)]
struct Draft {
    original: Option<WorldSelectionSettings>,
    choices: [Option<ActionName>; 3],
}

impl Draft {
    fn new(original: Option<WorldSelectionSettings>) -> Self {
        Self {
            original,
            choices: original.map_or([None; 3], |settings| {
                [
                    Some(settings.next),
                    Some(settings.previous),
                    Some(settings.activate),
                ]
            }),
        }
    }

    fn settings(self) -> Option<WorldSelectionSettings> {
        let [Some(next), Some(previous), Some(activate)] = self.choices else {
            return None;
        };
        Some(WorldSelectionSettings {
            next,
            previous,
            activate,
        })
    }
}

impl Editor {
    pub(super) fn world_selection_settings(
        &mut self,
        ui: &mut egui::Ui,
        current: Option<WorldSelectionSettings>,
    ) {
        let id = ui.make_persistent_id((
            "world-selection-draft",
            self.document.as_ref().map(super::super::Document::path),
            &self.selected,
        ));
        let mut draft = ui
            .data(|data| data.get_temp::<Draft>(id))
            .filter(|draft| draft.original == current)
            .unwrap_or_else(|| Draft::new(current));
        let mut actions: Vec<_> =
            WorldSelectionSettings::gameplay_actions(self.session.project().input_map()).collect();
        actions.sort_unstable();
        for choice in &mut draft.choices {
            *choice = choice.filter(|name| actions.contains(name));
        }

        if actions.len() < 3 {
            ui.label("Bind three named Gameplay actions in the Input Map.");
        }
        let editable = !self.play.active() && !self.session.has_active_transaction();
        ui.add_enabled_ui(editable, |ui| {
            for (index, label) in ["Next", "Previous", "Activate"].into_iter().enumerate() {
                let mut choice = draft.choices[index];
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    egui::ComboBox::from_id_salt((id, index))
                        .selected_text(choice.as_ref().map_or("Unassigned", ActionName::as_str))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut choice, None, "Unassigned");
                            for &name in &actions {
                                let used =
                                    draft.choices.iter().enumerate().any(|(slot, selected)| {
                                        slot != index && *selected == Some(name)
                                    });
                                if !used {
                                    ui.selectable_value(&mut choice, Some(name), name.as_str());
                                }
                            }
                        });
                });
                draft.choices[index] = choice;
            }
            let settings = draft.settings();
            if ui
                .add_enabled(
                    settings.is_some() && settings != current,
                    egui::Button::new("Apply World Selection"),
                )
                .clicked()
            {
                self.execute(EditCommand::SetWorldSelection {
                    scene: self.selected.clone(),
                    settings,
                });
            }
            if current.is_some() && ui.button("Disable World Selection").clicked() {
                self.execute(EditCommand::SetWorldSelection {
                    scene: self.selected.clone(),
                    settings: None,
                });
            }
        });
        ui.data_mut(|data| data.insert_temp(id, draft));
    }
}
