mod orders;

use std::{cmp::Reverse, collections::BinaryHeap, fmt, mem::size_of};

use serde::{Deserialize, Serialize};

pub use orders::{MAX_ORDERS, OrderQueue};

pub const MAX_GRID_DIMENSION: u16 = 128;
pub const MAX_CELLS: usize = MAX_GRID_DIMENSION as usize * MAX_GRID_DIMENSION as usize;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Cell {
    pub x: u16,
    pub z: u16,
}

impl Cell {
    fn distance(self, other: Self) -> u32 {
        u32::from(self.x.abs_diff(other.x)) + u32::from(self.z.abs_diff(other.z))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NavError {
    InvalidDimensions { width: u16, height: u16 },
    OutsideGrid(Cell),
    Blocked(Cell),
    Unreachable { start: Cell, goal: Cell },
    ScratchTooSmall { required: usize, available: usize },
    InvalidOrderCapacity(usize),
    InvalidRoute,
    QueueFull,
    FormationFull { requested: usize, available: usize },
}

impl fmt::Display for NavError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::InvalidDimensions { width, height } => write!(
                out,
                "grid size {width}×{height} must be within 1..={MAX_GRID_DIMENSION} on each axis"
            ),
            Self::OutsideGrid(cell) => {
                write!(out, "cell ({}, {}) is outside the grid", cell.x, cell.z)
            }
            Self::Blocked(cell) => write!(out, "cell ({}, {}) is blocked", cell.x, cell.z),
            Self::Unreachable { start, goal } => write!(
                out,
                "cell ({}, {}) cannot be reached from ({}, {})",
                goal.x, goal.z, start.x, start.z
            ),
            Self::ScratchTooSmall {
                required,
                available,
            } => write!(
                out,
                "pathfinder needs scratch for {required} cells but has room for {available}"
            ),
            Self::InvalidOrderCapacity(capacity) => {
                write!(
                    out,
                    "order capacity {capacity} must be within 1..={MAX_ORDERS}"
                )
            }
            Self::InvalidRoute => write!(out, "route has invalid waypoints or destination"),
            Self::QueueFull => write!(out, "move order queue is full"),
            Self::FormationFull {
                requested,
                available,
            } => write!(
                out,
                "formation needs {requested} open cells but found {available} in range"
            ),
        }
    }
}

impl std::error::Error for NavError {}

#[derive(Debug)]
pub struct Grid {
    width: u16,
    height: u16,
    blocked: Vec<bool>,
}

