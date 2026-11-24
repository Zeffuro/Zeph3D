use std::{cmp::Ordering, iter, mem::size_of};

use crate::navigation::{Cell, Grid};

use super::{Actor, LanePosition};

const EMPTY: u16 = u16::MAX;

pub(super) struct Cells {
    width: u16,
    height: u16,
    heads: Vec<u16>,
    next: Vec<u16>,
}

impl Cells {
    pub(super) fn new(grid: &Grid, count: usize) -> Self {
        Self {
            width: grid.width(),
            height: grid.height(),
            heads: vec![EMPTY; grid.cell_count()],
            next: vec![EMPTY; count],
        }
    }

    pub(super) fn matches(&self, grid: &Grid) -> bool {
        self.width == grid.width() && self.height == grid.height()
    }

    pub(super) fn retained_bytes(&self) -> usize {
        (self.heads.capacity() + self.next.capacity()) * size_of::<u16>()
    }

    pub(super) fn rebuild(&mut self, actors: &[Actor], positions: &[LanePosition]) {
        self.heads.fill(EMPTY);
        for (index, (actor, position)) in actors.iter().zip(positions).enumerate() {
            if actor.active {
                let slot = &mut self.heads[cell_index(self.width, position.cell)];
                self.next[index] = std::mem::replace(slot, index as u16);
            }
        }
    }

    pub(super) fn nearby(&self, cell: Cell, range: u16) -> impl Iterator<Item = usize> {
        let min_x = cell.x.saturating_sub(range);
        let max_x = (cell.x + range).min(self.width - 1);
        let min_z = cell.z.saturating_sub(range);
        let max_z = (cell.z + range).min(self.height - 1);
        (min_z..=max_z)
            .flat_map(move |z| (min_x..=max_x).map(move |x| Cell { x, z }))
            .flat_map(move |cell| {
                let mut next = self.heads[cell_index(self.width, cell)];
                iter::from_fn(move || {
                    if next == EMPTY {
                        return None;
                    }
                    let index = usize::from(next);
                    next = self.next[index];
                    Some(index)
                })
            })
    }
}

fn cell_index(width: u16, cell: Cell) -> usize {
    usize::from(cell.z * width + cell.x)
}

pub(super) fn distance_squared(source: LanePosition, target: LanePosition) -> f64 {
    let [sx, sz] = source.point.map(f64::from);
    let [tx, tz] = target.point.map(f64::from);
    (tx - sx).powi(2) + (tz - sz).powi(2)
}

pub(super) fn can_reach(
    grid: &Grid,
    source: LanePosition,
    target: LanePosition,
    range_squared: f64,
) -> bool {
    distance_squared(source, target) <= range_squared && line_clear(grid, source.cell, target.cell)
}

pub(super) fn line_clear(grid: &Grid, start: Cell, end: Cell) -> bool {
    let mut x = i32::from(start.x);
    let mut z = i32::from(start.z);
    let dx = i32::from(end.x) - x;
    let dz = i32::from(end.z) - z;
    let [step_x, step_z] = [dx.signum(), dz.signum()];
    let [width, height] = [dx.abs(), dz.abs()];
    let (mut crossed_x, mut crossed_z) = (0, 0);
    let open = |x, z| {
        grid.is_open(Cell {
            x: x as u16,
            z: z as u16,
        })
    };
    while crossed_x < width || crossed_z < height {
        let next_x = (1 + 2 * crossed_x) * height;
        let next_z = (1 + 2 * crossed_z) * width;
        match next_x.cmp(&next_z) {
            Ordering::Less => {
                x += step_x;
                crossed_x += 1;
            }
            Ordering::Greater => {
                z += step_z;
                crossed_z += 1;
            }
            Ordering::Equal => {
                // A sight line touching a blocked corner is obstructed.
                if !open(x + step_x, z) || !open(x, z + step_z) {
                    return false;
                }
                x += step_x;
                z += step_z;
                crossed_x += 1;
                crossed_z += 1;
            }
        }
        if !open(x, z) {
            return false;
        }
    }
    true
}
