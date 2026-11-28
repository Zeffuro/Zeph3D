use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeph_rhi::ReflexMode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameGeneration {
    #[default]
    Off,
    On,
}

impl FrameGeneration {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::On => "On",
        }
    }
}

impl std::str::FromStr for FrameGeneration {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "on" => Ok(Self::On),
            _ => Err("expected off or on"),
        }
    }
}

pub(super) fn serialize_reflex<S: Serializer>(
    value: &Option<ReflexMode>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value.map(ReflexMode::as_str).serialize(serializer)
}

pub(super) fn deserialize_reflex<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ReflexMode>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|value| value.parse().map_err(serde::de::Error::custom))
        .transpose()
}
