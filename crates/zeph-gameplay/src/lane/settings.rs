use std::{collections::HashMap, fmt};

use serde::{Deserialize, Serialize};

use crate::{
    ability::{AbilityConfig, AbilityError, Targeting},
    navigation::{Cell, Grid, MAX_CELLS},
};

pub const MAX_LANE_RANGE_CELLS: u16 = 16;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaneSettings {
    pub hero: String,
    pub hero_health: u16,
    pub ability: AbilityConfig,
    pub energy: u16,
    pub ability_cost: u16,
    pub energy_regen_ticks: u16,
    pub vision_cells: u16,
    pub objective: String,
    pub objective_health: u16,
    pub wave_interval_ticks: u16,
    pub attack_range_cells: u16,
    pub attack_damage: u16,
    pub attack_cooldown_ticks: u16,
    pub unit_health: u16,
    pub allies: Vec<LaneUnitSettings>,
    pub enemies: Vec<LaneUnitSettings>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaneUnitSettings {
    pub unit: String,
    pub goal: Cell,
}

#[derive(Debug, Eq, PartialEq)]
pub enum LaneError {
    Setting(&'static str),
    UnknownUnit(String),
    DuplicateUnit(String),
    UnassignedUnit(String),
    InvalidGoal { unit: String, goal: Cell },
    GridDimensions,
    PoseCount { expected: usize, actual: usize },
    InvalidPosition(usize),
    TickOverflow,
    Ability(AbilityError),
}

impl fmt::Display for LaneError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setting(field) => write!(out, "invalid lane setting: {field}"),
            Self::UnknownUnit(id) => write!(out, "unknown lane navigation unit {id:?}"),
            Self::DuplicateUnit(id) => write!(out, "duplicate lane unit {id:?}"),
            Self::UnassignedUnit(id) => write!(out, "missing lane role for {id:?}"),
            Self::InvalidGoal { unit, goal } => {
                write!(
                    out,
                    "lane goal ({}, {}) for {unit:?} must be open",
                    goal.x, goal.z
                )
            }
            Self::GridDimensions => write!(out, "lane grid dimensions changed"),
            Self::PoseCount { expected, actual } => {
                write!(out, "expected {expected} lane poses, received {actual}")
            }
            Self::InvalidPosition(index) => write!(out, "invalid position for lane unit {index}"),
            Self::TickOverflow => write!(out, "lane tick counter exhausted"),
            Self::Ability(error) => error.fmt(out),
        }
    }
}

impl std::error::Error for LaneError {}

impl From<AbilityError> for LaneError {
    fn from(error: AbilityError) -> Self {
        Self::Ability(error)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Role {
    Hero,
    Objective,
    Ally(Cell),
    Enemy(Cell),
}

impl Role {
    pub(super) fn team(self) -> u8 {
        match self {
            Self::Hero | Self::Ally(_) => 1,
            Self::Objective | Self::Enemy(_) => 2,
        }
    }

    pub(super) fn goal(self) -> Option<Cell> {
        match self {
            Self::Ally(goal) | Self::Enemy(goal) => Some(goal),
            Self::Hero | Self::Objective => None,
        }
    }
}

pub(super) struct Roster {
    pub(super) hero: usize,
    pub(super) objective: usize,
    pub(super) roles: Vec<Role>,
}

impl LaneSettings {
    pub fn validate(&self, ids: &[&str], grid: &Grid, cell_size: f32) -> Result<(), LaneError> {
        self.bind(ids, grid, cell_size).map(|_| ())
    }

    pub(super) fn bind(
        &self,
        ids: &[&str],
        grid: &Grid,
        cell_size: f32,
    ) -> Result<Roster, LaneError> {
        self.ability.validate()?;
        for (field, valid) in [
            ("cell_size", cell_size.is_finite() && cell_size > 0.0),
            ("hero_health", self.hero_health > 0),
            ("objective_health", self.objective_health > 0),
            ("unit_health", self.unit_health > 0),
            ("energy", self.energy > 0),
            (
                "ability_cost",
                (1..=self.energy).contains(&self.ability_cost),
            ),
            ("energy_regen_ticks", self.energy_regen_ticks > 0),
            (
                "vision_cells",
                (1..=MAX_LANE_RANGE_CELLS).contains(&self.vision_cells),
            ),
            ("wave_interval_ticks", self.wave_interval_ticks > 0),
            (
                "attack_range_cells",
                (1..=MAX_LANE_RANGE_CELLS).contains(&self.attack_range_cells),
            ),
            ("attack_damage", self.attack_damage > 0),
            ("attack_cooldown_ticks", self.attack_cooldown_ticks > 0),
            ("allies", !self.allies.is_empty()),
            ("enemies", !self.enemies.is_empty()),
            (
                "roster size",
                ids.len() <= grid.cell_count() && ids.len() <= MAX_CELLS,
            ),
            (
                "ability targeting",
                matches!(self.ability.targeting, Targeting::Burst { radius }
                if f64::from(radius) <= f64::from(cell_size) * f64::from(MAX_LANE_RANGE_CELLS)),
            ),
        ] {
            if !valid {
                return Err(LaneError::Setting(field));
            }
        }

        let mut indexes = HashMap::with_capacity(ids.len());
        for (index, &id) in ids.iter().enumerate() {
            if id.is_empty() {
                return Err(LaneError::Setting("unit ID"));
            }
            if indexes.insert(id, index).is_some() {
                return Err(LaneError::DuplicateUnit(id.to_owned()));
            }
        }
        let mut roles = vec![None; ids.len()];
        let mut assign = |id: &str, role: Role| {
            let index = *indexes
                .get(id)
                .ok_or_else(|| LaneError::UnknownUnit(id.to_owned()))?;
            if roles[index].replace(role).is_some() {
                return Err(LaneError::DuplicateUnit(id.to_owned()));
            }
            Ok(index)
        };
        let hero = assign(&self.hero, Role::Hero)?;
        let objective = assign(&self.objective, Role::Objective)?;
        for (units, role) in [
            (&self.allies, Role::Ally as fn(Cell) -> Role),
            (&self.enemies, Role::Enemy),
        ] {
            for unit in units {
                assign(&unit.unit, role(unit.goal))?;
                if !grid.is_open(unit.goal) {
                    return Err(LaneError::InvalidGoal {
                        unit: unit.unit.clone(),
                        goal: unit.goal,
                    });
                }
            }
        }
        let roles = roles
            .into_iter()
            .zip(ids)
            .map(|(role, id)| role.ok_or_else(|| LaneError::UnassignedUnit((*id).to_owned())))
            .collect::<Result<_, _>>()?;
        Ok(Roster {
            hero,
            objective,
            roles,
        })
    }
}
