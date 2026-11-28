use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameLimit {
    #[default]
    Unlimited,
    #[serde(rename = "30")]
    Fps30,
    #[serde(rename = "60")]
    Fps60,
    #[serde(rename = "120")]
    Fps120,
    #[serde(rename = "144")]
    Fps144,
    #[serde(rename = "165")]
    Fps165,
    #[serde(rename = "240")]
    Fps240,
}

impl FrameLimit {
    pub const ALL: [Self; 7] = [
        Self::Unlimited,
        Self::Fps30,
        Self::Fps60,
        Self::Fps120,
        Self::Fps144,
        Self::Fps165,
        Self::Fps240,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unlimited => "unlimited",
            Self::Fps30 => "30",
            Self::Fps60 => "60",
            Self::Fps120 => "120",
            Self::Fps144 => "144",
            Self::Fps165 => "165",
            Self::Fps240 => "240",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Unlimited => "Unlimited",
            Self::Fps30 => "30 FPS",
            Self::Fps60 => "60 FPS",
            Self::Fps120 => "120 FPS",
            Self::Fps144 => "144 FPS",
            Self::Fps165 => "165 FPS",
            Self::Fps240 => "240 FPS",
        }
    }

    pub fn interval(self) -> Option<Duration> {
        let fps: u64 = match self {
            Self::Unlimited => return None,
            Self::Fps30 => 30,
            Self::Fps60 => 60,
            Self::Fps120 => 120,
            Self::Fps144 => 144,
            Self::Fps165 => 165,
            Self::Fps240 => 240,
        };
        Some(Duration::from_nanos(1_000_000_000_u64.div_ceil(fps)))
    }
}

impl std::str::FromStr for FrameLimit {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|limit| limit.as_str() == value)
            .ok_or("expected unlimited, 30, 60, 120, 144, 165 or 240")
    }
}
