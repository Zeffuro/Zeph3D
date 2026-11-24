use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use glam::DVec2;
use serde::{Deserialize, Serialize};
use zeph_gameplay::{
    lane::LaneSettings,
    navigation::{Cell, Grid, MAX_GRID_DIMENSION, Pathfinder},
};
use zeph_scene::FIXED_HZ;

use crate::{Entity, EntityScene, EntityVisual};

use super::bake::NavigationBakeSettings;

const MAX_NAVIGATION_ITEMS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NavigationGridSettings {
    pub width: u16,
    pub height: u16,
    pub cell_size: f32,
    pub origin: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NavigationSettings {
    pub grid: NavigationGridSettings,
    #[serde(default)]
    pub obstacles: Vec<String>,
    pub units: Vec<String>,
    pub speed: f32,
    pub seed: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crowd_avoidance: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<Box<LaneSettings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bake: Option<NavigationBakeSettings>,
}

impl NavigationGridSettings {
    pub fn world_bounds(self) -> [[f32; 2]; 2] {
        [self.origin, self.maximum().as_vec2().to_array()]
    }

    pub(super) fn center(self, cell: Cell) -> DVec2 {
        self.origin() + DVec2::new(f64::from(cell.x) + 0.5, f64::from(cell.z) + 0.5) * self.size()
    }

    pub fn cell(self, world: [f32; 2]) -> Option<Cell> {
        let location =
            (DVec2::new(f64::from(world[0]), f64::from(world[1])) - self.origin()) / self.size();
        (location.x >= 0.0
            && location.y >= 0.0
            && location.x < f64::from(self.width)
            && location.y < f64::from(self.height))
        .then_some(Cell {
            x: location.x as u16,
            z: location.y as u16,
        })
    }

    pub(super) fn maximum(self) -> DVec2 {
        self.origin() + DVec2::new(f64::from(self.width), f64::from(self.height)) * self.size()
    }

    pub(super) fn origin(self) -> DVec2 {
        DVec2::new(f64::from(self.origin[0]), f64::from(self.origin[1]))
    }

    fn size(self) -> f64 {
        f64::from(self.cell_size)
    }

    pub(super) fn cells(self) -> impl Iterator<Item = Cell> {
        (0..self.height).flat_map(move |z| (0..self.width).map(move |x| Cell { x, z }))
    }

    pub(super) fn overlaps(self, cell: Cell, bounds: &[[DVec2; 2]]) -> bool {
        let size = self.size();
        let min = self.origin() + DVec2::new(f64::from(cell.x), f64::from(cell.z)) * size;
        let max = min + size;
        bounds
            .iter()
            .any(|[lo, hi]| min.x < hi.x && lo.x < max.x && min.y < hi.y && lo.y < max.y)
    }

    pub(super) fn validate(self) -> Result<()> {
        ensure!(
            (1..=MAX_GRID_DIMENSION).contains(&self.width)
                && (1..=MAX_GRID_DIMENSION).contains(&self.height),
            "invalid navigation grid: dimensions must be in 1..={MAX_GRID_DIMENSION}"
        );
        ensure!(
            (0.125..=128.0).contains(&self.cell_size)
                && [self.origin(), self.maximum()]
                    .into_iter()
                    .all(|point| point.is_finite() && point.abs().max_element() <= 1_000_000.0),
            "navigation grid requires a cell size of 0.125..=128 and finite bounds within world limits"
        );
        Ok(())
    }
}

impl NavigationSettings {
    pub fn validate(&self, scene: &EntityScene) -> Result<()> {
        let roles = self.roles(scene)?;
        if let Some(bake) = &self.bake {
            return bake.validate();
        }
        let grid = self.flat_grid(&roles.obstacles)?;
        let spawns = spawn_points(self.speed, self.grid, &grid, &roles.units)?;
        if let Some(lane) = &self.lane {
            let ids: Vec<_> = self.units.iter().map(String::as_str).collect();
            lane.validate(&ids, &grid, self.grid.cell_size)?;
            let mut pathfinder = Pathfinder::new(&grid);
            let mut route = Vec::new();
            for wave_unit in lane.allies.iter().chain(&lane.enemies) {
                let spawn = spawns
                    .iter()
                    .find(|spawn| spawn.entity.id == wave_unit.unit)
                    .context("missing lane spawn")?;
                pathfinder
                    .find(&grid, spawn.cell, wave_unit.goal, &mut route)
                    .with_context(|| format!("lane goal for {:?}", wave_unit.unit))?;
            }
        }
        Ok(())
    }

    pub(super) fn resolve<'a>(&self, scene: &'a EntityScene) -> Result<(Grid, Vec<Spawn<'a>>)> {
        let roles = self.roles(scene)?;
        let (settings, grid) = if let Some(bake) = &self.bake {
            let data = bake.fresh_data(scene.terrain.as_ref(), &roles.obstacles)?;
            (data.grid, data.path_grid()?)
        } else {
            (self.grid, self.flat_grid(&roles.obstacles)?)
        };
        let spawns = spawn_points(self.speed, settings, &grid, &roles.units)?;
        Ok((grid, spawns))
    }

    fn flat_grid(&self, obstacles: &[&Entity]) -> Result<Grid> {
        let bounds: Vec<_> = obstacles
            .iter()
            .map(|entity| {
                let center = horizontal(entity.transform.translation);
                let half = horizontal(entity.transform.scale).abs();
                [center - half, center + half]
            })
            .collect();
        let blocked = self
            .grid
            .cells()
            .filter(|&cell| self.grid.overlaps(cell, &bounds));
        Grid::new(self.grid.width, self.grid.height, blocked).context("invalid navigation grid")
    }

    pub(super) fn roles<'a>(&self, scene: &'a EntityScene) -> Result<Roles<'a>> {
        ensure!(
            scene.character.is_none(),
            "navigation and character settings require separate scenes"
        );
        ensure!(
            self.lane.is_none() || scene.terrain.is_none() && self.bake.is_none(),
            "lane battle requires a flat navigation scene without terrain"
        );
        self.grid.validate()?;
        ensure!(
            self.speed.is_finite() && self.speed >= 0.01,
            "navigation speed must be finite and at least 0.01"
        );
        ensure!(
            !self.units.is_empty() && self.units.len() <= MAX_NAVIGATION_ITEMS,
            "navigation requires 1..={MAX_NAVIGATION_ITEMS} units"
        );
        let mut roles = HashSet::with_capacity(self.units.len());
        let obstacles = self.obstacle_entities(scene, &mut roles)?;
        let units = role_entities(scene, &self.units, &mut roles)?;
        for entity in &units {
            ensure!(
                entity.transform.translation.into_iter().all(f32::is_finite),
                "navigation unit {:?} requires a finite position",
                entity.id
            );
        }
        Ok(Roles { obstacles, units })
    }

    pub(super) fn obstacle_entities<'a, 'b>(
        &'b self,
        scene: &'a EntityScene,
        roles: &mut HashSet<&'b str>,
    ) -> Result<Vec<&'a Entity>> {
        ensure!(
            self.obstacles.len() <= MAX_NAVIGATION_ITEMS,
            "navigation supports at most {MAX_NAVIGATION_ITEMS} obstacles"
        );
        let obstacles = role_entities(scene, &self.obstacles, roles)?;
        for entity in &obstacles {
            let id = &entity.id;
            let transform = entity.transform;
            ensure!(
                entity.visual == Some(EntityVisual::Cube)
                    && transform
                        .scale
                        .into_iter()
                        .all(|axis| axis.is_finite() && axis > 0.0),
                "navigation obstacle {id:?} must be a cube with positive scale"
            );
            ensure!(
                transform.translation.into_iter().all(f32::is_finite)
                    && transform.rotation_degrees.into_iter().all(f32::is_finite),
                "navigation obstacle {id:?} requires a finite position and rotation"
            );
            ensure!(
                self.bake.is_some() || transform.rotation_degrees == [0.0; 3],
                "navigation obstacle {id:?} must be an unrotated cube on a flat board"
            );
        }
        Ok(obstacles)
    }
}

