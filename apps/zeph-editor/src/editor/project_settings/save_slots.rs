use eframe::egui;
use zeph_render::{GameplaySaveSettings, Project, editing::EditCommand};

#[derive(Default)]
pub(super) struct Panel {
    committed: Option<GameplaySaveSettings>,
    draft: Option<GameplaySaveSettings>,
}

impl Panel {
    pub(super) fn show(&mut self, ui: &mut egui::Ui, project: &Project) -> Option<EditCommand> {
        if self.committed.as_ref() != project.gameplay_saves() {
            self.committed = project.gameplay_saves().cloned();
            self.draft.clone_from(&self.committed);
        }
        let mut enabled = self.draft.is_some();
        if ui
            .checkbox(&mut enabled, "Enable gameplay save slots")
            .changed()
        {
            self.draft = enabled.then(|| {
                self.committed
                    .clone()
                    .unwrap_or_else(|| GameplaySaveSettings {
                        version: 1,
                        slots: vec!["checkpoint".into()],
                        variables: Vec::new(),
                    })
            });
        }

        let mut complete = true;
        if let Some(settings) = &mut self.draft {
            ui.horizontal(|ui| {
                ui.label("Save version");
                ui.add(egui::DragValue::new(&mut settings.version).range(1..=u32::MAX))
                    .on_hover_text("Change this when a new game version should reject old saves.");
            });

            ui.strong("Slots");
            let mut remove = None;
            for (index, name) in settings.slots.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(name)
                                .hint_text("Slot ID")
                                .char_limit(64),
                        );
                        if ui.small_button("Remove").clicked() {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                settings.slots.remove(index);
            }
            if ui
                .add_enabled(
                    settings.slots.len() < GameplaySaveSettings::MAX_SLOTS,
                    egui::Button::new("Add slot"),
                )
                .clicked()
            {
                settings.slots.push(String::new());
            }

            ui.strong("Saved game variables");
            if project.game_variables().is_empty() {
                ui.weak("Add a Game Variable before enabling save slots.");
            }
            for name in project.game_variables().keys() {
                let mut selected = settings.variables.contains(name);
                if ui.checkbox(&mut selected, name).changed() {
                    if selected {
                        settings.variables.push(name.clone());
                    } else {
                        settings.variables.retain(|variable| variable != name);
                    }
                }
            }
            complete = !settings.variables.is_empty()
                && !settings.slots.is_empty()
                && settings.slots.iter().all(|name| !name.is_empty());
        }
        let changed = self.draft != self.committed;
        ui.horizontal(|ui| {
            let apply = ui
                .add_enabled(changed && complete, egui::Button::new("Apply save slots"))
                .clicked();
            if ui
                .add_enabled(changed, egui::Button::new("Reset"))
                .clicked()
            {
                self.draft.clone_from(&self.committed);
            }
            apply.then(|| EditCommand::SetGameplaySaves {
                settings: self.draft.clone(),
                project_id: project
                    .project_id()
                    .unwrap_or_else(zeph_streamline::Uuid::new_v4),
            })
        })
        .inner
    }
}
