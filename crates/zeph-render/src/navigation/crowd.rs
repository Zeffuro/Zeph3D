use anyhow::{Result, ensure};
use glam::Vec3;
use serde::Serialize;
use zeph_gameplay::navigation::{Cell, Grid, MAX_CELLS, OrderQueue, Pathfinder};
use zeph_scene::Runtime;

use super::{NavigationScene, NavigationUnitSnapshot, Unit};

const REPLAN_INTERVAL: u64 = 12;
const MAX_REPLANS_PER_TICK: usize = 4;

#[derive(Debug, PartialEq, Serialize)]
pub struct NavigationCrowdSnapshot {
    pub waiting_units: usize,
    pub reserved_edges: usize,
    pub wait_ticks: u64,
    pub searches: u64,
    pub reroutes: u64,
    pub yields: u64,
}

#[derive(Clone, Copy, Default)]
struct Agent {
    edge: Option<Cell>,
    yielding: Option<Yield>,
    retry_at: u64,
    waiting: bool,
}

#[derive(Clone, Copy)]
struct Yield {
    blocker: usize,
    refuge: Cell,
    entrance: Cell,
}

pub(super) struct Crowd {
    width: usize,
    claims: Vec<Option<usize>>,
    agents: Vec<Agent>,
    route: Vec<Cell>,
    refuge: RefugeSearch,
    wait_ticks: u64,
    searches: u64,
    reroutes: u64,
    yields: u64,
}

impl Crowd {
    pub(super) fn new(grid: &Grid, units: &[Unit]) -> Self {
        let mut state = Self {
            width: usize::from(grid.width()),
            claims: vec![None; grid.cell_count()],
            agents: vec![Agent::default(); units.len()],
            route: Vec::new(),
            refuge: RefugeSearch::new(grid.cell_count()),
            wait_ticks: 0,
            searches: 0,
            reroutes: 0,
            yields: 0,
        };
        state.reset(units);
        state
    }

    pub(super) fn reset(&mut self, units: &[Unit]) {
        self.claims.fill(None);
        self.agents.fill(Agent::default());
        self.route.clear();
        self.wait_ticks = 0;
        self.searches = 0;
        self.reroutes = 0;
        self.yields = 0;
        for (index, unit) in units.iter().enumerate().filter(|(_, unit)| unit.enabled) {
            self.occupy(index, unit.cell);
        }
    }

    pub(super) fn occupy(&mut self, index: usize, cell: Cell) {
        debug_assert!(!self.is_claimed(cell));
        self.agents[index] = Agent::default();
        self.set_claim(cell, Some(index));
    }

    pub(super) fn release(&mut self, index: usize, unit: &Unit) {
        debug_assert_eq!(self.owner(unit.cell), Some(index));
        self.set_claim(unit.cell, None);
        if let Some(cell) = self.agents[index].edge {
            debug_assert_eq!(self.owner(cell), Some(index));
            self.set_claim(cell, None);
        }
        self.agents[index] = Agent::default();
        for agent in &mut self.agents {
            if agent
                .yielding
                .is_some_and(|yielding| yielding.blocker == index)
            {
                agent.yielding = None;
            }
        }
    }

    fn slot(&self, cell: Cell) -> usize {
        usize::from(cell.z) * self.width + usize::from(cell.x)
    }

    fn owner(&self, cell: Cell) -> Option<usize> {
        self.claims[self.slot(cell)]
    }

    pub(super) fn is_claimed(&self, cell: Cell) -> bool {
        self.owner(cell).is_some()
    }

    fn set_claim(&mut self, cell: Cell, owner: Option<usize>) {
        let slot = self.slot(cell);
        self.claims[slot] = owner;
    }

    pub(super) fn cancel(&mut self, index: usize, unit: &mut Unit) {
        unit.returning_to_cell = self.has_edge(index);
        self.reset_wait(index);
    }

    pub(super) fn has_edge(&self, index: usize) -> bool {
        self.agents[index].edge.is_some()
    }

    pub(super) fn reset_wait(&mut self, index: usize) {
        let agent = &mut self.agents[index];
        agent.retry_at = 0;
        agent.yielding = None;
        agent.waiting = false;
    }

    pub(super) fn snapshot_unit(&self, index: usize, snapshot: &mut NavigationUnitSnapshot) {
        let agent = self.agents[index];
        snapshot.reserved_cell = agent.edge;
        snapshot.crowd_waiting = agent.waiting;
    }

