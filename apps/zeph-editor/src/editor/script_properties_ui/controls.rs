use eframe::egui;
use zeph_render::{
    components::ComponentValue,
    script_properties::{
        MAX_PROPERTY_STRING_CHARS, ScriptProperty, ScriptPropertyKind, ScriptValue,
    },
};

use crate::editor::theme;

use super::typed_value;

#[derive(Default)]
pub(super) struct Drafts {
    text: Option<TextDraft>,
    slider: Option<SliderDraft>,
}

pub(super) struct FieldValue {
    pub(super) current: ComponentValue,
    pub(super) mixed: bool,
    pub(super) stale: bool,
}

struct TextDraft {
    id: egui::Id,
    original: String,
    text: String,
    error: Option<String>,
}

struct SliderDraft {
    id: egui::Id,
    original: f64,
    displayed: f64,
}

impl Drafts {
    pub(super) fn reset(&mut self, id: egui::Id) {
        self.text.take_if(|draft| owns_text(id, draft.id));
        self.slider.take_if(|draft| draft.id == id);
    }

    pub(super) fn error(&self, id: egui::Id) -> Option<&str> {
        self.text
            .as_ref()
            .filter(|draft| owns_text(id, draft.id))
            .and_then(|draft| draft.error.as_deref())
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        field: &ScriptProperty,
        value: FieldValue,
        id: egui::Id,
        label: egui::Id,
    ) -> Option<ComponentValue> {
        use ComponentValue::{Number, Script};
        use ScriptValue::{Integer, String, Vector3};
        let FieldValue {
            current,
            mixed,
            stale,
        } = value;
        match current {
            Number(value) if field.kind == ScriptPropertyKind::NumberSlider => self
                .slider(ui, id, label, f64::from(value), field.range?.map(f64::from), false)
                .map(|value| Number(value as f32)),
            Script(Integer(value)) if field.kind == ScriptPropertyKind::IntegerSlider => self
                .slider(ui, id, label, f64::from(value), field.integer_range?.map(f64::from), true)
                .map(|value| Script(Integer(value as i32))),
            Number(value) => self.text(ui, id, label, value.to_string(), (96.0, 64), |text| {
                typed_value(field, text)
            }),
            Script(Integer(value)) => {
                self.text(ui, id, label, value.to_string(), (96.0, 16), |text| {
                    let value = text.trim().parse::<i32>().map_err(|_| "Enter a 32-bit integer")?;
                    let value = Script(Integer(value));
                    field.accepts(&value).then_some(value).ok_or_else(|| {
                        let [min, max] = field.integer_range.unwrap_or([i32::MIN, i32::MAX]);
                        format!("Enter an integer from {min} to {max}")
                    })
                })
            }
            Script(String(ref value)) => {
                self.text(ui, id, label, value.clone(), (245.0, MAX_PROPERTY_STRING_CHARS), |text| {
                    let value = Script(String(text.to_owned()));
                    field.accepts(&value).then_some(value).ok_or_else(|| {
                        format!("Enter up to {MAX_PROPERTY_STRING_CHARS} characters without control characters")
                    })
                })
            }
            Script(Vector3(_)) if mixed => self.text(
                ui, id, label, std::string::String::new(), (180.0, 128),
                |text| vector_value(field, text),
            ),
            Script(Vector3(value)) => self.vector(ui, id, &field.label, value),
            _ => None,
        }
        .filter(|value| mixed || stale || value != &current)
    }

    fn text<T>(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        label: egui::Id,
        original: String,
        (width, limit): (f32, usize),
        parse: impl FnOnce(&str) -> Result<T, String>,
    ) -> Option<T> {
        let mut entry = self
            .text
            .take_if(|draft| draft.id == id)
            .filter(|draft| draft.original == original)
            .unwrap_or_else(|| TextDraft {
                id,
                text: original.clone(),
                original,
                error: None,
            });
        let response = ui
            .add(
                egui::TextEdit::singleline(&mut entry.text)
                    .id(id)
                    .desired_width(width.min(ui.available_width()))
                    .char_limit(limit),
            )
            .labelled_by(label)
            .on_hover_text("Press Enter to apply");
        if response.changed() {
            entry.error = None;
        }
        let enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui.is_enabled() && enter {
            match parse(&entry.text) {
                Ok(value) => return Some(value),
                Err(error) => entry.error = Some(error),
            }
        }
        if ui.is_enabled() && (response.has_focus() || entry.error.is_some()) {
            self.text = Some(entry);
        }
        None
    }

