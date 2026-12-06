use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_streamline::ExportPolicy;

use super::{Profile, Target, batch::TargetArtifact};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::editor) struct Preset {
    pub target: Target,
    pub player: String,
    pub output: String,
    pub profile: Profile,
    pub nvidia: ExportPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub player_blake3: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub additional_targets: Vec<TargetArtifact>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            target: Target::default(),
            player: String::new(),
            output: String::new(),
            profile: Profile::Checked,
            nvidia: ExportPolicy::Omit,
            player_blake3: None,
            additional_targets: Vec::new(),
        }
    }
}

pub(in crate::editor) enum Edit {
    Save { name: String, preset: Preset },
    Remove(String),
}

impl Edit {
    pub fn apply(self, presets: &mut BTreeMap<String, Preset>) -> Result<()> {
        match self {
            Self::Save { name, mut preset } => {
                let name = name.trim();
                validate_name(name)?;
                preset.player = preset.player.trim().to_owned();
                preset.output = preset.output.trim().to_owned();
                presets.insert(name.to_owned(), preset);
            }
            Self::Remove(name) => {
                ensure!(
                    presets.remove(&name).is_some(),
                    "No export preset named {name:?}"
                );
            }
        }
        Ok(())
    }
}

pub(in crate::editor) fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control),
        "Enter an export preset name on a single line"
    );
    Ok(())
}
