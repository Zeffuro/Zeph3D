use std::{cell::Cell, ops::RangeInclusive};

use eframe::egui;
use zeph_render::components::ComponentFieldKind;

use super::super::{
    MIXED,
    number_drag::{self, DragSample, NumberField},
};
use super::{ComponentControls, ComponentInspector, FieldKey};
use crate::editor::workbench_inspector::{
    PropertyRowOrigin, inspector_button_width, property_number_text,
};

pub(super) fn field_width(ui: &egui::Ui, value: f32) -> f32 {
    let font = ui.style().drag_value_text_style.resolve(ui.style());
    let width = |text| {
        ui.painter()
            .layout_no_wrap(text, font.clone(), egui::Color32::WHITE)
            .size()
            .x
    };
    let digits = width("-0.00000000".to_owned()).max(width(value.to_string()));
    (digits.ceil() + 2.0 * ui.spacing().button_padding.x).max(ui.spacing().interact_size.x)
}

pub(super) struct NumberSettings<'a> {
    range: RangeInclusive<f32>,
    units: &'static str,
    label: egui::Id,
    help: Option<&'static str>,
    origin: Option<PropertyRowOrigin>,
    unavailable_default: Option<&'a str>,
    pub(super) integer: bool,
}

pub(super) enum NumberInput {
    Apply(f32),
    Drag(DragSample),
}

#[derive(Clone, Copy)]
pub(super) enum NumberError {
    NotFinite,
    OutsideRange,
    NotInteger,
}

impl<'a> NumberSettings<'a> {
    pub(super) fn new(
        kind: ComponentFieldKind,
        label: egui::Id,
        help: Option<&'static str>,
        origin: Option<PropertyRowOrigin>,
        unavailable_default: Option<&'a str>,
    ) -> Self {
        let (range, units, integer) = match kind {
            ComponentFieldKind::Number { min, max, units } => (min..=max, units, false),
            ComponentFieldKind::Integer { min, max } => (f32::from(min)..=f32::from(max), "", true),
            _ => unreachable!(),
        };
        Self {
            range,
            units,
            label,
            help,
            origin,
            unavailable_default,
            integer,
        }
    }
}

impl NumberError {
    pub(super) fn show(self, ui: &mut egui::Ui, kind: ComponentFieldKind) {
        let message = match (self, kind) {
            (NumberError::OutsideRange, ComponentFieldKind::Number { min, max, .. }) => {
                format!("Enter a number between {min} and {max}")
            }
            (NumberError::OutsideRange, ComponentFieldKind::Integer { min, max }) => {
                format!("Enter a whole number between {min} and {max}")
            }
            (NumberError::NotInteger, _) => "Enter a whole number".to_owned(),
            _ => "Enter a finite number".to_owned(),
        };
        let validation = ui.colored_label(ui.visuals().error_fg_color, message);
        ui.ctx().accesskit_node_builder(validation.id, |node| {
            node.set_live(egui::accesskit::Live::Polite);
        });
    }
}

fn in_range(value: f64, range: &RangeInclusive<f64>) -> Result<f64, NumberError> {
    if range.contains(&value) {
        return Ok(value);
    }
    // A decimal endpoint such as 0.1 may fall just outside its stored f32 bound.
    let bound = value.clamp(*range.start(), *range.end());
    if value.to_string() == (bound as f32).to_string() {
        Ok(bound)
    } else {
        Err(NumberError::OutsideRange)
    }
}

