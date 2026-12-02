use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use zeph_asset::AssetId;

use crate::{EntityVisual, SpriteFacing};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EntityVisualFields {
    #[serde(
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub asset: Option<AssetId>,
    #[serde(
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub size: Option<[f32; 2]>,
    #[serde(
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub facing: Option<Option<SpriteFacing>>,
    #[serde(
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub material: Option<Option<String>>,
}

fn present_value<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl EntityVisualFields {
    pub(super) fn apply(&self, visual: &mut Option<EntityVisual>) -> Result<()> {
        ensure!(
            self.asset.is_some()
                || self.size.is_some()
                || self.facing.is_some()
                || self.material.is_some(),
            "choose one or more visual fields"
        );
        match visual {
            Some(EntityVisual::Sprite {
                texture,
                size,
                facing,
            }) => {
                ensure!(self.material.is_none(), "material requires a mesh visual");
                if let Some(asset) = &self.asset {
                    texture.clone_from(asset);
                }
                if let Some(value) = self.size {
                    *size = value;
                }
                if let Some(value) = self.facing {
                    *facing = value.unwrap_or_default();
                }
            }
            Some(EntityVisual::Mesh { asset, material }) => {
                ensure!(
                    self.size.is_none() && self.facing.is_none(),
                    "size and facing require a sprite visual"
                );
                if let Some(value) = &self.asset {
                    asset.clone_from(value);
                }
                if let Some(value) = &self.material {
                    material.clone_from(value);
                }
            }
            _ => bail!("visual fields require an authored sprite or mesh"),
        }
        Ok(())
    }
}
