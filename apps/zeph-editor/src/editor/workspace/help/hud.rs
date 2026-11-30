use eframe::egui;
use zeph_ui::WidgetId;

use super::{Editor, scene_entities};
use crate::editor::ui_authoring::WidgetSelection;

#[derive(Clone, Copy)]
pub(super) enum Availability {
    Project,
    Designer,
    Choose,
    Open,
    Busy,
}

impl Availability {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Project => "Open Project",
            Self::Designer => "Open UI Design",
            _ => "Open Gameplay text",
        }
    }

    pub(super) fn can_open(self) -> bool {
        matches!(self, Self::Project | Self::Designer | Self::Open)
    }
}

#[derive(Default)]
pub(super) struct Choice {
    scene: String,
    selection: Option<WidgetSelection>,
}

impl Choice {
    pub(super) fn take(&mut self) -> Option<WidgetSelection> {
        self.selection.take()
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, editor: &Editor) -> Availability {
        if self.scene != editor.selected {
            self.scene.clone_from(&editor.selected);
            self.selection = None;
        }
        if !editor.scene_navigation_enabled() {
            ui.weak("Stop Play or finish the active edit to open Gameplay text.");
            return Availability::Busy;
        }
        if scene_entities(&editor.session, &editor.selected).is_none() {
            self.selection = None;
            ui.weak("Open an editable 3D entity scene to bind a HUD label.");
            return Availability::Project;
        }
        let Some((document, labels)) = editor.workflow_gameplay_labels() else {
            self.selection = None;
            ui.weak("Attach a HUD to the scene in UI Design.");
            return Availability::Designer;
        };
        if labels.is_empty() {
            self.selection = None;
            ui.weak("Add a Label to the HUD to bind a gameplay variable.");
            return Availability::Designer;
        }
        let widget_id = |selection: &WidgetSelection| -> Option<WidgetId> {
            (selection.document == *document
                && labels.iter().any(|(id, _)| *id == selection.widget))
            .then_some(selection.widget)
        };
        let picked = self.selection.as_ref().and_then(widget_id);
        let mut chosen = picked.or_else(|| {
            if let [(only, _)] = labels.as_slice() {
                Some(*only)
            } else {
                editor.selected_ui_widget().and_then(widget_id)
            }
        });
        egui::ComboBox::from_id_salt("workflow-hud-label")
            .height(180.0)
            .selected_text(
                labels
                    .iter()
                    .find(|(id, _)| Some(*id) == chosen)
                    .map_or("Choose a HUD label", |(_, label)| label.as_str()),
            )
            .show_ui(ui, |ui| {
                for (id, label) in &labels {
                    ui.selectable_value(&mut chosen, Some(*id), label);
                }
            });
        self.selection = chosen.map(|widget| WidgetSelection {
            document: document.clone(),
            widget,
        });
        if chosen.is_some() {
            Availability::Open
        } else {
            Availability::Choose
        }
    }
}
