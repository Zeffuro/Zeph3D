use std::collections::BTreeMap;

use eframe::egui;
use zeph_render::editing::RuntimeUiEdit;
use zeph_render::{Project, Scene};
use zeph_ui::{Document, Flow, Layer, Node, ToggleSetting, Widget, WidgetId};

use crate::editor::workbench_inspector::{matches_property_filter, property_row, property_section};

use super::PreviewSettings;

mod behavior;
pub(super) use behavior::ActionListDraft;
mod layout;

pub(super) fn preview_guides(
    ui: &mut egui::Ui,
    mut settings: PreviewSettings,
    enabled: bool,
    show_focus: &mut bool,
) -> Option<PreviewSettings> {
    let mut changed = false;
    ui.add_enabled_ui(enabled, |ui| {
        egui::CollapsingHeader::new("Safe area").show(ui, |ui| {
            for (index, label) in ["Left", "Top", "Right", "Bottom"].into_iter().enumerate() {
                let full = if index % 2 == 0 {
                    settings.width
                } else {
                    settings.height
                };
                let max = (full as f32 - settings.insets[(index + 2) % 4] - 1.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.label(label);
                    changed |= ui
                        .add(egui::DragValue::new(&mut settings.insets[index]).range(0.0..=max))
                        .changed();
                });
            }
        });
        ui.checkbox(show_focus, "Focus guides");
    });
    changed.then_some(settings)
}

pub(super) fn layer_label(layer: Layer) -> String {
    match layer {
        Layer::Hud => "HUD",
        Layer::Pause => "Pause",
        Layer::Settings => "Settings",
        Layer::Confirm => "Confirmation",
        Layer::Named(ref id) => id.as_str(),
    }
    .into()
}

pub(in crate::editor) fn widget_kind(node: &Node) -> &'static str {
    match node.kind {
        Widget::Panel => match node.layout.flow {
            Flow::Overlay => "Panel",
            Flow::Row => "Row",
            Flow::Column => "Column",
            Flow::Grid => "Grid",
        },
        Widget::Section { .. } => "Collapsible Section",
        Widget::Label => "Label",
        Widget::ShapedLabel { .. } => "Unicode label",
        Widget::Image => "Image",
        Widget::TextEntry => "Profile name",
        Widget::Button { .. } => "Button",
        Widget::Slider { .. } => "Slider",
        Widget::ProgressBar { .. } => "Progress Bar",
        Widget::Toggle { .. } => "Toggle",
        Widget::ChoiceList { .. } => "Choice list",
        Widget::ItemList { .. } => "Item list",
    }
}

pub(super) fn widget_name(node: &Node) -> &str {
    if node.text.is_empty() {
        widget_kind(node)
    } else {
        &node.text
    }
}

pub(super) fn widget_label(node: &Node) -> String {
    format!("{} ({})", widget_name(node), node.id)
}

pub(in crate::editor) struct DocumentTree<'a> {
    widgets: BTreeMap<WidgetId, &'a Node>,
}

impl<'a> DocumentTree<'a> {
    pub(in crate::editor) fn new(document: &'a Document) -> Self {
        Self {
            widgets: document.nodes.iter().map(|node| (node.id, node)).collect(),
        }
    }

    pub(in crate::editor) fn ancestry(&self, node: &'a Node) -> impl Iterator<Item = &'a Node> {
        std::iter::successors(Some(node), |node| self.widgets.get(&node.parent?).copied())
    }

    fn layer(&self, node: &'a Node) -> Layer {
        self.ancestry(node)
            .last()
            .and_then(|root| root.layer)
            .unwrap_or_default()
    }

    fn focusable(&self, layer: Layer) -> impl Iterator<Item = &'a Node> {
        self.widgets
            .values()
            .copied()
            .filter(move |node| node.kind.interactive() && self.layer(node) == layer)
    }
}

pub(super) struct WidgetInputs<'a> {
    pub(super) active: Option<egui::Id>,
    pub(super) dragging: bool,
    pub(super) focus_text: bool,
    pub(super) named_action: &'a mut Option<String>,
    pub(super) action_list: &'a mut Option<ActionListDraft>,
}

