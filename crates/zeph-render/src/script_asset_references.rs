use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, AssetKind, CookedAssetDir, RuntimeAssetDir};

use crate::{Project, Scene, script_properties::ScriptAssetKind};

impl Project {
    fn script_property_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .flat_map(|scene| &scene.entities)
            .chain(self.prefabs.values().flat_map(|prefab| &prefab.entities))
            .flat_map(|entity| entity.components.script_property_assets())
    }

    pub(crate) fn script_property_assets(&self, audio: bool) -> impl Iterator<Item = &AssetId> {
        self.script_property_asset_ids()
            .filter(move |id| (ScriptAssetKind::of(id) == Some(ScriptAssetKind::Audio)) == audio)
    }

    pub fn verify_script_property_assets(&self) -> Result<()> {
        let mut ids = self.script_property_asset_ids().peekable();
        if ids.peek().is_none() {
            return Ok(());
        }
        let root = self
            .cooked_asset_root
            .as_deref()
            .context("project asset directory is unavailable")?;
        let cooked = CookedAssetDir::open(root)?;
        let runtime = RuntimeAssetDir::open(root)?;
        let mut seen = HashSet::new();
        for id in ids.filter(|id| seen.insert(*id)) {
            let kind = ScriptAssetKind::of(id).context("invalid script property asset kind")?;
            let expected = match kind {
                ScriptAssetKind::Mesh => AssetKind::Mesh,
                ScriptAssetKind::Texture => AssetKind::Texture,
                ScriptAssetKind::Animation => AssetKind::Animation,
                ScriptAssetKind::Environment => AssetKind::Environment,
                ScriptAssetKind::Font => AssetKind::Font,
                ScriptAssetKind::Audio => {
                    runtime
                        .load_audio_path(id)
                        .with_context(|| format!("script property asset {id}"))?;
                    continue;
                }
            };
            let actual = cooked
                .kind(id)
                .with_context(|| format!("script property asset {id}"))?;
            ensure!(
                actual == expected,
                "script property asset {id} is {actual:?}; expected {expected:?}"
            );
        }
        Ok(())
    }
}
