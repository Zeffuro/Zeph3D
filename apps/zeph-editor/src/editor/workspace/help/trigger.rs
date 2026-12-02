use eframe::egui;

use super::{Editor, scene_entities};

#[derive(Clone, Copy)]
pub(super) enum Availability {
    SceneSettings,
    Choose,
    Open,
    Busy,
}

impl Availability {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::SceneSettings => "Open Scene Settings",
            _ => "Open Trigger events",
        }
    }

    pub(super) fn can_open(self) -> bool {
        matches!(self, Self::SceneSettings | Self::Open)
    }
}

#[derive(Default)]
pub(super) struct Choice {
    scene: String,
    entity: Option<String>,
}

impl Choice {
    pub(super) fn take(&mut self) -> Option<String> {
        self.entity.take()
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, editor: &Editor) -> Availability {
        if self.scene != editor.selected {
            self.scene.clone_from(&editor.selected);
            self.entity = None;
        }
        if editor.play.active() || editor.session.has_active_transaction() {
            ui.weak("Stop Play or finish the active edit to open Trigger events.");
            return Availability::Busy;
        }
        let scene = scene_entities(&editor.session, &editor.selected);
        let triggers = scene
            .map(|scene| editor.entities.selectable_triggers(scene))
            .unwrap_or_default();
        if triggers.is_empty() {
            self.entity = None;
            ui.weak("Select an entity in the Hierarchy and add Box Trigger 3D, or unlock an existing trigger.");
            return Availability::SceneSettings;
        }
        if !triggers
            .iter()
            .any(|trigger| Some(&trigger.id) == self.entity.as_ref())
        {
            self.entity = if let [only] = triggers.as_slice() {
                Some(only.id.clone())
            } else if editor.entities.selection_count() == 1 {
                editor
                    .entities
                    .selected()
                    .filter(|id| triggers.iter().any(|trigger| trigger.id == *id))
                    .map(str::to_owned)
            } else {
                None
            };
        }
        egui::ComboBox::from_id_salt("workflow-trigger")
            .selected_text(
                triggers
                    .iter()
                    .find(|trigger| Some(&trigger.id) == self.entity.as_ref())
                    .map_or("Choose a trigger", |trigger| trigger.name.as_str()),
            )
            .show_ui(ui, |ui| {
                for trigger in triggers {
                    ui.selectable_value(&mut self.entity, Some(trigger.id.clone()), &trigger.name)
                        .on_hover_text(&trigger.id);
                }
            });
        if self.entity.is_some() {
            Availability::Open
        } else {
            Availability::Choose
        }
    }
}