impl WidgetInputs<'_> {
    fn text(&mut self, response: &egui::Response) {
        if std::mem::take(&mut self.focus_text) {
            response.scroll_to_me(None);
            response.request_focus();
        }
        self.track(response);
    }

    fn track(&mut self, response: &egui::Response) {
        if response.enabled() && !self.dragging && response.has_focus() {
            self.active = Some(response.id);
        }
    }

    pub(super) fn number(
        &mut self,
        ui: &mut egui::Ui,
        value: egui::DragValue<'_>,
    ) -> egui::Response {
        self.formatted_number(ui, value, |number| (number as f32).to_string())
    }

    pub(super) fn number_f64(&mut self, ui: &mut egui::Ui, value: egui::DragValue<'_>) {
        self.formatted_number(ui, value, |number| number.to_string());
    }

    fn formatted_number(
        &mut self,
        ui: &mut egui::Ui,
        value: egui::DragValue<'_>,
        format: impl Fn(f64) -> String + 'static,
    ) -> egui::Response {
        let id = ui.next_auto_id();
        let context = ui.ctx().clone();
        let display = ui.style().number_formatter.clone();
        let response = ui.add(value.clamp_existing_to_range(false).custom_formatter(
            move |number, decimals| {
                // DragValue can move focus before creating the buffer it parses on blur.
                if context.memory(|memory| memory.has_focus(id)) {
                    format(number)
                } else {
                    display.format(number, decimals)
                }
            },
        ));
        if response.enabled() && response.dragged() {
            self.dragging = true;
            self.active = Some(response.id);
        } else {
            self.track(&response);
        }
        response
    }
}

pub(super) struct Sections<'a> {
    filter: &'a str,
    matched: bool,
}

impl Sections<'_> {
    pub(super) fn show<T>(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        default_open: bool,
        labels: &[&str],
        controls: impl FnOnce(&mut egui::Ui) -> T,
    ) -> Option<T> {
        let matches = self.filter.split_whitespace().all(|word| {
            matches_property_filter(word, &[title]) || matches_property_filter(word, labels)
        });
        if !matches {
            return None;
        }
        self.matched = true;
        property_section(ui, title, default_open, !self.filter.is_empty(), controls)
    }

    pub(super) fn searching(&self) -> bool {
        !self.filter.is_empty()
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "The widget inspector keeps editable inputs and caller-provided controls separate"
)]
pub(super) fn widget(
    ui: &mut egui::Ui,
    document: &Document,
    scene: &Scene,
    project: &Project,
    layer: Layer,
    node: &mut Node,
    inputs: &mut WidgetInputs<'_>,
    filter: &str,
    content_controls: impl FnOnce(&mut egui::Ui, &mut Sections<'_>, &mut Node, &mut WidgetInputs<'_>),
) {
    let mut sections = Sections {
        filter,
        matched: false,
    };
    let tree = DocumentTree::new(document);
    sections.show(
        ui,
        "Widget",
        true,
        &[
            "text",
            "header",
            "wrap",
            "parent",
            "disabled",
            "hidden",
            "control hints",
            "initially expanded",
        ],
        |ui| {
            widget_fields(ui, node, inputs);
            let parents = document.nodes.iter().filter(|candidate| {
                candidate.kind.is_container()
                    && tree.layer(candidate) == layer
                    && !tree
                        .ancestry(candidate)
                        .any(|ancestor| ancestor.id == node.id)
            });
            if widget_choice(ui, "Parent", &mut node.parent, parents, "Page root") {
                node.layer = node.parent.is_none().then_some(layer);
            }
        },
    );
    let behavior_labels = match node.kind {
        Widget::Button { .. } => &[
            "action",
            "action ID",
            "action list",
            "signal name",
            "widget operations",
            "save slot",
            "target",
            "menu shortcut",
        ][..],
        Widget::Slider { .. } => &["minimum", "maximum", "step"],
        Widget::Toggle { .. } => &["setting", "control hints"],
        Widget::ChoiceList { .. } => &["visible rows", "scale presets"],
        _ => &[],
    };
    if !behavior_labels.is_empty() {
        let searching = sections.searching();
        sections.show(ui, "Behavior", true, behavior_labels, |ui| {
            behavior::controls(
                ui,
                document,
                scene,
                project,
                layer,
                node.id,
                &mut node.kind,
                inputs,
            );
            if let Widget::ChoiceList { rows, .. } = &mut node.kind {
                behavior::choices(ui, rows, &mut node.choices, inputs, searching);
            }
            if matches!(node.kind, Widget::Button { .. }) {
                behavior::menu_shortcut(ui, project.input_map(), &mut node.menu_action);
            }
        });
    }
    if let Widget::ProgressBar { bar } = &mut node.kind {
        sections.show(
            ui,
            "Progress Bar",
            true,
            &[
                "value",
                "minimum",
                "maximum",
                "direction",
                "fill",
                "track",
                "design preview",
                "variable",
            ],
            |ui| super::progress::controls(ui, project, scene, bar, inputs),
        );
    }
    if matches!(node.kind, Widget::ItemList { .. }) {
        sections.show(
            ui,
            "Item list",
            true,
            &[
                "items variable",
                "selected ID",
                "filter variable",
                "visible rows",
                "show item icons",
            ],
            |ui| {
                super::item_list::controls(ui, project, scene, &mut node.kind, inputs);
            },
        );
    }
    content_controls(ui, &mut sections, node, inputs);
    layout::show(ui, &mut sections, &mut node.layout, &node.kind, inputs);
    if node.kind.interactive() {
        sections.show(
            ui,
            "Focus links",
            false,
            &["up", "down", "left", "right"],
            |ui| {
                for (label, target) in [
                    ("Up", &mut node.navigation.up),
                    ("Down", &mut node.navigation.down),
                    ("Left", &mut node.navigation.left),
                    ("Right", &mut node.navigation.right),
                ] {
                    widget_choice(
                        ui,
                        label,
                        target,
                        tree.focusable(layer)
                            .filter(|candidate| candidate.id != node.id),
                        "Automatic",
                    );
                }
            },
        );
    }
    if !sections.matched {
        ui.weak("No matching properties");
    }
}

