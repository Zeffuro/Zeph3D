use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderScale(Option<u8>);

impl RenderScale {
    pub const RECOMMENDED: Self = Self(None);
    pub const MIN_PERCENT: u8 = 25;
    pub const MAX_PERCENT: u8 = 100;

    pub const fn from_percent(percent: u8) -> Result<Self, &'static str> {
        if percent >= Self::MIN_PERCENT && percent <= Self::MAX_PERCENT {
            Ok(Self(Some(percent)))
        } else {
            Err("expected recommended or an integer percentage from 25 to 100")
        }
    }

    pub const fn percent(self) -> Option<u8> {
        self.0
    }

    pub fn label(self) -> String {
        self.percent()
            .map_or_else(|| "SDK recommended".into(), |percent| format!("{percent}%"))
    }
}

impl fmt::Display for RenderScale {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.percent() {
            Some(percent) => write!(formatter, "{percent}"),
            None => formatter.write_str("recommended"),
        }
    }
}

impl FromStr for RenderScale {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value == "recommended" {
            Ok(Self::RECOMMENDED)
        } else {
            let percent = value
                .parse::<u8>()
                .map_err(|_| "expected recommended or an integer percentage from 25 to 100")?;
            Self::from_percent(percent)
        }
    }
}

impl Serialize for RenderScale {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for RenderScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_scale_round_trips_valid_preferences() {
        for requested in ["recommended", "25", "65", "100"] {
            let json = format!("\"{requested}\"");
            let scale: RenderScale = serde_json::from_str(&json).unwrap();
            assert_eq!(serde_json::to_string(&scale).unwrap(), json);
        }
        for invalid in [r#""24""#, r#""101""#, r#""65%""#, r#""65.5""#, "65"] {
            assert!(serde_json::from_str::<RenderScale>(invalid).is_err());
        }
    }
}
