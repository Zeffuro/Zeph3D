mod settings;
mod spatial;

use std::{convert::Infallible, mem::size_of};

use glam::Vec3;
use serde::Serialize;

use crate::{
    ability::{
        AbilityClock, AbilityConfig, AbilityHit, AbilityTarget, Combatant, DamageRequest, Health,
        ResolveError, resolve_targets,
    },
    navigation::{Cell, Grid},
};

use settings::Role;
pub use settings::{LaneError, LaneSettings, LaneUnitSettings, MAX_LANE_RANGE_CELLS};
use spatial::{Cells, can_reach, distance_squared, line_clear};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LanePosition {
    pub point: [f32; 2],
    pub cell: Cell,
}

impl LanePosition {
    fn world(self) -> Vec3 {
        Vec3::new(self.point[0], 0.0, self.point[1])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaneEvent {
    Spawn { index: usize, goal: Cell },
    Retire { index: usize },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LanePhase {
    Running,
    Won,
    Lost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct LaneSummary {
    pub phase: LanePhase,
    pub tick: u64,
    pub hero_health: u16,
    pub objective_health: u16,
    pub energy: u16,
    pub cooldown_remaining: u32,
    pub ability_ready: bool,
    pub waves: u64,
    pub casts: u64,
    pub hits: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct LaneActorSnapshot {
    pub index: usize,
    pub health: u16,
    pub alive: bool,
    pub visible: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct LaneSnapshot {
    #[serde(flatten)]
    pub summary: LaneSummary,
    pub actors: Vec<LaneActorSnapshot>,
    pub attacks: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub deferred_spawns: u64,
    pub retained_bytes: usize,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

struct Actor {
    role: Role,
    combatant: Combatant,
    health: Health,
    active: bool,
    in_hero_vision: bool,
    attack_clock: AbilityClock,
}

impl Actor {
    fn reset(&mut self, active: bool) {
        self.active = active;
        self.health.reset();
        self.in_hero_vision = false;
        self.attack_clock.reset();
    }
}

pub struct LaneBattle {
    hero: usize,
    objective: usize,
    actors: Vec<Actor>,
    cells: Cells,
    cell_size: f64,
    vision_cells: u16,
    attack_range_cells: u16,
    attack_damage: u16,
    wave_interval_ticks: u16,
    ability: AbilityConfig,
    ability_clock: AbilityClock,
    max_energy: u16,
    ability_cost: u16,
    energy_regen_ticks: u16,
    targets: Vec<AbilityTarget>,
    hits: Vec<AbilityHit>,
    damage: Vec<DamageRequest>,
    events: Vec<LaneEvent>,
    phase: LanePhase,
    tick: u64,
    energy: u16,
    waves: u64,
    casts: u64,
    total_hits: u64,
    attacks: u64,
    deferred_spawns: u64,
}

impl LaneBattle {
    pub fn new(
        settings: &LaneSettings,
        ids: &[&str],
        grid: &Grid,
        cell_size: f32,
    ) -> Result<Self, LaneError> {
        let roster = settings.bind(ids, grid, cell_size)?;
        let attack_clock = AbilityClock::new(u32::from(settings.attack_cooldown_ticks))?;
        let actors = roster
            .roles
            .into_iter()
            .enumerate()
            .map(|(index, role)| {
                let maximum = match role {
                    Role::Hero => settings.hero_health,
                    Role::Objective => settings.objective_health,
                    Role::Ally(_) | Role::Enemy(_) => settings.unit_health,
                };
                Ok(Actor {
                    role,
                    combatant: Combatant {
                        id: index as u32 + 1,
                        team: role.team(),
                    },
                    health: Health::new(maximum)?,
                    active: role.goal().is_none(),
                    in_hero_vision: false,
                    attack_clock,
                })
            })
            .collect::<Result<Vec<_>, LaneError>>()?;
        let count = actors.len();
        Ok(Self {
            hero: roster.hero,
            objective: roster.objective,
            actors,
            cells: Cells::new(grid, count),
            cell_size: f64::from(cell_size),
            vision_cells: settings.vision_cells,
            attack_range_cells: settings.attack_range_cells,
            attack_damage: settings.attack_damage,
            wave_interval_ticks: settings.wave_interval_ticks,
            ability: settings.ability,
            ability_clock: AbilityClock::new(settings.ability.cooldown_ticks)?,
            max_energy: settings.energy,
            ability_cost: settings.ability_cost,
            energy_regen_ticks: settings.energy_regen_ticks,
            targets: Vec::with_capacity(count),
            hits: Vec::with_capacity(count),
            damage: Vec::with_capacity(2 * count),
            events: Vec::with_capacity(2 * count),
            phase: LanePhase::Running,
            tick: 0,
            energy: settings.energy,
            waves: 0,
            casts: 0,
            total_hits: 0,
            attacks: 0,
            deferred_spawns: 0,
        })
    }

    pub fn hero(&self) -> usize {
        self.hero
    }

    pub fn alive(&self, index: usize) -> bool {
        self.actors.get(index).is_some_and(|actor| actor.active)
    }

    pub fn visible(&self, index: usize) -> bool {
        self.actors.get(index).is_some_and(|actor| {
            actor.active
                && (actor.combatant.team == self.actors[self.hero].combatant.team
                    || (self.alive(self.hero) && actor.in_hero_vision))
        })
    }

    pub fn events(&self) -> &[LaneEvent] {
        &self.events
    }

    pub fn summary(&self) -> LaneSummary {
        let cooldown_remaining = self.ability_clock.remaining(self.tick);
        LaneSummary {
            phase: self.phase,
            tick: self.tick,
            hero_health: self.actors[self.hero].health.current(),
            objective_health: self.actors[self.objective].health.current(),
            energy: self.energy,
            cooldown_remaining,
            ability_ready: self.phase == LanePhase::Running
                && cooldown_remaining == 0
                && self.energy >= self.ability_cost,
            waves: self.waves,
            casts: self.casts,
            hits: self.total_hits,
        }
    }

    pub fn snapshot(&self) -> LaneSnapshot {
        LaneSnapshot {
            summary: self.summary(),
            actors: self
                .actors
                .iter()
                .enumerate()
                .map(|(index, actor)| LaneActorSnapshot {
                    index,
                    health: if actor.active {
                        actor.health.current()
                    } else {
                        0
                    },
                    alive: actor.active,
                    visible: self.visible(index),
                })
                .collect(),
            attacks: self.attacks,
            deferred_spawns: self.deferred_spawns,
            retained_bytes: self.retained_bytes(),
        }
    }

    fn retained_bytes(&self) -> usize {
        self.actors.capacity() * size_of::<Actor>()
            + self.cells.retained_bytes()
            + self.targets.capacity() * size_of::<AbilityTarget>()
            + self.hits.capacity() * size_of::<AbilityHit>()
            + self.damage.capacity() * size_of::<DamageRequest>()
            + self.events.capacity() * size_of::<LaneEvent>()
    }

    pub fn reset(&mut self) {
        self.phase = LanePhase::Running;
        self.tick = 0;
        self.energy = self.max_energy;
        self.waves = 0;
        self.casts = 0;
        self.total_hits = 0;
        self.attacks = 0;
        self.deferred_spawns = 0;
        self.ability_clock.reset();
        self.events.clear();
        for actor in &mut self.actors {
            actor.reset(actor.role.goal().is_none());
        }
    }

    pub fn step(
        &mut self,
        grid: &Grid,
        positions: &[LanePosition],
        cast: bool,
    ) -> Result<(), LaneError> {
        self.step_with_spawn_gate(grid, positions, cast, |_| true)
    }

    /// Ask about each inactive slot at the wave boundary before making it targetable.
    pub fn step_with_spawn_gate(
        &mut self,
        grid: &Grid,
        positions: &[LanePosition],
        cast: bool,
        mut can_spawn: impl FnMut(usize) -> bool,
    ) -> Result<(), LaneError> {
        if self.phase != LanePhase::Running {
            self.events.clear();
            return Ok(());
        }
        self.validate_positions(grid, positions)?;
        self.tick = self.tick.checked_add(1).ok_or(LaneError::TickOverflow)?;
        self.events.clear();
        self.damage.clear();
        if self.tick.is_multiple_of(u64::from(self.energy_regen_ticks)) {
            self.energy = self.energy.saturating_add(1).min(self.max_energy);
        }
        if (self.tick - 1).is_multiple_of(u64::from(self.wave_interval_ticks)) {
            self.spawn_wave(&mut can_spawn);
        }

        self.cells.rebuild(&self.actors, positions);
        self.update_vision(grid, positions);
        if cast && self.summary().ability_ready {
            self.cast(positions)?;
        }
        self.attack(grid, positions);
        self.apply_damage();
        Ok(())
    }

    fn validate_positions(&self, grid: &Grid, positions: &[LanePosition]) -> Result<(), LaneError> {
        if !self.cells.matches(grid) {
            return Err(LaneError::GridDimensions);
        }
        if positions.len() != self.actors.len() {
            return Err(LaneError::PoseCount {
                expected: self.actors.len(),
                actual: positions.len(),
            });
        }
        for (index, position) in positions.iter().enumerate() {
            if !position.point.into_iter().all(f32::is_finite) || !grid.is_open(position.cell) {
                return Err(LaneError::InvalidPosition(index));
            }
        }
        Ok(())
    }

    fn spawn_wave(&mut self, can_spawn: &mut impl FnMut(usize) -> bool) {
        let previous = self.events.len();
        for (index, actor) in self.actors.iter_mut().enumerate() {
            if let Some(goal) = actor.role.goal().filter(|_| !actor.active) {
                if !can_spawn(index) {
                    self.deferred_spawns = self.deferred_spawns.saturating_add(1);
                    continue;
                }
                actor.reset(true);
                self.events.push(LaneEvent::Spawn { index, goal });
            }
        }
        if self.events.len() > previous {
            self.waves += 1;
        }
    }

    fn update_vision(&mut self, grid: &Grid, positions: &[LanePosition]) {
        for actor in &mut self.actors {
            actor.in_hero_vision = false;
        }
        let source = positions[self.hero];
        let team = self.actors[self.hero].combatant.team;
        let range_squared = (f64::from(self.vision_cells) * self.cell_size).powi(2);
        for index in self.cells.nearby(source.cell, self.vision_cells) {
            let actor = &mut self.actors[index];
            actor.in_hero_vision = actor.combatant.team != team
                && can_reach(grid, source, positions[index], range_squared);
        }
    }

    fn cast(&mut self, positions: &[LanePosition]) -> Result<(), LaneError> {
        self.targets.clear();
        for (actor, position) in self.actors.iter().zip(positions) {
            if actor.in_hero_vision {
                self.targets.push(AbilityTarget {
                    combatant: actor.combatant,
                    position: position.world(),
                    radius: 1.0, // A burst uses target centers.
                    alive: actor.active,
                });
            }
        }
        resolve_targets(
            self.ability,
            self.actors[self.hero].combatant,
            positions[self.hero].world(),
            Vec3::ZERO,
            &self.targets,
            |_| Ok::<_, Infallible>(false), // Gameplay vision already checks obstruction.
            &mut self.hits,
        )
        .map_err(|error| match error {
            ResolveError::Input(error) => LaneError::from(error),
            ResolveError::Obstruction(never) => match never {},
        })?;
        let consumed = self.ability_clock.try_use(self.tick);
        debug_assert!(consumed);
        self.energy -= self.ability_cost;
        self.casts += 1;
        self.total_hits = self.total_hits.saturating_add(self.hits.len() as u64);
        self.damage.extend(self.hits.iter().map(|hit| hit.request));
        Ok(())
    }

    fn attack(&mut self, grid: &Grid, positions: &[LanePosition]) {
        let first_attack = self.damage.len();
        let range_squared = (f64::from(self.attack_range_cells) * self.cell_size).powi(2);
        for (index, source) in self.actors.iter().enumerate() {
            if !source.active
                || source.role.goal().is_none()
                || source.attack_clock.remaining(self.tick) != 0
            {
                continue;
            }
            let position = positions[index];
            let mut best = None;
            for other in self.cells.nearby(position.cell, self.attack_range_cells) {
                let target = &self.actors[other];
                if target.combatant.team == source.combatant.team {
                    continue;
                }
                let distance = distance_squared(position, positions[other]);
                if distance <= range_squared
                    && best.is_none_or(|current| (distance, other) < current)
                    && line_clear(grid, position.cell, positions[other].cell)
                {
                    best = Some((distance, other));
                }
            }
            if let Some((_, target)) = best {
                self.damage.push(DamageRequest {
                    source: source.combatant,
                    recipient: self.actors[target].combatant,
                    amount: self.attack_damage,
                });
            }
        }
        let attacks = &self.damage[first_attack..];
        self.attacks = self.attacks.saturating_add(attacks.len() as u64);
        for request in attacks {
            let used = self.actors[request.source.id as usize - 1]
                .attack_clock
                .try_use(self.tick);
            debug_assert!(used);
        }
    }

    fn apply_damage(&mut self) {
        for &request in &self.damage {
            let target = &mut self.actors[request.recipient.id as usize - 1];
            target.health.apply(target.combatant, request);
        }
        for (index, actor) in self.actors.iter_mut().enumerate() {
            if actor.active && !actor.health.alive() {
                actor.active = false;
                self.events.push(LaneEvent::Retire { index });
            }
        }
        self.phase = if !self.alive(self.hero) {
            LanePhase::Lost
        } else if !self.alive(self.objective) {
            LanePhase::Won
        } else {
            LanePhase::Running
        };
    }
}

#[cfg(test)]
mod tests;