fn role_entities<'a, 'b>(
    scene: &'a EntityScene,
    ids: &'b [String],
    roles: &mut HashSet<&'b str>,
) -> Result<Vec<&'a Entity>> {
    ids.iter()
        .map(|id| {
            ensure!(
                roles.insert(id.as_str()),
                "duplicate navigation role for {id:?}"
            );
            let entity = scene
                .entities
                .iter()
                .find(|entity| entity.id == *id)
                .with_context(|| format!("unknown navigation entity {id:?}"))?;
            ensure!(
                entity.parent.is_none(),
                "navigation entity {id:?} must be a root"
            );
            Ok(entity)
        })
        .collect()
}

pub(super) struct Roles<'a> {
    pub(super) obstacles: Vec<&'a Entity>,
    pub(super) units: Vec<&'a Entity>,
}

pub(super) fn spawn_points<'a>(
    speed: f32,
    settings: NavigationGridSettings,
    grid: &Grid,
    units: &[&'a Entity],
) -> Result<Vec<Spawn<'a>>> {
    ensure!(
        speed <= settings.cell_size * FIXED_HZ as f32,
        "navigation speed must be at most one cell per fixed update"
    );
    let mut occupied = HashSet::with_capacity(units.len());
    units
        .iter()
        .map(|&entity| {
            let id = &entity.id;
            let [x, _, z] = entity.transform.translation;
            let cell = settings
                .cell([x, z])
                .with_context(|| format!("navigation unit {id:?} must start inside the grid"))?;
            ensure!(
                grid.is_open(cell),
                "navigation unit {id:?} starts in a blocked cell"
            );
            ensure!(
                occupied.insert(cell),
                "multiple navigation units start in cell ({}, {})",
                cell.x,
                cell.z
            );
            Ok(Spawn { entity, cell })
        })
        .collect()
}

pub(super) struct Spawn<'a> {
    pub entity: &'a Entity,
    pub cell: Cell,
}

pub(super) fn horizontal([x, _, z]: [f32; 3]) -> DVec2 {
    DVec2::new(f64::from(x), f64::from(z))
}
