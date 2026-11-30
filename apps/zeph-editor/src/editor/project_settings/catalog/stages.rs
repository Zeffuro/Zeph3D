use eframe::egui;
use zeph_render::{CatalogQuestStage, MAX_QUEST_STAGES};

use super::references::{Targets, reference};
use super::{entry_controls, fresh_entry_id, text};

pub(super) fn edit(ui: &mut egui::Ui, stages: &mut Vec<CatalogQuestStage>, items: Targets<'_>) {
    ui.separator();
    ui.label("Quest stages");
    let count = stages.len();
    let mut action = None;
    for (index, stage) in stages.iter_mut().enumerate() {
        egui::CollapsingHeader::new(&stage.id)
            .id_salt(("quest-stage", index))
            .default_open(stage.objective.is_empty())
            .show(ui, |ui| {
                text(ui, "Stage ID", &mut stage.id, false);
                text(ui, "Stage objective", &mut stage.objective, true);
                text(ui, "Completion signal", &mut stage.signal, false);
                reference(ui, "Required item", &mut stage.required_item, items);
                if let Some(edit) = entry_controls(ui, index, count, "Remove stage") {
                    action = Some(edit);
                }
            });
    }
    if let Some(edit) = action {
        edit.apply(stages);
    }
    if ui
        .add_enabled(
            stages.len() < MAX_QUEST_STAGES,
            egui::Button::new("Add stage"),
        )
        .clicked()
    {
        let id = fresh_entry_id("stage", stages.iter().map(|stage| stage.id.as_str()));
        stages.push(CatalogQuestStage {
            signal: id.clone(),
            id,
            ..Default::default()
        });
    }
}
