use serde::Deserialize;
use zeph_input::{ActionMap, Control};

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

    pub(super) fn map(self) -> ActionMap {
        let mut map = ActionMap::default();
        map.bindings.retain(|binding| match self {
            Self::AllDevices => true,
            Self::Keyboard => matches!(binding.control, Control::Keyboard(_)),
            Self::Gamepad => matches!(binding.control, Control::Gamepad(_)),
            Self::Touch => matches!(binding.control, Control::Touch(_)),
        });
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_presets_partition_the_default_map() -> anyhow::Result<()> {
        let default = ActionMap::default();
        assert!(InputPreset::AllDevices.map().is_default());
        let mut count = 0;
        for preset in [
            InputPreset::Keyboard,
            InputPreset::Gamepad,
            InputPreset::Touch,
        ] {
            let map = preset.map();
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
}
