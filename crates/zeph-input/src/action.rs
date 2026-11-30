use std::fmt;

use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

macro_rules! actions {
    ($($action:ident => ($index:literal, $name:literal)),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Action {
            $($action,)+
            Named(ActionName),
        }

        impl Action {
            pub const ALL: [Self; 16] = [$(Self::$action,)+];

            pub fn name(&self) -> &str {
                match self {
                    $(Self::$action => $name,)+
                    Self::Named(name) => name.as_str(),
                }
            }

            pub(crate) fn builtin_index(self) -> Option<usize> {
                match self {
                    $(Self::$action => Some($index),)+
                    Self::Named(_) => None,
                }
            }
        }
    };
}

actions! {
    MoveLeft => (0, "move_left"),
    MoveRight => (1, "move_right"),
    MoveForward => (2, "move_forward"),
    MoveBack => (3, "move_back"),
    Reset => (4, "reset"),
    Confirm => (5, "confirm"),
    Cancel => (6, "cancel"),
    Jump => (7, "jump"),
    Interact => (8, "interact"),
    Ability => (9, "ability"),
    CameraLeft => (10, "camera_left"),
    CameraRight => (11, "camera_right"),
    CameraUp => (12, "camera_up"),
    CameraDown => (13, "camera_down"),
    CameraZoomIn => (14, "camera_zoom_in"),
    CameraZoomOut => (15, "camera_zoom_out"),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActionName {
    bytes: [u8; 64],
    len: u8,
}

impl ActionName {
    pub fn new(name: &str) -> Result<Self> {
        ensure!(
            name.len() <= 64
                && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'_' | b'-')
                }),
            "Action name must start with a lowercase letter and use up to 64 letters, digits, underscores or hyphens"
        );
        ensure!(
            !Action::ALL.into_iter().any(|action| action.name() == name),
            "Action name {name:?} is already built in"
        );
        let mut bytes = [0; 64];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Ok(Self {
            bytes,
            len: name.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("validated action name")
    }
}

impl fmt::Display for ActionName {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.as_str())
    }
}

impl fmt::Debug for ActionName {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(out)
    }
}

impl Serialize for ActionName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ActionName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::new(&name).map_err(de::Error::custom)
    }
}
