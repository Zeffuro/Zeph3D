use std::sync::Arc;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::Scene;
use zeph_ui::{
    Node, TextAlignment, TextEffects, TextFace, TextFormat, TextOutline, TextShadow, Widget,
};

use crate::editor::workbench_inspector::{property_row, property_section};

use super::{AssetPicker, inspector::WidgetInputs};

pub(super) fn controls(
    ui: &mut egui::Ui,
    scene: &Scene,
    node: &mut Node,
    picker: &mut AssetPicker,
    fonts: &Arc<[AssetId]>,
    inputs: &mut WidgetInputs<'_>,
    searching: bool,
) {
    let unicode_label = matches!(node.kind, Widget::ShapedLabel { .. });
    if scene.uses_shaped_ui_font() {
        face_picker(ui, node, picker, fonts, unicode_label);
    }
    let size = node.resolved_font_size(scene.uses_shaped_ui_font());
    font_size(ui, node, inputs, size);
    let shaped = scene.uses_shaped_ui_font() && node.uses_proportional_text();
    property_section(ui, "Spacing and alignment", false, searching, |ui| {
        let format = &mut node.text_format;
        property_row(ui, "Alignment", |ui, _| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut format.alignment, TextAlignment::Start, "Start")
                    .on_hover_text("Left for left-to-right text and right for right-to-left text.");
                ui.selectable_value(&mut format.alignment, TextAlignment::Center, "Center");
                ui.selectable_value(&mut format.alignment, TextAlignment::End, "End")
                    .on_hover_text("Right for left-to-right text and left for right-to-left text.");
            })
        });
        if shaped {
            property_row(ui, "Kerning", |ui, row| {
                ui.checkbox(&mut format.kerning, "")
                    .labelled_by(row)
                    .on_hover_text("Use the font's spacing adjustments for letter pairs.");
            });
        }
        spacing(ui, "Letter spacing", &mut format.letter_spacing, inputs);
        if unicode_label {
            spacing(ui, "Line spacing", &mut format.line_spacing, inputs);
        }
        if ui
            .add_enabled(
                *format != TextFormat::default(),
                egui::Button::new("Reset spacing and alignment"),
            )
            .clicked()
        {
            *format = TextFormat::default();
        }
    });
    property_section(
        ui,
        "Outline and shadow",
        !node.text_effects.is_empty(),
        searching,
        |ui| effects(ui, &mut node.text_effects, inputs),
    );
}

pub(super) fn entry_controls(
    ui: &mut egui::Ui,
    scene: &Scene,
    node: &mut Node,
    picker: &mut AssetPicker,
    fonts: &Arc<[AssetId]>,
    inputs: &mut WidgetInputs<'_>,
) {
    if scene.uses_shaped_ui_font() {
        face_picker(ui, node, picker, fonts, true);
    }
    let size = node.font_size.unwrap_or(12.0);
    font_size(ui, node, inputs, size);
}

fn font_size(ui: &mut egui::Ui, node: &mut Node, inputs: &mut WidgetInputs<'_>, before: f32) {
    property_row(ui, "Font size", |ui, row| {
        ui.horizontal_wrapped(|ui| {
            let mut size = before;
            inputs
                .number(
                    ui,
                    egui::DragValue::new(&mut size)
                        .range(Node::FONT_SIZE_RANGE)
                        .suffix(" px"),
                )
                .labelled_by(row);
            if size != before {
                node.font_size = Some(size);
            }
            let reset = ui.add_enabled(node.font_size.is_some(), egui::Button::new("Reset"));
            ui.ctx().accesskit_node_builder(reset.id, |node| {
                node.set_label("Reset Font size");
            });
            if reset.clicked() {
                node.font_size = None;
            }
        })
    });
}

