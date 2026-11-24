use std::collections::VecDeque;

use super::*;

fn cell(x: u16, z: u16) -> Cell {
    Cell { x, z }
}

#[test]
fn a_star_uses_a_stable_shortest_detour_and_keeps_failed_output() -> Result<(), NavError> {
    let start = cell(0, 1);
    let goal = cell(2, 1);
    let blocked = cell(1, 1);
    let grid = Grid::new(3, 3, [blocked])?;
    let mut finder = Pathfinder::new(&grid);
    let mut route = Vec::new();
    let stats = finder.find(&grid, start, goal, &mut route)?;
    assert_eq!(route, [cell(0, 0), cell(1, 0), cell(2, 0), goal]);
    assert!((route.len() + 1..=grid.cell_count()).contains(&stats.expanded));
    assert_eq!(stats.output_capacity, route.capacity());

    let separated = Grid::new(3, 3, (0..3).map(|z| cell(1, z)))?;
    let saved = route.clone();
    assert_eq!(
        finder.find(&separated, start, goal, &mut route),
        Err(NavError::Unreachable { start, goal })
    );
    assert_eq!(finder.last_stats().expanded, 3);
    assert_eq!(
        finder.find(&grid, start, blocked, &mut route),
        Err(NavError::Blocked(blocked))
    );
    assert_eq!(
        finder.find(&grid, cell(3, 1), goal, &mut route),
        Err(NavError::OutsideGrid(cell(3, 1)))
    );
    assert_eq!(route, saved);
    assert_eq!(route.capacity(), stats.output_capacity);
    assert_eq!(finder.last_stats().expanded, 0);

    assert_eq!(finder.find(&grid, goal, goal, &mut route)?.expanded, 0);
    assert!(route.is_empty());
    assert_eq!(finder.find(&grid, start, goal, &mut route)?, stats);
    assert_eq!(route, saved);
    Ok(())
}

fn breadth_first_distances(grid: &Grid, start: Cell) -> [Option<usize>; 9] {
    let mut distances = [None; 9];
    let mut frontier = VecDeque::from([start]);
    let index = |cell: Cell| usize::from(cell.z * 3 + cell.x);
    distances[index(start)] = Some(0);
    while let Some(cell) = frontier.pop_front() {
        let next_distance = distances[index(cell)].unwrap() + 1;
        for (dx, dz) in [(0, 1), (1, 0), (0, -1), (-1, 0)] {
            let x = cell.x.checked_add_signed(dx);
            let z = cell.z.checked_add_signed(dz);
            let Some((x, z)) = x.zip(z) else {
                continue;
            };
            let next = Cell { x, z };
            if grid.is_open(next) && distances[index(next)].is_none() {
                distances[index(next)] = Some(next_distance);
                frontier.push_back(next);
            }
        }
    }
    distances
}

#[test]
fn a_star_matches_breadth_first_search_for_all_three_by_three_obstacles() -> Result<(), NavError> {
    let cells = (0..9).map(|index| cell(index % 3, index / 3));
    let mut finder = Pathfinder::new(&Grid::new(3, 3, [])?);
    let mut route = Vec::with_capacity(8);
    let scratch = finder.scratch_bytes();
    for mask in 0..(1 << 9) {
        let grid = Grid::new(
            3,
            3,
            cells
                .clone()
                .enumerate()
                .filter_map(|(index, cell)| (mask & (1 << index) != 0).then_some(cell)),
        )?;
        for start in cells.clone().filter(|&cell| grid.is_open(cell)) {
            let expected = breadth_first_distances(&grid, start);
            for (index, goal) in cells.clone().enumerate().filter(|&(_, c)| grid.is_open(c)) {
                let result = finder.find(&grid, start, goal, &mut route);
                let Some(distance) = expected[index] else {
                    assert_eq!(result, Err(NavError::Unreachable { start, goal }));
                    continue;
                };
                let stats = result?;
                assert_eq!(route.len(), distance, "obstacles mask {mask:#b}");
                let mut previous = start;
                for &waypoint in &route {
                    assert!(grid.is_open(waypoint));
                    assert_eq!(waypoint.distance(previous), 1);
                    previous = waypoint;
                }
                assert_eq!(previous, goal);
                assert!(stats.expanded <= 9);
                assert!(stats.frontier_peak <= 36);
            }
        }
    }
    assert_eq!(finder.scratch_bytes(), scratch);
    assert_eq!(route.capacity(), 8);
    Ok(())
}

