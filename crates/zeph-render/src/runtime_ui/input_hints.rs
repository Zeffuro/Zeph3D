use zeph_input::{
    Action, ActionMap, Binding, Context as InputContext, Control, GamepadControl, Key,
};

pub(super) fn action_hint(map: &ActionMap, action: Action, label: &str) -> String {
    let candidates = || {
        map.bindings
            .iter()
            .filter(|binding| binding.context == InputContext::Gameplay && binding.action == action)
    };
    let desktop = candidates().find_map(|binding| {
        let label = match binding.control {
            Control::Keyboard(key) => keyboard_label(key),
            Control::Mouse(control) => control.label().to_ascii_uppercase(),
            _ => return None,
        };
        Some(chord_label(*binding, &label))
    });
    let controller = map
        .gamepad_hint_control(InputContext::Gameplay, action)
        .map(gamepad_label);
    let primary = desktop.or_else(|| {
        candidates().find_map(|binding| match binding.control {
            Control::Touch(control) if control.is_recordable() => {
                Some(control.label().to_ascii_uppercase())
            }
            _ => None,
        })
    });
    match (primary, controller) {
        (Some(key), Some(pad)) => format!("{key} / {pad} {label}"),
        (Some(key), None) => format!("{key} {label}"),
        (None, Some(pad)) => format!("{pad} {label}"),
        (None, None) => format!("{label} UNBOUND"),
    }
}

fn chord_label(binding: Binding, name: &str) -> String {
    let mut keys = String::new();
    for (enabled, component) in [
        (binding.modifiers.control, "CTRL+"),
        (binding.modifiers.shift, "SHIFT+"),
        (binding.modifiers.alt, "ALT+"),
        (binding.modifiers.logo, "META+"),
    ] {
        if enabled {
            keys.push_str(component);
        }
    }
    keys.push_str(name);
    keys
}

fn keyboard_label(key: Key) -> String {
    let name = format!("{key:?}").to_ascii_uppercase();
    name.strip_prefix("DIGIT")
        .map_or_else(|| name.clone(), str::to_owned)
}

fn gamepad_label(button: GamepadControl) -> &'static str {
    match button {
        GamepadControl::Left => "PAD LEFT",
        GamepadControl::Right => "PAD RIGHT",
        GamepadControl::Up => "PAD UP",
        GamepadControl::Down => "PAD DOWN",
        GamepadControl::Reset => "X",
        GamepadControl::Confirm => "A",
        GamepadControl::Cancel => "B/START",
        GamepadControl::Jump => "RB",
        GamepadControl::Interact => "Y",
        GamepadControl::Ability => "LB",
        GamepadControl::LookLeft => "RS LEFT",
        GamepadControl::LookRight => "RS RIGHT",
        GamepadControl::LookUp => "RS UP",
        GamepadControl::LookDown => "RS DOWN",
        GamepadControl::LeftTrigger => "LT",
        GamepadControl::RightTrigger => "RT",
        GamepadControl::ButtonA => "A",
        GamepadControl::ButtonB => "B",
        GamepadControl::ButtonX => "X",
        GamepadControl::ButtonY => "Y",
        GamepadControl::LeftBumper => "LB",
        GamepadControl::RightBumper => "RB",
        GamepadControl::Back => "BACK",
        GamepadControl::Start => "START",
        GamepadControl::LeftStickClick => "L3",
        GamepadControl::RightStickClick => "R3",
        GamepadControl::DpadLeft => "D-PAD LEFT",
        GamepadControl::DpadRight => "D-PAD RIGHT",
        GamepadControl::DpadUp => "D-PAD UP",
        GamepadControl::DpadDown => "D-PAD DOWN",
        GamepadControl::LeftStickLeft => "LS LEFT",
        GamepadControl::LeftStickRight => "LS RIGHT",
        GamepadControl::LeftStickUp => "LS UP",
        GamepadControl::LeftStickDown => "LS DOWN",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_input::TouchControl;

    #[test]
    fn physical_touch_replaces_a_missing_desktop_hint() {
        let mut map = ActionMap::default();
        map.bindings
            .retain(|binding| binding.action != Action::Ability);
        map.bindings.push(Binding {
            action: Action::Ability,
            context: InputContext::Gameplay,
            control: Control::Touch(TouchControl::Tap),
            modifiers: Default::default(),
        });
        assert_eq!(
            action_hint(&map, Action::Ability, "USE ABILITY"),
            "TAP USE ABILITY"
        );
    }

    #[test]
    fn gamepad_hint_keeps_only_effective_sources_after_physical_rebind() {
        let mut map = ActionMap::default();
        assert_eq!(
            action_hint(&map, Action::Cancel, "BACK"),
            "ESCAPE / B/START BACK"
        );
        map.bindings.push(Binding {
            action: Action::Ability,
            context: InputContext::Gameplay,
            control: Control::Gamepad(GamepadControl::ButtonB),
            modifiers: Default::default(),
        });
        assert_eq!(
            action_hint(&map, Action::Cancel, "BACK"),
            "ESCAPE / START BACK"
        );
        map.bindings.push(Binding {
            control: Control::Gamepad(GamepadControl::Start),
            ..*map.bindings.last().unwrap()
        });
        assert_eq!(action_hint(&map, Action::Cancel, "BACK"), "ESCAPE BACK");
    }
}
