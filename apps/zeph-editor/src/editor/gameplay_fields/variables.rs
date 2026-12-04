use std::collections::BTreeMap;

use eframe::egui;
use zeph_render::{GameplayNumber, GameplayValue, editing::EditCommand};

use super::value_field_with_assets;
use crate::editor::{Editor, assets::AssetBrowser};

#[derive(Clone)]
struct Drafts {
    name: String,
    initial: GameplayValue,
    values: BTreeMap<String, (GameplayValue, GameplayValue)>,
    error: Option<String>,
}

impl Default for Drafts {
    fn default() -> Self {
        Self {
            name: String::new(),
            initial: GameplayValue::Integer(0),
            values: BTreeMap::new(),
            error: None,
        }
    }
}

enum Edit {
    Add,
    Set(String, GameplayValue),
    Remove(String),
}

impl Editor {
    pub(in crate::editor) fn gameplay_value_settings(
        &mut self,
        ui: &mut egui::Ui,
        key: egui::Id,
        game_scope: bool,
    ) {
        let variables = if game_scope {
            ui.weak("Game variables keep their values across scenes until Play stops or the game exits.");
            self.session.project().game_variables()
        } else {
            let Some(scene) = crate::editor::scene_entities(&self.session, &self.selected) else {
                return;
            };
            ui.weak("Scene variables start at these values each time the scene loads.");
            &scene.gameplay_values
        };
        let mut drafts = ui.data_mut(|data| data.get_temp::<Drafts>(key).unwrap_or_default());
        let editable = self.scene_navigation_enabled();
        if self.play.active() {
            ui.weak("Stop Play to edit initial values.");
        }
        let edit = ui
            .add_enabled_ui(editable, |ui| drafts.show(ui, variables, &self.assets))
            .inner;
        if let Some(edit) = edit {
            let adding = matches!(edit, Edit::Add);
            let (name, value) = match edit {
                Edit::Add => (drafts.name.trim().to_owned(), Some(drafts.initial.clone())),
                Edit::Set(name, value) => (name, Some(value)),
                Edit::Remove(name) => (name, None),
            };
            let (action, command) = if game_scope {
                (
                    "set_game_variable",
                    EditCommand::SetGameVariable {
                        name: name.clone(),
                        value,
                    },
                )
            } else {
                (
                    "set_gameplay_value",
                    EditCommand::SetGameplayValue {
                        scene: self.selected.clone(),
                        name: name.clone(),
                        value,
                    },
                )
            };
            let result = self.invoke_action(action, Some(command));
            match result {
                Ok(()) => {
                    drafts.error = None;
                    drafts.values.remove(&name);
                    if adding {
                        drafts.name.clear();
                        drafts.initial = GameplayValue::Integer(0);
                    }
                }
                Err(error) => drafts.error = Some(format!("{error:#}")),
            }
        }
        if let Some(error) = &drafts.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.data_mut(|data| data.insert_temp(key, drafts));
    }
}

impl Drafts {
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        variables: &BTreeMap<String, GameplayValue>,
        assets: &AssetBrowser,
    ) -> Option<Edit> {
        let width = ui.available_width();
        let label_width = (width * 0.39).clamp(72.0, 170.0);
        let wide = width >= 225.0;
        let mut edit = None;
        self.values
            .retain(|name, (initial, _)| variables.get(name).is_some_and(|value| value == initial));
        if !variables.is_empty() {
            row(ui, wide, label_width, egui::Label::new("Variable"), |ui| {
                ui.strong("Initial value");
            });
        }
        for (name, initial) in variables {
            let mut value = self
                .values
                .get(name)
                .map_or(initial, |(_, value)| value)
                .clone();
            let label = egui::Label::new(egui::RichText::new(name).monospace()).truncate();
            ui.push_id(name, |ui| {
                row(ui, wide, label_width, label, |ui| {
                    value_field_with_assets(ui, &mut value, Some(assets));
                    if ui
                        .add_enabled(&value != initial, egui::Button::new("Apply"))
                        .clicked()
                    {
                        edit = Some(Edit::Set(name.clone(), value.clone()));
                    }
                    if ui.button("Remove").clicked() {
                        edit = Some(Edit::Remove(name.clone()));
                    }
                })
                .on_hover_text(format!("{name} ({})", initial.type_label()));
            });
            if &value != initial {
                self.values.insert(name.clone(), (initial.clone(), value));
            } else {
                self.values.remove(name);
            }
        }
        if !variables.is_empty() {
            ui.separator();
        }
        let duplicate = variables.contains_key(self.name.trim());
        let can_add = !self.name.trim().is_empty() && !duplicate;
        let label = egui::TextEdit::singleline(&mut self.name)
            .hint_text("New variable")
            .desired_width(if wide { label_width } else { width })
            .char_limit(64);
        row(ui, wide, label_width, label, |ui| {
            egui::ComboBox::from_id_salt("new-gameplay-value-type")
                .selected_text(self.initial.type_label())
                .show_ui(ui, |ui| {
                    for initial in [
                        GameplayValue::Integer(0),
                        GameplayValue::Number(GameplayNumber::default()),
                        GameplayValue::Toggle(false),
                        GameplayValue::Text(String::new()),
                        GameplayValue::Items(Default::default()),
                    ] {
                        let label = initial.type_label();
                        let selected = label == self.initial.type_label();
                        if ui.selectable_label(selected, label).clicked() && !selected {
                            self.initial = initial;
                        }
                    }
                })
                .response
                .on_hover_text("New variable type");
            value_field_with_assets(ui, &mut self.initial, Some(assets))
                .on_hover_text("New variable's initial value");
            let mut add = ui.add_enabled(can_add, egui::Button::new("Add variable"));
            if duplicate {
                add = add.on_disabled_hover_text("This variable already exists");
            }
            if add.clicked() {
                edit = Some(Edit::Add);
            }
        })
        .on_hover_text(
            "Start with a lowercase letter. Use lowercase letters, digits, underscores or hyphens.",
        );
        edit
    }
}

fn row(
    ui: &mut egui::Ui,
    wide: bool,
    label_width: f32,
    label: impl egui::Widget,
    controls: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    if wide {
        ui.horizontal_top(|ui| {
            let label = ui.add_sized([label_width, ui.spacing().interact_size.y], label);
            ui.vertical(|ui| ui.horizontal_wrapped(controls));
            label
        })
        .inner
    } else {
        let label = ui.add(label);
        ui.horizontal_wrapped(controls);
        label
    }
}