#[test]
fn grid_bounds_and_scratch_capacity_cover_the_largest_board() -> Result<(), NavError> {
    let side = MAX_GRID_DIMENSION;
    let invalid = std::iter::from_fn(|| -> Option<Cell> { panic!("invalid grid was traversed") });
    assert_eq!(
        Grid::new(side + 1, side, invalid).unwrap_err(),
        NavError::InvalidDimensions {
            width: side + 1,
            height: side,
        }
    );
    assert_eq!(
        Grid::new(side, 1, [cell(0, 1)]).unwrap_err(),
        NavError::OutsideGrid(cell(0, 1))
    );

    let board = Grid::new(side, side, (0..side - 1).map(|z| cell(side / 2, z)))?;
    let start = cell(0, 0);
    let goal = cell(side - 1, 0);
    let mut route = vec![start];
    let mut tiny = Pathfinder::new(&Grid::new(1, 1, [])?);
    assert_eq!(
        tiny.find(&board, start, goal, &mut route),
        Err(NavError::ScratchTooSmall {
            required: MAX_CELLS,
            available: 1,
        })
    );
    assert_eq!(route, [start]);

    let mut finder = Pathfinder::new(&board);
    let scratch = finder.scratch_bytes();
    let stats = finder.find(&board, start, goal, &mut route)?;
    assert_eq!(route.len(), usize::from(3 * (side - 1)));
    assert_eq!(route.last(), Some(&goal));
    assert!(stats.expanded <= MAX_CELLS);
    assert!(stats.frontier_peak <= 4 * MAX_CELLS);
    assert_eq!(finder.find(&board, start, goal, &mut route)?, stats);
    assert_eq!(finder.scratch_bytes(), scratch);

    let column = Grid::new(1, side, [])?;
    finder.find(&column, start, cell(0, side - 1), &mut route)?;
    assert_eq!(route.len(), usize::from(side - 1));
    assert_eq!(finder.scratch_bytes(), scratch);
    assert_eq!(route.capacity(), stats.output_capacity);
    Ok(())
}

#[test]
fn queue_failures_leave_active_and_waiting_orders_intact() -> Result<(), NavError> {
    let mut queue = OrderQueue::new(2)?;
    let first = cell(2, 0);
    let second = cell(2, 2);
    let third = cell(1, 2);
    queue.replace(first, &[cell(1, 0), first])?;
    queue.append(second, &[cell(2, 1), second])?;
    assert_eq!(queue.advance(), Some(cell(1, 0)));
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.destination(), Some(first));
    assert_eq!(queue.last_destination(), Some(second));
    assert_eq!(queue.append(third, &[third]), Err(NavError::QueueFull));
    assert_eq!(queue.replace(first, &[second]), Err(NavError::InvalidRoute));
    assert_eq!(queue.append(third, &[]), Err(NavError::InvalidRoute));
    queue.append(second, &[])?;
    assert_eq!(
        queue.orders().collect::<Vec<_>>(),
        [
            (first, [first].as_slice()),
            (second, [cell(2, 1), second].as_slice()),
        ]
    );
    assert_eq!(queue.advance(), Some(first));
    assert_eq!(queue.next_cell(), Some(cell(2, 1)));
    assert_eq!(queue.destination(), Some(second));
    assert_eq!(queue.advance(), Some(cell(2, 1)));
    assert_eq!(queue.advance(), Some(second));
    assert_eq!(queue.advance(), None);
    Ok(())
}

#[test]
fn repeated_replaces_cancels_and_appends_reuse_waypoint_storage() -> Result<(), NavError> {
    assert!(matches!(
        OrderQueue::new(MAX_ORDERS + 1),
        Err(NavError::InvalidOrderCapacity(_))
    ));
    let mut queue = OrderQueue::new(2)?;
    let first = cell(2, 0);
    let second = cell(2, 2);
    let first_route = [cell(1, 0), first];
    let second_route = [cell(2, 1), second];
    queue.append(first, &first_route)?;
    queue.append(second, &second_route)?;
    let bytes = queue.retained_bytes();

    for _ in 0..128 {
        queue.replace(first, &first_route)?;
        queue.append(second, &second_route)?;
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.advance(), Some(cell(1, 0)));
        queue.replace(first, &[])?;
        assert!(queue.is_empty());
        queue.append(first, &first_route)?;
        queue.cancel();
        assert!(queue.orders().next().is_none());
        assert_eq!(queue.retained_bytes(), bytes);
    }
    Ok(())
}

#[test]
fn formation_is_ordered_unique_and_transactional_at_edges() -> Result<(), NavError> {
    let blocked = cell(1, 0);
    let grid = Grid::new(3, 2, [blocked])?;
    let center = cell(0, 0);
    let mut slots = Vec::new();
    let all = [center, cell(0, 1), cell(2, 0), cell(1, 1), cell(2, 1)];
    formation_slots(&grid, center, all.len(), u16::MAX, &mut slots)?;
    assert_eq!(slots, all);
    assert_eq!(
        formation_slots(&grid, center, 3, 1, &mut slots),
        Err(NavError::FormationFull {
            requested: 3,
            available: 2,
        })
    );
    assert_eq!(
        formation_slots(&grid, blocked, 1, 2, &mut slots),
        Err(NavError::Blocked(blocked))
    );
    assert_eq!(slots, all);
    formation_slots(&grid, center, 1, 0, &mut slots)?;
    assert_eq!(slots, [center]);
    formation_slots(&grid, center, 0, 0, &mut slots)?;
    assert!(slots.is_empty());
    assert_eq!(slots.capacity(), all.len());
    Ok(())
}
