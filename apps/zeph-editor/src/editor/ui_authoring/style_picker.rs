use std::sync::Arc;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Scene, editing::RuntimeUiEdit};
use zeph_ui::{Document, MAX_TEXT_STYLES, Node, TextFace, TextStyle, Widget};

use crate::editor::workbench_inspector::property_row;

use super::{AssetPicker, inspector::WidgetInputs, typography};

#[expect(
    clippy::too_many_arguments,
    reason = "Text style controls use document styles, project fonts and mutable inspector state"
)]
pub(super) fn controls(
    ui: &mut egui::Ui,
    scene: &Scene,
    document: &Document,
    node: &mut Node,
    picker: &mut AssetPicker,
    fonts: &Arc<[AssetId]>,
    inputs: &mut WidgetInputs<'_>,
    searching: bool,
) -> Option<RuntimeUiEdit> {
    let selected = node.text_style.clone();
    property_row(ui, "Text style", |ui, row| {
        egui::ComboBox::from_id_salt("text-style")
            .selected_text(selected.as_deref().unwrap_or("Local"))
            .truncate()
            .show_ui(ui, |ui| {
                if let Some(style) = selected
                    .as_deref()
                    .and_then(|name| document.text_styles.get(name))
                {
                    if ui
                        .selectable_label(false, "Make local")
                        .on_hover_text("Keep the current typography and stop sharing it.")
                        .clicked()
                    {
                        node.unlink_text_style(style.clone());
                    }
                    ui.separator();
                }
                for (name, style) in &document.text_styles {
                    let compatible = if scene.uses_shaped_ui_font() {
                        style.font != TextFace::Pixel
                            || !matches!(node.kind, Widget::ShapedLabel { .. })
                    } else {
                        style.font != TextFace::Proportional && style.typeface.is_none()
                    };
                    if ui
                        .add_enabled(
                            compatible && style.validate_caption(node).is_ok(),
                            egui::Button::selectable(selected.as_deref() == Some(name), name),
                        )
                        .on_disabled_hover_text(
                            "This font cannot display the current widget or caption.",
                        )
                        .clicked()
                    {
                        node.link_text_style(name.clone());
                    }
                }
                if document.text_styles.is_empty() {
                    ui.weak("Create a style from this widget to reuse its typography.");
                }
            })
            .response
            .labelled_by(row);
    });
    let action = ui
        .horizontal_wrapped(|ui| {
            let created = if selected.is_none() && document.text_styles.len() < MAX_TEXT_STYLES {
                create(ui, document, node)
            } else {
                None
            };
            created.or_else(|| library(ui, scene, document, node, picker, fonts))
        })
        .inner;
    if node.text_style.is_none() {
        typography::controls(ui, scene, node, picker, fonts, inputs, searching);
    }
    action
}

fn create(ui: &mut egui::Ui, document: &Document, node: &Node) -> Option<RuntimeUiEdit> {
    let id = ui.make_persistent_id("new-text-style-name");
    let response = ui.button("Create style…");
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut name = ui.data_mut(|data| data.get_temp::<String>(id).unwrap_or_default());
            let label = ui.label("Style ID");
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut name)
                        .hint_text("e.g. menu-title")
                        .char_limit(48),
                )
                .labelled_by(label.id);
            if response.clicked() {
                edit.request_focus();
            }
            if edit.changed() {
                name.make_ascii_lowercase();
            }
            let problem = TextStyle::validate_name(&name)
                .err()
                .map(|error| error.to_string())
                .or_else(|| {
                    document
                        .text_styles
                        .contains_key(&name)
                        .then(|| "A style with this name already exists.".into())
                });
            let create = ui.add_enabled(problem.is_none(), egui::Button::new("Create and link"));
            let enter = edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if create.clicked() || enter && problem.is_none() {
                ui.data_mut(|data| data.remove::<String>(id));
                ui.close();
                return Some(RuntimeUiEdit::CreateTextStyle {
                    name,
                    widget: node.id,
                });
            }
            if !name.is_empty()
                && let Some(message) = problem
            {
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
            ui.data_mut(|data| data.insert_temp(id, name));
            None
        })
        .and_then(|response| response.inner)
}

#[derive(Clone)]
struct StyleDraft {
    original: TextStyle,
    value: TextStyle,
}

