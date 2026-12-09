use eframe::egui;

use super::{Availability, EntityEditor, HierarchyAction, PointerFrame, hierarchy_row_height};
use crate::editor::{
    theme, ui_authoring::HierarchyWidgets, workbench_inspector::inspector_button_width,
};

const DISCLOSURE: [(&str, bool); 2] = [("Expand all", false), ("Collapse all", true)];
const SHOW_UI_DOCUMENT: &str = "Show UI Document";

#[derive(Clone, Copy)]
pub(super) struct ToolbarContext<'a, 'widgets> {
    pub scene_id: &'a str,
    pub availability: Option<Availability<'a>>,
    pub widgets: Option<&'a HierarchyWidgets<'widgets>>,
    pub create_ui_document: bool,
    pub empty: bool,
    pub notice: egui::Id,
}

#[derive(Default)]
pub(super) struct ToolbarResult {
    pub action: Option<HierarchyAction>,
    pub collapse: Option<bool>,
    pub filter_changed: bool,
    pub reveal_widget: bool,
}

#[derive(Clone)]
enum ActionsPage {
    Actions {
        returning: bool,
    },
    Presets {
        parent: Option<String>,
        opening: bool,
    },
    Widgets {
        opening: bool,
    },
}

impl Default for ActionsPage {
    fn default() -> Self {
        Self::Actions { returning: false }
    }
}

