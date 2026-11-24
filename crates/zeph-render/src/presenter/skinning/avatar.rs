use std::sync::Arc;

use anyhow::{Context, Result};
use glam::{Mat4, Quat};
use zeph_asset::SkinAsset;

use crate::{EntityScene, Project, character::CharacterScene, skinned::SkinSample};

pub(in crate::presenter) struct Avatar {
    pub asset: Arc<SkinAsset>,
    clip: u16,
    joint: u16,
    fixed_root_rotation: bool,
}

impl Avatar {
    pub fn new(project: &Project, entities: &EntityScene) -> Result<Option<Self>> {
        let Some(settings) = entities
            .character
            .as_ref()
            .and_then(|character| character.root_motion.as_ref())
            .filter(|settings| settings.avatar.is_some())
        else {
            return Ok(None);
        };
        let asset = project
            .shared_animation_asset(&settings.asset)
            .with_context(|| format!("missing avatar animation {}", settings.asset))?;
        Ok(Some(Self {
            asset: Arc::clone(asset),
            clip: settings.clip,
            joint: settings.joint,
            fixed_root_rotation: settings.extract_yaw,
        }))
    }

    pub fn pose(&self, character: Option<&CharacterScene>, model: Mat4) -> (SkinSample, Mat4) {
        let (seconds, yaw) = character
            .and_then(CharacterScene::avatar_sample)
            .unwrap_or_default();
        let sample = SkinSample::InPlace {
            seconds,
            clip: self.clip,
            joint: self.joint,
            fixed_root_rotation: self.fixed_root_rotation,
        };
        // Turn about the visual's origin without changing the solved character transform.
        let model = if yaw == 0.0 {
            model
        } else {
            Mat4::from_rotation_translation(Quat::from_rotation_y(yaw), model.w_axis.truncate())
                * Mat4 {
                    w_axis: glam::Vec4::W,
                    ..model
                }
        };
        (sample, model)
    }
}

#[cfg(test)]
mod tests;
