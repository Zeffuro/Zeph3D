mod action;
mod binding;
mod frame;
mod gamepad;
mod local_duel;
mod mouse;
mod router;
mod touch;

pub use action::{Action, ActionName};
pub use binding::{ActionMap, MAX_BINDINGS};
pub use frame::{ActionState, InputFrame, PlayerActions};
pub use gamepad::Gamepads;
pub use mouse::MouseControl;
pub use router::Router;
pub use touch::{TouchControl, TouchGesture};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Context {
    #[default]
    Gameplay,
    Menu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Keyboard,
    Gamepad,
    Touch,
    Mouse,
}

impl DeviceKind {
    fn supports_modifiers(self) -> bool {
        matches!(self, Self::Keyboard | Self::Mouse)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub kind: DeviceKind,
    pub id: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Insert,
    Backquote,
    Backslash,
    BracketLeft,
    BracketRight,
    Comma,
    Equal,
    IntlBackslash,
    Minus,
    Period,
    Quote,
    Semicolon,
    Slash,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    F25,
    F26,
    F27,
    F28,
    F29,
    F30,
    F31,
    F32,
    F33,
    F34,
    F35,
}

impl Key {
    const COUNT: usize = Self::F35 as usize + 1;
}

const _: () = assert!(Key::COUNT <= 2 * u64::BITS as usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadControl {
    Left,
    Right,
    Up,
    Down,
    Reset,
    Confirm,
    Cancel,
    Jump,
    Interact,
    Ability,
    LookLeft,
    LookRight,
    LookUp,
    LookDown,
    LeftTrigger,
    RightTrigger,
    ButtonA,
    ButtonB,
    ButtonX,
    ButtonY,
    LeftBumper,
    RightBumper,
    Back,
    Start,
    LeftStickClick,
    RightStickClick,
    DpadLeft,
    DpadRight,
    DpadUp,
    DpadDown,
    LeftStickLeft,
    LeftStickRight,
    LeftStickUp,
    LeftStickDown,
}

impl GamepadControl {
    pub(crate) const ANALOG: [Self; 10] = [
        Self::LeftStickLeft,
        Self::LeftStickRight,
        Self::LeftStickUp,
        Self::LeftStickDown,
        Self::LookLeft,
        Self::LookRight,
        Self::LookUp,
        Self::LookDown,
        Self::LeftTrigger,
        Self::RightTrigger,
    ];

    pub const ALL: [Self; 34] = [
        Self::Left,
        Self::Right,
        Self::Up,
        Self::Down,
        Self::Reset,
        Self::Confirm,
        Self::Cancel,
        Self::Jump,
        Self::Interact,
        Self::Ability,
        Self::LookLeft,
        Self::LookRight,
        Self::LookUp,
        Self::LookDown,
        Self::LeftTrigger,
        Self::RightTrigger,
        Self::ButtonA,
        Self::ButtonB,
        Self::ButtonX,
        Self::ButtonY,
        Self::LeftBumper,
        Self::RightBumper,
        Self::Back,
        Self::Start,
        Self::LeftStickClick,
        Self::RightStickClick,
        Self::DpadLeft,
        Self::DpadRight,
        Self::DpadUp,
        Self::DpadDown,
        Self::LeftStickLeft,
        Self::LeftStickRight,
        Self::LeftStickUp,
        Self::LeftStickDown,
    ];

    const COUNT: usize = Self::ALL.len();

    pub fn legacy_fallback(self) -> Option<Self> {
        Some(match self {
            Self::DpadLeft | Self::LeftStickLeft => Self::Left,
            Self::DpadRight | Self::LeftStickRight => Self::Right,
            Self::DpadUp | Self::LeftStickUp => Self::Up,
            Self::DpadDown | Self::LeftStickDown => Self::Down,
            Self::ButtonX => Self::Reset,
            Self::ButtonA => Self::Confirm,
            Self::ButtonB | Self::Start => Self::Cancel,
            Self::RightBumper => Self::Jump,
            Self::ButtonY => Self::Interact,
            Self::LeftBumper => Self::Ability,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left stick or D-pad left",
            Self::Right => "Left stick or D-pad right",
            Self::Up => "Left stick or D-pad up",
            Self::Down => "Left stick or D-pad down",
            Self::Reset => "X",
            Self::Confirm => "A",
            Self::Cancel => "B or Start",
            Self::Jump => "Right bumper",
            Self::Interact => "Y",
            Self::Ability => "Left bumper",
            Self::LookLeft => "Right stick left",
            Self::LookRight => "Right stick right",
            Self::LookUp => "Right stick up",
            Self::LookDown => "Right stick down",
            Self::LeftTrigger => "Left trigger",
            Self::RightTrigger => "Right trigger",
            Self::ButtonA => "A button",
            Self::ButtonB => "B button",
            Self::ButtonX => "X button",
            Self::ButtonY => "Y button",
            Self::LeftBumper => "Left bumper (LB)",
            Self::RightBumper => "Right bumper (RB)",
            Self::Back => "Back button",
            Self::Start => "Start button",
            Self::LeftStickClick => "Left stick click",
            Self::RightStickClick => "Right stick click",
            Self::DpadLeft => "D-pad left",
            Self::DpadRight => "D-pad right",
            Self::DpadUp => "D-pad up",
            Self::DpadDown => "D-pad down",
            Self::LeftStickLeft => "Left stick left",
            Self::LeftStickRight => "Left stick right",
            Self::LeftStickUp => "Left stick up",
            Self::LeftStickDown => "Left stick down",
        }
    }
}

const _: () = {
    assert!(GamepadControl::COUNT <= u64::BITS as usize);
    let mut index = 0;
    while index < GamepadControl::COUNT {
        assert!(GamepadControl::ALL[index] as usize == index);
        index += 1;
    }
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Keyboard(Key),
    Gamepad(GamepadControl),
    Touch(TouchControl),
    Mouse(MouseControl),
}

impl Control {
    const COUNT: usize = Self::offset(DeviceKind::Mouse) + MouseControl::ALL.len();

    fn kind(self) -> DeviceKind {
        match self {
            Self::Keyboard(_) => DeviceKind::Keyboard,
            Self::Gamepad(_) => DeviceKind::Gamepad,
            Self::Touch(_) => DeviceKind::Touch,
            Self::Mouse(_) => DeviceKind::Mouse,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Keyboard(key) => key as usize,
            Self::Gamepad(button) => button as usize,
            Self::Touch(control) => control as usize,
            Self::Mouse(control) => control as usize,
        }
    }

    const fn offset(kind: DeviceKind) -> usize {
        match kind {
            DeviceKind::Keyboard => 0,
            DeviceKind::Gamepad => Key::COUNT,
            DeviceKind::Touch => Key::COUNT + GamepadControl::COUNT,
            DeviceKind::Mouse => Key::COUNT + GamepadControl::COUNT + TouchControl::COUNT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Modifiers {
    const COUNT: usize = 16;

    fn index(self) -> usize {
        (self.shift as usize)
            | ((self.control as usize) << 1)
            | ((self.alt as usize) << 2)
            | ((self.logo as usize) << 3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub action: Action,
    pub context: Context,
    pub control: Control,
    #[serde(default)]
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Button {
        device: Device,
        control: Control,
        pressed: bool,
        #[serde(default)]
        modifiers: Modifiers,
    },
    GamepadAxis {
        device: Device,
        control: GamepadControl,
        magnitude: u16,
    },
    Modifiers {
        device: Device,
        modifiers: Modifiers,
    },
    Disconnect {
        device: Device,
    },
    Assign {
        device: Device,
        player: u8,
    },
    SetContext {
        context: Context,
    },
}