pub(super) fn linked_widget(
    ui: &mut egui::Ui,
    node: &mut Node,
    inputs: &mut WidgetInputs<'_>,
    filter: &str,
    content_controls: impl FnOnce(&mut egui::Ui, &mut Sections<'_>),
) {
    let mut sections = Sections {
        filter,
        matched: false,
    };
    sections.show(
        ui,
        "Instance overrides",
        true,
        &[
            "local overrides",
            "text",
            "header",
            "layout",
            "size",
            "offset",
            "width",
            "height",
        ],
        |ui| {
            caption(ui, node, inputs);
            layout::size_and_offset(
                ui,
                &mut node.layout,
                matches!(node.kind, Widget::Section { .. }),
                inputs,
            );
        },
    );
    content_controls(ui, &mut sections);
    if !sections.matched {
        ui.weak("No matching properties");
    }
}

fn caption(ui: &mut egui::Ui, node: &mut Node, inputs: &mut WidgetInputs<'_>) {
    let id = ui.make_persistent_id(("widget-caption", node.id));
    if matches!(node.kind, Widget::ShapedLabel { .. }) {
        property_row(ui, "Text", |ui, row| {
            let text = caption_input(ui, id, &mut node.text, true)
                .labelled_by(row)
                .on_hover_text(
                    "Enter or Shift+Enter adds a line. Click away or press Ctrl+Enter to apply.",
                );
            if text.has_focus()
                && ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                })
            {
                text.surrender_focus();
            }
            inputs.text(&text);
        });
    } else if !matches!(
        node.kind,
        Widget::ChoiceList { .. }
            | Widget::ItemList { .. }
            | Widget::Image
            | Widget::ProgressBar { .. }
    ) {
        let label = if matches!(node.kind, Widget::Section { .. }) {
            "Header text"
        } else {
            "Text"
        };
        property_row(ui, label, |ui, row| {
            inputs.text(&caption_input(ui, id, &mut node.text, false).labelled_by(row));
        });
    }
}

fn caption_input(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &mut String,
    multiline: bool,
) -> egui::Response {
    use egui::accesskit::{Action, ActionData};

    // Reserve the same ID slot as an ordinary TextEdit.
    ui.skip_ahead_auto_ids(1);
    if ui.is_enabled() {
        let replacement = ui.input_mut(|input| {
            let mut replacement = None;
            input.consume_accesskit_action_requests(id, |request| {
                if request.action == Action::SetValue
                    && let Some(ActionData::Value(text)) = &request.data
                {
                    replacement = Some(text.clone());
                    return true;
                }
                false
            });
            replacement
        });
        if let Some(text) = replacement {
            let text = text.replace("\r\n", "\n");
            *value = if multiline {
                text
            } else {
                text.replace(['\r', '\n'], " ")
            };
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let caret = egui::text::CCursor::new(value.chars().count());
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(caret)));
            state.store(ui.ctx(), id);
        }
    }
    let editor = if multiline {
        egui::TextEdit::multiline(value)
    } else {
        egui::TextEdit::singleline(value)
    };
    let response = ui.add(editor.id(id));
    if response.enabled() {
        ui.ctx()
            .accesskit_node_builder(id, |node| node.add_action(Action::SetValue));
    }
    response
}

