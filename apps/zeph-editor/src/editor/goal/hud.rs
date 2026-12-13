use eframe::egui;
use zeph_render::{RuntimeUiMode, Scene};
use zeph_ui::WidgetId;

use super::{Editor, Restart, Setup, UiChoices, property_row};
use crate::preview::PreviewSettings;

const CLIPPED: &str = "Goal text may clip. Check the label in UI Design.";

#[derive(Clone, Copy, PartialEq)]
pub(super) struct CaptionCheck {
    revision: u64,
    preview: PreviewSettings,
    widget: WidgetId,
    restart: bool,
}

impl Setup {
    pub(in crate::editor) fn invalidate_caption(&mut self) {
        self.caption = None;
    }

    fn caption_may_clip(&mut self, editor: &Editor, scene: &Scene, restart: bool) -> bool {
        let Some(widget) = self.label else {
            return false;
        };
        let key = CaptionCheck {
            revision: editor.session.revision(),
            preview: editor.runtime_ui_preview().unwrap_or_default(),
            widget,
            restart,
        };
        if let Some((cached, clipped)) = self.caption
            && cached == key
        {
            return clipped;
        }
        let clipped = editor.session.project().goal_caption_may_clip(
            scene,
            widget,
            restart,
            key.preview.dimensions(),
            key.preview.insets,
        ) == Some(true);
        self.caption = Some((key, clipped));
        clipped
    }
}

impl UiChoices<'_> {
    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        setup: &mut Setup,
        editor: &Editor,
        scene: &Scene,
    ) {
        let mut picker = None;
        if self.labels.is_empty() && self.hidden_labels {
            ui.label("Show a label and its parents in UI Design to use it here.");
        } else if self.labels.is_empty() {
            ui.label("No HUD label is available for this goal.");
        } else {
            let scope = if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
                "Choosing a label creates a UI attachment for this scene only."
            } else {
                "Choosing a label binds the goal status in this scene only."
            };
            let selected = self
                .labels
                .iter()
                .find(|(widget, _)| Some(*widget) == setup.label)
                .map_or("No HUD label", |(_, label)| label.as_str());
            let combo = property_row(ui, "HUD status", |ui, label| {
                let modal = ui.layer_id();
                egui::ComboBox::from_id_salt("goal-hud-label")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        // A fast click can raise the reopened modal over its own popup.
                        ui.ctx().set_sublayer(modal, ui.layer_id());
                        let mut choose = |value, name: &str| {
                            if ui.selectable_value(&mut setup.label, value, name).clicked() {
                                ui.close();
                            }
                        };
                        choose(None, "No HUD label");
                        for (id, name) in &self.labels {
                            choose(Some(*id), name);
                        }
                    })
                    .response
                    .labelled_by(label)
            });
            picker = Some((combo.id, scope));
            ui.label(scope);
        }
        let condition = self.restart.condition();
        if let Some(reason) = condition {
            ui.label(reason);
        }
        if self.restart == Restart::Available {
            ui.label("Keep the existing Restart action on Pause.");
        } else if self.restart_widget.is_some() {
            let label = if condition.is_some() {
                "Add another Restart to Pause"
            } else {
                "Add Restart to Pause"
            };
            let restart = ui.checkbox(&mut setup.restart, label);
            if restart.changed()
                && !setup.restart
                && setup
                    .error
                    .as_ref()
                    .is_some_and(|err| err.is::<super::restart::NoRoom>())
            {
                setup.error = None;
            }
            ui.ctx().accesskit_node_builder(restart.id, |node| {
                match (condition, self.restart_scope.as_deref()) {
                    (Some(reason), Some(scope)) => {
                        node.set_description(format!("{reason} {scope}"))
                    }
                    (Some(description), None) | (None, Some(description)) => {
                        node.set_description(description)
                    }
                    (None, None) => {}
                }
            });
            if let Some(scope) = &self.restart_scope {
                ui.label(scope);
            }
        }
        if let Some((id, scope)) = picker {
            let clipped = setup.caption_may_clip(
                editor,
                scene,
                self.restart == Restart::Available || setup.restart,
            );
            ui.ctx().accesskit_node_builder(id, |node| {
                if clipped {
                    node.set_description(format!("{scope} {CLIPPED}"));
                } else {
                    node.set_description(scope);
                }
            });
            if clipped {
                ui.colored_label(ui.visuals().warn_fg_color, CLIPPED);
            }
        }
    }
}
