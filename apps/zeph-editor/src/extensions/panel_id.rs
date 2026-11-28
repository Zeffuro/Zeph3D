use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

use super::valid_segment;

const LIMIT: usize = 64;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct PanelId {
    bytes: [u8; LIMIT],
    len: u8,
}

impl PanelId {
    pub fn new(id: &str) -> Option<Self> {
        let (owner, name) = id.split_once('/')?;
        if id.len() > LIMIT || !valid_segment(owner) || !valid_segment(name) {
            return None;
        }
        let mut bytes = [0; LIMIT];
        bytes[..id.len()].copy_from_slice(id.as_bytes());
        Some(Self {
            bytes,
            len: id.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("validated dock panel ID")
    }
}

impl std::fmt::Debug for PanelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}

impl Serialize for PanelId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PanelId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Self::new(&id).ok_or_else(|| {
            D::Error::custom(format!(
                "Expected a namespaced dock panel ID of at most {LIMIT} bytes"
            ))
        })
    }
}
