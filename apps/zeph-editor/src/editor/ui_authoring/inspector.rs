use std::{collections::BTreeMap, sync::Arc};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::editing::RuntimeUiEdit;
use zeph_ui::{
    Anchor, Choice, Document, Flow, Image, ImageAlpha, ImageFit, Intent, Layer, Node,
    ToggleSetting, Widget, WidgetId,
};

use super::{AssetPicker, LAYERS, PreviewSettings};

pub(super) fn preview_controls(
    ui: &mut egui::Ui,
    mut settings: PreviewSettings,
    enabled: bool,
    show_focus: &mut bool,
) -> Option<PreviewSettings> {
    let mut changed = false;
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt("ui-preview-layer")
            .selected_text(layer_label(settings.layer))
            .show_ui(ui, |ui| {
                for layer in LAYERS {
                    changed |= ui
                        .selectable_value(&mut settings.layer, layer, layer_label(layer))
                        .changed();
                }
            });
        egui::ComboBox::from_id_salt("ui-preview-resolution")
            .selected_text(format!("{} × {}", settings.width, settings.height))
            .show_ui(ui, |ui| {
                for [width, height] in [[960, 600], [1280, 720], [640, 960], [1920, 1080]] {
                    let active = width == settings.width && height == settings.height;
                    if ui
                        .selectable_label(active, format!("{width} × {height}"))
                        .clicked()
                        && !active
                    {
                        [settings.width, settings.height] = [width, height];
                        changed = true;
                    }
                }
            });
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

pub(super) fn layer_label(layer: Layer) -> &'static str {
    match layer {
        Layer::Hud => "HUD",
        Layer::Pause => "Pause",
        Layer::Settings => "Settings",
        Layer::Confirm => "Confirmation",
    }
}

pub(super) fn widget_label(node: &Node) -> String {
    let kind = match node.kind {
        Widget::Panel => "Panel",
        Widget::Label => "Label",
        Widget::ShapedLabel { .. } => "Unicode label",
        Widget::Image => "Image",
        Widget::TextEntry => "Profile name",
        Widget::Button { .. } => "Button",
        Widget::Slider { .. } => "Slider",
        Widget::Toggle { .. } => "Toggle",
        Widget::ChoiceList { .. } => "Choice list",
    };
    if node.text.is_empty() {
        format!("{kind} · {}", node.id)
    } else {
        format!("{} · {}", node.text, node.id)
    }
}

struct DocumentTree<'a> {
    widgets: BTreeMap<WidgetId, &'a Node>,
}

impl<'a> DocumentTree<'a> {
    fn new(document: &'a Document) -> Self {
        Self {
            widgets: document.nodes.iter().map(|node| (node.id, node)).collect(),
        }
    }

    fn ancestry(&self, node: &'a Node) -> impl Iterator<Item = &'a Node> {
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

pub(super) fn widget(ui: &mut egui::Ui, document: &Document, layer: Layer, node: &mut Node) {
    ui.heading(widget_label(node));
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut node.disabled, "Disabled");
        ui.checkbox(&mut node.hidden, "Hidden");
    });
    let mut needs_hints = node.visible_if == Some(ToggleSetting::ControlHints);
    if ui
        .checkbox(&mut needs_hints, "Visible when control hints are on")
        .changed()
    {
        node.visible_if = needs_hints.then_some(ToggleSetting::ControlHints);
    }
    if let Widget::ShapedLabel { wrap } = &mut node.kind {
        ui.label("Text");
        ui.text_edit_multiline(&mut node.text);
        ui.checkbox(wrap, "Wrap text");
    } else if !matches!(node.kind, Widget::ChoiceList { .. } | Widget::Image) {
        ui.label("Text");
        ui.text_edit_singleline(&mut node.text);
    }
    egui::ComboBox::from_id_salt("ui-widget-style")
        .selected_text(if node.style.is_empty() {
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
        });

