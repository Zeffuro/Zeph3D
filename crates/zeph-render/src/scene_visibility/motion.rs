use std::time::Duration;

use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use zeph_rhi::{ResidentVisibilityInstances, VisibilityTranslationSource};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TranslationAnimation {
    offset: [f32; 3],
    period_ms: u32,
}

impl TranslationAnimation {
    pub(super) fn validate(self) -> Result<()> {
        let length = Vec3::from_array(self.offset).length();
        ensure!(
            length > 0.0 && length <= 1.0,
            "mesh visibility animation offset must be finite and have length in (0, 1]"
        );
        ensure!(
            self.period_ms > 0,
            "mesh visibility animation period must be positive"
        );
        Ok(())
    }

    fn displacement(self, elapsed: Duration) -> Vec3 {
        let period = u128::from(self.period_ms) * 1_000_000;
        let phase = (elapsed.as_nanos() % period) as f64 / period as f64;
        let progress = (0.5 * (1.0 - (phase * std::f64::consts::TAU).cos())) as f32;
        Vec3::from_array(self.offset) * progress
    }
}

pub(super) struct BatchMotion {
    animation: TranslationAnimation,
    source: VisibilityTranslationSource,
    origin: ResidentVisibilityInstances,
    displacement: Vec3,
}

impl BatchMotion {
    pub(super) fn new(
        animation: TranslationAnimation,
        base: &ResidentVisibilityInstances,
        negative_slots: impl IntoIterator<Item = bool>,
    ) -> Result<(ResidentVisibilityInstances, Self)> {
        let source = VisibilityTranslationSource::new(base, negative_slots)?;
        let origin = source.translated([0.0; 3])?;
        let motion = Self {
            animation,
            source,
            origin: origin.clone(),
            displacement: Vec3::ZERO,
        };
        Ok((origin, motion))
    }

    pub(super) fn sample(
        &mut self,
        elapsed: Duration,
    ) -> Result<Option<ResidentVisibilityInstances>> {
        let displacement = self.animation.displacement(elapsed);
        if displacement == self.displacement {
            return Ok(None);
        }
        let instances = if displacement == Vec3::ZERO {
            self.origin.clone()
        } else {
            self.source.translated(displacement.to_array())?
        };
        self.displacement = displacement;
        Ok(Some(instances))
    }

    pub(super) fn caster_envelope(&self) -> (&ResidentVisibilityInstances, Vec3) {
        (
            self.source.base(),
            Vec3::from_array(self.animation.offset).abs(),
        )
    }
}

#[cfg(test)]
mod tests;