fn effects(ui: &mut egui::Ui, effects: &mut TextEffects, inputs: &mut WidgetInputs<'_>) {
    let mut outline_enabled = effects.outline.is_some();
    if ui.checkbox(&mut outline_enabled, "Outline").changed() {
        effects.outline = outline_enabled.then(TextOutline::default);
    }
    if let Some(outline) = &mut effects.outline {
        property_row(ui, "Width", |ui, _| {
            ui.horizontal_wrapped(|ui| {
                let width = inputs.number(
                    ui,
                    egui::DragValue::new(&mut outline.width)
                        .range(TextOutline::WIDTH_RANGE)
                        .speed(0.1)
                        .suffix(" px"),
                );
                ui.ctx().accesskit_node_builder(width.id, |node| {
                    node.set_label("Outline width");
                });
                ui.color_edit_button_rgba_unmultiplied(&mut outline.color)
                    .on_hover_text("Outline color");
            })
        });
    }
    let mut shadow_enabled = effects.shadow.is_some();
    if ui.checkbox(&mut shadow_enabled, "Shadow").changed() {
        effects.shadow = shadow_enabled.then(TextShadow::default);
    }
    if let Some(shadow) = &mut effects.shadow {
        property_row(ui, "Offset", |ui, _| {
            ui.horizontal_wrapped(|ui| {
                for ((prefix, name), value) in
                    [("X ", "Shadow offset X"), ("Y ", "Shadow offset Y")]
                        .into_iter()
                        .zip(&mut shadow.offset)
                {
                    let offset = inputs.number(
                        ui,
                        egui::DragValue::new(value)
                            .range(TextShadow::OFFSET_RANGE)
                            .speed(0.25)
                            .prefix(prefix)
                            .suffix(" px"),
                    );
                    ui.ctx().accesskit_node_builder(offset.id, |node| {
                        node.set_label(name);
                    });
                }
                ui.color_edit_button_rgba_unmultiplied(&mut shadow.color)
                    .on_hover_text("Shadow color");
            })
        });
    }
}

fn spacing(ui: &mut egui::Ui, label: &str, value: &mut f32, inputs: &mut WidgetInputs<'_>) {
    property_row(ui, label, |ui, row| {
        inputs
            .number(
                ui,
                egui::DragValue::new(value)
                    .range(TextFormat::SPACING_RANGE)
                    .speed(0.25)
                    .suffix(" px"),
            )
            .labelled_by(row);
    });
}

fn face_picker(
    ui: &mut egui::Ui,
    node: &mut Node,
    picker: &mut AssetPicker,
    fonts: &Arc<[AssetId]>,
    unicode_label: bool,
) {
    property_row(ui, "Font", |ui, row| {
        let name = match node.font {
            TextFace::Default if unicode_label => "Default (Ubuntu Light)",
            TextFace::Default => "Default",
            TextFace::Pixel => "Pixel",
            TextFace::Proportional => "Ubuntu Light",
        };
        egui::ComboBox::from_id_salt("ui-widget-font")
            .selected_text(node.typeface.as_ref().map_or(name, AssetId::as_str))
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                for (face, label) in [
                    (
                        TextFace::Default,
                        if unicode_label {
                            "Default (Ubuntu Light)"
                        } else {
                            "Default"
                        },
                    ),
                    (TextFace::Pixel, "Pixel"),
                    (TextFace::Proportional, "Ubuntu Light"),
                ] {
                    if unicode_label && face == TextFace::Pixel
                        || node.kind == Widget::TextEntry && face != TextFace::Default
                    {
                        continue;
                    }
                    if ui
                        .selectable_label(node.typeface.is_none() && node.font == face, label)
                        .clicked()
                    {
                        node.typeface = None;
                        node.font = face;
                        ui.close();
                    }
                }
                if fonts.is_empty() {
                    ui.weak("Import a TTF or OTF in Assets to add a font.");
                } else if let Some(id) =
                    picker.choose(ui, fonts, node.typeface.as_ref(), "project fonts")
                {
                    node.typeface = Some(id);
                    node.font = TextFace::Default;
                }
            })
            .response
            .labelled_by(row);
    });
}
