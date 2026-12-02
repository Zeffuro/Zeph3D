use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::{API_VERSION, PanelId, valid_segment};

const MAX_MANIFEST_BYTES: usize = 320 * 1024;
pub const MAX_PACKAGES: usize = 32;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub schema: u32,
    pub owner: String,
    pub version: u32,
    pub engine: EngineRange,
    #[serde(default)]
    pub requires: Vec<Dependency>,
    pub capabilities: Vec<Capability>,
    pub editor: EditorEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<RuntimeEntry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EngineRange {
    pub min: [u32; 3],
    pub before: [u32; 3],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub owner: String,
    pub version: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ReadScene,
    CreateEntity,
    WasmActor,
    ReadAssetSources,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorTool {
    #[default]
    SceneTools,
    AssetReview,
}

impl EditorTool {
    fn is_scene_tools(&self) -> bool {
        *self == Self::SceneTools
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EditorEntry {
    pub api: u32,
    #[serde(default, skip_serializing_if = "EditorTool::is_scene_tools")]
    pub tool: EditorTool,
    pub dock: PanelId,
    pub dock_label: String,
    pub command: PanelId,
    pub command_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEntry {
    pub abi: u32,
    pub wasm: Vec<u8>,
}

impl Package {
    pub fn read(path: &Path) -> Result<Self> {
        ensure!(
            path.metadata()?.is_file(),
            "Expected a package manifest file"
        );
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_MANIFEST_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_MANIFEST_BYTES,
            "Package manifest is too large"
        );
        serde_json::from_slice(&bytes).context("Read editor extension package")
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == 1,
            "Unsupported package schema {}",
            self.schema
        );
        ensure!(
            valid_segment(&self.owner)
                && !self.owner.contains('.')
                && self.owner.len() <= 48
                && self.version > 0,
            "Invalid package owner or version"
        );
        self.owned_asset_id()
            .context("Package owner cannot be used as a portable asset path")?;
        let current = [
            env!("CARGO_PKG_VERSION_MAJOR").parse::<u32>()?,
            env!("CARGO_PKG_VERSION_MINOR").parse::<u32>()?,
            env!("CARGO_PKG_VERSION_PATCH").parse::<u32>()?,
        ];
        ensure!(
            self.engine.min <= current && current < self.engine.before,
            "Package engine range {:?} to {:?} excludes Zeph3D {}",
            self.engine.min,
            self.engine.before,
            env!("CARGO_PKG_VERSION")
        );
        ensure!(
            self.editor.api == API_VERSION,
            "Package requires editor API {}, host provides {API_VERSION}",
            self.editor.api
        );
        ensure!(
            self.editor.dock != self.editor.command,
            "Dock and command IDs must differ"
        );
        for id in [self.editor.dock, self.editor.command] {
            ensure!(
                id.as_str()
                    .split_once('/')
                    .is_some_and(|(owner, _)| owner == self.owner),
                "Contribution {id:?} must belong to {}",
                self.owner
            );
        }
        for label in [&self.editor.dock_label, &self.editor.command_label]
            .into_iter()
            .chain(&self.editor.entity_name)
        {
            ensure!(
                !label.trim().is_empty()
                    && label.len() <= 96
                    && !label.chars().any(char::is_control),
                "Package labels must contain 1 to 96 bytes of display text"
            );
        }
        ensure!(
            self.requires.len() <= MAX_PACKAGES,
            "Too many package dependencies"
        );
        let mut owners = BTreeSet::new();
        for dependency in &self.requires {
            ensure!(
                valid_segment(&dependency.owner)
                    && dependency.owner.len() <= 48
                    && dependency.owner != self.owner
                    && dependency.version > 0
                    && owners.insert(&dependency.owner),
                "Invalid or duplicate dependency {}",
                dependency.owner
            );
        }
        let requested: BTreeSet<_> = self.capabilities.iter().copied().collect();
        let granted = match self.editor.tool {
            EditorTool::SceneTools => {
                ensure!(
                    self.editor.entity_name.is_some(),
                    "Scene Tools requires an entity name"
                );
                let mut granted = BTreeSet::from([Capability::ReadScene, Capability::CreateEntity]);
                if self.runtime.is_some() {
                    granted.insert(Capability::WasmActor);
                }
                granted
            }
            EditorTool::AssetReview => {
                ensure!(
                    self.editor.entity_name.is_none() && self.runtime.is_none(),
                    "Asset Review cannot specify an entity name or runtime entry"
                );
                BTreeSet::from([Capability::ReadAssetSources])
            }
        };
        ensure!(
            requested == granted && requested.len() == self.capabilities.len(),
            "Capabilities must match the dock, command and runtime entries"
        );
        if let Some(runtime) = &self.runtime {
            ensure!(
                runtime.abi == 1,
                "Unsupported actor behavior ABI {}",
                runtime.abi
            );
            ensure!(
                runtime.wasm.len() <= zeph_asset::MAX_WASM_PLUGIN_BYTES,
                "Wasm behavior exceeds the asset size limit"
            );
            ensure!(
                cfg!(feature = "wasm"),
                "This editor build does not support Wasm actor behavior"
            );
        }
        Ok(())
    }

    pub fn validate_runtime(&self) -> Result<()> {
        if let Some(runtime) = &self.runtime {
            #[cfg(feature = "wasm")]
            {
                zeph_render::rust_script_properties(&runtime.wasm)?;
                zeph_render::validate_entity_wasm(&runtime.wasm)?;
            }
            #[cfg(not(feature = "wasm"))]
            {
                let _ = runtime;
                anyhow::bail!("This editor build does not support Wasm actor behavior");
            }
        }
        Ok(())
    }

    pub fn runtime_asset(&self) -> Result<Option<AssetId>> {
        self.runtime
            .as_ref()
            .map(|_| self.owned_asset_id())
            .transpose()
    }

    fn owned_asset_id(&self) -> Result<AssetId> {
        AssetId::parse(format!("plugin/{}/v{}", self.owner, self.version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSET_REVIEW: &str =
        include_str!("../../../../projects/showcase/source/asset-review.zephextension.json");
    const SURVEY_TOOLS: &str =
        include_str!("../../../../projects/showcase/source/survey-tools.zephextension.json");

    #[test]
    fn package_tools_round_trip_showcase_manifests() {
        for (sample, tool) in [
            (SURVEY_TOOLS, EditorTool::SceneTools),
            (ASSET_REVIEW, EditorTool::AssetReview),
        ] {
            let original: serde_json::Value = serde_json::from_str(sample).unwrap();
            let package: Package = serde_json::from_value(original.clone()).unwrap();
            assert_eq!(package.editor.tool, tool);
            assert_eq!(serde_json::to_value(&package).unwrap(), original);
            if cfg!(feature = "wasm") || package.runtime.is_none() {
                package.validate().unwrap();
            }
        }
    }

    #[test]
    fn package_tools_reject_incompatible_entries() {
        let review: Package = serde_json::from_str(ASSET_REVIEW).unwrap();
        let survey: Package = serde_json::from_str(SURVEY_TOOLS).unwrap();
        let mut package = review.clone();
        package.editor.entity_name = survey.editor.entity_name.clone();
        assert!(package.validate().is_err());

        let mut package = review.clone();
        package.runtime = survey.runtime;
        assert_eq!(
            package.validate().unwrap_err().to_string(),
            "Asset Review cannot specify an entity name or runtime entry"
        );

        let mut package = review.clone();
        package.capabilities.push(Capability::ReadScene);
        assert!(package.validate().is_err());

        let mut package = review;
        package.capabilities.push(Capability::ReadAssetSources);
        assert!(package.validate().is_err());

        let mut package: Package = serde_json::from_str(SURVEY_TOOLS).unwrap();
        package.runtime = None;
        package
            .capabilities
            .retain(|cap| *cap != Capability::WasmActor);
        package.validate().unwrap();
        package.editor.entity_name = None;
        assert!(package.validate().is_err());
    }
}