    pub(super) fn snapshot(&self) -> NavigationCrowdSnapshot {
        NavigationCrowdSnapshot {
            waiting_units: self.agents.iter().filter(|agent| agent.waiting).count(),
            reserved_edges: self
                .agents
                .iter()
                .filter(|agent| agent.edge.is_some())
                .count(),
            wait_ticks: self.wait_ticks,
            searches: self.searches,
            reroutes: self.reroutes,
            yields: self.yields,
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.claims.capacity() * size_of::<Option<usize>>()
            + self.agents.capacity() * size_of::<Agent>()
            + self.route.capacity() * size_of::<Cell>()
            + self.refuge.retained_bytes()
    }

    fn wait(&mut self, index: usize) {
        self.agents[index].waiting = true;
        self.wait_ticks = self.wait_ticks.saturating_add(1);
    }

    fn reserve(
        &mut self,
        index: usize,
        units: &mut [Unit],
        grid: &Grid,
        pathfinder: &mut Pathfinder,
        tick: u64,
        replans: &mut usize,
    ) -> Result<bool> {
        let unit = &units[index];
        let Some(next) = unit.orders.next_cell() else {
            return Ok(false);
        };
        if let Some(yielding) = self.agents[index].yielding
            && unit.cell == yielding.refuge
        {
            let blocker = &units[yielding.blocker];
            if blocker.enabled
                && (blocker.cell == yielding.entrance
                    || blocker
                        .orders
                        .orders()
                        .any(|(_, route)| route.contains(&yielding.entrance)))
            {
                self.wait(index);
                return Ok(false);
            }
            self.agents[index].yielding = None;
        }
        let occupant = self.owner(next);
        if grid.is_open(next) && occupant.is_none() {
            self.take_edge(index, next);
            return Ok(true);
        }
        let goal = unit.orders.destination().expect("route has a destination");
        let goal_held =
            next == goal && occupant.is_some_and(|other| units[other].next_cell().is_none());
        if goal_held || *replans == 0 || tick < self.agents[index].retry_at {
            self.wait(index);
            return Ok(false);
        }

        *replans -= 1;
        self.searches = self.searches.saturating_add(1);
        self.agents[index].retry_at = tick.saturating_add(REPLAN_INTERVAL);
        let start = unit.cell;
        let width = self.width;
        let claims = &self.claims;
        if pathfinder
            .find_avoiding(grid, start, goal, &mut self.route, |from, to| {
                let occupied = claims[usize::from(to.z) * width + usize::from(to.x)].is_some();
                occupied && (to != goal || from == start)
            })
            .is_ok()
            && !self.route.is_empty()
        {
            units[index].orders.reroute(&self.route)?;
            self.agents[index].yielding = None;
            self.reroutes = self.reroutes.saturating_add(1);
            self.take_edge(index, self.route[0]);
            return Ok(true);
        }

        if let Some(blocker) = occupant
            && self.agents[blocker].edge.is_none()
            && self.agents[blocker].yielding.is_none()
            && units[blocker].next_cell() == Some(start)
            && let Some((refuge, entrance)) = self.refuge.find(
                grid,
                start,
                &self.claims,
                &units[blocker].orders,
                &mut self.route,
            )
            && self.route.len() * 2 + unit.orders.route().len() < MAX_CELLS
        {
            // Return through the same spur after the opposing unit passes its entrance.
            for index in (0..self.route.len() - 1).rev() {
                self.route.push(self.route[index]);
            }
            self.route.push(start);
            self.route.extend_from_slice(unit.orders.route());
            units[index].orders.reroute(&self.route)?;
            self.agents[index].yielding = Some(Yield {
                blocker,
                refuge,
                entrance,
            });
            self.yields = self.yields.saturating_add(1);
            self.take_edge(index, self.route[0]);
            return Ok(true);
        }
        self.wait(index);
        Ok(false)
    }

    fn take_edge(&mut self, index: usize, next: Cell) {
        debug_assert!(!self.is_claimed(next));
        self.agents[index].edge = Some(next);
        self.set_claim(next, Some(index));
    }
}

struct RefugeSearch {
    parents: Vec<u16>,
    opposing_route: Vec<bool>,
    pending: Vec<Cell>,
}

impl RefugeSearch {
    fn new(count: usize) -> Self {
        Self {
            parents: vec![u16::MAX; count],
            opposing_route: vec![false; count],
            pending: Vec::with_capacity(count),
        }
    }

    fn retained_bytes(&self) -> usize {
        self.parents.capacity() * size_of::<u16>()
            + self.opposing_route.capacity() * size_of::<bool>()
            + self.pending.capacity() * size_of::<Cell>()
    }

