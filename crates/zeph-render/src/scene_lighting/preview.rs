use glam::Vec3;

use super::{HdrSettings, PreparedLighting, ShadowCascadeSettings};

/// Values that can change without loading a new environment or rebuilding geometry.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SunPreview {
    exposure: f32,
    intensity: f32,
    direction: Option<Vec3>,
    fill: f32,
    cascades: Option<ShadowCascadeSettings>,
}

impl SunPreview {
    pub fn from_hdr(settings: &HdrSettings) -> Option<Self> {
        settings.validate_sun().ok()?;
        Some(Self {
            exposure: settings.exposure_ev,
            intensity: settings.sun_intensity,
            direction: settings
                .sun_direction
                .map(|v| Vec3::from_array(v).normalize()),
            fill: settings.environment_intensity,
            cascades: settings.shadow_cascades.filter(|s| s.enabled),
        })
    }
}

impl PreparedLighting {
    pub(crate) fn set_sun_preview(&mut self, preview: SunPreview) -> bool {
        let Some(shadow) = &mut self.geometry_shadow else {
            return false;
        };
        if self.exposure_ev == preview.exposure
            && self.sun_intensity == preview.intensity
            && self.sun_direction == preview.direction
            && self.environment_intensity == preview.fill
            && shadow.settings == preview.cascades
        {
            return false;
        }
        self.exposure_ev = preview.exposure;
        self.sun_intensity = preview.intensity;
        self.sun_direction = preview.direction;
        self.environment_intensity = preview.fill;
        shadow.settings = preview.cascades;
        true
    }
}
