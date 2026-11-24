mod binding;
mod gamepad;
mod local_duel;
mod router;

pub use binding::ActionMap;
pub use gamepad::Gamepads;
pub use router::{InputFrame, PlayerActions, Router};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    MoveLeft,
    MoveRight,
    MoveForward,
    MoveBack,
    Reset,
    Confirm,
    Cancel,
    Jump,
    Interact,
    Ability,
    CameraLeft,
    CameraRight,
    CameraUp,
    CameraDown,
    CameraZoomIn,
    CameraZoomOut,
}

impl Action {
    pub const ALL: [Self; 16] = [
        Self::MoveLeft,
        Self::MoveRight,
        Self::MoveForward,
        Self::MoveBack,
        Self::Reset,
        Self::Confirm,
        Self::Cancel,
        Self::Jump,
        Self::Interact,
        Self::Ability,
        Self::CameraLeft,
        Self::CameraRight,
        Self::CameraUp,
        Self::CameraDown,
        Self::CameraZoomIn,
        Self::CameraZoomOut,
    ];

    fn bit(self) -> u16 {
        1 << self as usize
    }
}

const _: () = assert!(Action::ALL.len() <= u16::BITS as usize);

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
}

impl Key {
    const COUNT: usize = Self::F12 as usize + 1;
}

const _: () = assert!(Key::COUNT <= u64::BITS as usize);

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
}

impl GamepadControl {
    pub const ALL: [Self; 16] = [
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
    ];

    const COUNT: usize = Self::ALL.len();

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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchControl {
    Left,
    Right,
    Up,
    Down,
    Reset,
    Confirm,
    Cancel,
}

impl TouchControl {
    const COUNT: usize = Self::Cancel as usize + 1;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Keyboard(Key),
    Gamepad(GamepadControl),
    Touch(TouchControl),
}

impl Control {
    const COUNT: usize = Key::COUNT + GamepadControl::COUNT + TouchControl::COUNT;

    fn kind(self) -> DeviceKind {
        match self {
            Self::Keyboard(_) => DeviceKind::Keyboard,
            Self::Gamepad(_) => DeviceKind::Gamepad,
            Self::Touch(_) => DeviceKind::Touch,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Keyboard(key) => key as usize,
            Self::Gamepad(button) => button as usize,
            Self::Touch(control) => control as usize,
        }
    }

    fn offset(kind: DeviceKind) -> usize {
        match kind {
            DeviceKind::Keyboard => 0,
            DeviceKind::Gamepad => Key::COUNT,
            DeviceKind::Touch => Key::COUNT + GamepadControl::COUNT,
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
