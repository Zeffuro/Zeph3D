use eframe::egui;
use zeph_input::{
    Action, ActionMap, ActionName, Binding, Context, Control, GamepadControl, TouchControl,
};
use zeph_render::editing::EditCommand;

use super::rebind::{Device, Target};
use super::{Editor, InputPreset, Rebind, chord};

#[derive(Default)]
pub struct MapEditor {
    query: String,
    new_action: String,
    preset: InputPreset,
    pub(super) error: Option<String>,
}

enum Change {
    Capture(Rebind),
    Add(Binding),
    Replace(usize, Control),
    Remove(usize),
    CreateAction(ActionName),
    RemoveAction(ActionName),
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
            if let Change::Capture(rebind) = change {
                self.input_binding = Some((ui.ctx().viewport_id(), rebind));
            } else {
                let mut map = self.session.project().input_map().clone();
                let created = match &change {
                    Change::CreateAction(name) => Some(*name),
                    _ => None,
                };
                change.apply(&mut map);
                if let Err(error) =
                    self.invoke_action("set_input_map", Some(EditCommand::SetInputMap { map }))
                {
                    self.input_map_editor.error = Some(format!("{error:#}"));
                    self.error = self.input_map_editor.error.clone();
                } else if let Some(name) = created {
                    self.input_map_editor.new_action.clear();
                    self.input_map_editor.query = name.to_string();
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
                .on_hover_text("Set built-in bindings while keeping project actions and bindings")
                .clicked()
        })
        .inner
    }

    fn actions(&mut self, ui: &mut egui::Ui, map: &ActionMap, editable: bool) -> Option<Change> {
        let mut change = None;
        if editable {
            let create = ui
                .horizontal_wrapped(|ui| {
                    let label = ui.label("New action name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_action)
                            .desired_width(160.0)
                            .char_limit(64),
                    )
                    .labelled_by(label.id);
                    ui.add_enabled(!self.new_action.is_empty(), egui::Button::new("Add action"))
                        .clicked()
                })
                .inner;
            if create {
                match ActionName::new(&self.new_action) {
                    Ok(name) => change = Some(Change::CreateAction(name)),
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
        }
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
        for (context, group) in [(Context::Gameplay, "Gameplay"), (Context::Menu, "Menu")] {
            let actions = Action::ALL
                .into_iter()
                .chain(map.named_actions.iter().copied().map(Action::Named))
                .filter(|&action| matches_action(&query, group, context, action, map));
            let mut first = true;
            for action in actions {
                if first {
                    ui.separator();
                    ui.heading(group);
                    first = false;
                    matched = true;
                }
                let result = egui::CollapsingHeader::new(action_label(&action))
                    .id_salt(("input-action", context as u8, action.name()))
                    .default_open(
                        context == Context::Gameplay
                            && (action == Action::MoveLeft || action.name() == query),
                    )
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
            Self::Capture(_) => unreachable!(),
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
            Self::CreateAction(name) => map.named_actions.push(name),
            Self::RemoveAction(name) => {
                map.named_actions.retain(|&action| action != name);
                map.bindings
                    .retain(|binding| binding.action != Action::Named(name));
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
                let target = Target::Add { action, context };
                for (label, device) in [
                    ("Keyboard", Device::Keyboard),
                    ("Mouse", Device::Mouse(None)),
                    ("Touch (record gesture)", Device::Touch(None)),
                ] {
                    if ui.button(label).clicked() {
                        ui.close();
                        return Some(Change::Capture(Rebind::new(target, device)));
                    }
                }
                #[cfg(any(windows, target_os = "linux"))]
                if ui.button("Gamepad (press to bind)").clicked() {
                    ui.close();
                    return Some(Change::Capture(Rebind::new(target, Device::gamepad())));
                }
                let gamepad = add_control(ui, "Gamepad", gamepad_controls(), action, context);
                let touch = add_control(ui, "Touch", touch_controls(), action, context);
                gamepad.or(touch)
            })
            .inner
            .flatten()
        })
        .inner;
    let remove = if let Action::Named(name) = action {
        ui.add_enabled(editable, egui::Button::new("Remove project action"))
            .on_hover_text("Remove the action and its bindings from Gameplay and Menu")
            .clicked()
            .then_some(Change::RemoveAction(name))
    } else {
        None
    };
    change.or(add).or(remove)
}

fn binding_row(
    ui: &mut egui::Ui,
    map: &ActionMap,
    index: usize,
    binding: Binding,
) -> Option<Change> {
    ui.horizontal_wrapped(|ui| {
        let device = ui.label(device_label(binding.control));
        let change_from_picker = match binding.control {
            Control::Keyboard(_) | Control::Mouse(_) => ui
                .button(binding_label(binding))
                .labelled_by(device.id)
                .on_hover_text("Change binding")
                .clicked()
                .then(|| {
                    let device = match binding.control {
                        Control::Keyboard(_) => Device::Keyboard,
                        Control::Mouse(_) => Device::Mouse(None),
                        _ => unreachable!(),
                    };
                    Change::Capture(Rebind::new(
                        Target::Replace {
                            index,
                            previous: binding,
                        },
                        device,
                    ))
                }),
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
                                format!("{label}, Swap with {}", action_label(&other.action))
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
                            Control::Keyboard(_) | Control::Mouse(_) => unreachable!(),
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
        let record = match binding.control {
            Control::Touch(_)
                if ui
                    .button("Press to bind")
                    .on_hover_text("Record a tap or drag")
                    .clicked() =>
            {
                Some(Device::Touch(None))
            }
            #[cfg(any(windows, target_os = "linux"))]
            Control::Gamepad(_)
                if ui
                    .button("Press to bind")
                    .on_hover_text("Capture a gamepad control")
                    .clicked() =>
            {
                Some(Device::gamepad())
            }
            _ => None,
        };
        let change = record.map(|device| {
            Change::Capture(Rebind::new(
                Target::Replace {
                    index,
                    previous: binding,
                },
                device,
            ))
        });
        change.or(change_from_picker).or_else(|| {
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
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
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
    let label = action_label(&action).to_lowercase();
    let name = action.name();
    let group = group.to_lowercase();
    query.split_whitespace().all(|term| {
        label.contains(term)
            || name.contains(term)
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
    [Left, Right, Up, Down, Tap, Reset, Confirm, Cancel]
        .into_iter()
        .map(Control::Touch)
}

fn device_label(control: Control) -> &'static str {
    match control {
        Control::Keyboard(_) => "Keyboard",
        Control::Gamepad(_) => "Gamepad",
        Control::Touch(_) => "Touch",
        Control::Mouse(_) => "Mouse",
    }
}

fn binding_label(binding: Binding) -> String {
    match binding.control {
        Control::Keyboard(key) => chord(&format!("{key:?}"), binding.modifiers),
        Control::Mouse(control) => chord(control.label(), binding.modifiers),
        control => control_label(control).into(),
    }
}

fn control_label(control: Control) -> &'static str {
    match control {
        Control::Gamepad(control) => control.label(),
        Control::Mouse(control) => control.label(),
        Control::Touch(control) => control.label(),
        Control::Keyboard(_) => unreachable!(),
    }
}

pub(super) fn action_label(action: &Action) -> &str {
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
        Action::Named(name) => name.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_action_search_and_removal_cover_both_contexts() -> anyhow::Result<()> {
        let default = ActionMap::default();
        let mut map = default.clone();
        let name = ActionName::new("signal_beacon")?;
        let action = Action::Named(name);
        let other = ActionName::new("reset_beacon")?;
        Change::CreateAction(name).apply(&mut map);
        Change::CreateAction(other).apply(&mut map);
        let key = Control::Keyboard(zeph_input::Key::F10);
        let device = Control::Gamepad(GamepadControl::LeftTrigger);
        for (context, control) in [(Context::Gameplay, key), (Context::Menu, device)] {
            Change::Add(Binding {
                action,
                context,
                control,
                modifiers: Default::default(),
            })
            .apply(&mut map);
        }
        assert!(matches_action(
            "signal_beacon keyboard",
            "Gameplay",
            Context::Gameplay,
            action,
            &map
        ));
        assert!(matches_action(
            "signal_beacon gamepad",
            "Menu",
            Context::Menu,
            action,
            &map
        ));
        assert!(!matches_action(
            "signal_beacon keyboard",
            "Menu",
            Context::Menu,
            action,
            &map
        ));
        Change::RemoveAction(name).apply(&mut map);
        assert_eq!(map.named_actions, [other]);
        assert_eq!(map.bindings, default.bindings);
        map.validate()?;
        Ok(())
    }
}