    let tree = DocumentTree::new(document);
    let parents = document.nodes.iter().filter(|candidate| {
        candidate.kind == Widget::Panel
            && tree.layer(candidate) == layer
            && !tree
                .ancestry(candidate)
                .any(|ancestor| ancestor.id == node.id)
    });
    if widget_choice(ui, "Parent", &mut node.parent, parents, "Layer root") {
        node.layer = node.parent.is_none().then_some(layer);
    }
    behavior(ui, layer, &mut node.kind);
    if let Widget::ChoiceList { rows, .. } = &mut node.kind {
        choices(ui, rows, &mut node.choices);
    }
    egui::CollapsingHeader::new("Layout")
        .default_open(true)
        .show(ui, |ui| {
            layout(ui, &mut node.layout, node.kind == Widget::Panel);
        });
    if node.kind.interactive() {
        egui::CollapsingHeader::new("Focus links").show(ui, |ui| {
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
        });
    }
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
    let mut changed = false;
    ui.label(label);
    egui::ComboBox::from_id_salt(("ui-widget-choice", label))
        .selected_text(caption)
        .show_ui(ui, |ui| {
            changed |= ui.selectable_value(value, None, none).changed();
            for node in choices {
                changed |= ui
                    .selectable_value(value, Some(node.id), widget_label(node))
                    .changed();
            }
        });
    changed
}

fn behavior(ui: &mut egui::Ui, layer: Layer, kind: &mut Widget) {
    match kind {
        Widget::Button { intent } => {
            let options: &[Intent] = match layer {
                Layer::Hud => &[Intent::Pause],
                Layer::Pause => &[Intent::Resume, Intent::OpenSettings],
                Layer::Settings => &[
                    Intent::AcceptSettings,
                    Intent::CancelSettings,
                    Intent::OpenConfirm,
                ],
                Layer::Confirm => &[Intent::Confirm, Intent::CancelConfirm],
            };
            ui.label("Action");
            egui::ComboBox::from_id_salt("ui-intent")
                .selected_text(intent_label(*intent))
                .show_ui(ui, |ui| {
                    for &option in options {
                        ui.selectable_value(intent, option, intent_label(option));
                    }
                });
        }
        Widget::Slider {
            min,
            max,
            step,
            value,
            ..
        } => {
            for (label, field, range) in [
                ("Minimum", &mut *min, 0.75..=1.5),
                ("Maximum", &mut *max, 0.75..=1.5),
                ("Step", step, 0.001..=0.75),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(field).speed(0.005).range(range));
                });
            }
            if *min <= *max {
                *value = (*value).clamp(*min, *max);
            }
        }
        Widget::Toggle {
            setting: ToggleSetting::ControlHints,
        } => {
            ui.label("Setting  Control hints");
        }
        Widget::Label
        | Widget::ShapedLabel { .. }
        | Widget::Image
        | Widget::Panel
        | Widget::ChoiceList { .. }
        | Widget::TextEntry => {}
    }
}

fn choices(ui: &mut egui::Ui, rows: &mut u8, choices: &mut Vec<Choice>) {
    ui.add(
        egui::DragValue::new(rows)
            .range(1..=zeph_ui::MAX_VISIBLE_CHOICES)
            .prefix("Visible rows "),
    );
    egui::CollapsingHeader::new("Scale presets")
        .default_open(true)
        .show(ui, |ui| {
            let count = choices.len();
            let mut remove = None;
            let mut swap = None;
            for (index, choice) in choices.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut choice.label).desired_width(95.0));
                        ui.add(
                            egui::DragValue::new(&mut choice.value)
                                .speed(0.005)
                                .range(0.75..=1.5),
                        );
                        if ui.add_enabled(index > 0, egui::Button::new("↑")).clicked() {
                            swap = Some((index, index - 1));
                        }
                        if ui
                            .add_enabled(index + 1 < count, egui::Button::new("↓"))
                            .clicked()
                        {
                            swap = Some((index, index + 1));
                        }
                        if ui
                            .add_enabled(count > 1, egui::Button::new("Remove"))
                            .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            }
            if let Some(index) = remove {
                choices.remove(index);
            } else if let Some((from, to)) = swap {
                choices.swap(from, to);
            }
            if ui
                .add_enabled(
                    choices.len() < zeph_ui::MAX_CHOICES,
                    egui::Button::new("Add preset"),
                )
                .clicked()
                && let Some(value) = (750..=1500)
                    .step_by(5)
                    .map(|value| value as f32 / 1000.0)
                    .find(|value| choices.iter().all(|choice| choice.value != *value))
            {
                choices.push(Choice {
                    label: format!("{:.1}%", value * 100.0),
                    value,
                });
            }
        });
}

