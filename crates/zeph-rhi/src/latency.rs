#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum ReflexMode {
    #[default]
    Off = 0,
    On = 1,
    Boost = 2,
}

impl ReflexMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Boost => "boost",
        }
    }
}

impl std::str::FromStr for ReflexMode {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "on" => Ok(Self::On),
            "boost" => Ok(Self::Boost),
            _ => Err("expected off, on or boost"),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct LatencyInput {
    pub ping: bool,
    pub flash: bool,
}

#[derive(Clone, Copy)]
pub struct ReflexReport {
    pub completed_frames: u32,
    pub latest_frame: u64,
}