    fn vector(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        property: &str,
        mut vector: [f32; 3],
    ) -> Option<ComponentValue> {
        let width = ui.available_width();
        let inline = width >= 195.0;
        let entry_width = if inline {
            (width / 3.0 - 21.0).clamp(38.0, 80.0)
        } else {
            80.0
        };
        ui.with_layout(
            if inline {
                egui::Layout::left_to_right(egui::Align::Center)
            } else {
                egui::Layout::top_down(egui::Align::Min)
            },
            |ui| {
                let mut changed = false;
                for (axis, component) in ["X", "Y", "Z"].into_iter().zip(&mut vector) {
                    ui.horizontal(|ui| {
                        let label = ui.label(theme::axis_text(ui, axis));
                        theme::qualify_axis_label(&label, property, axis);
                        if let Some(value) = self.text(
                            ui,
                            id.with(axis),
                            label.id,
                            component.to_string(),
                            (entry_width, 32),
                            |text| {
                                text.trim()
                                    .parse::<f32>()
                                    .ok()
                                    .filter(|value| value.is_finite())
                                    .ok_or_else(|| format!("{axis} needs a finite number"))
                            },
                        ) {
                            *component = value;
                            changed = true;
                        }
                    });
                }
                changed.then_some(ComponentValue::Script(ScriptValue::Vector3(vector)))
            },
        )
        .inner
    }

    fn slider(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        label: egui::Id,
        original: f64,
        [min, max]: [f64; 2],
        integer: bool,
    ) -> Option<f64> {
        let draft = self
            .slider
            .take_if(|draft| draft.id == id)
            .filter(|draft| draft.original == original);
        let mut shown = draft.as_ref().map_or(original, |draft| draft.displayed);
        let response = ui
            .push_id(id, |ui| {
                let available = ui.available_width();
                let sample = if integer {
                    "-2147483648"
                } else {
                    "-1.23456789e-45"
                };
                let value_width = ui
                    .painter()
                    .layout_no_wrap(
                        sample.into(),
                        ui.style().drag_value_text_style.resolve(ui.style()),
                        ui.visuals().text_color(),
                    )
                    .size()
                    .x
                    + 2.0 * ui.spacing().button_padding.x;
                let space_for_rail = available - value_width - ui.spacing().item_spacing.x;
                let (layout, width) = if space_for_rail >= 48.0 {
                    (
                        egui::Layout::left_to_right(egui::Align::Center),
                        space_for_rail,
                    )
                } else {
                    (egui::Layout::top_down(egui::Align::Min), available)
                };
                ui.with_layout(layout, |ui| {
                    ui.spacing_mut().slider_width = width.min(170.0);
                    let slider = egui::Slider::new(&mut shown, min..=max).show_value(false);
                    let slider = if integer { slider.integer() } else { slider };
                    let rail = ui.add(slider).labelled_by(label);
                    let handle_aspect = match ui.visuals().handle_shape {
                        egui::style::HandleShape::Circle => 1.0,
                        egui::style::HandleShape::Rect { aspect_ratio } => aspect_ratio,
                    };
                    let travel =
                        (rail.rect.width() - 0.8 * rail.rect.height() * handle_aspect).max(1.0);
                    let arrow = ui.input(|input| {
                        [
                            egui::Key::ArrowUp,
                            egui::Key::ArrowDown,
                            egui::Key::ArrowLeft,
                            egui::Key::ArrowRight,
                        ]
                        .into_iter()
                        .any(|key| input.key_pressed(key))
                    });
                    let speed = if integer && arrow {
                        1.0
                    } else {
                        let half_step = (max - min) / (2.0 * f64::from(travel));
                        (shown + half_step).min(max) - (shown - half_step).max(min)
                    };
                    let control = egui::DragValue::new(&mut shown)
                        .range(min..=max)
                        .speed(speed)
                        .update_while_editing(false);
                    let control = if integer {
                        control.fixed_decimals(0)
                    } else {
                        let formatter = ui.style().number_formatter.clone();
                        control
                            .custom_formatter(move |value, precision| {
                                let value = value as f32;
                                let text = formatter.format(f64::from(value), precision);
                                if text.len() <= 15 && text.parse::<f32>() == Ok(value) {
                                    text
                                } else {
                                    let decimal = value.to_string();
                                    if decimal.len() <= 15 {
                                        decimal
                                    } else {
                                        format!("{value:e}")
                                    }
                                }
                            })
                            .custom_parser(|text| {
                                text.chars()
                                    .filter(|character| !character.is_whitespace())
                                    .map(|character| if character == '−' { '-' } else { character })
                                    .collect::<String>()
                                    .parse::<f32>()
                                    .ok()
                                    .map(f64::from)
                            })
                    };
                    let number = ui.add(control).labelled_by(label);
                    shown = shown.clamp(min, max);
                    if integer {
                        shown = min + (shown - min).round();
                    }
                    rail.union(number)
                })
                .inner
            })
            .inner;
        if !ui.is_enabled()
            || ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape))
        {
            return None;
        }
        if response.is_pointer_button_down_on() {
            self.slider = Some(SliderDraft {
                id,
                original,
                displayed: shown,
            });
            None
        } else {
            (response.changed()
                || (draft.is_some() && (response.drag_stopped() || response.clicked())))
            .then_some(shown)
        }
    }
}