    fn find(
        &mut self,
        grid: &Grid,
        start: Cell,
        claims: &[Option<usize>],
        blocking_orders: &OrderQueue,
        output: &mut Vec<Cell>,
    ) -> Option<(Cell, Cell)> {
        let width = grid.width();
        let slot = |cell: Cell| cell.z * width + cell.x;
        let cell = |slot: u16| Cell {
            x: slot % width,
            z: slot / width,
        };
        let first = slot(start);
        self.parents.fill(u16::MAX);
        self.opposing_route.fill(false);
        let last_stop = blocking_orders.last_destination();
        for (_, route) in blocking_orders.orders() {
            for &waypoint in route {
                self.opposing_route[usize::from(slot(waypoint))] = true;
            }
        }
        self.pending.clear();
        self.pending.push(start);
        self.parents[usize::from(first)] = first;
        let mut read = 0;
        while let Some(&from) = self.pending.get(read) {
            read += 1;
            for to in neighbors(from).filter(|&next| grid.is_open(next)) {
                let next = slot(to);
                let index = usize::from(next);
                if self.parents[index] != u16::MAX || claims[index].is_some() {
                    continue;
                }
                self.parents[index] = slot(from);
                if !self.opposing_route[index] {
                    if Some(from) == last_stop {
                        continue;
                    }
                    output.clear();
                    let mut current = next;
                    while current != first {
                        output.push(cell(current));
                        current = self.parents[usize::from(current)];
                    }
                    output.reverse();
                    return Some((to, from));
                }
                self.pending.push(to);
            }
        }
        None
    }
}

impl NavigationScene {
    pub(super) fn step_crowd(&mut self, runtime: &mut Runtime, tick: u64) -> Result<()> {
        let crowd = self.crowd.as_mut().expect("crowd mode enabled");
        let count = self.assignment.len();
        let first = (tick % count as u64) as usize;
        let mut replans = MAX_REPLANS_PER_TICK;
        for &index in self.assignment[first..]
            .iter()
            .chain(&self.assignment[..first])
        {
            crowd.agents[index].waiting = false;
            if !self.units[index].enabled {
                continue;
            }
            let start = self.units[index].position;
            let mut budget = self.distance_per_step;
            while budget > 0.0 && self.units[index].next_cell().is_some() {
                if crowd.agents[index].edge.is_none()
                    && !crowd.reserve(
                        index,
                        &mut self.units,
                        &self.grid,
                        &mut self.pathfinder,
                        tick,
                        &mut replans,
                    )?
                {
                    break;
                }
                let unit = &mut self.units[index];
                let next = unit.next_cell().expect("reserved movement has a waypoint");
                if !unit.travel(self.settings, next, &mut budget) {
                    break;
                }
                let edge = crowd.agents[index].edge.take().expect("unit owns an edge");
                if unit.returning_to_cell {
                    crowd.set_claim(edge, None);
                    unit.returning_to_cell = false;
                } else {
                    debug_assert_eq!(next, edge);
                    crowd.set_claim(unit.cell, None);
                    unit.cell = next;
                    unit.orders.advance();
                }
            }
            let unit = &mut self.units[index];
            if start != unit.position {
                if let Some(terrain) = &self.terrain {
                    unit.height = terrain.height(unit.position)?;
                }
                runtime
                    .publish_translation(unit.entity, Vec3::from_array(unit.world_position()))?;
            }
        }
        Ok(())
    }

    pub(super) fn set_crowd_unit_enabled(
        &mut self,
        index: usize,
        enabled: bool,
        runtime: &mut Runtime,
    ) -> Result<()> {
        let Some(crowd) = &mut self.crowd else {
            return Ok(());
        };
        let unit = &mut self.units[index];
        if enabled {
            ensure!(
                self.grid.is_open(unit.cell) && !crowd.is_claimed(unit.cell),
                "The navigation unit's cell is occupied or blocked"
            );
            crowd.occupy(index, unit.cell);
        } else {
            let position = self.settings.center(unit.cell);
            let height = self
                .terrain
                .as_ref()
                .map_or(Ok(unit.height), |terrain| terrain.height(position))?;
            runtime.publish_translation(
                unit.entity,
                Vec3::new(position.x as f32, height, position.y as f32),
            )?;
            unit.position = position;
            unit.height = height;
            crowd.release(index, unit);
        }
        Ok(())
    }
}

fn neighbors(cell: Cell) -> impl Iterator<Item = Cell> {
    [
        cell.z.checked_sub(1).map(|z| Cell { z, ..cell }),
        cell.x.checked_sub(1).map(|x| Cell { x, ..cell }),
        Some(Cell {
            x: cell.x + 1,
            ..cell
        }),
        Some(Cell {
            z: cell.z + 1,
            ..cell
        }),
    ]
    .into_iter()
    .flatten()
}