fn library(
    ui: &mut egui::Ui,
    scene: &Scene,
    document: &Document,
    node: &Node,
    picker: &mut AssetPicker,
    fonts: &Arc<[AssetId]>,
) -> Option<RuntimeUiEdit> {
    let first = document.text_styles.keys().next()?;
    let id = ui.make_persistent_id("manage-text-styles");
    let popup_id = id.with("popup");
    let mut open = ui.data(|data| data.get_temp::<bool>(popup_id).unwrap_or_default())
        && ui.ctx().read_response(popup_id).is_some();
    let response = ui
        .add(egui::Button::selectable(open, "Manage text styles"))
        .on_hover_text("Edit typography shared across this UI document");
    open = response.enabled() && ui.is_rect_visible(response.rect) && (open != response.clicked());
    // Combo boxes and color pickers use a separate foreground layer.
    let clicked_popup = egui::Popup::is_any_open(ui.ctx())
        && ui
            .input(|input| input.pointer.interact_pos())
            .and_then(|pos| ui.ctx().layer_id_at(pos))
            .is_some_and(|layer| layer.order == egui::Order::Foreground);
    let close_behavior = if clicked_popup {
        egui::PopupCloseBehavior::IgnoreClicks
    } else {
        egui::PopupCloseBehavior::CloseOnClickOutside
    };
    let width = (ui.ctx().content_rect().width() - 24.0).clamp(0.0, 320.0);
    let max_height = (ui.ctx().content_rect().height() * 0.65).min(480.0);
    let action = egui::Popup::from_response(&response)
        .id(popup_id)
        .open_bool(&mut open)
        .align(egui::RectAlign::LEFT_START)
        .gap(4.0)
        .width(width)
        .close_behavior(close_behavior)
        .show(|ui| {
            ui.set_width(width);
            let mut name = ui
                .data_mut(|data| data.get_temp::<String>(id))
                .filter(|name| document.text_styles.contains_key(name))
                .unwrap_or_else(|| {
                    node.text_style
                        .as_deref()
                        .filter(|name| document.text_styles.contains_key(*name))
                        .unwrap_or(first)
                        .to_owned()
                });
            ui.horizontal_wrapped(|ui| {
                let label = ui.label("Style");
                egui::ComboBox::from_id_salt("manage-text-style")
                    .selected_text(&name)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for style in document.text_styles.keys() {
                            ui.selectable_value(&mut name, style.clone(), style);
                        }
                    })
                    .response
                    .labelled_by(label.id);
                if ui.button("Done").clicked() {
                    ui.close();
                }
            });
            ui.data_mut(|data| data.insert_temp(id, name.clone()));
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(max_height)
                .min_scrolled_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    edit_style(ui, scene, document, name, picker, fonts)
                })
                .inner
        })
        .and_then(|popup| popup.inner);
    ui.data_mut(|data| data.insert_temp(popup_id, open));
    action
}

fn edit_style(
    ui: &mut egui::Ui,
    scene: &Scene,
    document: &Document,
    name: String,
    picker: &mut AssetPicker,
    fonts: &Arc<[AssetId]>,
) -> Option<RuntimeUiEdit> {
    let original = document.text_styles.get(&name)?;
    let id = ui.make_persistent_id((&name, "draft"));
    let mut draft = ui
        .data_mut(|data| data.get_temp::<StyleDraft>(id))
        .filter(|draft| &draft.original == original)
        .unwrap_or_else(|| StyleDraft {
            original: original.clone(),
            value: original.clone(),
        });
    let users = document
        .nodes
        .iter()
        .filter(|node| node.text_style.as_deref() == Some(name.as_str()));
    let count = users.clone().count();
    ui.weak(format!(
        "Used by {count} {} across this document",
        if count == 1 { "widget" } else { "widgets" }
    ));
    let mut sample = users
        .max_by_key(|node| {
            (
                matches!(node.kind, Widget::ShapedLabel { .. }),
                node.uses_proportional_text(),
            )
        })
        .map_or_else(
            || Node {
                kind: Widget::Label,
                ..Default::default()
            },
            Clone::clone,
        );
    sample.set_text_style_values(draft.value);
    let mut named_action = None;
    let mut action_list = None;
    let mut inputs = WidgetInputs {
        active: None,
        dragging: false,
        focus_text: false,
        named_action: &mut named_action,
        action_list: &mut action_list,
    };
    ui.push_id(&name, |ui| {
        typography::controls(ui, scene, &mut sample, picker, fonts, &mut inputs, false)
    });
    draft.value = sample.text_style_values();
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        let dirty = &draft.value != original;
        if ui
            .add_enabled(dirty, egui::Button::new("Apply to all linked widgets"))
            .clicked()
        {
            action = Some(RuntimeUiEdit::SetTextStyle {
                name: name.clone(),
                typography: Box::new(draft.value.clone()),
            });
        }
        if ui
            .add_enabled(dirty, egui::Button::new("Revert style edits"))
            .clicked()
        {
            draft.value = original.clone();
        }
        ui.menu_button("More", |ui| {
            if ui
                .button("Delete style")
                .on_hover_text("Linked widgets keep a local copy of the current style.")
                .clicked()
            {
                action = Some(RuntimeUiEdit::DeleteTextStyle { name });
                ui.close();
            }
        });
    });
    ui.data_mut(|data| data.insert_temp(id, draft));
    action
}
