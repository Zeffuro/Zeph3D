use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Project, Scene, editing::RuntimeUiEdit};
use zeph_ui::{Document, Layer, Widget, WidgetId};

use super::super::{
    Authoring, PanelAction, attachment, button_appearance, effective_layer, gameplay_binding,
    image, inspector, style_picker, typography,
};
use super::component_actions;
use crate::editor::{
    assets::AssetBrowser,
    workbench_inspector::{
        inspector_button_width, inspector_id, inspector_identity, inspector_scroll,
        inspector_toolbar,
    },
};

pub(super) struct Properties<'a> {
    pub scene: &'a Scene,
    pub document_id: &'a AssetId,
    pub document: &'a Document,
    pub assets: &'a AssetBrowser,
    pub project: &'a Project,
    pub widget: WidgetId,
}

impl Properties<'_> {
    pub(super) fn show(self, ui: &mut egui::Ui, state: &mut Authoring) -> Option<PanelAction> {
        let size = ui.available_size();
        let id = ui.make_persistent_id(("widget-form", self.document_id.as_str(), self.widget));
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let short = size.y < 15.0 * row || size.x < 150.0;
        let previous = ui.data(|data| data.get_temp::<(egui::Vec2, bool)>(id));
        let scroll_header = short || previous == Some((size, true));
        let resized = previous.is_some_and(|(last, _)| last != size);
        ui.data_mut(|data| data.insert_temp(id, (size, scroll_header)));
        let show = |ui: &mut egui::Ui| {
            ui.scope_builder(egui::UiBuilder::new().id(id), |ui| {
                self.contents(ui, state, scroll_header, resized)
            })
            .inner
        };
        if scroll_header {
            inspector_scroll(ui, size.y)
                .animated(false)
                .id_salt(id)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let result = show(ui);
                    reveal_focus(ui, resized);
                    result
                })
                .inner
        } else {
            show(ui)
        }
    }

    fn contents(
        self,
        ui: &mut egui::Ui,
        state: &mut Authoring,
        scroll_header: bool,
        resized: bool,
    ) -> Option<PanelAction> {
        let Self {
            scene,
            document_id,
            document,
            assets,
            project,
            widget,
        } = self;
        let size = ui.available_size();
        let draft = state.draft.as_mut()?;
        let linked = project.linked_ui_widget(document_id, widget);
        let source = project.ui_component_source(document_id, widget);
        let layer = effective_layer(document, &draft.original);
        let bindable = layer == Layer::Hud && draft.original.kind == Widget::Label;
        state.script_name.sync(scene, document_id, widget);
        let select_document = ui
            .horizontal_wrapped(|ui| {
                ui.weak(&scene.title);
                let document = ui
                    .small_button("UI Document")
                    .on_hover_text(document_id.as_str())
                    .clicked();
                ui.weak(inspector::layer_label(layer));
                document
            })
            .inner;
        if select_document {
            return Some(PanelAction::SelectDocument);
        }
        let identity = format!("Widget #{widget}");
        let context = format!(
            "{} / {}",
            inspector::widget_kind(&draft.original),
            document_id.as_str()
        );
        let name = inspector::widget_name(&draft.original);
        if scroll_header {
            let text = egui::WidgetText::from(egui::RichText::new(name).strong());
            let mut job = std::sync::Arc::unwrap_or_clone(text.into_layout_job(
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            ));
            job.wrap.max_rows = 3;
            ui.add(egui::Label::new(job).wrap()).on_hover_text(name);
            inspector_id(ui, &identity, &context, None, false);
        } else {
            inspector_identity(ui, name, &identity, &context, None, false);
        }
        use crate::editor::workbench_inspector::PropertyState;
        let references = attachment::document_scenes(project, document_id).count();
        if let Some(link) = linked {
            let state = if link.overridden {
                PropertyState::Override
            } else {
                PropertyState::Inherited
            };
            state.show(ui);
            ui.weak(format!("Linked component / {}", link.name))
                .on_hover_text(
                    "Widget property edits override this component instance in the document.",
                );
        } else {
            let shared = source.is_some()
                || attachment::document_is_shared(project, document_id, references);
            if shared {
                PropertyState::Shared.show(ui);
            } else {
                PropertyState::Authored.show(ui);
            }
            if let Some(name) = source {
                ui.weak(format!("Component source / {name}"))
                    .on_hover_text("Source edits also affect linked instances.");
            }
        }
        if references > 1 {
            if linked.is_some() {
                ui.weak(format!("Component overrides apply in {references} scenes."));
            } else {
                ui.weak(format!("This document is used by {references} scenes."));
            }
        }
        let actions_width = inspector_button_width(ui, "Actions");
        let mut action = inspector_toolbar(
            ui,
            ("widget-inspector-header", document_id.as_str()),
            &mut state.property_filter,
            true,
            actions_width,
            |ui| {
                ui.menu_button("Actions", |ui| {
                    if let Some(edit) = component_actions(ui, project, document_id, widget) {
                        ui.close();
                        Some(PanelAction::Edit(edit))
                    } else if linked.is_none_or(|link| link.root == widget)
                        && source.is_none()
                        && ui.button("Delete widget and children").clicked()
                    {
                        ui.close();
                        Some(PanelAction::Edit(RuntimeUiEdit::DeleteWidget { widget }))
                    } else {
                        None
                    }
                })
                .inner
                .flatten()
            },
        );
        let (apply, revert) = ui.horizontal_wrapped(|ui| {
            let apply_hint = "Changes apply when you leave a text field or finish editing. Enter applies single-line text.";
            let apply = ui
                .add_enabled(
                    draft.dirty() && draft.actions_complete(),
                    egui::Button::new("Apply widget"),
                )
                .on_hover_text(apply_hint)
                .on_disabled_hover_text(apply_hint)
                .clicked();
            let revert = ui
                .add_enabled(draft.dirty(), egui::Button::new("Revert"))
                .clicked();
            (apply, revert)
        }).inner;
        if let Some(error) = &draft.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(error) = state.script_name.error() {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        // Long scene names and validation messages can fill even a normally tall header.
        if !scroll_header && ui.available_height() < 3.0 * ui.spacing().interact_size.y {
            let id = ui.id();
            ui.data_mut(|data| data.insert_temp(id, (size, true)));
            ui.ctx()
                .request_discard("Scroll the widget header with the fields");
        }
        if revert {
            if let Some(id) = draft.active_input {
                ui.memory_mut(|memory| memory.surrender_focus(id));
                ui.data_mut(|data| data.remove::<String>(id));
            }
            draft.revert();
        }
        let before = draft.value.clone();
        let previous_input = draft.active_input;
        if let Some(id) = previous_input
            && (!state.show_widget_properties || ui.input(|input| !input.focused))
        {
            ui.memory_mut(|memory| memory.surrender_focus(id));
        }
        let mut inputs = inspector::WidgetInputs {
            active: None,
            dragging: false,
            focus_text: std::mem::take(&mut state.focus_text),
            named_action: &mut draft.named_action,
            action_list: &mut draft.action_list,
        };
        let filter = state.property_filter.to_lowercase();
        let fields_id = ui.id().with("fields");
        let mut fields = |ui: &mut egui::Ui| {
            let mut binding_action = None;
            ui.scope_builder(egui::UiBuilder::new().id(fields_id), |ui| {
                let mut scene_fields =
                    |ui: &mut egui::Ui, sections: &mut inspector::Sections<'_>, action| {
                        let mut result = action;
                        if bindable {
                            result = sections
                                .show(
                                    ui,
                                    "Gameplay text",
                                    true,
                                    &["gameplay variable", "prefix", "binding"],
                                    |ui| {
                                        state.gameplay_binding.show(
                                            ui,
                                            project,
                                            scene,
                                            document_id,
                                            widget,
                                        )
                                    },
                                )
                                .flatten()
                                .or(result);
                        }
                        result.or(state.script_name.show(ui, sections, scene, widget))
                    };
                if linked.is_some() {
                    inspector::linked_widget(
                        ui,
                        &mut draft.value,
                        &mut inputs,
                        filter.trim(),
                        |ui, sections| {
                            binding_action = scene_fields(ui, sections, None);
                        },
                    );
                    return;
                }
                inspector::widget(
                    ui,
                    document,
                    scene,
                    project,
                    layer,
                    &mut draft.value,
                    &mut inputs,
                    filter.trim(),
                    |ui, sections, node, inputs| {
                        if !matches!(node.kind, Widget::ProgressBar { .. }) {
                            sections.show(
                                ui,
                                "Appearance",
                                true,
                                &[
                                    "style",
                                    "background image",
                                    "texture",
                                    "fit",
                                    "nine-slice",
                                    "slice margins",
                                    "draw center",
                                    "transparency",
                                ],
                                |ui| {
                                    inspector::widget_style(ui, node);
                                    image::controls(
                                        ui,
                                        node,
                                        project,
                                        &mut state.image_picker,
                                        assets,
                                        inputs,
                                    );
                                },
                            );
                        }
                        if matches!(node.kind, Widget::Button { .. }) {
                            binding_action = button_appearance::section(
                                ui,
                                sections,
                                document,
                                node,
                                &mut state.button_sound_pickers,
                                assets,
                            )
                            .map(PanelAction::Edit);
                        }
                        if node.supports_text_style() {
                            let searching = sections.searching();
                            binding_action = sections
                                .show(
                                    ui,
                                    "Typography",
                                    true,
                                    &[
                                        "text style",
                                        "font",
                                        "font size",
                                        "spacing",
                                        "alignment",
                                        "kerning",
                                        "outline",
                                        "shadow",
                                    ],
                                    |ui| {
                                        style_picker::controls(
                                            ui,
                                            scene,
                                            document,
                                            node,
                                            &mut state.font_picker,
                                            assets.fonts(),
                                            inputs,
                                            searching,
                                        )
                                    },
                                )
                                .flatten()
                                .map(PanelAction::Edit)
                                .or(binding_action.take());
                        } else if node.kind == Widget::TextEntry {
                            sections.show(ui, "Typography", true, &["font", "font size"], |ui| {
                                typography::entry_controls(
                                    ui,
                                    scene,
                                    node,
                                    &mut state.font_picker,
                                    assets.fonts(),
                                    inputs,
                                );
                            });
                        }
                        if scene.entities().is_some() {
                            binding_action = sections
                                .show(
                                    ui,
                                    "Gameplay visibility",
                                    scene.gameplay_visibility(widget).is_some(),
                                    &["toggle", "show when", "hidden"],
                                    |ui| gameplay_binding::visibility(ui, project, scene, widget),
                                )
                                .flatten()
                                .or(binding_action.take());
                        }
                        binding_action = scene_fields(ui, sections, binding_action.take());
                    },
                );
            });
            binding_action
        };
        let binding_action = if scroll_header {
            fields(ui)
        } else {
            inspector_scroll(ui, ui.available_height())
                .animated(false)
                .id_salt(("runtime-ui-properties", document_id.as_str(), widget))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let result = fields(ui);
                    reveal_focus(ui, resized);
                    result
                })
                .inner
        };
        state.script_name.observe_blur(ui.ctx());
        if ui.is_enabled() && state.script_name.pending() {
            ui.ctx().request_repaint();
        }
        draft.active_input = inputs.active;
        let automatic = !inputs.dragging
            && (previous_input.is_some() && previous_input != draft.active_input
                || draft.active_input.is_none() && !draft.value.same_authored_values(&before));
        let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
        if action.is_none()
            && ui.is_enabled()
            && !revert
            && (apply || automatic && !cancelled)
            && draft.actions_complete()
            && draft.dirty()
        {
            if binding_action.is_some() {
                draft.active_input = previous_input;
                ui.ctx().request_repaint();
                return binding_action;
            }
            action = Some(PanelAction::Edit(RuntimeUiEdit::SetWidget {
                node: draft.value.clone(),
            }));
        }
        action.or(binding_action).or_else(|| {
            if !ui.is_enabled() {
                return None;
            }
            state
                .script_name
                .take_text(ui.ctx(), false)
                .ok()
                .flatten()
                .map(|text| PanelAction::SetScriptName { widget, text })
        })
    }
}

fn reveal_focus(ui: &egui::Ui, resized: bool) {
    // Reading the new response on a pointer click can surrender focus requested by a popup.
    if ui.input(|input| input.pointer.any_pressed() || input.pointer.any_released()) {
        return;
    }
    if let Some(id) = ui.memory(|memory| memory.focused())
        && let Some(field) = ui.ctx().read_response(id)
        && (resized || field.gained_focus())
        && field.layer_id == ui.layer_id()
        && ui.min_rect().contains(field.rect.center())
        && !ui.clip_rect().contains_rect(field.rect)
    {
        field.scroll_to_me(None);
    }
}