impl ComponentInspector {
    pub(super) fn number(
        &mut self,
        ui: &mut egui::Ui,
        key: FieldKey,
        current: f32,
        mixed: bool,
        settings: NumberSettings<'_>,
        controls: &mut ComponentControls<'_>,
    ) -> Option<NumberInput> {
        let NumberSettings {
            range,
            units,
            label,
            help,
            origin,
            unavailable_default,
            integer,
        } = settings;
        let field = NumberField::Component(key.0, key.1);
        let editing = controls.drag.filter(|drag| drag.field == field);
        let idle = controls.idle();
        let mut value = editing.map_or(current, |drag| drag.value);
        if integer {
            value = value.round();
        }
        let parsed = Cell::new(None);
        let show_mixed = mixed && editing.is_none();
        let formatter = ui.style().number_formatter.clone();
        let speed = if integer { 1.0 } else { 0.05 };
        let numeric_range = f64::from(*range.start())..=f64::from(*range.end());
        let inline_units = !units.is_empty()
            && field_width(ui, value) + inspector_button_width(ui, units) <= ui.available_width();
        let mut widget = egui::DragValue::new(&mut value)
            .speed(speed)
            .range(numeric_range.clone())
            .update_while_editing(false)
            .custom_formatter(|value, precision| {
                if show_mixed && value as f32 == current {
                    MIXED.to_owned()
                } else if (value == *numeric_range.start() || value == *numeric_range.end())
                    && value.fract() != 0.0
                {
                    (value as f32).to_string()
                } else {
                    property_number_text(&formatter, value, precision, Some(&numeric_range))
                }
            })
            .custom_parser(|text| {
                let text = text.trim();
                if text == MIXED {
                    return None;
                }
                let result = text
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .ok_or(NumberError::NotFinite)
                    .and_then(|value| in_range(value, &numeric_range))
                    .and_then(|value| {
                        (!integer || value.fract() == 0.0)
                            .then_some(value)
                            .ok_or(NumberError::NotInteger)
                    });
                parsed.set(Some(result));
                result.ok()
            });
        if inline_units {
            widget = widget.suffix(format!(" {units}"));
        }
        if integer {
            widget = widget.max_decimals(0);
        }
        let response = ui
            .horizontal_wrapped(|ui| {
                let mut clip = ui.clip_rect();
                clip.max.x = clip.max.x.min(ui.max_rect().right());
                ui.set_clip_rect(clip);
                let response = ui
                    .add_enabled(idle || editing.is_some(), widget)
                    .labelled_by(label);
                if !units.is_empty()
                    && (!inline_units || (response.has_focus() && !response.clicked()))
                {
                    ui.add(egui::Label::new(egui::RichText::new(units).small().weak()).extend());
                }
                response
            })
            .inner;
        if show_mixed
            || help.is_some()
            || !units.is_empty()
            || origin.is_some()
            || unavailable_default.is_some()
        {
            ui.ctx().accesskit_node_builder(response.id, |node| {
                let mixed_help = show_mixed.then_some("Mixed values.");
                let unit_help = (!units.is_empty()).then(|| format!("Units: {units}."));
                let origin_help = origin.map(|origin| origin.label_and_help().1);
                let default_help = unavailable_default
                    .map(|reason| format!("Reset unavailable. {}.", reason.trim_end_matches('.')));
                let mut description = String::new();
                for part in [
                    mixed_help,
                    help,
                    unit_help.as_deref(),
                    origin_help,
                    default_help.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    if !description.is_empty() {
                        description.push(' ');
                    }
                    description.push_str(part);
                }
                node.set_description(description);
            });
        }
        let response = if show_mixed {
            response.on_hover_text(format!("Mixed values (active: {current})"))
        } else {
            response
        };
        // egui can report the same focus loss on two consecutive passes.
        if response.lost_focus() {
            let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
            if self.finished_number == Some(key) {
                return None;
            }
            if cancelled || parsed.get().is_some() {
                self.finished_number = Some(key);
            }
            if cancelled {
                return None;
            }
        } else if self.finished_number == Some(key) {
            self.finished_number = None;
        }
        if let Some(sample) = number_drag::sample(
            controls.drag,
            field,
            current,
            ui,
            &response,
            speed,
            range.clone(),
        ) {
            return Some(NumberInput::Drag(sample));
        }
        if !idle || response.dragged() || response.drag_stopped() {
            return None;
        }
        if let Some(result) = parsed.get() {
            return match result {
                Ok(value) => {
                    if self.invalid.is_some_and(|(invalid, _)| invalid == key) {
                        self.invalid = None;
                    }
                    let value = value as f32;
                    (mixed || value != current).then_some(NumberInput::Apply(value))
                }
                Err(error) => {
                    self.invalid = Some((key, error));
                    None
                }
            };
        }
        let value = value.clamp(*range.start(), *range.end());
        (value != current).then_some(NumberInput::Apply(value))
    }
}

#[cfg(test)]
mod tests {
    use super::{NumberError, in_range};

    #[test]
    fn decimal_limit_only_accepts_the_exact_endpoint_outside_the_stored_range() {
        let minimum = f64::from(0.1_f32);
        let range = minimum..=1.0;
        assert_eq!(in_range(0.1, &range).ok(), Some(minimum));
        assert_eq!(in_range(-0.1, &(-1.0..=-minimum)).ok(), Some(-minimum));
        for value in [0.1_f64.next_down(), 0.1_f64.next_up(), 1.0_f64.next_up()] {
            assert!(matches!(
                in_range(value, &range),
                Err(NumberError::OutsideRange)
            ));
        }
    }
}
