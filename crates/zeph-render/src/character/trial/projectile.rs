use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use zeph_gameplay::ability::{AbilityConfig, Targeting, resolve_targets};
use zeph_physics::{PhysicsError, PhysicsWorld3d};
use zeph_scene::{FIXED_HZ, Runtime};

use super::{ALL_COLLIDERS, Aim, Pulse, Trial};

const MAX_PROJECTILES: f64 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrialDelivery {
    #[default]
    Immediate,
    Projectile {
        speed: f32,
    },
}

impl TrialDelivery {
    pub(super) fn is_immediate(&self) -> bool {
        *self == Self::Immediate
    }

    pub(crate) fn capacity(self, ability: AbilityConfig) -> Result<usize> {
        let Self::Projectile { speed } = self else {
            return Ok(0);
        };
        let Targeting::Ray { range } = ability.targeting else {
            anyhow::bail!("Traveling pulses require ray targeting");
        };
        ensure!(
            (0.125..=512.0).contains(&speed),
            "Pulse speed must be from 0.125 to 512 units per second"
        );
        let ticks = flight_ticks(range, speed);
        let capacity = (ticks / f64::from(ability.cooldown_ticks)).ceil();
        ensure!(
            (1.0..=MAX_PROJECTILES).contains(&capacity),
            "Pulse range, speed and cooldown must fit {MAX_PROJECTILES} simultaneous pulses"
        );
        Ok(capacity as usize)
    }
}

fn distance_per_tick(speed: f32) -> f64 {
    f64::from(speed) / f64::from(FIXED_HZ)
}

fn flight_ticks(range: f32, speed: f32) -> f64 {
    (f64::from(range) / distance_per_tick(speed)).ceil()
}

#[derive(Clone, Copy)]
pub(super) struct Flight {
    pub aim: Aim,
    pub launch_tick: u64,
    distance: f64,
}

impl Flight {
    pub(super) fn new(aim: Aim, launch_tick: u64) -> Self {
        Self {
            aim,
            launch_tick,
            distance: 0.0,
        }
    }

    pub(super) fn position(self) -> Vec3 {
        self.aim.origin + self.aim.direction * self.distance as f32
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectileSnapshot {
    pub launch_tick: u64,
    pub position: [f32; 3],
    pub direction: [f32; 3],
}

impl From<Flight> for ProjectileSnapshot {
    fn from(flight: Flight) -> Self {
        Self {
            launch_tick: flight.launch_tick,
            position: flight.position().to_array(),
            direction: flight.aim.direction.to_array(),
        }
    }
}

impl Trial {
    pub(super) fn advance_flights(
        &mut self,
        tick: u64,
        world: &PhysicsWorld3d,
        runtime: &mut Runtime,
    ) -> Result<()> {
        let TrialDelivery::Projectile { speed } = self.config.delivery else {
            return Ok(());
        };
        let Targeting::Ray { range } = self.targeting() else {
            unreachable!("validated pulse targeting");
        };
        let mut index = 0;
        while self.active() && index < self.flights.len() {
            let mut flight = self.flights[index];
            let from = flight.position();
            let direction = flight.aim.direction;
            let age = (tick - flight.launch_tick) as f64;
            let progress = if age >= flight_ticks(range, speed) {
                f64::from(range)
            } else {
                distance_per_tick(speed) * age
            };
            let distance = (progress - flight.distance) as f32;
            if distance <= 0.0 {
                index += 1;
                continue;
            }
            let terrain = world.raycast_solids(from, direction, distance, ALL_COLLIDERS)?;
            self.collect_candidates();
            resolve_targets(
                AbilityConfig {
                    targeting: Targeting::Ray { range: distance },
                    ..self.config.ability
                },
                self.player,
                from,
                direction,
                &self.candidates,
                |segment| {
                    Ok::<_, PhysicsError>(
                        terrain.is_some_and(|hit| hit.distance <= segment.distance),
                    )
                },
                &mut self.resolved,
            )?;
            if terrain.is_some_and(|hit| hit.distance == 0.0) {
                self.resolved.clear();
            }
            flight.distance = progress;
            if terrain.is_none() && self.resolved.is_empty() && progress < f64::from(range) {
                self.flights[index] = flight;
                index += 1;
                continue;
            }
            let endpoint = self.resolved.first().map_or_else(
                || terrain.map_or_else(|| flight.position(), |hit| from + direction * hit.distance),
                |hit| hit.position,
            );
            let last_hit = self.apply_resolved_hits(runtime)?;
            self.pulse = Some(Pulse {
                aim: flight.aim,
                endpoint: Some(endpoint),
                tick,
                last_hit,
            });
            self.flights.remove(index);
        }
        Ok(())
    }
}
