use eframe::egui;
use zeph_input::{Action, ActionMap, Binding, Context, Control, GamepadControl, TouchControl};
use zeph_render::editing::EditCommand;

use super::{Editor, InputPreset, Rebind, chord};

#[derive(Default)]
pub struct MapEditor {
    query: String,
    preset: InputPreset,
    error: Option<String>,
}

enum Change {
    Keyboard(Rebind),
    Add(Binding),
    Replace(usize, Control),
    Remove(usize),
}

impl Editor {
    pub(super) fn input_map_authoring(&mut self, ui: &mut egui::Ui) {
        let editable = !self.play.active() && !self.session.has_active_transaction();
        if !editable {
            let reason = if self.play.active() {
                "Stop Play to edit bindings"
            } else {
                "Finish or cancel the current edit to change bindings"
            };
            ui.weak(reason);
        }

        if editable && self.input_map_editor.preset_picker(ui) {
            let result = self.apply_input_preset(self.input_map_editor.preset);
            self.input_map_editor.error = result.err().map(|error| format!("{error:#}"));
        }
        let change =
            self.input_map_editor
                .actions(ui, self.session.project().input_map(), editable);
        if let Some(change) = change {
            self.input_map_editor.error = None;
            if let Change::Keyboard(rebind) = change {
                self.input_binding = Some((ui.ctx().viewport_id(), rebind));
            } else {
                let mut map = self.session.project().input_map().clone();
                change.apply(&mut map);
                if let Err(error) =
                    self.invoke_action("set_input_map", Some(EditCommand::SetInputMap { map }))
                {
                    self.input_map_editor.error = Some(format!("{error:#}"));
                    self.error = self.input_map_editor.error.clone();
                }
            }
        }
    }
}

impl MapEditor {
    fn preset_picker(&mut self, ui: &mut egui::Ui) -> bool {
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Preset");
            egui::ComboBox::from_id_salt("input-map-preset")
                .selected_text(self.preset.label())
                .show_ui(ui, |ui| {
                    for preset in InputPreset::ALL {
                        ui.selectable_value(&mut self.preset, preset, preset.label());
                    }
                })
                .response
                .labelled_by(label.id);
            ui.button("Apply preset")
                .on_hover_text("Replace the project input map with the selected preset")
                .clicked()
        })
        .inner
    }

    fn actions(&mut self, ui: &mut egui::Ui, map: &ActionMap, editable: bool) -> Option<Change> {
        let label = ui.label("Search actions or bindings");
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .desired_width(ui.available_width())
                .char_limit(128),
        )
        .labelled_by(label.id);
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

        let query = self.query.to_lowercase();
        let mut matched = false;
        let mut change = None;
        for (context, group) in [(Context::Gameplay, "Gameplay"), (Context::Menu, "Menu")] {
            let actions = Action::ALL
                .into_iter()
                .filter(|&action| matches_action(&query, group, context, action, map));
            let mut first = true;
            for action in actions {
                if first {
                    ui.separator();
                    ui.heading(group);
                    first = false;
                    matched = true;
                }
                let result = egui::CollapsingHeader::new(action_label(action))
                    .id_salt(("input-action", context as u8, action as u8))
                    .default_open(context == Context::Gameplay && action == Action::MoveLeft)
                    .show(ui, |ui| action_bindings(ui, map, context, action, editable));
                if let Some(candidate) = result.body_returned.flatten() {
                    change = Some(candidate);
                }
            }
        }
        if !matched {
            ui.weak("No matching actions or bindings");
        }
        change
    }
}

impl Change {
    fn apply(self, map: &mut ActionMap) {
        match self {
            Self::Keyboard(_) => unreachable!(),
            Self::Add(binding) => map.bindings.push(binding),
            Self::Replace(index, control) => {
                let previous = map.bindings[index];
                if matches!(control, Control::Gamepad(_))
                    && let Some(other) = map
                        .bindings
                        .iter_mut()
                        .find(|other| other.context == previous.context && other.control == control)
                {
                    other.control = previous.control;
                }
                map.bindings[index].control = control;
            }
            Self::Remove(index) => {
                map.bindings.remove(index);
            }
        }
    }
}

fn action_bindings(
    ui: &mut egui::Ui,
    map: &ActionMap,
    context: Context,
    action: Action,
    editable: bool,
) -> Option<Change> {
    let mut found = false;
    let mut change = None;
    for (index, &binding) in map.bindings.iter().enumerate() {
        if binding.context == context && binding.action == action {
            found = true;
            let row = ui.push_id(index, |ui| {
                ui.add_enabled_ui(editable, |ui| binding_row(ui, map, index, binding))
                    .inner
            });
            if row.inner.is_some() {
                change = row.inner;
            }
        }
    }
    if !found {
        ui.weak("No bindings");
    }
    let add = ui
        .add_enabled_ui(editable, |ui| {
            let enabled = ui.is_enabled();
            ui.menu_button("Add binding", |ui| {
                if !enabled {
                    ui.close();
                    return None;
                }
                if ui.button("Keyboard").clicked() {
                    ui.close();
                    return Some(Change::Keyboard(Rebind::Add { action, context }));
                }
                let gamepad = add_control(ui, "Gamepad", gamepad_controls(), action, context);
                let touch = add_control(ui, "Touch", touch_controls(), action, context);
                gamepad.or(touch)
            })
            .inner
            .flatten()
        })
        .inner;
    change.or(add)
}