impl EntityEditor {
    pub(super) fn hierarchy_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        context: ToolbarContext<'_, '_>,
        pointer: Option<&mut PointerFrame>,
    ) -> ToolbarResult {
        let filter = ui.make_persistent_id(("entity-filter", context.scene_id));
        if use_compact_toolbar(ui, context) {
            return self.compact_toolbar(ui, context, pointer, filter);
        }
        let mut result = context
            .availability
            .map_or_else(ToolbarResult::default, |availability| {
                ui.horizontal_wrapped(|ui| self.author_actions(ui, context, availability, pointer))
                    .inner
            });
        if matches!(result.action, None | Some(HierarchyAction::SceneSettings)) {
            drop_notice(ui, context.notice);
            if !context.empty {
                result.filter_changed = self.hierarchy_filter(ui, context, filter, f32::INFINITY);
                result.collapse = ui
                    .horizontal_wrapped(|ui| disclosure_actions(ui, self.tree.filtered()))
                    .inner;
            }
        }
        result
    }

    fn author_actions(
        &mut self,
        ui: &mut egui::Ui,
        context: ToolbarContext<'_, '_>,
        availability: Availability<'_>,
        pointer: Option<&mut PointerFrame>,
    ) -> ToolbarResult {
        let root = ui
            .push_id(("hierarchy-root", context.scene_id), |ui| ui.button("Add root"))
            .inner
            .on_hover_text("Choose a root entity preset. Drop here to move an existing entity to the scene root.");
        let mut paste_at_root = false;
        root.context_menu(|ui| {
            if ui.button("Paste at scene root").clicked() {
                paste_at_root = true;
                ui.close();
            }
        });
        self.root_drop_target(ui, &root, pointer);
        let selected = self.selected().map(str::to_owned);
        let child = ui.add_enabled(selected.is_some(), egui::Button::new("Add child"));
        let root_choice = self.creation_catalog.show(ui, &root, None, availability);
        let child_choice =
            self.creation_catalog
                .show(ui, &child, selected.as_deref(), availability);
        let mut result = ToolbarResult::default();
        let settings = ui.button("Scene Settings").clicked();
        self.reveal_action(ui, context.widgets, &mut result);
        let document = show_ui_document_action(ui, context.widgets);
        let widget = context
            .widgets
            .and_then(|widgets| widgets.add_menu(ui))
            .map(HierarchyAction::Widget);
        let attach = attach_ui_action(ui, context.create_ui_document);
        result.action = paste_at_root
            .then_some(HierarchyAction::PasteAtRoot)
            .or_else(|| {
                root_choice
                    .or(child_choice)
                    .map(|(choice, parent)| HierarchyAction::from_catalog(choice, parent))
            })
            .or(document)
            .or(widget)
            .or(attach)
            .or(settings.then_some(HierarchyAction::SceneSettings));
        result
    }

    fn compact_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        context: ToolbarContext<'_, '_>,
        pointer: Option<&mut PointerFrame>,
        filter: egui::Id,
    ) -> ToolbarResult {
        ui.horizontal(|ui| {
            let size = ui.spacing().interact_size.y;
            let filter_width = (ui.available_width() - size - ui.spacing().item_spacing.x).max(0.0);
            let mut result = ToolbarResult::default();
            if !context.empty {
                result.filter_changed = self.hierarchy_filter(ui, context, filter, filter_width);
            }
            let message = ui.data(|data| data.get_temp::<String>(context.notice));
            let caption = message.as_ref().map_or_else(
                || egui::RichText::new("…"),
                |_| {
                    egui::RichText::new("!")
                        .strong()
                        .color(ui.visuals().error_fg_color)
                },
            );
            let actions = ui
                .add_sized([size, size], egui::Button::new(caption).truncate())
                .on_hover_text(if context.availability.is_some() {
                    "Hierarchy actions. Drop an entity here to move it to the scene root."
                } else {
                    "Hierarchy actions"
                });
            if let Some(message) = message {
                actions.clone().on_hover_text(message);
            }
            actions.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    "Hierarchy actions",
                )
            });
            self.root_drop_target(ui, &actions, pointer);
            let popup = egui::Popup::from_toggle_button_response(&actions)
                .layout(egui::Layout::top_down(egui::Align::Min))
                .gap(4.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            let popup_id = popup.get_id();
            let state_id = popup_id.with("page");
            // Accessibility can open the menu before the native window receives keyboard focus.
            let (focused, close) = ui.input(|input| {
                (
                    input.focused,
                    input.key_pressed(egui::Key::Escape)
                        || input.events.contains(&egui::Event::WindowFocused(false)),
                )
            });
            if popup.is_open() && close {
                egui::Popup::close_id(ui.ctx(), popup_id);
                if focused {
                    actions.request_focus();
                }
                return result;
            }
            if actions.clicked() && !popup.is_open() {
                ui.data_mut(|data| data.remove::<ActionsPage>(state_id));
            }
            let revealed = popup
                .show(|ui| self.compact_actions(ui, context, state_id, &mut result))
                .is_some_and(|popup| popup.inner);
            if revealed || result.action.is_some() || result.collapse.is_some() {
                egui::Popup::close_id(ui.ctx(), popup_id);
                actions.request_focus();
            }
            result
        })
        .inner
    }

    fn compact_actions(
        &mut self,
        ui: &mut egui::Ui,
        context: ToolbarContext<'_, '_>,
        state_id: egui::Id,
        result: &mut ToolbarResult,
    ) -> bool {
        let page = ui
            .data_mut(|data| data.get_temp::<ActionsPage>(state_id))
            .unwrap_or_default();
        let scope = match page {
            ActionsPage::Actions { .. } => "actions",
            ActionsPage::Presets { .. } => "presets",
            ActionsPage::Widgets { .. } => "widgets",
        };
        let mut revealed = false;
        let next = ui
            .push_id(scope, |ui| {
                if !matches!(page, ActionsPage::Actions { .. }) {
                    let back = ui.button("Back");
                    if matches!(page, ActionsPage::Widgets { opening: true }) {
                        back.request_focus();
                    }
                    if back.clicked() {
                        return Some(ActionsPage::Actions { returning: true });
                    }
                }
                match page {
                    ActionsPage::Actions { returning } => {
                        let mut next = returning.then(ActionsPage::default);
                        drop_notice(ui, context.notice);
                        if context.availability.is_some() {
                            let selected = self.selected();
                            let add_root = ui.button("Add root…");
                            if returning {
                                add_root.request_focus();
                            }
                            if add_root.clicked() {
                                next = Some(ActionsPage::Presets {
                                    parent: None,
                                    opening: true,
                                });
                            }
                            if ui
                                .add_enabled(selected.is_some(), egui::Button::new("Add child…"))
                                .clicked()
                            {
                                next = Some(ActionsPage::Presets {
                                    parent: selected.map(str::to_owned),
                                    opening: true,
                                });
                            }
                            if ui.button("Paste at scene root").clicked() {
                                result.action = Some(HierarchyAction::PasteAtRoot);
                            }
                            revealed = self.reveal_action(ui, context.widgets, result);
                            if ui.button("Scene Settings").clicked() {
                                result.action = Some(HierarchyAction::SceneSettings);
                            }
                            result.action = result
                                .action
                                .take()
                                .or(show_ui_document_action(ui, context.widgets));
                            if context.widgets.is_some() && ui.button("Add UI…").clicked() {
                                next = Some(ActionsPage::Widgets { opening: true });
                            }
                            result.action = result
                                .action
                                .take()
                                .or(attach_ui_action(ui, context.create_ui_document));
                        }
                        if !context.empty {
                            result.collapse = disclosure_actions(ui, self.tree.filtered());
                        }
                        next
                    }
                    ActionsPage::Presets { parent, opening } => {
                        result.action = context.availability.and_then(|availability| {
                            self.creation_catalog
                                .search(ui, opening, availability)
                                .map(|choice| HierarchyAction::from_catalog(choice, parent.clone()))
                        });
                        opening.then_some(ActionsPage::Presets {
                            parent,
                            opening: false,
                        })
                    }
                    ActionsPage::Widgets { opening } => {
                        result.action = context
                            .widgets
                            .and_then(|widgets| widgets.add_choices(ui))
                            .map(HierarchyAction::Widget);
                        opening.then_some(ActionsPage::Widgets { opening: false })
                    }
                }
            })
            .inner;
        if let Some(next) = next {
            ui.data_mut(|data| data.insert_temp(state_id, next));
            ui.ctx().request_repaint();
        }
        revealed
    }

    fn hierarchy_filter(
        &mut self,
        ui: &mut egui::Ui,
        context: ToolbarContext<'_, '_>,
        id: egui::Id,
        width: f32,
    ) -> bool {
        let label = if context.widgets.is_some() {
            "Filter hierarchy"
        } else {
            "Filter entities"
        };
        let filter = self.tree.filter_mut();
        let hint = if width.is_finite() { "Filter" } else { label };
        let response = ui.add(
            egui::TextEdit::singleline(filter)
                .id(id)
                .hint_text(hint)
                .desired_width(width),
        );
        let changed = theme::accessible_text_edit(response, label, filter, usize::MAX).changed();
        if changed {
            self.tree.rebuild_rows();
        }
        changed
    }

    fn reveal_action(
        &mut self,
        ui: &mut egui::Ui,
        widgets: Option<&HierarchyWidgets<'_>>,
        result: &mut ToolbarResult,
    ) -> bool {
        let widget_selected = widgets.is_some_and(|widgets| widgets.has_selection());
        let reveal = ui
            .add_enabled(
                self.selected().is_some() || widget_selected,
                egui::Button::new("Reveal"),
            )
            .clicked();
        if reveal && !widget_selected {
            self.reveal_selected();
        }
        result.reveal_widget = reveal && widget_selected;
        reveal
    }

    fn root_drop_target(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        pointer: Option<&mut PointerFrame>,
    ) {
        if let Some(frame) = pointer {
            frame.row(
                response.rect.intersect(ui.clip_rect()),
                None,
                &self.tree.drag_scope,
                false,
            );
        }
    }
}

