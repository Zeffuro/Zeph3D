use anyhow::{Context, Result};
use zeph_asset::AssetId;

use super::{HdrSettings, LightingEnvironment, Project};

pub(super) struct PreparedEnvironment {
    preset: LightingEnvironment,
    map: Option<ImportedMap>,
}

struct ImportedMap {
    asset: AssetId,
    irradiance: Option<[[f32; 4]; 9]>,
}

impl PreparedEnvironment {
    pub fn from_settings(settings: &HdrSettings) -> Self {
        Self {
            preset: settings.environment,
            map: settings.environment_map.clone().map(|asset| ImportedMap {
                asset,
                irradiance: None,
            }),
        }
    }

    pub fn prepare(&mut self, project: &Project) -> Result<()> {
        if let Some(map) = &mut self.map {
            let cooked = project
                .environments
                .get(&map.asset)
                .with_context(|| format!("missing cooked environment {}", map.asset))?;
            map.irradiance = cooked
                .irradiance()
                .map(|coefficients| coefficients.map(|[r, g, b]| [r, g, b, 0.0]));
        }
        Ok(())
    }

    pub fn set_preset(&mut self, preset: LightingEnvironment) {
        self.preset = preset;
        self.map = None;
    }

    pub fn cycle(&mut self) {
        self.set_preset(match self.preset {
            LightingEnvironment::Studio => LightingEnvironment::Courtyard,
            LightingEnvironment::Courtyard => LightingEnvironment::Studio,
        });
    }

    pub fn asset(&self) -> Option<&AssetId> {
        Some(&self.map.as_ref()?.asset)
    }

    pub fn uniforms(&self) -> (f32, [[f32; 4]; 9]) {
        match &self.map {
            Some(ImportedMap {
                irradiance: Some(coefficients),
                ..
            }) => (3.0, *coefficients),
            Some(_) => (2.0, Default::default()),
            None => {
                let layer = if self.preset == LightingEnvironment::Courtyard {
                    1.0
                } else {
                    0.0
                };
                (layer, Default::default())
            }
        }
    }
}