impl Grid {
    pub fn new(
        width: u16,
        height: u16,
        blocked: impl IntoIterator<Item = Cell>,
    ) -> Result<Self, NavError> {
        if !(1..=MAX_GRID_DIMENSION).contains(&width) || !(1..=MAX_GRID_DIMENSION).contains(&height)
        {
            return Err(NavError::InvalidDimensions { width, height });
        }

        let mut grid = Self {
            width,
            height,
            blocked: vec![false; usize::from(width) * usize::from(height)],
        };
        for cell in blocked {
            let index = grid.index(cell).ok_or(NavError::OutsideGrid(cell))?;
            grid.blocked[usize::from(index)] = true;
        }
        Ok(grid)
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    pub fn cell_count(&self) -> usize {
        self.blocked.len()
    }

    pub fn contains(&self, cell: Cell) -> bool {
        cell.x < self.width && cell.z < self.height
    }

    pub fn is_open(&self, cell: Cell) -> bool {
        self.open_index(cell).is_ok()
    }

    pub fn set_blocked(&mut self, cell: Cell, blocked: bool) -> Result<(), NavError> {
        let index = self.index(cell).ok_or(NavError::OutsideGrid(cell))?;
        self.blocked[usize::from(index)] = blocked;
        Ok(())
    }

    fn index(&self, cell: Cell) -> Option<u16> {
        self.contains(cell).then(|| cell.z * self.width + cell.x)
    }

    fn cell(&self, index: u16) -> Cell {
        Cell {
            x: index % self.width,
            z: index / self.width,
        }
    }

    fn open_index(&self, cell: Cell) -> Result<u16, NavError> {
        let index = self.index(cell).ok_or(NavError::OutsideGrid(cell))?;
        if self.blocked[usize::from(index)] {
            return Err(NavError::Blocked(cell));
        }
        Ok(index)
    }

    fn neighbors(&self, index: u16) -> [Option<u16>; 4] {
        let cell = self.cell(index);
        [
            index.checked_sub(self.width),
            (cell.x > 0).then(|| index - 1),
            (cell.x + 1 < self.width).then(|| index + 1),
            (cell.z + 1 < self.height).then(|| index + self.width),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PathStats {
    pub expanded: usize,
    pub frontier_peak: usize,
    pub output_capacity: usize,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Candidate {
    estimate: u16,
    remaining: u16,
    index: u16,
}

impl Candidate {
    fn new(index: u16, cost: u16, remaining: u16) -> Self {
        Self {
            estimate: cost + remaining,
            remaining,
            index,
        }
    }

    fn cost(self) -> u16 {
        self.estimate - self.remaining
    }
}

pub struct Pathfinder {
    costs: Vec<u16>,
    parents: Vec<u16>,
    frontier: BinaryHeap<Reverse<Candidate>>,
    stats: PathStats,
}

impl Pathfinder {
    pub fn new(grid: &Grid) -> Self {
        let count = grid.cell_count();
        Self {
            costs: vec![u16::MAX; count],
            parents: vec![0; count],
            // Manhattan distance is consistent, so each outgoing edge is relaxed at most once.
            frontier: BinaryHeap::with_capacity(4 * count),
            stats: PathStats::default(),
        }
    }

    pub fn scratch_bytes(&self) -> usize {
        (self.costs.capacity() + self.parents.capacity()) * size_of::<u16>()
            + self.frontier.capacity() * size_of::<Candidate>()
    }

    pub fn last_stats(&self) -> PathStats {
        self.stats
    }

    /// Find a shortest four-neighbor route. The output excludes `start` and survives errors.
    pub fn find(
        &mut self,
        grid: &Grid,
        start: Cell,
        goal: Cell,
        output: &mut Vec<Cell>,
    ) -> Result<PathStats, NavError> {
        self.find_avoiding(grid, start, goal, output, |_, _| false)
    }

    /// Find a route while excluding directed steps in addition to the grid's static cells.
    pub fn find_avoiding(
        &mut self,
        grid: &Grid,
        start: Cell,
        goal: Cell,
        output: &mut Vec<Cell>,
        mut blocked_step: impl FnMut(Cell, Cell) -> bool,
    ) -> Result<PathStats, NavError> {
        self.stats = PathStats {
            output_capacity: output.capacity(),
            ..PathStats::default()
        };
        let count = grid.cell_count();
        if count > self.costs.len() {
            return Err(NavError::ScratchTooSmall {
                required: count,
                available: self.costs.len(),
            });
        }
        let start_index = grid.open_index(start)?;
        let goal_index = grid.open_index(goal)?;
        if start_index == goal_index {
            output.clear();
            return Ok(self.stats);
        }

        self.frontier.clear();
        self.costs[..count].fill(u16::MAX);
        self.costs[usize::from(start_index)] = 0;
        self.frontier.push(Reverse(Candidate::new(
            start_index,
            0,
            start.distance(goal) as u16,
        )));
        self.stats.frontier_peak = 1;

        while let Some(Reverse(candidate)) = self.frontier.pop() {
            let cost = candidate.cost();
            if cost != self.costs[usize::from(candidate.index)] {
                continue;
            }
            self.stats.expanded += 1;
            if candidate.index == goal_index {
                self.write_route(grid, start_index, goal_index, usize::from(cost), output);
                self.stats.output_capacity = output.capacity();
                return Ok(self.stats);
            }
            let next_cost = cost + 1;
            for index in grid.neighbors(candidate.index).into_iter().flatten() {
                let slot = usize::from(index);
                if grid.blocked[slot]
                    || next_cost >= self.costs[slot]
                    || blocked_step(grid.cell(candidate.index), grid.cell(index))
                {
                    continue;
                }
                self.costs[slot] = next_cost;
                self.parents[slot] = candidate.index;
                let remaining = grid.cell(index).distance(goal) as u16;
                self.frontier
                    .push(Reverse(Candidate::new(index, next_cost, remaining)));
            }
            self.stats.frontier_peak = self.stats.frontier_peak.max(self.frontier.len());
        }
        Err(NavError::Unreachable { start, goal })
    }

    fn write_route(&self, grid: &Grid, start: u16, goal: u16, len: usize, output: &mut Vec<Cell>) {
        output.clear();
        output.reserve_exact(len);
        let mut index = goal;
        while index != start {
            output.push(grid.cell(index));
            index = self.parents[usize::from(index)];
        }
        output.reverse();
    }
}

/// Choose open cells by Manhattan distance, with ties in ascending z, then x.
pub fn formation_slots(
    grid: &Grid,
    destination: Cell,
    count: usize,
    radius: u16,
    output: &mut Vec<Cell>,
) -> Result<(), NavError> {
    grid.open_index(destination)?;
    let slots = || {
        let radius = radius.min(grid.width + grid.height - 2);
        (0..=radius)
            .flat_map(move |distance| {
                let min_z = destination.z.saturating_sub(distance);
                let max_z = (destination.z + distance).min(grid.height - 1);
                (min_z..=max_z).flat_map(move |z| {
                    let dx = distance - z.abs_diff(destination.z);
                    let left = destination.x.checked_sub(dx).map(|x| Cell { x, z });
                    let right = (dx > 0).then_some(Cell {
                        x: destination.x + dx,
                        z,
                    });
                    [left, right].into_iter().flatten()
                })
            })
            .filter(|&cell| grid.is_open(cell))
            .take(count)
    };
    let available = slots().count();
    if available < count {
        return Err(NavError::FormationFull {
            requested: count,
            available,
        });
    }
    output.clear();
    output.reserve_exact(count);
    output.extend(slots());
    Ok(())
}

#[cfg(test)]
mod tests;
