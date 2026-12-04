use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use zeph_gameplay::ability::{
    AbilityClock, AbilityConfig, AbilityHit, AbilityTarget, Combatant, DamageRequest, Health,
    Targeting, resolve_targets,
};
use zeph_physics::{MotorConfig3d, MotorShape3d, PhysicsError, PhysicsWorld3d};
use zeph_scene::{EntityId, Runtime};

use super::{ALL_COLLIDERS, EntityScene, feet, root};

mod projectile;
use projectile::Flight;
pub use projectile::{ProjectileSnapshot, TrialDelivery};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrialSettings {
    pub ability: AbilityConfig,
    #[serde(default, skip_serializing_if = "TrialDelivery::is_immediate")]
    pub delivery: TrialDelivery,
    pub team: u8,
    pub health: u16,
    pub targets: Vec<TrialTargetSettings>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrialTargetSettings {
    pub entity: String,
    pub team: u8,
    pub health: u16,
    pub radius: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact: Option<TrialContactSettings>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrialContactSettings {
    pub damage: u16,
    pub cooldown_ticks: u16,
}

impl TrialSettings {
    pub(super) fn validate<'a>(
        &'a self,
        scene: &EntityScene,
        mut occupied: HashSet<&'a str>,
    ) -> Result<()> {
        self.ability.validate()?;
        self.delivery.capacity(self.ability)?;
        Health::new(self.health).context("invalid trial player health")?;
        ensure!(
            self.targets.len() <= scene.entities.len(),
            "too many trial targets"
        );
        ensure!(
            self.targets.iter().any(|target| target.team != self.team),
            "trial needs at least one hostile target"
        );
        for target in &self.targets {
            root(scene, &target.entity)?;
            ensure!(
                occupied.insert(&target.entity),
                "trial target {:?} must be a separate entity",
                target.entity
            );
            Health::new(target.health)
                .with_context(|| format!("invalid health for trial target {:?}", target.entity))?;
            ensure!(
                target.radius.is_finite() && target.radius > 0.0,
                "trial target {:?} radius must be positive and finite",
                target.entity
            );
            if let Some(contact) = target.contact {
                ensure!(
                    contact.damage > 0 && contact.cooldown_ticks > 0,
                    "trial target {:?} contact needs positive damage and cooldown",
                    target.entity
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct TrialSummary {
    pub health: u16,
    pub hostile_remaining: usize,
    pub won: bool,
    pub lost: bool,
    pub cooldown_remaining: u32,
}

#[derive(Debug, Serialize)]
pub struct TrialSnapshot<'a> {
    pub config: &'a TrialSettings,
    #[serde(flatten)]
    pub summary: TrialSummary,
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub activations: u64,
    pub hits: u64,
    pub restarts: u64,
    pub last_activation_tick: Option<u64>,
    pub last_hit: Option<&'a str>,
    pub last_endpoint: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_impact_tick: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projectiles: Vec<ProjectileSnapshot>,
    pub targets: Vec<TrialTargetSnapshot<'a>>,
}

#[derive(Debug, Serialize)]
pub struct TrialTargetSnapshot<'a> {
    pub entity: &'a str,
    pub health: u16,
    pub alive: bool,
}

pub(super) struct Trial {
    config: TrialSettings,
    player: Combatant,
    health: Health,
    clock: AbilityClock,
    targets: Vec<Target>,
    candidates: Vec<AbilityTarget>,
    resolved: Vec<AbilityHit>,
    hostile_remaining: usize,
    activations: u64,
    hits: u64,
    restarts: u64,
    last_activation_tick: Option<u64>,
    pulse: Option<Pulse>,
    flights: Vec<Flight>,
    flight_capacity: usize,
}

struct Target {
    entity: EntityId,
    position: Vec3,
    health: Health,
    contact_clock: Option<AbilityClock>,
}

#[derive(Clone, Copy)]
pub(super) struct Aim {
    pub origin: Vec3,
    pub direction: Vec3,
}

#[derive(Clone, Copy)]
pub(super) struct Pulse {
    pub aim: Aim,
    pub endpoint: Option<Vec3>,
    tick: u64,
    last_hit: Option<usize>,
}

impl Trial {
    pub(super) fn new(
        config: &TrialSettings,
        scene: &EntityScene,
        handle_for: impl Fn(&str) -> Result<EntityId>,
    ) -> Result<Self> {
        let targets = config
            .targets
            .iter()
            .map(|target| {
                Ok(Target {
                    entity: handle_for(&target.entity)?,
                    position: feet(root(scene, &target.entity)?),
                    health: Health::new(target.health)?,
                    contact_clock: target
                        .contact
                        .map(|contact| AbilityClock::new(u32::from(contact.cooldown_ticks)))
                        .transpose()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let flight_capacity = config.delivery.capacity(config.ability)?;
        Ok(Self {
            config: config.clone(),
            player: Combatant {
                id: u32::MAX,
                team: config.team,
            },
            health: Health::new(config.health)?,
            clock: AbilityClock::new(config.ability.cooldown_ticks)?,
            candidates: Vec::with_capacity(targets.len()),
            resolved: Vec::with_capacity(targets.len()),
            targets,
            hostile_remaining: hostile_count(config),
            activations: 0,
            hits: 0,
            restarts: 0,
            last_activation_tick: None,
            pulse: None,
            flights: Vec::with_capacity(flight_capacity),
            flight_capacity,
        })
    }

    pub(super) fn active(&self) -> bool {
        self.hostile_remaining != 0 && self.health.alive()
    }

    pub(super) fn targeting(&self) -> Targeting {
        self.config.ability.targeting
    }

    pub(super) fn traveling(&self) -> bool {
        self.flight_capacity != 0
    }

    pub(super) fn flight_markers(&self) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        self.flights
            .iter()
            .map(|flight| (flight.position(), flight.aim.direction))
    }

    pub(super) fn recent_pulse(&self, tick: u64) -> Option<Pulse> {
        self.pulse.filter(|pulse| tick - pulse.tick < 8)
    }

    pub(super) fn summary(&self, tick: u64) -> TrialSummary {
        TrialSummary {
            health: self.health.current(),
            hostile_remaining: self.hostile_remaining,
            won: self.hostile_remaining == 0,
            lost: !self.health.alive(),
            cooldown_remaining: self.clock.remaining(tick),
        }
    }

    pub(super) fn snapshot(&self, tick: u64, aim: Aim) -> TrialSnapshot<'_> {
        TrialSnapshot {
            config: &self.config,
            summary: self.summary(tick),
            origin: aim.origin.to_array(),
            direction: aim.direction.to_array(),
            activations: self.activations,
            hits: self.hits,
            restarts: self.restarts,
            last_activation_tick: self.last_activation_tick,
            last_hit: self
                .pulse
                .and_then(|pulse| pulse.last_hit)
                .map(|index| self.config.targets[index].entity.as_str()),
            last_endpoint: self
                .pulse
                .and_then(|pulse| pulse.endpoint)
                .map(|point| point.to_array()),
            last_impact_tick: self
                .pulse
                .filter(|_| self.traveling())
                .map(|pulse| pulse.tick),
            projectiles: self
                .flights
                .iter()
                .copied()
                .map(ProjectileSnapshot::from)
                .collect(),
            targets: self
                .config
                .targets
                .iter()
                .zip(&self.targets)
                .map(|(spec, target)| TrialTargetSnapshot {
                    entity: &spec.entity,
                    health: target.health.current(),
                    alive: target.health.alive(),
                })
                .collect(),
        }
    }

    pub(super) fn restart(&mut self, runtime: &mut Runtime) -> Result<()> {
        for target in &mut self.targets {
            if !target.health.alive() {
                runtime.set_subtree_visible(target.entity, true)?;
            }
            target.health.reset();
            if let Some(clock) = &mut target.contact_clock {
                clock.reset();
            }
        }
        self.health.reset();
        self.clock.reset();
        self.hostile_remaining = hostile_count(&self.config);
        self.activations = 0;
        self.hits = 0;
        self.restarts = self.restarts.saturating_add(1);
        self.last_activation_tick = None;
        self.pulse = None;
        self.flights.clear();
        Ok(())
    }

    pub(super) fn step(
        &mut self,
        tick: u64,
        pressed: bool,
        aim: Aim,
        player_motor: MotorConfig3d,
        world: &PhysicsWorld3d,
        runtime: &mut Runtime,
    ) -> Result<()> {
        if self.traveling() {
            self.advance_flights(tick, world, runtime)?;
        }
        if self.active() && pressed && self.clock.remaining(tick) == 0 {
            if self.traveling() {
                ensure!(
                    self.flights.len() < self.flight_capacity,
                    "Traveling pulse limit reached"
                );
                self.flights.push(Flight::new(aim, tick));
            } else {
                self.activate(tick, aim, world, runtime)?;
            }
            let used = self.clock.try_use(tick);
            debug_assert!(used);
            self.last_activation_tick = Some(tick);
            self.activations = self.activations.saturating_add(1);
        }
        if self.active() {
            self.resolve_contact(tick, aim.origin, player_motor, world)?;
        }
        if !self.active() {
            self.flights.clear();
        }
        Ok(())
    }

    fn activate(
        &mut self,
        tick: u64,
        aim: Aim,
        world: &PhysicsWorld3d,
        runtime: &mut Runtime,
    ) -> Result<()> {
        let ray = if let Targeting::Ray { range } = self.targeting() {
            let terrain = world.raycast_solids(aim.origin, aim.direction, range, ALL_COLLIDERS)?;
            Some((range, terrain.map(|hit| hit.distance)))
        } else {
            None
        };
        self.collect_candidates();
        resolve_targets(
            self.config.ability,
            self.player,
            aim.origin,
            aim.direction,
            &self.candidates,
            |segment| match ray {
                Some((_, terrain)) => {
                    Ok(terrain.is_some_and(|distance| distance <= segment.distance))
                }
                None => terrain_blocks(world, segment.origin, segment.direction, segment.distance),
            },
            &mut self.resolved,
        )?;
        let last_hit = self.apply_resolved_hits(runtime)?;
        self.pulse = Some(Pulse {
            aim,
            endpoint: ray.map(|(range, terrain)| {
                self.resolved.first().map_or_else(
                    || aim.origin + aim.direction * terrain.unwrap_or(range),
                    |hit| hit.position,
                )
            }),
            tick,
            last_hit,
        });
        Ok(())
    }

    fn collect_candidates(&mut self) {
        self.candidates.clear();
        self.candidates.extend(
            self.targets
                .iter()
                .zip(&self.config.targets)
                .enumerate()
                .map(|(index, (target, spec))| AbilityTarget {
                    combatant: combatant(index, spec.team),
                    position: target.position,
                    radius: spec.radius,
                    alive: target.health.alive(),
                }),
        );
    }

    fn apply_resolved_hits(&mut self, runtime: &mut Runtime) -> Result<Option<usize>> {
        let mut last_hit = None;
        for hit in &self.resolved {
            let index = hit.request.recipient.id as usize - 1;
            let target = &mut self.targets[index];
            if target
                .health
                .apply(self.candidates[index].combatant, hit.request)
            {
                self.hits = self.hits.saturating_add(1);
                last_hit = Some(index);
                if !target.health.alive() {
                    runtime.set_subtree_visible(target.entity, false)?;
                    self.hostile_remaining -= 1;
                }
            }
        }
        Ok(last_hit)
    }

    fn resolve_contact(
        &mut self,
        tick: u64,
        center: Vec3,
        motor: MotorConfig3d,
        world: &PhysicsWorld3d,
    ) -> Result<()> {
        for (index, (target, spec)) in self
            .targets
            .iter_mut()
            .zip(&self.config.targets)
            .enumerate()
        {
            let Some((clock, contact)) = target.contact_clock.as_mut().zip(spec.contact) else {
                continue;
            };
            if spec.team == self.config.team || !target.health.alive() || clock.remaining(tick) != 0
            {
                continue;
            }
            let (origin, radius) = match motor.shape {
                MotorShape3d::Capsule => {
                    let half_axis = motor.height * 0.5 - motor.radius;
                    let offset = (target.position.y - center.y).clamp(-half_axis, half_axis);
                    (center + Vec3::Y * offset, motor.radius)
                }
                MotorShape3d::Box { width, depth } => {
                    let half = Vec3::new(width, motor.height, depth) * 0.5;
                    (target.position.clamp(center - half, center + half), 0.0)
                }
            };
            let delta = target.position - origin;
            let distance = delta.length();
            if distance > spec.radius + radius || terrain_blocks(world, origin, delta, distance)? {
                continue;
            }
            clock.try_use(tick);
            self.health.apply(
                self.player,
                DamageRequest {
                    source: combatant(index, spec.team),
                    recipient: self.player,
                    amount: contact.damage,
                },
            );
            if !self.health.alive() {
                break;
            }
        }
        Ok(())
    }
}

fn combatant(index: usize, team: u8) -> Combatant {
    Combatant {
        id: index as u32 + 1,
        team,
    }
}

fn hostile_count(config: &TrialSettings) -> usize {
    config
        .targets
        .iter()
        .filter(|target| target.team != config.team)
        .count()
}

fn terrain_blocks(
    world: &PhysicsWorld3d,
    origin: Vec3,
    direction: Vec3,
    distance: f32,
) -> Result<bool, PhysicsError> {
    Ok(distance > 1e-4
        && world
            .raycast_solids(origin, direction, distance - 1e-4, ALL_COLLIDERS)?
            .is_some())
}

#[cfg(test)]
mod tests;
