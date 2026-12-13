use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    GameplayValue, GameplayVisibilityBinding, HudGameplayLabelBinding, Project, RuntimeUiMode,
    Scene,
};
use zeph_ui::{Layer, Widget, WidgetId};

use super::{Editor, PanelAction, attached_document, attachment, effective_layer, inspector};
use crate::editor::workbench_inspector::property_row;

impl Editor {
    pub(in crate::editor) fn workflow_gameplay_labels(
        &self,
    ) -> Option<(&AssetId, Vec<(WidgetId, String)>)> {
        let (scene, id, document) = attached_document(&self.session, &self.selected)?;
        scene.entities()?;
        let labels = document
            .nodes
            .iter()
            .filter(|node| {
                node.kind == Widget::Label && effective_layer(document, node) == Layer::Hud
            })
            .filter(|node| !scene.hud_label_has_builtin_binding(node.id))
            .map(|node| (node.id, inspector::widget_label(node)))
            .collect();
        Some((id, labels))
    }

    pub(in crate::editor) fn focus_runtime_ui_gameplay_text(&mut self) {
        self.ui_authoring.property_filter = "gameplay text".into();
        self.ui_authoring.focus_text = false;
    }
}

pub(super) fn visibility(
    ui: &mut egui::Ui,
    project: &Project,
    scene: &Scene,
    widget: WidgetId,
) -> Option<PanelAction> {
    let entities = scene.entities()?;
    let saved = scene.gameplay_visibility(widget);
    if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
        if let Some(binding) = saved {
            let when = if binding.visible_when { "On" } else { "Off" };
            ui.label(format!("{} / {when}", binding.variable));
        }
        return attachment::local_binding_hint(ui);
    }
    let variables = project.gameplay_variables_for(Some(entities));
    let toggles = variables
        .iter()
        .filter(|(_, value)| matches!(value, GameplayValue::Toggle(_)));
    if toggles.clone().next().is_none() {
        ui.weak("Add a scene or game Toggle to control this widget.");
        if ui.button("Open Scene Settings").clicked() {
            ui.data_mut(|data| data.insert_temp(variables_request_id(), true));
        }
        return None;
    }
    let mut binding = saved.clone();
    property_row(ui, "Toggle", |ui, label| {
        egui::ComboBox::from_id_salt("gameplay-visibility-toggle")
            .selected_text(
                saved
                    .as_ref()
                    .map_or("Use widget settings", |rule| rule.variable.as_str()),
            )
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(saved.is_none(), "Use widget settings")
                    .clicked()
                {
                    binding = None;
                }
                for (name, _) in toggles {
                    let selected = saved.as_ref().is_some_and(|rule| rule.variable == *name);
                    if ui.selectable_label(selected, name.as_str()).clicked() && !selected {
                        binding = Some(GameplayVisibilityBinding {
                            variable: name.clone(),
                            visible_when: true,
                        });
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    if let Some(rule) = binding.as_mut() {
        property_row(ui, "Show when", |ui, _| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut rule.visible_when, true, "On");
                ui.selectable_value(&mut rule.visible_when, false, "Off");
            });
        });
    }
    (binding != saved).then_some(PanelAction::BindVisibility { widget, binding })
}

#[derive(Default)]
pub(super) struct Draft(Option<BindingDraft>);

struct BindingDraft {
    scene: String,
    document: AssetId,
    widget: WidgetId,
    saved: Option<HudGameplayLabelBinding>,
    variable: Option<String>,
    prefix: String,
}

