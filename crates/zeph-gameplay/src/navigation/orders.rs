use std::{collections::VecDeque, mem::size_of};

use super::{Cell, MAX_CELLS, NavError};

pub const MAX_ORDERS: usize = 16;

struct MoveOrder {
    destination: Cell,
    route: Vec<Cell>,
    cursor: usize,
}

impl MoveOrder {
    fn remaining(&self) -> &[Cell] {
        &self.route[self.cursor..]
    }
}

pub struct OrderQueue {
    capacity: usize,
    pending: VecDeque<MoveOrder>,
    free: Vec<Vec<Cell>>,
}

impl OrderQueue {
    pub fn new(capacity: usize) -> Result<Self, NavError> {
        if !(1..=MAX_ORDERS).contains(&capacity) {
            return Err(NavError::InvalidOrderCapacity(capacity));
        }
        Ok(Self {
            capacity,
            pending: VecDeque::with_capacity(capacity),
            free: Vec::with_capacity(capacity),
        })
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn destination(&self) -> Option<Cell> {
        self.pending.front().map(|order| order.destination)
    }

    pub fn last_destination(&self) -> Option<Cell> {
        self.pending.back().map(|order| order.destination)
    }

    pub fn next_cell(&self) -> Option<Cell> {
        self.route().first().copied()
    }

    pub fn route(&self) -> &[Cell] {
        self.pending.front().map_or(&[], MoveOrder::remaining)
    }

    pub fn orders(&self) -> impl ExactSizeIterator<Item = (Cell, &[Cell])> + '_ {
        self.pending
            .iter()
            .map(|order| (order.destination, order.remaining()))
    }

    pub fn retained_bytes(&self) -> usize {
        let waypoints = self
            .pending
            .iter()
            .map(|order| order.route.capacity())
            .chain(self.free.iter().map(Vec::capacity))
            .sum::<usize>();
        self.pending.capacity() * size_of::<MoveOrder>()
            + self.free.capacity() * size_of::<Vec<Cell>>()
            + waypoints * size_of::<Cell>()
    }

    /// Consume the next waypoint after the unit reaches it.
    pub fn advance(&mut self) -> Option<Cell> {
        let order = self.pending.front_mut()?;
        let cell = order.route[order.cursor];
        order.cursor += 1;
        if order.cursor == order.route.len() {
            self.free.push(self.pending.pop_front().unwrap().route);
        }
        Some(cell)
    }

    pub fn cancel(&mut self) {
        self.free
            .extend(self.pending.drain(..).map(|order| order.route));
    }

    /// Update the active route while preserving its destination and all queued orders.
    pub fn reroute(&mut self, route: &[Cell]) -> Result<(), NavError> {
        let order = self.pending.front_mut().ok_or(NavError::InvalidRoute)?;
        validate_route(order.destination, route)?;
        if route.is_empty() {
            return Err(NavError::InvalidRoute);
        }
        order.route.clear();
        order.route.reserve_exact(route.len());
        order.route.extend_from_slice(route);
        order.cursor = 0;
        Ok(())
    }

    /// Replace all orders once the new route has passed validation. An empty route cancels them.
    pub fn replace(&mut self, destination: Cell, route: &[Cell]) -> Result<(), NavError> {
        validate_route(destination, route)?;
        self.cancel();
        self.store(destination, route);
        Ok(())
    }

    /// Append a route from the last queued destination, or from the current cell when idle.
    pub fn append(&mut self, destination: Cell, route: &[Cell]) -> Result<(), NavError> {
        validate_route(destination, route)?;
        if let Some(tail) = self.last_destination() {
            let connected = match route.first() {
                Some(&first) => tail.distance(first) == 1,
                None => tail == destination,
            };
            if !connected {
                return Err(NavError::InvalidRoute);
            }
        }
        if !route.is_empty() && self.len() == self.capacity {
            return Err(NavError::QueueFull);
        }
        self.store(destination, route);
        Ok(())
    }

    fn store(&mut self, destination: Cell, route: &[Cell]) {
        if route.is_empty() {
            return;
        }
        let mut waypoints = self.free.pop().unwrap_or_default();
        waypoints.clear();
        waypoints.reserve_exact(route.len());
        waypoints.extend_from_slice(route);
        self.pending.push_back(MoveOrder {
            destination,
            route: waypoints,
            cursor: 0,
        });
    }
}

fn validate_route(destination: Cell, route: &[Cell]) -> Result<(), NavError> {
    if route.len() >= MAX_CELLS
        || route.last().is_some_and(|&last| last != destination)
        || route.windows(2).any(|pair| pair[0].distance(pair[1]) != 1)
    {
        return Err(NavError::InvalidRoute);
    }
    Ok(())
}
