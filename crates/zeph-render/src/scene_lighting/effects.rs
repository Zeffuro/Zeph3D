use crate::Scene;

use super::{
    AmbientOcclusionSettings, BloomSettings, FogSettings, GradeSettings, HdrSettings,
    HeightFogSettings, ScreenEdgeSettings,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneEffects {
    pub fog: Option<FogSettings>,
    pub height_fog: Option<HeightFogSettings>,
    pub bloom: Option<BloomSettings>,
    pub screen_edges: Option<ScreenEdgeSettings>,
    pub grade: Option<GradeSettings>,
    pub ambient_occlusion: Option<AmbientOcclusionSettings>,
}

impl SceneEffects {
    pub fn from_scene(scene: &Scene) -> Option<Self> {
        scene.lighting_settings().map(Self::from_settings)
    }

    pub(super) fn from_settings(settings: &HdrSettings) -> Self {
        Self {
            fog: settings.fog,
            height_fog: settings.height_fog,
            bloom: settings.bloom,
            screen_edges: settings.screen_edges,
            grade: settings.grade,
            ambient_occlusion: settings.ambient_occlusion,
        }
    }

    pub(super) fn validated_or(self, authored: Self) -> Self {
        Self {
            fog: valid_or(self.fog, authored.fog, |fog| fog.validate().is_ok()),
            height_fog: valid_or(self.height_fog, authored.height_fog, |fog| {
                fog.validate().is_ok()
            }),
            bloom: valid_or(self.bloom, authored.bloom, |bloom| bloom.validate().is_ok()),
            screen_edges: valid_or(self.screen_edges, authored.screen_edges, |edges| {
                edges.validate().is_ok()
            }),
            grade: valid_or(self.grade, authored.grade, |grade| grade.validate().is_ok()),
            ambient_occlusion: valid_or(self.ambient_occlusion, authored.ambient_occlusion, |ao| {
                ao.validate().is_ok()
            }),
        }
    }
}

fn valid_or<T: Copy>(
    draft: Option<T>,
    authored: Option<T>,
    valid: impl FnOnce(T) -> bool,
) -> Option<T> {
    if draft.is_none_or(valid) {
        draft
    } else {
        authored
    }
}
