use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use glam::{DVec2, Mat3};
use serde::{Deserialize, Serialize};
use zeph_gameplay::navigation::{Cell, Grid};

use crate::{
    Entity, EntityScene, TerrainSettings,
    terrain::{CELL_SIZES, MAX_SAMPLES},
};

use super::settings::{NavigationGridSettings, NavigationSettings, horizontal, spawn_points};

const BAKE_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavigationBakeSettings {
    pub max_slope_degrees: f32,
    pub agent_radius: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<NavigationBakeData>,
}

impl Default for NavigationBakeSettings {
    fn default() -> Self {
        Self {
            max_slope_degrees: 35.0,
            agent_radius: 0.2,
            data: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NavigationBakeData {
    pub version: u32,
    pub grid: NavigationGridSettings,
    pub blocked: Vec<Cell>,
    pub source_fingerprint: String,
    pub checksum: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NavigationBakeStatus {
    Disabled,
    NeedsBake,
    Stale,
    Ready,
    MissingTerrain,
}

impl NavigationSettings {
    pub fn effective_grid(&self) -> NavigationGridSettings {
        self.bake
            .as_ref()
            .and_then(|bake| bake.data.as_ref())
            .map_or(self.grid, |data| data.grid)
    }

    pub fn bake_status(&self, scene: &EntityScene) -> NavigationBakeStatus {
        let Some(bake) = &self.bake else {
            return NavigationBakeStatus::Disabled;
        };
        let Some(terrain) = &scene.terrain else {
            return NavigationBakeStatus::MissingTerrain;
        };
        if bake.data.is_none() {
            return NavigationBakeStatus::NeedsBake;
        }
        let ready = self
            .obstacle_entities(scene, &mut HashSet::new())
            .and_then(|obstacles| bake.fresh_data(Some(terrain), &obstacles))
            .is_ok();
        if ready {
            NavigationBakeStatus::Ready
        } else {
            NavigationBakeStatus::Stale
        }
    }

    pub fn bake_terrain(&mut self, scene: &EntityScene) -> Result<()> {
        let roles = self.roles(scene)?;
        let bake = self
            .bake
            .as_mut()
            .context("terrain navigation is disabled")?;
        let terrain = scene
            .terrain
            .as_ref()
            .context("terrain navigation requires a terrain height grid")?;
        let data = bake.build(terrain, &roles.obstacles)?;
        let grid = data.path_grid()?;
        spawn_points(self.speed, data.grid, &grid, &roles.units)?;
        bake.data = Some(data);
        Ok(())
    }
}

impl NavigationBakeSettings {
    pub(super) fn validate(&self) -> Result<()> {
        self.validate_parameters()?;
        if let Some(data) = &self.data {
            data.validate()?;
        }
        Ok(())
    }

    pub(super) fn fresh_data(
        &self,
        terrain: Option<&TerrainSettings>,
        obstacles: &[&Entity],
    ) -> Result<&NavigationBakeData> {
        let terrain = terrain.context("terrain navigation requires a terrain height grid")?;
        let data = self
            .data
            .as_ref()
            .context("terrain navigation requires a bake")?;
        self.validate()?;
        let grid = terrain_grid(terrain)?;
        ensure!(
            data.grid == grid && data.source_fingerprint == self.fingerprint(terrain, obstacles),
            "terrain navigation bake is stale. Bake navigation again"
        );
        Ok(data)
    }

    fn validate_parameters(&self) -> Result<()> {
        ensure!(
            (0.0..=70.0).contains(&self.max_slope_degrees),
            "navigation bake slope must be in 0..=70 degrees"
        );
        ensure!(
            (0.0..=4.0).contains(&self.agent_radius),
            "navigation bake agent radius must be in 0..=4"
        );
        Ok(())
    }

    fn build(
        &self,
        terrain: &TerrainSettings,
        obstacles: &[&Entity],
    ) -> Result<NavigationBakeData> {
        self.validate_parameters()?;
        let grid = terrain_grid(terrain)?;
        let radius = f64::from(self.agent_radius);
        let bounds: Vec<_> = obstacles
            .iter()
            .map(|entity| expanded_bounds(entity, radius))
            .collect();
        let blocked = grid
            .cells()
            .filter(|&cell| {
                let center = grid.center(cell);
                let clearance = (center - grid.origin())
                    .min(grid.maximum() - center)
                    .min_element();
                clearance < radius
                    || grid.overlaps(cell, &bounds)
                    || exceeds_slope(terrain, cell, f64::from(self.max_slope_degrees))
            })
            .collect();
        let mut data = NavigationBakeData {
            version: BAKE_VERSION,
            grid,
            blocked,
            source_fingerprint: self.fingerprint(terrain, obstacles),
            checksum: String::new(),
        };
        data.checksum = data.checksum();
        Ok(data)
    }

    fn fingerprint(&self, terrain: &TerrainSettings, obstacles: &[&Entity]) -> String {
        let mut hash = blake3::Hasher::new_derive_key("Zeph3D navigation bake source v1");
        hash.update(&terrain.width.to_le_bytes());
        hash.update(&terrain.depth.to_le_bytes());
        hash_floats(&mut hash, terrain.origin);
        hash_floats(
            &mut hash,
            [terrain.cell_size, self.max_slope_degrees, self.agent_radius],
        );
        hash_floats(&mut hash, terrain.heights.iter().copied());
        let mut transforms: Vec<_> = obstacles
            .iter()
            .map(|entity| {
                let [x, _, z] = entity.transform.translation;
                let [sx, sy, sz] = entity.transform.scale;
                let [rx, ry, rz] = entity.transform.rotation_degrees;
                [x, z, sx, sy, sz, rx, ry, rz].map(f32::to_bits)
            })
            .collect();
        transforms.sort_unstable();
        for transform in transforms {
            for component in transform {
                hash.update(&component.to_le_bytes());
            }
        }
        hash.finalize().to_hex().to_string()
    }
}

impl NavigationBakeData {
    pub(super) fn path_grid(&self) -> Result<Grid> {
        Grid::new(
            self.grid.width,
            self.grid.height,
            self.blocked.iter().copied(),
        )
        .context("invalid baked navigation grid")
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == BAKE_VERSION,
            "unsupported navigation bake version {}",
            self.version
        );
        self.grid.validate()?;
        ensure!(
            self.grid.width < MAX_SAMPLES
                && self.grid.height < MAX_SAMPLES
                && CELL_SIZES.contains(&self.grid.cell_size),
            "baked navigation grid is outside terrain limits"
        );
        ensure!(
            self.blocked
                .iter()
                .all(|cell| cell.x < self.grid.width && cell.z < self.grid.height)
                && self.blocked.windows(2).all(|pair| {
                    let [first, second] = [pair[0], pair[1]];
                    (first.z, first.x) < (second.z, second.x)
                }),
            "navigation bake blocked cells must be in bounds, unique and in row order"
        );
        blake3::Hash::from_hex(&self.source_fingerprint)
            .context("invalid navigation bake source fingerprint")?;
        ensure!(
            self.checksum == self.checksum(),
            "invalid navigation bake checksum"
        );
        Ok(())
    }

    fn checksum(&self) -> String {
        let mut hash = blake3::Hasher::new_derive_key("Zeph3D navigation bake mask v1");
        hash.update(&self.version.to_le_bytes());
        hash.update(self.source_fingerprint.as_bytes());
        hash.update(&self.grid.width.to_le_bytes());
        hash.update(&self.grid.height.to_le_bytes());
        hash_floats(&mut hash, self.grid.origin);
        hash_floats(&mut hash, [self.grid.cell_size]);
        for cell in &self.blocked {
            hash.update(&cell.x.to_le_bytes());
            hash.update(&cell.z.to_le_bytes());
        }
        hash.finalize().to_hex().to_string()
    }
}

fn terrain_grid(terrain: &TerrainSettings) -> Result<NavigationGridSettings> {
    terrain.validate_geometry()?;
    let [x, _, z] = terrain.origin;
    Ok(NavigationGridSettings {
        width: terrain.width - 1,
        height: terrain.depth - 1,
        cell_size: terrain.cell_size,
        origin: [x, z],
    })
}

fn expanded_bounds(entity: &Entity, radius: f64) -> [DVec2; 2] {
    let transform = entity.transform;
    let rotation = Mat3::from_quat(transform.local().rotation).to_cols_array_2d();
    let mut half = DVec2::splat(radius);
    for (axis, scale) in rotation.into_iter().zip(transform.scale) {
        half += horizontal(axis).abs() * f64::from(scale.abs());
    }
    let center = horizontal(transform.translation);
    [center - half, center + half]
}

fn exceeds_slope(terrain: &TerrainSettings, cell: Cell, limit_degrees: f64) -> bool {
    terrain
        .cell_triangles(cell.x, cell.z)
        .into_iter()
        .any(|triangle| {
            let [a, b, c] = triangle.map(|index| terrain.vertex(index).as_dvec3());
            let normal = (b - a).cross(c - a);
            normal.x.hypot(normal.z).atan2(normal.y).to_degrees() > limit_degrees
        })
}

fn hash_floats(hash: &mut blake3::Hasher, values: impl IntoIterator<Item = f32>) {
    for value in values {
        hash.update(&value.to_le_bytes());
    }
}

#[cfg(test)]
mod tests;
