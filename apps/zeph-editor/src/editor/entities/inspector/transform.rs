use std::cell::Cell;

use eframe::egui::{self, RichText};
use zeph_render::editing::{EntityAxis, EntityPropertyEdit, EntityTransformField, PropertyUnits};
use zeph_render::{EntityTransform, PrefabProperty, PrefabPropertyLayer};

use super::number_drag::{self, NumberField};
use super::{Inspector, InspectorEdit, InspectorMode, MIXED, SelectionView, matches_filter};
use crate::editor::{theme, workbench_inspector::property_number_text};

const AXIS_WIDTH: f32 = 12.0;
const CONTROL_GAP: f32 = 3.0;
const COLUMN_GAP: f32 = 6.0;
const ICON_WIDTH: f32 = 23.0;
const MIN_NUMBER_WIDTH: f32 = 42.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct AxisField {
    property: EntityTransformField,
    axis: EntityAxis,
}

impl AxisField {
    fn value(self, transform: &EntityTransform) -> f32 {
        self.property.values(transform)[self.axis.index()]
    }
}

#[derive(Clone, Copy)]
struct AxisLayout {
    number_width: f32,
    reset_width: f32,
    reset_text: &'static str,
}

fn matches_field(filter: &str, property: EntityTransformField) -> bool {
    let alias = match property.metadata().units {
        PropertyUnits::SceneUnits => "position",
        PropertyUnits::Degrees => "degrees",
        PropertyUnits::Multiplier => "size",
    };
    matches_filter(filter, &["transform", property.metadata().label, alias])
}

pub(super) fn matches_transform(filter: &str) -> bool {
    EntityTransformField::ALL
        .into_iter()
        .any(|property| matches_field(filter, property))
}