fn widget_fields(ui: &mut egui::Ui, node: &mut Node, inputs: &mut WidgetInputs<'_>) {
    caption(ui, node, inputs);
    if let Widget::ShapedLabel { wrap } = &mut node.kind {
        property_row(ui, "Wrap text", |ui, row| {
            ui.checkbox(wrap, "").labelled_by(row);
        });
    }
    for (label, value) in [
        ("Disabled", &mut node.disabled),
        ("Hidden", &mut node.hidden),
    ] {
        property_row(ui, label, |ui, row| {
            ui.checkbox(value, "").labelled_by(row);
        });
    }
    let mut needs_hints = node.visible_if == Some(ToggleSetting::ControlHints);
    if property_row(ui, "Control hints only", |ui, row| {
        ui.checkbox(&mut needs_hints, "")
            .labelled_by(row)
            .on_hover_text("Show this widget when control hints are enabled.")
            .changed()
    }) {
        node.visible_if = needs_hints.then_some(ToggleSetting::ControlHints);
    }
    if let Widget::Section { initially_open } = &mut node.kind {
        property_row(ui, "Initially expanded", |ui, row| {
            ui.checkbox(initially_open, "").labelled_by(row);
        });
    }
}

pub(super) fn widget_style(ui: &mut egui::Ui, node: &mut Node) {
    property_row(ui, "Style", |ui, row| {
        egui::ComboBox::from_id_salt("ui-widget-style")
            .selected_text(if matches!(node.style.as_str(), "" | "shaped") {
                "Default style"
            } else {
                &node.style
            })
            .show_ui(ui, |ui| {
                for (style, label) in [
                    ("", "Default style"),
                    ("container", "Container"),
                    ("title", "Title"),
                    ("hint", "Hint"),
                ] {
                    ui.selectable_value(&mut node.style, style.to_owned(), label);
                }
                if matches!(node.kind, Widget::ShapedLabel { .. }) {
                    ui.selectable_value(&mut node.style, "display".to_owned(), "Display");
                }
            })
            .response
            .labelled_by(row);
    });
}

pub(super) fn layer_focus(
    ui: &mut egui::Ui,
    document: &Document,
    layer: Layer,
) -> Option<RuntimeUiEdit> {
    let mut focus = document
        .layers
        .iter()
        .find(|config| config.layer == layer)
        .and_then(|config| config.focus);
    let tree = DocumentTree::new(document);
    widget_choice(
        ui,
        "Initial focus",
        &mut focus,
        tree.focusable(layer),
        "Automatic",
    )
    .then_some(RuntimeUiEdit::SetLayerFocus { layer, focus })
}

pub(super) fn selector(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    label: egui::Id,
    caption: impl Into<egui::WidgetText>,
    choices: impl FnOnce(&mut egui::Ui),
) {
    let width = ui
        .available_rect_before_wrap()
        .intersect(ui.clip_rect())
        .width()
        .max(0.0);
    ui.set_max_width(width);
    if width < ui.spacing().combo_width {
        let spacing = ui.spacing_mut();
        spacing.button_padding.x = 2.0;
        spacing.icon_width = 10.0;
        spacing.icon_spacing = 2.0;
    }
    let response = egui::ComboBox::from_id_salt(id)
        .width(width.min(ui.spacing().combo_width))
        .wrap()
        .selected_text(caption)
        .show_ui(ui, choices)
        .response
        .labelled_by(label);
    if response.gained_focus() && !ui.clip_rect().contains_rect(response.rect) {
        response.scroll_to_me(None);
    }
}

fn widget_choice<'a>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<WidgetId>,
    choices: impl Iterator<Item = &'a Node>,
    none: &str,
) -> bool {
    let choices: Vec<_> = choices.collect();
    let caption = value
        .and_then(|id| choices.iter().find(|node| node.id == id))
        .map_or_else(
            || value.map_or_else(|| none.to_owned(), |id| format!("Widget {id}")),
            |node| widget_label(node),
        );
    property_row(ui, label, |ui, row| {
        let mut changed = false;
        selector(ui, "ui-widget-choice", row, caption, |ui| {
            changed |= ui.selectable_value(value, None, none).changed();
            for node in choices {
                changed |= ui
                    .selectable_value(value, Some(node.id), widget_label(node))
                    .changed();
            }
        });
        changed
    })
}
