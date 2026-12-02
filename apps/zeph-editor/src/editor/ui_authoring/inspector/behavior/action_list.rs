use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Scene, UiButtonAction};
use zeph_ui::{Intent, MAX_BUTTON_ACTIONS, WidgetId};

use crate::editor::workbench_inspector::property_row;

use super::{WidgetInputs, host_action_label, picker};

pub(in crate::editor::ui_authoring) struct Draft {
    rows: Vec<Row>,
    next_id: usize,
}

struct Row {
    id: usize,
    action: Action,
}

enum Action {
    Empty,
    Host(AssetId),
    Signal(String),
}

impl Action {
    fn from_id(id: &AssetId, signal_draft: Option<String>) -> Self {
        match UiButtonAction::from_id(id.as_str()) {
            Some(UiButtonAction::Emit { name }) => {
                Self::Signal(signal_draft.unwrap_or_else(|| name.to_owned()))
            }
            _ => Self::Host(id.clone()),
        }
    }

    fn completed_id(&self) -> Option<AssetId> {
        match self {
            Self::Empty => None,
            Self::Host(id) => Some(id.clone()),
            Self::Signal(name) => UiButtonAction::signal_id(name).ok(),
        }
    }
}

enum RowEdit {
    Move { from: usize, to: usize },
    Remove(usize),
}

impl Draft {
    pub(super) fn from_intent(intent: &Intent, signal_draft: Option<String>) -> Self {
        let actions = match intent {
            Intent::ActionList { actions } => {
                actions.iter().map(|id| Action::from_id(id, None)).collect()
            }
            Intent::HostAction { id }
                if id.as_str().starts_with("gameplay/")
                    || UiButtonAction::from_id(id.as_str()).is_some() =>
            {
                vec![Action::from_id(id, signal_draft)]
            }
            _ => vec![Action::Empty],
        };
        let rows: Vec<_> = actions
            .into_iter()
            .enumerate()
            .map(|(id, action)| Row { id, action })
            .collect();
        Self {
            next_id: rows.len(),
            rows,
        }
    }

    pub(in crate::editor::ui_authoring) fn is_complete(&self) -> bool {
        !self.rows.is_empty()
            && self.rows.iter().all(|row| match &row.action {
                Action::Empty => false,
                Action::Host(_) => true,
                Action::Signal(name) => UiButtonAction::signal_id(name).is_ok(),
            })
    }

    pub(super) fn actions(&self) -> Option<Vec<AssetId>> {
        if self.rows.is_empty() {
            return None;
        }
        self.rows
            .iter()
            .map(|row| row.action.completed_id())
            .collect()
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        widget: WidgetId,
        inputs: &mut WidgetInputs<'_>,
    ) {
        let count = self.rows.len();
        let mut edit = None;
        for (index, row) in self.rows.iter_mut().enumerate() {
            ui.push_id(("button-action-list", widget, row.id), |ui| {
                let new_signal = property_row(ui, &format!("Action {}", index + 1), |ui, label| {
                    let current = row.action.completed_id().map(|id| Intent::HostAction { id });
                    let signal = matches!(row.action, Action::Signal(_));
                    let title = match &current {
                        Some(Intent::HostAction { id }) => host_action_label(id),
                        _ if signal => "Emit UI signal".into(),
                        _ => "Choose action".into(),
                    };
                    let selected = if signal {
                        picker::Selection::Signal
                    } else {
                        current.as_ref().map_or(picker::Selection::None, picker::Selection::Intent)
                    };
                    match picker::show(ui, label, &title, selected, scene, picker::Scope::Ordered) {
                        Some(picker::Choice::Intent(Intent::HostAction { id })) => {
                            row.action = Action::from_id(&id, None);
                        }
                        Some(picker::Choice::Signal) if !signal => {
                            row.action = Action::Signal(String::new());
                            return true;
                        }
                        _ => {}
                    }
                    false
                });
                if let Action::Signal(name) = &mut row.action {
                    property_row(ui, "Signal name", |ui, label| {
                        let response = ui.add(
                            egui::TextEdit::singleline(name)
                                .id_salt("action-list-signal")
                                .hint_text("e.g. inventory-open")
                                .char_limit(128),
                        )
                        .labelled_by(label)
                        .on_hover_text("Start with a lowercase letter. Use up to 64 lowercase letters, digits, hyphens or underscores.");
                        if new_signal {
                            response.request_focus();
                        }
                        inputs.track(&response);
                        if (!name.is_empty() || !response.has_focus())
                            && let Err(error) = UiButtonAction::signal_id(name)
                        {
                            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(index > 0, egui::Button::new("Move up")).clicked() {
                        edit = Some(RowEdit::Move { from: index, to: index - 1 });
                    }
                    if ui.add_enabled(index + 1 < count, egui::Button::new("Move down")).clicked() {
                        edit = Some(RowEdit::Move { from: index, to: index + 1 });
                    }
                    if ui.button("Remove").clicked() {
                        edit = Some(RowEdit::Remove(index));
                    }
                });
            });
        }
        match edit {
            Some(RowEdit::Move { from, to }) => self.rows.swap(from, to),
            Some(RowEdit::Remove(index)) => {
                self.rows.remove(index);
            }
            None => {}
        }
        if ui
            .add_enabled(
                self.rows.len() < MAX_BUTTON_ACTIONS,
                egui::Button::new("Add action"),
            )
            .clicked()
        {
            self.rows.push(Row {
                id: self.next_id,
                action: Action::Empty,
            });
            self.next_id += 1;
            ui.scroll_to_cursor(Some(egui::Align::Max));
        }
        if self.rows.is_empty() {
            ui.weak("Add at least one action.");
        }
    }
}