fn intent_label(intent: Intent) -> &'static str {
    match intent {
        Intent::Pause => "Pause",
        Intent::Resume => "Resume",
        Intent::OpenSettings => "Open settings",
        Intent::AcceptSettings => "Apply settings",
        Intent::CancelSettings => "Cancel settings",
        Intent::OpenConfirm => "Open confirmation",
        Intent::Confirm => "Confirm",
        Intent::CancelConfirm => "Cancel confirmation",
        Intent::HostAction { .. } => "Host action",
        Intent::SetSetting { .. } => "Set scale",
        Intent::SetToggle { .. } => "Set toggle",
    }
}

pub(super) fn image(
    ui: &mut egui::Ui,
    image: &mut Image,
    picker: &mut AssetPicker,
    textures: &Arc<[AssetId]>,
) {
    let label = ui.label("Texture");
    egui::ComboBox::from_id_salt("ui-image-texture")
        .selected_text(image.texture.as_str())
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            if let Some(id) = picker.choose(ui, textures, Some(&image.texture), "textures") {
                image.texture = id;
            }
        })
        .response
        .labelled_by(label.id);
    ui.horizontal_wrapped(|ui| {
        ui.label("Fit");
        for (fit, label) in [
            (ImageFit::Contain, "Contain"),
            (ImageFit::Cover, "Cover"),
            (ImageFit::Stretch, "Stretch"),
        ] {
            ui.selectable_value(&mut image.fit, fit, label);
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Transparency");
        ui.selectable_value(&mut image.alpha, ImageAlpha::Cutout, "Cutout");
        ui.selectable_value(&mut image.alpha, ImageAlpha::Blend, "Alpha Blend");
    });
}

fn layout(ui: &mut egui::Ui, layout: &mut zeph_ui::Layout, panel: bool) {
    ui.label("Child layout");
    egui::ComboBox::from_id_salt("ui-layout-flow")
        .selected_text(format!("{:?}", layout.flow))
        .show_ui(ui, |ui| {
            for (flow, label) in [
                (Flow::Overlay, "Overlay"),
                (Flow::Row, "Row"),
                (Flow::Column, "Column"),
                (Flow::Grid, "Grid"),
            ] {
                ui.selectable_value(&mut layout.flow, flow, label);
            }
        });
    if layout.flow == Flow::Grid {
        ui.add(
            egui::DragValue::new(&mut layout.columns)
                .range(1..=32)
                .prefix("Columns "),
        );
    }
    for (index, label) in ["Horizontal anchor", "Vertical anchor"]
        .into_iter()
        .enumerate()
    {
        ui.label(label);
        egui::ComboBox::from_id_salt(("ui-anchor", index))
            .selected_text(format!("{:?}", layout.anchor[index]))
            .show_ui(ui, |ui| {
                for (anchor, label) in [
                    (Anchor::Start, "Start"),
                    (Anchor::Center, "Center"),
                    (Anchor::End, "End"),
                    (Anchor::Stretch, "Stretch"),
                ] {
                    ui.selectable_value(&mut layout.anchor[index], anchor, label);
                }
            });
    }
    optional_size(ui, "Use fixed size", &mut layout.size, [160.0, 36.0]);
    ui.label("Minimum size");
    dimensions(ui, &mut layout.min_size);
    optional_size(
        ui,
        "Limit maximum size",
        &mut layout.max_size,
        [960.0, 600.0],
    );
    ui.add(
        egui::DragValue::new(&mut layout.gap)
            .range(0.0..=16384.0)
            .prefix("Gap "),
    );
    for (label, value) in [
        "Left padding",
        "Top padding",
        "Right padding",
        "Bottom padding",
    ]
    .into_iter()
    .zip(&mut layout.padding)
    {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(egui::DragValue::new(value).range(0.0..=16384.0));
        });
    }
    ui.checkbox(&mut layout.clip, "Clip children");
    if panel && layout.flow == Flow::Column {
        ui.checkbox(&mut layout.scroll_y, "Scroll vertically");
    } else {
        layout.scroll_y = false;
    }
}

fn optional_size(ui: &mut egui::Ui, label: &str, size: &mut Option<[f32; 2]>, fallback: [f32; 2]) {
    let mut active = size.is_some();
    if ui.checkbox(&mut active, label).changed() {
        *size = active.then_some(fallback);
    }
    if let Some(size) = size {
        dimensions(ui, size);
    }
}

fn dimensions(ui: &mut egui::Ui, size: &mut [f32; 2]) {
    ui.horizontal_wrapped(|ui| {
        for (label, value) in ["Width ", "Height "].into_iter().zip(size) {
            ui.add(
                egui::DragValue::new(value)
                    .range(0.0..=16384.0)
                    .prefix(label),
            );
        }
    });
}
