use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseControl {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

impl MouseControl {
    pub const ALL: [Self; 9] = [
        Self::Left,
        Self::Right,
        Self::Middle,
        Self::Back,
        Self::Forward,
        Self::WheelUp,
        Self::WheelDown,
        Self::WheelLeft,
        Self::WheelRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left button",
            Self::Right => "Right button",
            Self::Middle => "Middle button",
            Self::Back => "Back button",
            Self::Forward => "Forward button",
            Self::WheelUp => "Wheel up",
            Self::WheelDown => "Wheel down",
            Self::WheelLeft => "Wheel left",
            Self::WheelRight => "Wheel right",
        }
    }

    /// The deltas describe content motion. Wheel labels describe the direction revealed.
    pub fn wheel(x: f64, y: f64) -> [Option<Self>; 2] {
        let direction = |delta: f64, positive, negative| {
            (delta.is_finite() && delta != 0.0).then_some(if delta > 0.0 {
                positive
            } else {
                negative
            })
        };
        [
            direction(y, Self::WheelUp, Self::WheelDown),
            direction(x, Self::WheelLeft, Self::WheelRight),
        ]
    }

    pub(crate) fn is_wheel(self) -> bool {
        matches!(
            self,
            Self::WheelUp | Self::WheelDown | Self::WheelLeft | Self::WheelRight
        )
    }
}
