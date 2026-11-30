use std::time::Duration;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_rhi::{
    Extent,
    radiance_2d::{Block, Lighting, MAX_BLOCKS},
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Radiance {
    resolution: [u32; 2],
    ambient: [f32; 3],
    blocks: Vec<Rectangle>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rectangle {
    bounds: [f32; 4],
    #[serde(default)]
    emission: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<Motion>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Motion {
    offset: [f32; 2],
    period_seconds: f32,
}

impl Radiance {
    pub(super) fn validate(&self, canvas_size: [f32; 2]) -> Result<()> {
        ensure!(
            self.blocks.len() <= MAX_BLOCKS,
            "2D radiance cascades support at most {MAX_BLOCKS} blocks"
        );
        for block in &self.blocks {
            if let Some(motion) = &block.motion {
                ensure!(
                    motion.offset.into_iter().all(f32::is_finite)
                        && motion.period_seconds.is_finite()
                        && motion.period_seconds > 0.0,
                    "radiance cascade motion needs a finite offset and positive period"
                );
            }
        }
        let mut blocks = Vec::with_capacity(self.blocks.len());
        for endpoint in [0.0, 1.0] {
            blocks.clear();
            blocks.extend(self.blocks.iter().map(|block| block.at_fraction(endpoint)));
            self.lighting(
                canvas_size,
                Extent {
                    width: 1,
                    height: 1,
                },
                &blocks,
            )
            .validate()?;
        }
        Ok(())
    }

    pub(super) fn sample<'a>(
        &self,
        canvas_size: [f32; 2],
        canvas_view: Extent,
        elapsed: Duration,
        blocks: &'a mut Vec<Block>,
    ) -> Lighting<'a> {
        let projection = self.lighting(canvas_size, canvas_view, &[]);
        blocks.clear();
        // A moving block can lose its area if both edges round to one grid coordinate.
        blocks.extend(
            self.blocks
                .iter()
                .map(|block| block.at_time(elapsed))
                .filter(|block| projection.block_has_area(*block)),
        );
        self.lighting(canvas_size, canvas_view, blocks)
    }

    fn lighting<'a>(
        &self,
        canvas_size: [f32; 2],
        canvas_view: Extent,
        blocks: &'a [Block],
    ) -> Lighting<'a> {
        let [width, height] = self.resolution;
        Lighting {
            probe_extent: Extent { width, height },
            canvas_view,
            canvas_size,
            ambient: self.ambient,
            blocks,
        }
    }
}

impl Rectangle {
    fn at_time(&self, elapsed: Duration) -> Block {
        let fraction = self.motion.as_ref().map_or(0.0, |motion| {
            let period = f64::from(motion.period_seconds);
            let phase = elapsed.as_secs_f64().rem_euclid(period) / period;
            (0.5 * (1.0 - (std::f64::consts::TAU * phase).cos())) as f32
        });
        self.at_fraction(fraction)
    }

    fn at_fraction(&self, fraction: f32) -> Block {
        let [x, y] = self
            .motion
            .as_ref()
            .map_or([0.0; 2], |motion| motion.offset);
        let [left, top, right, bottom] = self.bounds;
        let [r, g, b] = self.emission;
        let dx = x * fraction;
        let dy = y * fraction;
        Block {
            bounds: [left + dx, top + dy, right + dx, bottom + dy],
            radiance: [r, g, b, 0.0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radiance_motion_samples_start_midpoint_and_return() -> Result<()> {
        let definition: Radiance = serde_json::from_str(
            r#"{
            "resolution": [64, 40],
            "ambient": [0.1, 0.1, 0.1],
            "blocks": [{"bounds": [0.25, 0.25, 0.5, 0.5], "emission": [2.0, 1.0, 0.0],
                        "motion": {"offset": [1.0, 0.5], "period_seconds": 4.0}}]
        }"#,
        )?;
        definition.validate([2.0, 1.0])?;
        let mut blocks = Vec::new();
        for (seconds, expected) in [
            (0, [0.25, 0.25, 0.5, 0.5]),
            (1, [0.75, 0.5, 1.0, 0.75]),
            (2, [1.25, 0.75, 1.5, 1.0]),
            (4, [0.25, 0.25, 0.5, 0.5]),
        ] {
            let frame = definition.sample(
                [2.0, 1.0],
                Extent {
                    width: 40,
                    height: 20,
                },
                Duration::from_secs(seconds),
                &mut blocks,
            );
            assert_eq!(frame.blocks[0].bounds, expected);
            assert_eq!(frame.blocks[0].radiance, [2.0, 1.0, 0.0, 0.0]);
        }
        Ok(())
    }

    #[test]
    fn radiance_motion_skips_an_edge_pair_that_rounds_to_one_coordinate() -> Result<()> {
        let mut definition: Radiance = serde_json::from_str(
            r#"{
            "resolution": [64, 40],
            "ambient": [0.0, 0.0, 0.0],
            "blocks": [{"bounds": [1.0000001192092896, 0.25, 1.000000238418579, 0.5],
                        "motion": {"offset": [1.1920928955078125e-7, 0.0], "period_seconds": 4.0}}]
        }"#,
        )?;
        let canvas = [2.0, 1.0];
        let view = Extent {
            width: 64,
            height: 40,
        };
        definition.validate(canvas)?;
        let mut scratch = Vec::new();
        assert!(
            definition
                .sample(canvas, view, Duration::from_secs(1), &mut scratch)
                .blocks
                .is_empty()
        );
        assert_eq!(
            definition
                .sample(canvas, view, Duration::from_secs(2), &mut scratch)
                .blocks
                .len(),
            1
        );
        definition.blocks[0].bounds[2] = definition.blocks[0].bounds[0];
        assert!(definition.validate(canvas).is_err());
        Ok(())
    }
}
