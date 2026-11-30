use serde::Deserialize;
use zeph_input::{Action, ActionMap, Control};

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum InputPreset {
    #[default]
    AllDevices,
    Keyboard,
    Gamepad,
    Touch,
}

impl InputPreset {
    pub(super) const ALL: [Self; 4] =
        [Self::AllDevices, Self::Keyboard, Self::Gamepad, Self::Touch];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::AllDevices => "All devices",
            Self::Keyboard => "Keyboard",
            Self::Gamepad => "Gamepad",
            Self::Touch => "Touch",
        }
    }

    pub(super) fn map(self, project: &ActionMap) -> ActionMap {
        let mut map = ActionMap::default();
        map.bindings.retain(|binding| match self {
            Self::AllDevices => true,
            Self::Keyboard => matches!(binding.control, Control::Keyboard(_)),
            Self::Gamepad => matches!(binding.control, Control::Gamepad(_)),
            Self::Touch => matches!(binding.control, Control::Touch(_)),
        });
        map.named_actions.clone_from(&project.named_actions);
        for &binding in &project.bindings {
            if matches!(binding.action, Action::Named(_)) {
                map.bindings.retain(|default| {
                    default.context != binding.context
                        || default.control != binding.control
                        || default.modifiers != binding.modifiers
                });
                map.bindings.push(binding);
            }
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_presets_partition_the_default_map() -> anyhow::Result<()> {
        let default = ActionMap::default();
        assert!(InputPreset::AllDevices.map(&default).is_default());
        let mut count = 0;
        for preset in [
            InputPreset::Keyboard,
            InputPreset::Gamepad,
            InputPreset::Touch,
        ] {
            let map = preset.map(&default);
            map.validate()?;
            assert!(!map.bindings.is_empty());
            assert!(
                map.bindings
                    .iter()
                    .all(|binding| default.bindings.contains(binding))
            );
            count += map.bindings.len();
        }
        assert_eq!(count, default.bindings.len());
        Ok(())
    }

    #[test]
    fn device_presets_keep_project_actions_and_their_bindings() -> anyhow::Result<()> {
        let mut project = ActionMap::default();
        let name = zeph_input::ActionName::new("signal_beacon")?;
        project.named_actions.push(name);
        project
            .named_actions
            .push(zeph_input::ActionName::new("without_bindings")?);
        let replaced_default = project.bindings[0];
        project.bindings[0].action = Action::Named(name);
        let custom = project.bindings[0];
        for preset in InputPreset::ALL {
            let map = preset.map(&project);
            map.validate()?;
            assert_eq!(map.named_actions, project.named_actions);
            assert!(map.bindings.contains(&custom));
            assert!(!map.bindings.contains(&replaced_default));
        }
        Ok(())
    }
}
