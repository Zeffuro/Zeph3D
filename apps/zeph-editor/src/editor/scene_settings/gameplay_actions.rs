use std::collections::BTreeMap;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    GameplayUiAction, GameplayValue, GameplayValueAction, RuntimeUiMode, Scene,
    editing::EditCommand,
};

use crate::editor::{
    Editor,
    assets::AssetBrowser,
    gameplay_fields::{action_value_field, action_value_label, choose_action, choose_variable},
};

#[derive(Clone, Default)]
struct Draft {
    selected: Option<String>,
    name: String,
    saved: Option<GameplayUiAction>,
    binding: Option<GameplayUiAction>,
    error: Option<String>,
}

impl Editor {
    pub(super) fn gameplay_actions_settings(&mut self, ui: &mut egui::Ui, key: egui::Id) {
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return;
        };
        match scene.scene.runtime_ui_mode() {
            RuntimeUiMode::Inherit => {
                ui.weak(
                    "Choose Use scene attachment in Runtime UI to edit this scene’s gameplay actions.",
                );
                return;
            }
            RuntimeUiMode::Disabled => return,
            RuntimeUiMode::Override => {}
        }
        let Some(entities) = scene.scene.entities() else {
            return;
        };
        let mut draft = ui.data_mut(|data| data.get_temp::<Draft>(key).unwrap_or_default());
        let values = self
            .session
            .project()
            .gameplay_variables_for(Some(entities));
        ui.weak("Define an action here, then select it in a Runtime UI button’s Action menu.");
        let command = ui
            .add_enabled_ui(self.scene_navigation_enabled(), |ui| {
                draft.show(ui, scene.scene, &values, &self.assets)
            })
            .inner;
        if let Some((id, binding)) = command {
            let selected = binding.as_ref().map(|_| id.to_string());
            match self.invoke_action(
                "set_gameplay_ui_action",
                Some(EditCommand::SetGameplayUiAction {
                    scene: self.selected.clone(),
                    id,
                    binding,
                }),
            ) {
                Ok(()) => {
                    draft = Draft {
                        selected,
                        ..Default::default()
                    };
                }
                Err(error) => draft.error = Some(format!("{error:#}")),
            }
        }
        if let Some(error) = &draft.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.data_mut(|data| data.insert_temp(key, draft));
    }
}

impl Draft {
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        values: &BTreeMap<String, GameplayValue>,
        assets: &AssetBrowser,
    ) -> Option<(AssetId, Option<GameplayUiAction>)> {
        let Some((first, initial)) = values.first_key_value() else {
            ui.weak("Add a gameplay variable first.");
            return None;
        };
        let previous = self.selected.clone();
        egui::ComboBox::from_id_salt("gameplay-button-action")
            .selected_text(self.selected.as_deref().map_or("New action", short_name))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.selected, None, "New action");
                for (id, _) in scene.gameplay_ui_actions() {
                    ui.selectable_value(&mut self.selected, Some(id.to_owned()), short_name(id));
                }
            });
        let saved = self.selected.as_deref().and_then(|selected| {
            scene
                .gameplay_ui_actions()
                .find_map(|(id, binding)| (id == selected).then_some(binding))
        });
        if saved.is_none() {
            self.selected = None;
        }
        if previous != self.selected || self.saved.as_ref() != saved || self.binding.is_none() {
            self.saved = saved.cloned();
            self.binding = Some(saved.cloned().unwrap_or_else(|| GameplayUiAction {
                variable: first.clone(),
                action: GameplayValueAction::Set {
                    value: initial.clone(),
                },
            }));
            self.error = None;
        }
        let binding = self.binding.as_mut()?;
        if !values.contains_key(&binding.variable) {
            binding.variable.clone_from(first);
            binding.action = GameplayValueAction::Set {
                value: initial.clone(),
            };
        }
        let id = if let Some(id) = &self.selected {
            AssetId::parse(id.clone()).ok()
        } else {
            let label = ui.label("Action name");
            ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .char_limit(64)
                    .hint_text("show-hint"),
            )
            .labelled_by(label.id);
            let name = self.name.trim();
            (!name.is_empty())
                .then(|| AssetId::parse(format!("gameplay/{name}")).ok())
                .flatten()
        };
        ui.label("Variable");
        choose_variable(ui, values, &mut binding.variable, &mut binding.action);
        let initial = &values[&binding.variable];
        ui.label("Operation");
        choose_action(ui, &mut binding.action, initial);
        ui.label(action_value_label(&binding.action));
        action_value_field(ui, &mut binding.action, Some(assets));
        let existing = self.selected.is_some();
        let duplicate = !existing
            && id.as_ref().is_some_and(|id| {
                scene
                    .gameplay_ui_actions()
                    .any(|(other, _)| id.as_str() == other)
            });
        let changed = self.saved.as_ref() != Some(binding);
        ui.horizontal_wrapped(|ui| {
            let save = ui.add_enabled(
                id.is_some() && changed && !duplicate && binding.action.valid_for(initial),
                egui::Button::new(if existing {
                    "Apply action"
                } else {
                    "Add action"
                }),
            );
            if save
                .on_disabled_hover_text(if duplicate {
                    "This action name is already in use"
                } else {
                    "Enter a name and a valid value"
                })
                .clicked()
            {
                return id.map(|id| (id, Some(binding.clone())));
            }
            if existing && ui.button("Remove action").clicked() {
                return id.map(|id| (id, None));
            }
            None
        })
        .inner
    }
}

fn short_name(id: &str) -> &str {
    id.strip_prefix("gameplay/").unwrap_or(id)
}