fn disclosure_actions(ui: &mut egui::Ui, filtered: bool) -> Option<bool> {
    let mut result = None;
    for (label, collapsed) in DISCLOSURE {
        if ui
            .add_enabled(!filtered, egui::Button::new(label))
            .on_disabled_hover_text("Clear the entity filter to change disclosure.")
            .clicked()
        {
            result = Some(collapsed);
        }
    }
    result
}

fn drop_notice(ui: &mut egui::Ui, id: egui::Id) {
    if let Some(message) = ui.data(|data| data.get_temp::<String>(id)) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(ui.visuals().error_fg_color, message);
            let dismiss = ui.small_button("Dismiss");
            if dismiss.clicked() {
                dismiss.surrender_focus();
                ui.data_mut(|data| data.remove::<String>(id));
            }
        });
    }
}

fn attach_ui_action(ui: &mut egui::Ui, available: bool) -> Option<HierarchyAction> {
    (available
        && ui
            .button("Attach UI…")
            .on_hover_text("Create a UI document or share one from another scene")
            .clicked())
    .then_some(HierarchyAction::CreateUiDocument)
}

fn show_ui_document_action(
    ui: &mut egui::Ui,
    widgets: Option<&HierarchyWidgets<'_>>,
) -> Option<HierarchyAction> {
    let action = widgets?.document_action()?;
    ui.button(SHOW_UI_DOCUMENT)
        .on_hover_text("Show the attached document in the Hierarchy and Inspector")
        .clicked()
        .then_some(HierarchyAction::Widget(action))
}

fn use_compact_toolbar(ui: &egui::Ui, context: ToolbarContext<'_, '_>) -> bool {
    let author_labels = [
        Some("Add root"),
        Some("Add child"),
        Some("Scene Settings"),
        Some("Reveal"),
        context
            .widgets
            .filter(|widgets| widgets.is_document_tree())
            .map(|_| SHOW_UI_DOCUMENT),
        context.widgets.map(|_| "Add UI"),
        context.create_ui_document.then_some("Attach UI…"),
    ];
    let author_rows = context
        .availability
        .map_or(0, |_| wrapped_rows(ui, author_labels.into_iter().flatten()));
    let filter_and_tree = if context.empty {
        0
    } else {
        2 + wrapped_rows(ui, DISCLOSURE.map(|(label, _)| label))
    };
    let remaining = ui
        .available_rect_before_wrap()
        .intersect(ui.clip_rect())
        .height();
    remaining
        < (author_rows + filter_and_tree) as f32
            * (hierarchy_row_height(ui) + ui.spacing().item_spacing.y)
}

fn wrapped_rows<'a>(ui: &egui::Ui, labels: impl IntoIterator<Item = &'a str>) -> usize {
    let mut rows = 1;
    let mut occupied = 0.0;
    for label in labels {
        let width = inspector_button_width(ui, label);
        if occupied > 0.0 && occupied + width > ui.available_width() {
            rows += 1;
            occupied = 0.0;
        }
        occupied += width + ui.spacing().item_spacing.x;
    }
    rows
}
