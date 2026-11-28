use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DlssModel {
    #[default]
    Auto,
    PresetJ,
    PresetK,
    PresetM,
}

impl DlssModel {
    pub const ALL: [Self; 4] = [Self::Auto, Self::PresetJ, Self::PresetK, Self::PresetM];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Recommended",
            Self::PresetJ => "Preset J",
            Self::PresetK => "Preset K",
            Self::PresetM => "Preset M",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::PresetJ => "preset-j",
            Self::PresetK => "preset-k",
            Self::PresetM => "preset-m",
        }
    }
}

impl std::str::FromStr for DlssModel {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|model| model.as_str() == value)
            .ok_or("expected auto, preset-j, preset-k or preset-m")
    }
}
