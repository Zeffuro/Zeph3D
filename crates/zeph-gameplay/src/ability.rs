use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AbilityConfig {
    pub targeting: Targeting,
    pub damage: u16,
    pub cooldown_ticks: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Targeting {
    Ray { range: f32 },
    Burst { radius: f32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AbilityError {
    Setting(&'static str),
    InvalidSource,
    InvalidPose,
    DuplicateId(u32),
}

impl fmt::Display for AbilityError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setting(field) => write!(out, "invalid ability setting: {field}"),
            Self::InvalidSource => write!(out, "expected a nonzero ability source ID"),
            Self::InvalidPose => write!(out, "invalid ability origin or direction"),
            Self::DuplicateId(id) => write!(out, "duplicate ability target ID: {id}"),
        }
    }
}

impl std::error::Error for AbilityError {}

#[derive(Debug, Eq, PartialEq)]
pub enum ResolveError<E> {
    Input(AbilityError),
    Obstruction(E),
}

impl<E: fmt::Display> fmt::Display for ResolveError<E> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(error) => error.fmt(out),
            Self::Obstruction(error) => write!(out, "ability obstruction query failed: {error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for ResolveError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(error) => Some(error),
            Self::Obstruction(error) => Some(error),
        }
    }
}

impl<E> From<AbilityError> for ResolveError<E> {
    fn from(error: AbilityError) -> Self {
        Self::Input(error)
    }
}

impl AbilityConfig {
    pub fn validate(&self) -> Result<(), AbilityError> {
        let (field, extent) = match self.targeting {
            Targeting::Ray { range } => ("range", range),
            Targeting::Burst { radius } => ("radius", radius),
        };
        setting(field, extent.is_finite() && extent > 0.0)?;
        setting("damage", self.damage > 0)?;
        setting("cooldown_ticks", self.cooldown_ticks > 0)
    }
}

