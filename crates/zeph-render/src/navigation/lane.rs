use glam::{DVec2, Vec3};
use zeph_gameplay::lane::{LaneBattle, LaneEvent, LanePosition};

use super::*;
use crate::{LanePhase, LaneSettings, LaneSummary, LaneTargeting};

pub(super) struct LaneRuntime {
    battle: LaneBattle,
    spawns: Vec<LaneSpawn>,
    positions: Vec<LanePosition>,
    shown: Vec<bool>,
    radius: f32,
    last_cast: Option<u64>,
}

struct LaneSpawn {
    combat: LanePosition,
    position: DVec2,
}

impl LaneRuntime {
    pub(super) fn new(
        settings: &LaneSettings,
        grid: &Grid,
        projection: NavigationGridSettings,
        units: &mut [Unit],
        runtime: &mut Runtime,
    ) -> Result<Self> {
        let ids: Vec<_> = units.iter().map(|unit| unit.id.as_str()).collect();
        let battle = LaneBattle::new(settings, &ids, grid, projection.cell_size)?;
        let spawns: Vec<_> = units
            .iter()
            .map(|unit| LaneSpawn {
                combat: unit.lane_position(projection),
                position: unit.position,
            })
            .collect();
        let LaneTargeting::Burst { radius } = settings.ability.targeting else {
            anyhow::bail!("lane battle requires a burst ability");
        };
        let mut lane = Self {
            battle,
            positions: spawns.iter().map(|spawn| spawn.combat).collect(),
            spawns,
            shown: vec![true; units.len()],
            radius,
            last_cast: None,
        };
        lane.reset(units, runtime)?;
        Ok(lane)
    }

    pub(super) fn running(&self) -> bool {
        self.battle.summary().phase == LanePhase::Running
    }

    pub(super) fn snapshot(&self) -> LaneSnapshot {
        self.battle.snapshot()
    }

    fn reset(&mut self, units: &mut [Unit], runtime: &mut Runtime) -> Result<()> {
        self.battle.reset();
        self.last_cast = None;
        for (index, unit) in units.iter_mut().enumerate() {
            unit.move_to_spawn(&self.spawns[index], runtime)?;
            unit.controllable = index == self.battle.hero();
            unit.enabled = self.battle.alive(index);
            unit.selected = unit.controllable && unit.enabled;
        }
        self.sync_visibility(units, runtime)
    }

    fn sync_visibility(&mut self, units: &[Unit], runtime: &mut Runtime) -> Result<()> {
        for (index, unit) in units.iter().enumerate() {
            let visible = unit.enabled && self.battle.visible(index);
            if visible != self.shown[index] {
                runtime.set_subtree_visible(unit.entity, visible)?;
                self.shown[index] = visible;
            }
        }
        Ok(())
    }

    fn simulate(
        &mut self,
        grid: &Grid,
        space: NavigationGridSettings,
        units: &[Unit],
        crowd: Option<&Crowd>,
        cast: bool,
    ) -> Result<()> {
        for (index, unit) in units.iter().enumerate() {
            self.positions[index] = if unit.enabled {
                unit.lane_position(space)
            } else {
                self.spawns[index].combat
            };
        }
        let before = self.battle.summary().casts;
        self.battle
            .step_with_spawn_gate(grid, &self.positions, cast, |index| {
                crowd.is_none_or(|crowd| !crowd.is_claimed(self.spawns[index].combat.cell))
            })?;
        let after = self.battle.summary();
        if after.casts != before {
            self.last_cast = Some(after.tick);
        }
        Ok(())
    }
}

impl NavigationScene {
    pub(crate) fn lane_summary(&self) -> Option<LaneSummary> {
        self.lane.as_ref().map(|lane| lane.battle.summary())
    }

    pub(crate) fn lane_burst(&self) -> Option<(Vec3, f32, bool)> {
        let lane = self.lane.as_ref()?;
        let hero = &self.units[lane.battle.hero()];
        let active = lane
            .last_cast
            .is_some_and(|tick| lane.battle.summary().tick.saturating_sub(tick) < 12);
        hero.enabled.then(|| {
            let point = Vec3::from_array(hero.world_position()) + Vec3::Y * 0.045;
            (point, lane.radius, active)
        })
    }

    pub(crate) fn step_lane(
        &mut self,
        runtime: &mut Runtime,
        restart: bool,
        cast: bool,
    ) -> Result<bool> {
        let Some(lane) = &mut self.lane else {
            return Ok(false);
        };
        if restart {
            lane.reset(&mut self.units, runtime)?;
            if let Some(crowd) = &mut self.crowd {
                crowd.reset(&self.units);
            }
            self.step(runtime)?;
            return Ok(true);
        }
        self.step(runtime)?;
        let lane = self.lane.as_mut().expect("lane runtime exists");
        if !lane.running() {
            return Ok(true);
        }
        lane.simulate(
            &self.grid,
            self.settings,
            &self.units,
            self.crowd.as_ref(),
            cast,
        )?;
        for event in lane.battle.events() {
            match *event {
                LaneEvent::Spawn { index, goal } => {
                    let unit = &mut self.units[index];
                    unit.move_to_spawn(&lane.spawns[index], runtime)?;
                    if let Some(crowd) = &mut self.crowd {
                        crowd.occupy(index, unit.cell);
                    }
                    unit.enabled = true;
                    let route = &mut self.planned[index];
                    self.pathfinder
                        .find(&self.grid, unit.cell, goal, route)
                        .context("route for a validated lane spawn")?;
                    let stats = self.pathfinder.last_stats();
                    self.path_searches = self.path_searches.saturating_add(1);
                    self.expanded_cells = self.expanded_cells.saturating_add(stats.expanded as u64);
                    self.frontier_peak = self.frontier_peak.max(stats.frontier_peak);
                    unit.orders.replace(goal, route)?;
                }
                LaneEvent::Retire { index } => {
                    let unit = &mut self.units[index];
                    if let Some(crowd) = &mut self.crowd {
                        crowd.release(index, unit);
                    }
                    unit.cancel();
                    unit.enabled = false;
                    unit.selected = false;
                }
            }
        }
        if !lane.running() {
            for (index, unit) in self.units.iter_mut().enumerate() {
                unit.cancel();
                if let Some(crowd) = &mut self.crowd {
                    crowd.reset_wait(index);
                }
            }
        }
        lane.sync_visibility(&self.units, runtime)?;
        Ok(true)
    }
}

impl Unit {
    fn lane_position(&self, grid: NavigationGridSettings) -> LanePosition {
        let point = self.position.as_vec2().to_array();
        LanePosition {
            point,
            cell: grid.cell(point).unwrap_or(self.cell),
        }
    }

    fn move_to_spawn(&mut self, spawn: &LaneSpawn, runtime: &mut Runtime) -> Result<()> {
        self.cancel();
        self.cell = spawn.combat.cell;
        self.position = spawn.position;
        runtime.publish_translation(self.entity, Vec3::from_array(self.world_position()))
    }
}
