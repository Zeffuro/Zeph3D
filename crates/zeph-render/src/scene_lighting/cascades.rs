use anyhow::{Result, ensure};
use glam::{Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_rhi::{ShadowCascadeUniform, cascade_tile_size};

use crate::materials::View;

pub(super) fn sun_up(sun: Vec3) -> Vec3 {
    if sun.y.abs() >= 0.9999 {
        Vec3::Z
    } else {
        Vec3::Y
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ShadowFilter {
    #[default]
    Box = 0,
    Tent = 1,
    Bilinear = 2,
}

impl ShadowFilter {
    fn is_box(&self) -> bool {
        *self == Self::Box
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShadowCascadeSettings {
    pub enabled: bool,
    pub split_depth: f32,
    pub blend_width: f32,
    pub far_depth: f32,
    #[serde(default, skip_serializing_if = "ShadowFilter::is_box")]
    pub filter: ShadowFilter,
}

impl Default for ShadowCascadeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            split_depth: 10.0,
            blend_width: 2.0,
            far_depth: 24.0,
            filter: ShadowFilter::Tent,
        }
    }
}

impl ShadowCascadeSettings {
    pub(crate) fn validate(self) -> Result<()> {
        let half_blend = self.blend_width * 0.5;
        ensure!(
            (0.25..=32.0).contains(&self.blend_width)
                && self.split_depth - half_blend >= 0.2
                && self.split_depth + half_blend + 1.0 <= self.far_depth
                && self.far_depth <= 128.0,
            "directional shadow depth must leave room for the overlap and fade within 128 units"
        );
        Ok(())
    }
}

pub(super) struct ShadowCascades {
    depth: [f32; 4],
    bounds: CasterBounds,
    filter: ShadowFilter,
}

#[derive(Clone, Copy, Default)]
pub(super) struct CasterBounds {
    center: Vec3,
    half: Vec3,
}

impl CasterBounds {
    pub(super) fn new(positions: impl IntoIterator<Item = Vec3>) -> Self {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for position in positions {
            min = min.min(position);
            max = max.max(position);
        }
        if !min.is_finite() || !max.is_finite() {
            return Self::default();
        }
        Self {
            center: (min + max) * 0.5,
            half: (max - min) * 0.5,
        }
    }

    pub(super) fn matrix(self, sun: Vec3) -> Mat4 {
        let half = self.half.length().max(1.0) * 1.02;
        let light_view = Mat4::look_to_rh(self.center + sun * (half + 1.0), -sun, sun_up(sun));
        let light_projection =
            Mat4::orthographic_rh(-half, half, -half, half, 2.0 * half + 2.0, 0.1);
        light_projection * light_view
    }
}

impl ShadowCascades {
    pub(super) fn new(
        settings: ShadowCascadeSettings,
        positions: impl IntoIterator<Item = Vec3>,
    ) -> Self {
        Self::fitted(settings, CasterBounds::new(positions))
    }

    pub(super) fn fitted(settings: ShadowCascadeSettings, bounds: CasterBounds) -> Self {
        let start = settings.split_depth - settings.blend_width * 0.5;
        let end = settings.split_depth + settings.blend_width * 0.5;
        let far = settings.far_depth;
        let fade = far - (0.1 * far).min((far - end) * 0.5);
        Self {
            depth: [start, end, fade, far],
            bounds,
            filter: settings.filter,
        }
    }

    pub(super) fn matrices(&self, camera: View, sun: Vec3) -> Option<(Mat4, ShadowCascadeUniform)> {
        let rays = ViewRays::from_view(camera)?;
        let center_z = self.bounds.center.dot(sun);
        let radius_z = self.bounds.half.dot(sun.abs());
        // Include offscreen casters in both tiles' depth ranges.
        let range = 2.0 * radius_z + 2.0;
        let light_view = Mat4::from_translation(Vec3::new(0.0, 0.0, -center_z - radius_z - 1.0))
            * Mat4::look_to_rh(Vec3::ZERO, -sun, sun_up(sun));
        let (near, near_bias) = fit(light_view, range, rays.slice(rays.near, self.depth[1]));
        let (far, far_bias) = fit(light_view, range, rays.slice(self.depth[0], self.depth[3]));
        (near.is_finite() && far.is_finite()).then_some((
            near,
            ShadowCascadeUniform {
                far_matrix: far.to_cols_array_2d(),
                depth: self.depth,
                bias: [near_bias, far_bias, self.filter as u8 as f32, 0.0],
            },
        ))
    }
}

struct ViewRays {
    origins: [Vec3; 4],
    directions: [Vec3; 4],
    near: f32,
}

impl ViewRays {
    fn from_view(camera: View) -> Option<Self> {
        let inverse = camera.clip.inverse();
        if !inverse.is_finite() {
            return None;
        }
        let corners = [
            Vec4::new(-1.0, -1.0, 1.0, 1.0),
            Vec4::new(1.0, -1.0, 1.0, 1.0),
            Vec4::new(-1.0, 1.0, 1.0, 1.0),
            Vec4::new(1.0, 1.0, 1.0, 1.0),
        ]
        .map(|ndc| {
            let world = inverse * ndc;
            world.truncate() / world.w
        });
        let forward = camera.view_depth.truncate();
        let near = camera.view_depth.dot(corners[0].extend(1.0));
        if !(0.05..=0.15).contains(&near) || !corners.iter().all(|corner| corner.is_finite()) {
            return None;
        }
        let directions = if camera.orthographic {
            [forward; 4]
        } else {
            corners.map(|corner| {
                let ray = corner - camera.eye;
                ray / forward.dot(ray)
            })
        };
        Some(Self {
            origins: corners,
            directions,
            near,
        })
    }

    fn slice(&self, start: f32, end: f32) -> [Vec3; 8] {
        std::array::from_fn(|i| {
            let depth = if i < 4 { start } else { end };
            self.origins[i % 4] + (depth - self.near) * self.directions[i % 4]
        })
    }
}

fn fit(light_view: Mat4, depth: f32, corners: [Vec3; 8]) -> (Mat4, f32) {
    let center = corners.into_iter().sum::<Vec3>() / 8.0;
    let radius = corners
        .into_iter()
        .map(|corner| corner.distance_squared(center))
        .fold(0.0, f32::max)
        .sqrt();
    // A fixed-size sphere and texel-aligned center reduce shimmer while panning.
    let half = (16.0 * (radius * 1.005 + 0.0625)).ceil() / 16.0;
    let texel = 2.0 * half / cascade_tile_size() as f32;
    let center_light = light_view.transform_point3(center);
    let snapped = (center_light / texel).round() * texel;
    let reverse_z = Mat4::orthographic_rh(
        snapped.x - half,
        snapped.x + half,
        snapped.y - half,
        snapped.y + half,
        depth,
        0.1,
    );
    (reverse_z * light_view, texel / (depth - 0.1))
}

#[cfg(test)]
mod tests;