impl Inspector {
    pub(super) fn transform(
        &mut self,
        ui: &mut egui::Ui,
        filter: &str,
        selection: &SelectionView<'_>,
        draft: &EntityTransform,
        mode: InspectorMode,
    ) -> Option<InspectorEdit> {
        let mut command = None;
        let linked = selection
            .layers
            .iter()
            .any(|layer| matches!(layer, PrefabPropertyLayer::Linked(_)));
        for property in EntityTransformField::ALL {
            let metadata = property.metadata();
            if !matches_field(filter, property) {
                continue;
            }
            if metadata.units == PropertyUnits::Degrees {
                ui.label("Rotation (degrees)");
            } else {
                ui.label(metadata.label);
            }

            let mut bounds = ui.available_rect_before_wrap();
            bounds.max.x = bounds.max.x.min(ui.clip_rect().max.x);
            let available = bounds.width();
            let axis_overhead = AXIS_WIDTH + 2.0 * CONTROL_GAP;
            let column_width = (available - 2.0 * COLUMN_GAP) / 3.0;
            let single_width = axis_overhead + ICON_WIDTH + MIN_NUMBER_WIDTH;
            let min_column_width = if linked { 118.0 } else { single_width };
            let compact = column_width >= min_column_width;
            let (reset_text, reset_width) = if available < single_width {
                ("↺", ui.spacing().interact_size.y.min(ICON_WIDTH))
            } else if compact || available < 115.0 {
                ("↺", ICON_WIDTH)
            } else {
                ("Default", 53.0)
            };
            let cell_width = if compact { column_width } else { available };
            let axis_layout = AxisLayout {
                number_width: (cell_width - axis_overhead - reset_width).clamp(24.0, 100.0),
                reset_width,
                reset_text,
            };
            let layout = if compact {
                bounds.set_height(ui.spacing().interact_size.y);
                egui::Layout::left_to_right(egui::Align::Center)
            } else {
                egui::Layout::top_down(egui::Align::Min)
            };
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt(metadata.id)
                    .max_rect(bounds)
                    .layout(layout),
                |ui| {
                    ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                    for axis in EntityAxis::ALL {
                        let field = AxisField { property, axis };
                        let edit = ui
                            .push_id(axis.label(), |ui| {
                                self.number(ui, field, selection, draft, mode, axis_layout)
                            })
                            .inner;
                        command = edit.or(command.take());
                    }
                },
            );
            if self
                .invalid_number
                .is_some_and(|field| field.property == property)
            {
                ui.colored_label(ui.visuals().error_fg_color, "Enter a finite number");
            }
        }
        command
    }

    fn number(
        &mut self,
        ui: &mut egui::Ui,
        field: AxisField,
        selection: &SelectionView<'_>,
        draft: &EntityTransform,
        mode: InspectorMode,
        layout: AxisLayout,
    ) -> Option<InspectorEdit> {
        let metadata = field.property.metadata();
        let speed = match metadata.units {
            PropertyUnits::SceneUnits => 0.05,
            PropertyUnits::Degrees => 1.0,
            PropertyUnits::Multiplier => 0.01,
        };
        let current = field.value(&selection.active.transform);
        let mixed = selection.is_mixed(|entity| field.value(&entity.transform).to_bits());
        let original = field.value(draft);
        let key = NumberField::Transform(field);
        let editing = self.drag.filter(|drag| drag.field == key);
        let idle = mode == InspectorMode::Idle && self.drag.is_none();
        let mut value = editing.map_or(if idle { original } else { current }, |drag| drag.value);
        let parsed = Cell::new(None);
        let default = field.value(&EntityTransform::default());
        let show_mixed = mixed && editing.is_none() && original.to_bits() == current.to_bits();
        let formatter = ui.style().number_formatter.clone();
        let property_label = metadata.label;
        let axis = field.axis.label();
        let prefab_property = PrefabProperty::TransformAxis {
            property: field.property,
            axis: field.axis,
        };
        let origins = selection.origins(&prefab_property);
        let row_origin = origins.row();
        let can_revert = origins.can_revert();
        let can_default = mixed || original.to_bits() != default.to_bits();
        let reset_text = if can_revert && layout.reset_text == "Default" {
            "Revert"
        } else {
            layout.reset_text
        };
        let default_help = format!("Reset {property_label} {axis} to {default}");
        let revert_help =
            || format!("Restore inherited {property_label} {axis} on overridden entities");
        let describe_action = |button: egui::Response, action: &str, help: &str| {
            let disabled_help = if idle {
                help
            } else {
                "Finish the current edit first"
            };
            button.ctx.accesskit_node_builder(button.id, |node| {
                node.set_label(format!("{action} {property_label} {axis}"));
                node.set_description(disabled_help);
            });
            button
                .on_hover_text(help)
                .on_disabled_hover_text(disabled_help)
                .clicked()
        };
        let height = ui.spacing().interact_size.y;
        let mut row = |ui: &mut egui::Ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = CONTROL_GAP;
                if layout.number_width < MIN_NUMBER_WIDTH {
                    ui.spacing_mut().button_padding.x = 1.0;
                }
                let label = ui
                    .add_sized(
                        [AXIS_WIDTH, height],
                        egui::Label::new(theme::axis_text(ui, axis)),
                    )
                    .on_hover_text(format!("{property_label} {axis}"));
                theme::qualify_axis_label(&label, property_label, axis);
                let number_size = egui::vec2(layout.number_width, height);
                if mode == InspectorMode::ExternalPreview {
                    let value = if mixed {
                        MIXED.to_owned()
                    } else {
                        formatter.format(f64::from(current), 0..=6)
                    };
                    let mut text = RichText::new(value);
                    if current.to_bits() != original.to_bits() {
                        text = text.color(theme::editing(ui));
                    }
                    ui.add_sized(number_size, egui::Label::new(text).truncate())
                        .labelled_by(label.id)
                        .on_hover_text(value_hint(mixed, current));
                    ui.allocate_space(egui::vec2(layout.reset_width, height));
                    return None;
                }

                let drag = egui::DragValue::new(&mut value)
                    .speed(speed)
                    .update_while_editing(false)
                    .custom_formatter(|value, precision| {
                        if show_mixed && value as f32 == current {
                            MIXED.to_owned()
                        } else {
                            property_number_text(&formatter, value, precision, None)
                        }
                    })
                    .custom_parser(|text| {
                        let text = text.trim();
                        if text == MIXED {
                            return None;
                        }
                        let number = text.parse::<f32>().ok().filter(|value| value.is_finite());
                        parsed.set(Some(number));
                        number.map(f64::from)
                    });
                let (rect, _) = ui.allocate_exact_size(number_size, egui::Sense::hover());
                let mut number = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("number")
                        .max_rect(rect)
                        .layout(egui::Layout::centered_and_justified(
                            egui::Direction::LeftToRight,
                        )),
                );
                number.shrink_clip_rect(rect);
                number.spacing_mut().interact_size = number_size;
                let hint = value_hint(show_mixed, editing.map_or(current, |drag| drag.value));
                let response = number
                    .add_enabled(idle || editing.is_some(), drag)
                    .labelled_by(label.id)
                    .on_hover_text(&hint)
                    .on_disabled_hover_text(hint);
                if editing.is_some() {
                    let mark = rect.shrink(2.0);
                    ui.painter().line_segment(
                        [mark.left_bottom(), mark.right_bottom()],
                        egui::Stroke::new(1.0, theme::editing(ui)),
                    );
                }
                let reset = ui
                    .add_enabled_ui(idle && (can_revert || can_default), |ui| {
                        ui.add_sized([layout.reset_width, height], egui::Button::new(reset_text))
                    })
                    .inner;
                let reset = if can_revert {
                    describe_action(reset, "Revert", &revert_help())
                } else {
                    describe_action(reset, "Reset", &default_help)
                };
                Some((response, reset))
            })
            .inner
        };
        let (controls, reset_default) = if let Some(origin) = row_origin {
            ui.vertical(|ui| {
                let result = row(ui);
                let reset_default = ui
                    .horizontal(|ui| {
                        origin.show(ui);
                        can_revert
                            && mode != InspectorMode::ExternalPreview
                            && describe_action(
                                ui.add_enabled(
                                    idle && can_default,
                                    egui::Button::new("Default").small(),
                                ),
                                "Reset",
                                &default_help,
                            )
                    })
                    .inner;
                (result, reset_default)
            })
            .inner
        } else {
            (row(ui), false)
        };
        let (response, reset) = controls?;
        let property = |value| EntityPropertyEdit::Transform {
            property: field.property,
            axis: field.axis,
            value,
        };
        if let Some(sample) = number_drag::sample(
            &mut self.drag,
            key,
            original,
            ui,
            &response,
            speed,
            -f32::MAX..=f32::MAX,
        ) {
            if self.invalid_number == Some(field) {
                self.invalid_number = None;
            }
            return Some(sample.edit(property));
        }
        if !idle || response.dragged() || response.drag_stopped() {
            return None;
        }
        if reset && can_revert {
            self.invalid_number = None;
            return selection.revert(prefab_property).map(InspectorEdit::Apply);
        }

        let submit = ui.input(|input| {
            input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Tab)
        });
        let new_value = if reset || reset_default {
            Some(default)
        } else if submit && response.lost_focus() {
            if parsed.get() == Some(None) {
                self.invalid_number = Some(field);
            }
            parsed.get().flatten()
        } else if parsed.get().is_none() && value.to_bits() != original.to_bits() {
            Some(value)
        } else {
            None
        };
        if new_value.is_some() && self.invalid_number == Some(field) {
            self.invalid_number = None;
        }
        new_value
            .filter(|value| mixed || value.to_bits() != original.to_bits())
            .map(|value| InspectorEdit::Apply(selection.edit(property(value))))
    }
}

fn value_hint(mixed: bool, value: f32) -> String {
    if mixed {
        format!("Mixed values (active: {value})")
    } else {
        value.to_string()
    }
}
