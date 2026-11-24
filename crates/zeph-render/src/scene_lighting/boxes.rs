use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use zeph_rhi::LightingVertex;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LightingBox {
    min: [f32; 3],
    max: [f32; 3],
    color: [f32; 3],
}

impl LightingBox {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.min
                .into_iter()
                .zip(self.max)
                .all(|(min, max)| { min >= -32.0 && max <= 32.0 && max - min >= 0.01 })
                && self
                    .color
                    .into_iter()
                    .all(|value| (0.0..=1.0).contains(&value)),
            "HDR box bounds or color outside the supported range"
        );
        Ok(())
    }

    pub(super) fn append(&self, vertices: &mut Vec<LightingVertex>) {
        let half = (Vec3::from_array(self.max) - Vec3::from_array(self.min)) * 0.5;
        let center = Vec3::from_array(self.min) + half;
        for (normal, across, up) in [
            (Vec3::X, Vec3::Y, Vec3::Z),
            (Vec3::Y, Vec3::Z, Vec3::X),
            (Vec3::Z, Vec3::X, Vec3::Y),
        ] {
            for direction in [-1.0, 1.0] {
                let normal = direction * normal;
                let origin = center + normal * half;
                let across = direction * across * half;
                let up = up * half;
                for position in [
                    origin - across - up,
                    origin + across - up,
                    origin + across + up,
                    origin - across - up,
                    origin + across + up,
                    origin - across + up,
                ] {
                    vertices.push(LightingVertex {
                        position: position.to_array(),
                        normal: normal.to_array(),
                        albedo_metallic: Vec3::from_array(self.color).extend(0.0).to_array(),
                        roughness: 0.88,
                        emission: 0.0,
                    });
                }
            }
        }
    }
}