impl Draft {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        scene: &Scene,
        document: &AssetId,
        widget: WidgetId,
    ) -> Option<PanelAction> {
        if scene.hud_label_has_builtin_binding(widget) {
            ui.weak("This label is already driven by built-in gameplay or settings.");
            return None;
        }
        let saved = scene.hud_gameplay_label(widget);
        if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
            ui.weak("Gameplay text comes from Project Default UI.");
            if let Some(binding) = saved {
                ui.label(&binding.variable);
                if !binding.prefix.is_empty() {
                    ui.label(format!("Prefix / {}", binding.prefix));
                }
            }
            return attachment::local_binding_hint(ui);
        }
        if project.linked_ui_component(document, widget).is_some() {
            ui.weak("Gameplay text applies only to this scene.");
        }
        let variables = project.gameplay_variables_for(Some(scene.entities()?));
        let scalar = || {
            variables
                .iter()
                .filter(|(_, value)| !matches!(value, GameplayValue::Items(_)))
        };
        if self.0.as_ref().is_none_or(|draft| {
            draft.scene != scene.id
                || &draft.document != document
                || draft.widget != widget
                || fields(draft.saved.as_ref()) != fields(saved.as_ref())
        }) {
            let (variable, prefix) = draft_fields(saved.as_ref());
            self.0 = Some(BindingDraft {
                scene: scene.id.clone(),
                document: document.clone(),
                widget,
                saved,
                variable,
                prefix,
            });
        }
        let draft = self.0.as_mut()?;
        if scalar().next().is_none() {
            ui.weak("This scene has no gameplay variables.");
            if ui.button("Open Scene Settings").clicked() {
                ui.data_mut(|data| data.insert_temp(variables_request_id(), true));
            }
            return None;
        }
        property_row(ui, "Gameplay variable", |ui, row| {
            egui::ComboBox::from_id_salt(("hud-gameplay-variable", &scene.id))
                .selected_text(draft.variable.as_deref().unwrap_or("Static text"))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(draft.variable.is_none(), "Static text")
                        .clicked()
                    {
                        draft.variable = None;
                    }
                    for (name, value) in scalar() {
                        if ui
                            .selectable_label(
                                draft.variable.as_ref() == Some(name),
                                format!("{name} / {}", value.type_label()),
                            )
                            .clicked()
                        {
                            draft.variable = Some(name.clone());
                        }
                    }
                })
                .response
                .labelled_by(row)
                .on_hover_text("Static text uses the widget's Text field in preview and Play.");
        });
        ui.add_enabled_ui(draft.variable.is_some(), |ui| {
            property_row(ui, "Prefix", |ui, row| {
                ui.text_edit_singleline(&mut draft.prefix).labelled_by(row);
            });
        });
        let current = draft
            .variable
            .as_deref()
            .map(|name| (name, draft.prefix.as_str()));
        let changed = current != fields(draft.saved.as_ref());
        ui.horizontal_wrapped(|ui| {
            let apply = ui
                .add_enabled(changed, egui::Button::new("Apply binding"))
                .clicked();
            if ui
                .add_enabled(changed, egui::Button::new("Revert binding"))
                .clicked()
            {
                (draft.variable, draft.prefix) = draft_fields(draft.saved.as_ref());
            }
            apply.then(|| PanelAction::BindGameplay {
                widget,
                binding: draft
                    .variable
                    .clone()
                    .map(|variable| HudGameplayLabelBinding {
                        variable,
                        prefix: draft.prefix.clone(),
                    }),
            })
        })
        .inner
    }
}

fn fields(binding: Option<&HudGameplayLabelBinding>) -> Option<(&str, &str)> {
    binding.map(|binding| (binding.variable.as_str(), binding.prefix.as_str()))
}

fn draft_fields(binding: Option<&HudGameplayLabelBinding>) -> (Option<String>, String) {
    binding.map_or_else(
        || (None, String::new()),
        |binding| (Some(binding.variable.clone()), binding.prefix.clone()),
    )
}

fn variables_request_id() -> egui::Id {
    egui::Id::new("runtime-ui-open-gameplay-variables")
}

impl Editor {
    pub(in crate::editor) fn take_gameplay_variables_request(ctx: &egui::Context) -> bool {
        ctx.data_mut(|data| {
            let id = variables_request_id();
            let requested = data.get_temp::<bool>(id).unwrap_or(false);
            data.remove::<bool>(id);
            requested
        })
    }
}
