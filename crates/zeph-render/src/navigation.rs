mod bake;
mod crowd;
mod lane;
mod runtime_terrain;
mod settings;

use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use glam::{DVec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_gameplay::navigation::{Cell, Grid, NavError, OrderQueue, Pathfinder, formation_slots};
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

use crate::{EntityScene, LaneSnapshot, Project};
use crowd::Crowd;
use lane::LaneRuntime;
pub(crate) use runtime_terrain::MAX_DYNAMIC_BLOCKERS;
use runtime_terrain::TerrainNavigation;
use settings::horizontal;

pub use bake::{NavigationBakeData, NavigationBakeSettings, NavigationBakeStatus};
pub use crowd::NavigationCrowdSnapshot;
pub use settings::{NavigationGridSettings, NavigationSettings};
pub use zeph_gameplay::navigation::Cell as NavigationCell;

const QUEUE_LIMIT: usize = 8;
const FORMATION_RADIUS: u16 = 8;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NavigationCommand {
    Select {
        units: Vec<String>,
        #[serde(default)]
        additive: bool,
    },
    SelectAll,
    Move {
        destination: Cell,
        #[serde(default)]
        queued: bool,
    },
    Cancel,
    SetUnitEnabled {
        unit: String,
        enabled: bool,
    },
    SetCellBlocked {
        cell: Cell,
        blocked: bool,
    },
}

#[derive(Debug, PartialEq, Serialize)]
pub struct NavigationSnapshot {
    pub tick: u64,
    pub seed: u64,
    pub selected: usize,
    pub active: usize,
    pub queued_orders: usize,
    pub accepted_moves: u64,
    pub rejected_moves: u64,
    pub last_move_error: Option<String>,
    pub path_searches: u64,
    pub failed_searches: u64,
    pub expanded_cells: u64,
    pub frontier_peak: usize,
    pub retained_bytes: usize,
    pub units: Vec<NavigationUnitSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<LaneSnapshot>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dynamic_blocked: Vec<Cell>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crowd: Option<NavigationCrowdSnapshot>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct NavigationUnitSnapshot {
    pub id: String,
    pub position: [f32; 3],
    pub cell: Cell,
    pub enabled: bool,
    pub selected: bool,
    pub destination: Option<Cell>,
    pub queued_orders: usize,
    pub route: Vec<Cell>,
    pub pending_orders: Vec<NavigationOrderSnapshot>,
    pub returning_to_cell: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserved_cell: Option<Cell>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub crowd_waiting: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct NavigationOrderSnapshot {
    pub destination: Cell,
    pub route: Vec<Cell>,
}

pub(crate) struct NavigationScene {
    settings: NavigationGridSettings,
    grid: Grid,
    pathfinder: Pathfinder,
    units: Vec<Unit>,
    assignment: Vec<usize>,
    selected: Vec<usize>,
    slots: Vec<Cell>,
    planned: Vec<Vec<Cell>>,
    distance_per_step: f64,
    seed: u64,
    tick: u64,
    accepted_moves: u64,
    rejected_moves: u64,
    last_move_error: Option<MoveRejection>,
    path_searches: u64,
    failed_searches: u64,
    expanded_cells: u64,
    frontier_peak: usize,
    lane: Option<Box<LaneRuntime>>,
    terrain: Option<TerrainNavigation>,
    crowd: Option<Crowd>,
}

struct Unit {
    id: String,
    entity: EntityId,
    position: DVec2,
    height: f32,
    cell: Cell,
    enabled: bool,
    controllable: bool,
    selected: bool,
    returning_to_cell: bool,
    orders: OrderQueue,
}

enum MoveRejection {
    OutsideBoard,
    NoSelection,
    Formation(NavError),
    UnitPath { index: usize, source: NavError },
    QueueFull(usize),
}

impl Project {
    pub(crate) fn validate_navigation_export(&self) -> Result<()> {
        for scene in &self.scenes {
            if let Some(entities) = scene.entities()
                && let Some(navigation) = entities.navigation.as_deref()
                && navigation.bake.is_some()
            {
                navigation.resolve(entities).with_context(|| {
                    format!("validate navigation bake for scene {:?}", scene.id)
                })?;
            }
        }
        Ok(())
    }
}

impl NavigationScene {
    pub fn new(
        settings: &NavigationSettings,
        scene: &EntityScene,
        entities: &HashMap<EntityId, String>,
        runtime: &mut Runtime,
    ) -> Result<Self> {
        let (grid, spawns) = settings.resolve(scene)?;
        let grid_settings = settings.effective_grid();
        let terrain = TerrainNavigation::from_settings(settings, scene);
        let units = spawns
            .into_iter()
            .map(|spawn| {
                let id = &spawn.entity.id;
                let entity = entities
                    .iter()
                    .find_map(|(&handle, name)| (name == id).then_some(handle))
                    .with_context(|| format!("missing runtime navigation entity {id:?}"))?;
                let translation = spawn.entity.transform.translation;
                let center_spawns = settings.crowd_avoidance || terrain.is_some();
                let position = if center_spawns {
                    grid_settings.center(spawn.cell)
                } else {
                    horizontal(translation)
                };
                let height = terrain
                    .as_ref()
                    .map_or(Ok(translation[1]), |terrain| terrain.height(position))?;
                if center_spawns {
                    runtime.publish_translation(
                        entity,
                        Vec3::new(position.x as f32, height, position.y as f32),
                    )?;
                }
                Ok(Unit {
                    id: id.clone(),
                    entity,
                    position,
                    height,
                    cell: spawn.cell,
                    enabled: true,
                    controllable: true,
                    selected: false,
                    returning_to_cell: false,
                    orders: OrderQueue::new(QUEUE_LIMIT)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut assignment: Vec<_> = (0..units.len()).collect();
        assignment.sort_unstable_by_key(|&index| seeded_rank(settings.seed, index));
        let mut board = Self {
            settings: grid_settings,
            pathfinder: Pathfinder::new(&grid),
            grid,
            assignment,
            selected: Vec::with_capacity(units.len()),
            slots: Vec::with_capacity(units.len()),
            planned: (0..units.len()).map(|_| Vec::new()).collect(),
            units,
            distance_per_step: f64::from(settings.speed) / f64::from(FIXED_HZ),
            seed: settings.seed,
            tick: 0,
            accepted_moves: 0,
            rejected_moves: 0,
            last_move_error: None,
            path_searches: 0,
            failed_searches: 0,
            expanded_cells: 0,
            frontier_peak: 0,
            lane: None,
            terrain,
            crowd: None,
        };
        if let Some(config) = &settings.lane {
            board.lane = Some(Box::new(LaneRuntime::new(
                config,
                &board.grid,
                board.settings,
                &mut board.units,
                runtime,
            )?));
        }
        board.crowd = settings
            .crowd_avoidance
            .then(|| Crowd::new(&board.grid, &board.units));
        Ok(board)
    }

    pub fn step(&mut self, runtime: &mut Runtime) -> Result<()> {
        let tick = self
            .tick
            .checked_add(1)
            .context("navigation clock overflow")?;
        if self.crowd.is_some() {
            self.step_crowd(runtime, tick)?;
            self.tick = tick;
            return Ok(());
        }
        for unit in self.units.iter_mut().filter(|unit| unit.enabled) {
            if unit.step(self.settings, self.distance_per_step) {
                if let Some(terrain) = &self.terrain {
                    unit.height = terrain.height(unit.position)?;
                }
                runtime
                    .publish_translation(unit.entity, Vec3::from_array(unit.world_position()))?;
            }
        }
        self.tick = tick;
        Ok(())
    }

    pub fn command(&mut self, command: NavigationCommand, runtime: &mut Runtime) -> Result<()> {
        match command {
            NavigationCommand::Select { units, additive } => {
                for id in &units {
                    ensure!(
                        self.units
                            .iter()
                            .any(|unit| unit.id == *id && unit.controllable),
                        "unknown or uncontrolled navigation unit {id:?}"
                    );
                }
                for unit in &mut self.units {
                    unit.selected = unit.enabled
                        && unit.controllable
                        && (additive && unit.selected || units.contains(&unit.id));
                }
            }
            NavigationCommand::SelectAll => {
                for unit in &mut self.units {
                    unit.selected = unit.enabled && unit.controllable;
                }
            }
            NavigationCommand::Move {
                destination,
                queued,
            } => {
                self.move_to(Some(destination), queued)?;
            }
            NavigationCommand::Cancel => {
                for (index, unit) in self
                    .units
                    .iter_mut()
                    .enumerate()
                    .filter(|(_, unit)| unit.selected)
                {
                    unit.cancel();
                    if let Some(crowd) = &mut self.crowd {
                        crowd.cancel(index, unit);
                    }
                }
            }
            NavigationCommand::SetUnitEnabled { unit, enabled } => {
                ensure!(self.lane.is_none(), "Combat controls lane unit lifetimes");
                let index = self
                    .units
                    .iter()
                    .position(|candidate| candidate.id == unit)
                    .with_context(|| format!("unknown navigation unit {unit:?}"))?;
                if self.units[index].enabled != enabled {
                    self.set_crowd_unit_enabled(index, enabled, runtime)?;
                    let unit = &mut self.units[index];
                    runtime.set_subtree_visible(unit.entity, enabled)?;
                    unit.enabled = enabled;
                    unit.selected = false;
                    unit.cancel();
                }
            }
            NavigationCommand::SetCellBlocked { cell, blocked } => {
                self.set_cell_blocked(cell, blocked)?;
            }
        }
        Ok(())
    }

    pub fn select_pointer(
        &mut self,
        world: [f32; 2],
        additive: bool,
        runtime: &mut Runtime,
    ) -> Result<()> {
        if self.lane.is_some() {
            return self.command(NavigationCommand::SelectAll, runtime);
        }
        let point = DVec2::new(f64::from(world[0]), f64::from(world[1]));
        let radius_sq = (f64::from(self.settings.cell_size) * 0.5).powi(2);
        let hit = self
            .units
            .iter()
            .enumerate()
            .filter(|(_, unit)| unit.enabled)
            .map(|(index, unit)| (index, point.distance_squared(unit.position)))
            .filter(|(_, distance)| *distance <= radius_sq)
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(index, _)| index);
        for (index, unit) in self.units.iter_mut().enumerate() {
            unit.selected = unit.enabled && (additive && unit.selected || hit == Some(index));
        }
        Ok(())
    }

    pub fn move_pointer(
        &mut self,
        world: [f32; 2],
        queued: bool,
        _runtime: &mut Runtime,
    ) -> Result<()> {
        self.move_to(self.settings.cell(world), queued)
    }

    pub fn guide(&self, mut visit: impl FnMut([f32; 3], [f32; 3], bool)) {
        for unit in self.units.iter().filter(|unit| unit.selected) {
            let mut point = unit.world_position();
            if self.uses_terrain() {
                point[1] += 0.06;
            }
            visit(point, point, true);
            if let Some(target) = unit.next_cell() {
                let target = self.settings.center(target);
                let height = self
                    .terrain
                    .as_ref()
                    .and_then(|terrain| terrain.height(target).ok())
                    .map_or(unit.height, |y| y + 0.06);
                let next = [target.x as f32, height, target.y as f32];
                visit(point, next, false);
            }
        }
    }

    pub fn snapshot(&self) -> NavigationSnapshot {
        NavigationSnapshot {
            tick: self.tick,
            seed: self.seed,
            selected: self.units.iter().filter(|unit| unit.selected).count(),
            active: self.units.iter().filter(|unit| unit.enabled).count(),
            queued_orders: self.units.iter().map(|unit| unit.orders.len()).sum(),
            accepted_moves: self.accepted_moves,
            rejected_moves: self.rejected_moves,
            last_move_error: self.last_move_error.as_ref().map(|error| match error {
                MoveRejection::OutsideBoard => "destination is outside the navigation grid".into(),
                MoveRejection::NoSelection => "select at least one navigation unit".into(),
                MoveRejection::Formation(error) => error.to_string(),
                MoveRejection::UnitPath { index, source } => {
                    format!("unit {:?}: {source}", self.units[*index].id)
                }
                MoveRejection::QueueFull(index) => {
                    format!("unit {:?} has a full order queue", self.units[*index].id)
                }
            }),
            path_searches: self.path_searches,
            failed_searches: self.failed_searches,
            expanded_cells: self.expanded_cells,
            frontier_peak: self.frontier_peak,
            retained_bytes: self.pathfinder.scratch_bytes()
                + self
                    .units
                    .iter()
                    .map(|unit| unit.orders.retained_bytes())
                    .sum::<usize>()
                + self.planned.iter().map(Vec::capacity).sum::<usize>() * size_of::<Cell>()
                + self.crowd.as_ref().map_or(0, Crowd::retained_bytes),
            units: self
                .units
                .iter()
                .enumerate()
                .map(|(index, unit)| {
                    let mut snapshot = unit.snapshot();
                    if let Some(crowd) = &self.crowd {
                        crowd.snapshot_unit(index, &mut snapshot);
                    }
                    snapshot
                })
                .collect(),
            lane: self.lane.as_ref().map(|lane| lane.snapshot()),
            dynamic_blocked: self.terrain.as_ref().map_or_else(Vec::new, |terrain| {
                terrain.dynamic.iter().copied().collect()
            }),
            crowd: self.crowd.as_ref().map(Crowd::snapshot),
        }
    }

    fn move_to(&mut self, destination: Option<Cell>, queued: bool) -> Result<()> {
        ensure!(
            self.lane.as_ref().is_none_or(|lane| lane.running()),
            "The lane battle has ended. Restart to issue orders."
        );
        let result = destination
            .ok_or(MoveRejection::OutsideBoard)
            .and_then(|cell| self.plan_move(cell, queued));
        match result {
            Ok(()) => {
                for (&index, &goal) in self.selected.iter().zip(&self.slots) {
                    let unit = &mut self.units[index];
                    let was_empty = unit.orders.is_empty();
                    let prior_next = unit.orders.next_cell();
                    let route = &self.planned[index];
                    if queued {
                        unit.orders.append(goal, route)?;
                    } else {
                        unit.orders.replace(goal, route)?;
                        if let Some(crowd) = &mut self.crowd {
                            crowd.reset_wait(index);
                        }
                    }
                    if was_empty || !queued && prior_next != unit.orders.next_cell() {
                        // Return along the unfinished edge before following a different route.
                        unit.returning_to_cell = self.crowd.as_ref().map_or_else(
                            || unit.position != self.settings.center(unit.cell),
                            |crowd| crowd.has_edge(index),
                        );
                    }
                }
                self.accepted_moves = self.accepted_moves.saturating_add(1);
                self.last_move_error = None;
            }
            Err(error) => {
                self.rejected_moves = self.rejected_moves.saturating_add(1);
                self.last_move_error = Some(error);
            }
        }
        Ok(())
    }

    fn plan_move(&mut self, destination: Cell, queued: bool) -> Result<(), MoveRejection> {
        self.selected.clear();
        self.selected.extend(
            self.assignment
                .iter()
                .copied()
                .filter(|&index| self.units[index].selected),
        );
        if self.selected.is_empty() {
            return Err(MoveRejection::NoSelection);
        }
        if self.uses_terrain() && self.grid.contains(destination) && !self.grid.is_open(destination)
        {
            return Err(MoveRejection::Formation(NavError::Blocked(destination)));
        }
        formation_slots(
            &self.grid,
            destination,
            self.selected.len(),
            FORMATION_RADIUS,
            &mut self.slots,
        )
        .map_err(MoveRejection::Formation)?;
        for (&index, &goal) in self.selected.iter().zip(&self.slots) {
            let unit = &self.units[index];
            let origin = if queued {
                unit.orders.last_destination().unwrap_or(unit.cell)
            } else {
                unit.cell
            };
            if queued && origin != goal && unit.orders.len() == unit.orders.capacity() {
                return Err(MoveRejection::QueueFull(index));
            }
            self.path_searches = self.path_searches.saturating_add(1);
            let route = &mut self.planned[index];
            let search = self.pathfinder.find(&self.grid, origin, goal, route);
            let stats = self.pathfinder.last_stats();
            self.expanded_cells = self.expanded_cells.saturating_add(stats.expanded as u64);
            self.frontier_peak = self.frontier_peak.max(stats.frontier_peak);
            if let Err(source) = search {
                self.failed_searches = self.failed_searches.saturating_add(1);
                return Err(MoveRejection::UnitPath { index, source });
            }
        }
        Ok(())
    }
}

impl Unit {
    fn cancel(&mut self) {
        self.orders.cancel();
        self.returning_to_cell = false;
    }

    fn next_cell(&self) -> Option<Cell> {
        if self.returning_to_cell {
            Some(self.cell)
        } else {
            self.orders.next_cell()
        }
    }

    fn step(&mut self, grid: NavigationGridSettings, mut budget: f64) -> bool {
        let start = self.position;
        while let Some(next) = self.next_cell() {
            if !self.travel(grid, next, &mut budget) {
                break;
            }
            if self.returning_to_cell {
                self.returning_to_cell = false;
            } else {
                self.cell = next;
                let _ = self.orders.advance();
            }
        }
        self.position != start
    }

    fn travel(&mut self, grid: NavigationGridSettings, next: Cell, budget: &mut f64) -> bool {
        let target = grid.center(next);
        let delta = target - self.position;
        let distance = delta.length();
        if distance > *budget {
            self.position += delta * (*budget / distance);
            return false;
        }
        self.position = target;
        *budget -= distance;
        true
    }

    fn world_position(&self) -> [f32; 3] {
        [self.position.x as f32, self.height, self.position.y as f32]
    }

    fn snapshot(&self) -> NavigationUnitSnapshot {
        NavigationUnitSnapshot {
            id: self.id.clone(),
            position: self.world_position(),
            cell: self.cell,
            enabled: self.enabled,
            selected: self.selected,
            destination: self.orders.destination(),
            queued_orders: self.orders.len(),
            route: self.orders.route().to_vec(),
            pending_orders: self
                .orders
                .orders()
                .skip(1)
                .map(|(destination, route)| NavigationOrderSnapshot {
                    destination,
                    route: route.to_vec(),
                })
                .collect(),
            returning_to_cell: self.returning_to_cell,
            reserved_cell: None,
            crowd_waiting: false,
        }
    }
}

fn seeded_rank(seed: u64, index: usize) -> u64 {
    let value = seed
        .wrapping_add(index as u64)
        .wrapping_add(0x9e37_79b9_7f4a_7c15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests;