fn vector_value(field: &ScriptProperty, text: &str) -> Result<ComponentValue, String> {
    const ERROR: &str = "Enter three finite numbers separated by commas";
    let mut parts = text.split(',');
    let mut vector = [0.0; 3];
    for axis in &mut vector {
        *axis = parts
            .next()
            .and_then(|part| part.trim().parse::<f32>().ok())
            .ok_or(ERROR)?;
    }
    let value = ComponentValue::Script(ScriptValue::Vector3(vector));
    (parts.next().is_none() && field.accepts(&value))
        .then_some(value)
        .ok_or_else(|| ERROR.to_owned())
}

fn owns_text(row: egui::Id, text: egui::Id) -> bool {
    row == text
        || ["X", "Y", "Z"]
            .into_iter()
            .any(|axis| row.with(axis) == text)
}

#[test]
fn inspector_axes_use_the_script_property_label() -> anyhow::Result<()> {
    let schema = super::ScriptProperties::parse(
        r#"--@property {"name":"offset","label":"Investigation offset","type":"vector3","default":[0,0,0]}"#,
    )?;
    let field = &schema.fields()[0];
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    for width in [120.0, 340.0] {
        let frame = ctx.run_ui(Default::default(), |ui| {
            ui.set_max_width(width);
            let label = ui.label(&field.label);
            let value = FieldValue {
                current: ComponentValue::Script(ScriptValue::Vector3([0.0; 3])),
                mixed: false,
                stale: false,
            };
            assert!(
                Drafts::default()
                    .show(ui, field, value, label.id.with("field"), label.id)
                    .is_none()
            );
        });
        let tree = frame.platform_output.accesskit_update.unwrap();
        for axis in ["X", "Y", "Z"] {
            let name = format!("Investigation offset {axis}");
            let (id, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.value() == Some(&name))
                .unwrap_or_else(|| panic!("Missing {name}"));
            assert!(tree.nodes.iter().any(|(_, node)| {
                node.role() == egui::accesskit::Role::TextInput && node.labelled_by().contains(id)
            }));
        }
    }
    Ok(())
}