fn setting(field: &'static str, valid: bool) -> Result<(), AbilityError> {
    if valid {
        Ok(())
    } else {
        Err(AbilityError::Setting(field))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AbilityClock {
    cooldown_ticks: u32,
    last_used: Option<u64>,
}

impl AbilityClock {
    pub fn new(cooldown_ticks: u32) -> Result<Self, AbilityError> {
        setting("cooldown_ticks", cooldown_ticks > 0)?;
        Ok(Self {
            cooldown_ticks,
            last_used: None,
        })
    }

    pub fn try_use(&mut self, tick: u64) -> bool {
        if self.remaining(tick) != 0 {
            return false;
        }
        self.last_used = Some(tick);
        true
    }

    pub fn remaining(&self, tick: u64) -> u32 {
        self.last_used.map_or(0, |last_used| {
            u64::from(self.cooldown_ticks).saturating_sub(tick.saturating_sub(last_used)) as u32
        })
    }

    pub fn reset(&mut self) {
        self.last_used = None;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Combatant {
    pub id: u32,
    pub team: u8,
}

impl Combatant {
    fn can_damage(self, recipient: Self) -> bool {
        self.id != 0 && recipient.id != 0 && self.id != recipient.id && self.team != recipient.team
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DamageRequest {
    pub source: Combatant,
    pub recipient: Combatant,
    pub amount: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Health {
    current: u16,
    maximum: u16,
}

impl Health {
    pub fn new(max: u16) -> Result<Self, AbilityError> {
        setting("maximum health", max > 0)?;
        Ok(Self {
            current: max,
            maximum: max,
        })
    }

    pub fn current(&self) -> u16 {
        self.current
    }

    pub fn maximum(&self) -> u16 {
        self.maximum
    }

    pub fn alive(&self) -> bool {
        self.current > 0
    }

    pub fn reset(&mut self) {
        self.current = self.maximum;
    }

    pub fn apply(&mut self, recipient: Combatant, request: DamageRequest) -> bool {
        if recipient != request.recipient
            || !request.source.can_damage(recipient)
            || !self.alive()
            || request.amount == 0
        {
            return false;
        }
        self.current = self.current.saturating_sub(request.amount);
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AbilityTarget {
    pub combatant: Combatant,
    pub position: Vec3,
    pub radius: f32,
    pub alive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AbilitySegment {
    pub origin: Vec3,
    pub direction: Vec3,
    pub distance: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AbilityHit {
    pub request: DamageRequest,
    pub distance: f32,
    pub position: Vec3,
}

/// Clears and refills the caller's hit buffer. A zero-length segment is unobstructed.
pub fn resolve_targets<E>(
    config: AbilityConfig,
    source: Combatant,
    origin: Vec3,
    direction: Vec3,
    targets: &[AbilityTarget],
    mut obstruction: impl FnMut(AbilitySegment) -> Result<bool, E>,
    output: &mut Vec<AbilityHit>,
) -> Result<(), ResolveError<E>> {
    output.clear();
    config.validate()?;
    if source.id == 0 {
        return Err(AbilityError::InvalidSource.into());
    }
    if !origin.is_finite() || !direction.is_finite() {
        return Err(AbilityError::InvalidPose.into());
    }
    let direction = direction.as_dvec3().normalize_or_zero();
    if matches!(config.targeting, Targeting::Ray { .. }) && direction == DVec3::ZERO {
        return Err(AbilityError::InvalidPose.into());
    }
    check_unique_ids(targets)?;

    let origin64 = origin.as_dvec3();
    let eligible = targets.iter().filter(|target| {
        target.alive
            && source.can_damage(target.combatant)
            && target.position.is_finite()
            && target.radius.is_finite()
            && target.radius > 0.0
    });
    let hit = |recipient, distance, position| AbilityHit {
        request: DamageRequest {
            source,
            recipient,
            amount: config.damage,
        },
        distance,
        position,
    };
    match config.targeting {
        Targeting::Ray { range } => {
            let nearest = eligible
                .filter_map(|target| {
                    let offset = target.position.as_dvec3() - origin64;
                    let distance = sphere_entry(offset, direction, f64::from(target.radius))?;
                    (distance <= f64::from(range)).then_some((distance, target.combatant))
                })
                .min_by(|(left_distance, left), (right_distance, right)| {
                    left_distance
                        .total_cmp(right_distance)
                        .then(left.id.cmp(&right.id))
                });
            if let Some((distance, recipient)) = nearest {
                let position = (origin64 + direction * distance).as_vec3();
                let segment = AbilitySegment {
                    origin,
                    direction: direction.as_vec3(),
                    distance: distance as f32,
                };
                if position.is_finite()
                    && (distance == 0.0
                        || !obstruction(segment).map_err(ResolveError::Obstruction)?)
                {
                    output.push(hit(recipient, segment.distance, position));
                }
            }
        }
        Targeting::Burst { radius } => {
            for target in eligible {
                let offset = target.position.as_dvec3() - origin64;
                let distance = offset.length();
                if distance > f64::from(radius) {
                    continue;
                }
                let segment = AbilitySegment {
                    origin,
                    direction: offset.normalize_or_zero().as_vec3(),
                    distance: distance as f32,
                };
                let blocked = if distance == 0.0 {
                    false
                } else {
                    match obstruction(segment) {
                        Ok(blocked) => blocked,
                        Err(error) => {
                            output.clear();
                            return Err(ResolveError::Obstruction(error));
                        }
                    }
                };
                if !blocked {
                    output.push(hit(target.combatant, segment.distance, target.position));
                }
            }
            output.sort_unstable_by_key(|hit| hit.request.recipient.id);
        }
    }
    Ok(())
}

fn sphere_entry(offset: DVec3, direction: DVec3, radius: f64) -> Option<f64> {
    let radius_squared = radius * radius;
    let offset_squared = offset.length_squared();
    if offset_squared <= radius_squared {
        return Some(0.0);
    }
    let projection = offset.dot(direction);
    let discriminant = radius_squared - offset.cross(direction).length_squared();
    if projection < 0.0 || discriminant < 0.0 {
        return None;
    }
    // This form avoids cancellation for origins just outside a large sphere.
    Some((offset_squared - radius_squared) / (projection + discriminant.sqrt()))
}

fn check_unique_ids(targets: &[AbilityTarget]) -> Result<(), AbilityError> {
    for (index, pair) in targets.windows(2).enumerate() {
        let previous = pair[0].combatant.id;
        let next = pair[1].combatant.id;
        if previous == next {
            return Err(AbilityError::DuplicateId(next));
        }
        if previous > next {
            for (index, target) in targets.iter().enumerate().skip(index + 1) {
                let id = target.combatant.id;
                if targets[..index]
                    .iter()
                    .any(|other| other.combatant.id == id)
                {
                    return Err(AbilityError::DuplicateId(id));
                }
            }
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
