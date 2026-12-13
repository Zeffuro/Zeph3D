use std::{path::PathBuf, time::SystemTime};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    #[default]
    CurrentHost,
    Windows,
    Linux,
    Macos,
}

impl Target {
    pub fn resolved(self) -> Self {
        match (self, std::env::consts::OS) {
            (Self::CurrentHost, "windows") => Self::Windows,
            (Self::CurrentHost, "linux") => Self::Linux,
            (Self::CurrentHost, "macos") => Self::Macos,
            _ => self,
        }
    }

    pub fn local(self) -> bool {
        self.resolved() == Self::CurrentHost.resolved()
    }

    pub(super) fn player_name(self) -> &'static str {
        if self.resolved() == Self::Windows {
            "zeph-player.exe"
        } else {
            "zeph-player"
        }
    }

    pub fn directory(self) -> &'static str {
        match self.resolved() {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::CurrentHost => "current-host",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Delivery<'a> {
    pub target: Target,
    pub expected_player_hash: Option<&'a str>,
    pub profile: Option<&'a str>,
    pub resume: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Validation {
    Structural,
    NativePlayerCheck,
    RequiresNativeRunner,
}

impl Validation {
    pub(super) fn requested(target: Target, verify: bool) -> anyhow::Result<Self> {
        match (target.local(), verify) {
            (true, false) => Ok(Self::Structural),
            (true, true) => Ok(Self::NativePlayerCheck),
            (false, false) => Ok(Self::RequiresNativeRunner),
            (false, true) => {
                anyhow::bail!("A native runner is required to check this target player")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ContentFile {
    pub path: String,
    pub bytes: u64,
    pub blake3: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Evidence {
    pub version: u32,
    pub target: Target,
    pub build_host: String,
    pub player_source: PathBuf,
    pub player_source_blake3: String,
    pub player_blake3: String,
    pub source_player_hash_verified: bool,
    pub profile_blake3: String,
    pub validation: Validation,
    pub needs_executable_permission: bool,
    pub content: Vec<ContentFile>,
    pub started_at: SystemTime,
    pub validated_at: SystemTime,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resumed: bool,
}

#[derive(Deserialize)]
pub(super) struct SavedRecord {
    pub manifest_hash: String,
    pub files: usize,
    pub bytes: u64,
    #[serde(flatten)]
    pub evidence: Evidence,
}

#[derive(Serialize)]
pub(super) struct PackageRecord<'a> {
    pub manifest_hash: &'a str,
    pub files: usize,
    pub bytes: u64,
    #[serde(flatten)]
    pub evidence: &'a Evidence,
}