fn binding_row(
    ui: &mut egui::Ui,
    map: &ActionMap,
    index: usize,
    binding: Binding,
) -> Option<Change> {
    ui.horizontal_wrapped(|ui| {
        let device = ui.label(device_label(binding.control));
        let change = match binding.control {
            Control::Keyboard(key) => ui
                .button(chord(key, binding.modifiers))
                .labelled_by(device.id)
                .on_hover_text("Change keyboard binding")
                .clicked()
                .then_some(Change::Keyboard(Rebind::Replace {
                    index,
                    previous: binding,
                })),
            current => {
                let enabled = ui.is_enabled();
                let picker = egui::ComboBox::from_id_salt("binding-control")
                    .selected_text(control_label(current))
                    .width(ui.available_width().min(160.0))
                    .truncate()
                    .show_ui(ui, |ui| {
                        if !enabled {
                            ui.close();
                            return None;
                        }
                        let option = |control: Control| {
                            let label = control_label(control);
                            if control != current
                                && matches!(control, Control::Gamepad(_))
                                && let Some(other) = map.bindings.iter().find(|other| {
                                    other.context == binding.context && other.control == control
                                })
                            {
                                format!("{label} · Swap with {}", action_label(other.action))
                            } else {
                                label.into()
                            }
                        };
                        match current {
                            Control::Gamepad(_) => {
                                choose_control(ui, gamepad_controls(), current, option)
                            }
                            Control::Touch(_) => {
                                choose_control(ui, touch_controls(), current, option)
                            }
                            Control::Keyboard(_) => unreachable!(),
                        }
                    });
                picker
                    .response
                    .labelled_by(device.id)
                    .on_hover_text(control_label(current));
                picker
                    .inner
                    .flatten()
                    .map(|control| Change::Replace(index, control))
            }
        };
        change.or_else(|| {
            ui.button("Remove")
                .on_hover_text(format!("Remove {} binding", binding_label(binding)))
                .clicked()
                .then_some(Change::Remove(index))
        })
    })
    .inner
}

fn add_control(
    ui: &mut egui::Ui,
    label: &str,
    controls: impl Iterator<Item = Control>,
    action: Action,
    context: Context,
) -> Option<Change> {
    ui.menu_button(label, |ui| {
        for control in controls {
            if ui.button(control_label(control)).clicked() {
                ui.close();
                return Some(Change::Add(Binding {
                    action,
                    context,
                    control,
                    modifiers: Default::default(),
                }));
            }
        }
        None
    })
    .inner
    .flatten()
}

fn choose_control(
    ui: &mut egui::Ui,
    mut controls: impl Iterator<Item = Control>,
    current: Control,
    label: impl Fn(Control) -> String,
) -> Option<Control> {
    controls.find(|&control| {
        ui.selectable_label(control == current, label(control))
            .clicked()
            && control != current
    })
}

fn matches_action(
    query: &str,
    group: &str,
    context: Context,
    action: Action,
    map: &ActionMap,
) -> bool {
    if query.is_empty() {
        return true;
    }
    let name = action_label(action).to_lowercase();
    let id = format!("{action:?}").to_lowercase();
    let group = group.to_lowercase();
    query.split_whitespace().all(|term| {
        name.contains(term)
            || id.contains(term)
            || group.contains(term)
            || map.bindings.iter().any(|&binding| {
                binding.context == context
                    && binding.action == action
                    && (device_label(binding.control).to_lowercase().contains(term)
                        || binding_label(binding).to_lowercase().contains(term))
            })
    })
}

fn gamepad_controls() -> impl Iterator<Item = Control> {
    GamepadControl::ALL.into_iter().map(Control::Gamepad)
}

fn touch_controls() -> impl Iterator<Item = Control> {
    use TouchControl::*;
    [Left, Right, Up, Down, Reset, Confirm, Cancel]
        .into_iter()
        .map(Control::Touch)
}

fn device_label(control: Control) -> &'static str {
    match control {
        Control::Keyboard(_) => "Keyboard",
        Control::Gamepad(_) => "Gamepad",
        Control::Touch(_) => "Touch",
    }
}

fn binding_label(binding: Binding) -> String {
    match binding.control {
        Control::Keyboard(key) => chord(key, binding.modifiers),
        control => control_label(control).into(),
    }
}

fn control_label(control: Control) -> &'static str {
    match control {
        Control::Gamepad(control) => control.label(),
        Control::Touch(control) => match control {
            TouchControl::Left => "Drag left",
            TouchControl::Right => "Drag right",
            TouchControl::Up => "Drag up",
            TouchControl::Down => "Drag down",
            TouchControl::Reset => "Reset (API)",
            TouchControl::Confirm => "Confirm (API)",
            TouchControl::Cancel => "Cancel (API)",
        },
        Control::Keyboard(_) => unreachable!(),
    }
}

fn action_label(action: Action) -> &'static str {
    match action {
        Action::MoveLeft => "Move left",
        Action::MoveRight => "Move right",
        Action::MoveForward => "Move forward",
        Action::MoveBack => "Move back",
        Action::Reset => "Reset",
        Action::Confirm => "Confirm",
        Action::Cancel => "Cancel",
        Action::Jump => "Jump",
        Action::Interact => "Interact",
        Action::Ability => "Ability",
        Action::CameraLeft => "Camera left",
        Action::CameraRight => "Camera right",
        Action::CameraUp => "Camera up",
        Action::CameraDown => "Camera down",
        Action::CameraZoomIn => "Camera zoom in",
        Action::CameraZoomOut => "Camera zoom out",
    }
}
