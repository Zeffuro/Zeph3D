use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub use uuid::Uuid;

#[cfg(feature = "setup")]
mod archive;
#[cfg(feature = "setup")]
mod build;
#[cfg(feature = "setup")]
mod install;
mod manifest;

#[cfg(feature = "setup")]
pub use build::build_bridge;
#[cfg(feature = "setup")]
pub use install::{Progress, Source, VerifiedInstall, destination, install, verify_cache};
pub use manifest::{
    ARCHIVE_BYTES, ARCHIVE_SHA256, ARCHIVE_URL, BRIDGE_ABI, BRIDGE_NAME, FRAMEWORK_TERMS,
    REFLEX_TERMS, RELEASE_URL, RTX_TERMS, VERSION, bridge_abi, bridge_supports_dlss_options,
    bridge_supports_vulkan, maybe_runtime, verify_payload,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportPolicy {
    #[default]
    Omit,
    IfAvailable,
    Require,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum SdkVersion {
    #[serde(rename = "2.14.16")]
    V2_14_16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub version: SdkVersion,
    #[serde(default)]
    pub frame_generation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<u32>,
}

impl Default for Configuration {
    fn default() -> Self {
        Self {
            version: SdkVersion::V2_14_16,
            frame_generation: false,
            application_id: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Identity {
    pub project_id: Option<Uuid>,
    pub application_id: Option<u32>,
}

pub fn cache_root() -> Result<PathBuf> {
    ensure!(
        cfg!(all(windows, target_arch = "x86_64")),
        "DLSS setup requires Windows x64"
    );
    let data = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is unavailable")?;
    let data = PathBuf::from(data);
    ensure!(data.is_absolute(), "LOCALAPPDATA must be an absolute path");
    Ok(data.join("Zeph3D").join("Streamline"))
}

pub fn runtime_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("ZEPH_STREAMLINE_RUNTIME") {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute(),
            "Streamline runtime override must be an absolute path"
        );
        return Ok(path);
    }
    Ok(std::env::current_exe()?.with_file_name("streamline"))
}
