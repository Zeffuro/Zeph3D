use std::fmt;

use serde::{Deserialize, Serialize};

use super::DuelFighter;

const MAX_STAGE_UNITS: i32 = 1_000_000;
const MAX_ROUND_TICKS: u32 = 216_000;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelBox {
    pub x: i32,
    pub y: i32,
    pub half_width: u16,
    pub half_height: u16,
}

impl DuelBox {
    fn is_supported(self) -> bool {
        self.half_width > 0
            && self.half_height > 0
            && self.x.unsigned_abs() <= (MAX_STAGE_UNITS - i32::from(self.half_width)) as u32
            && (i32::from(self.half_height)..=MAX_STAGE_UNITS - i32::from(self.half_height))
                .contains(&self.y)
    }

    pub(super) fn at(mut self, fighter: DuelFighter) -> Self {
        self.x = fighter.x + self.x * i32::from(fighter.facing);
        self
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        self.x.abs_diff(other.x) < u32::from(self.half_width) + u32::from(other.half_width)
            && self.y.abs_diff(other.y) < u32::from(self.half_height) + u32::from(other.half_height)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DuelAttackPhase {
    Startup,
    Active,
    Recovery,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelStrike {
    pub startup: u8,
    pub active: u8,
    pub recovery: u8,
    pub hitstop: u8,
    pub hitstun: u8,
    pub damage: u16,
    pub hitbox: DuelBox,
}

impl DuelStrike {
    pub fn phase(self, frame: u16) -> Option<DuelAttackPhase> {
        let startup_end = u16::from(self.startup);
        let active_end = startup_end + u16::from(self.active);
        if frame < startup_end {
            Some(DuelAttackPhase::Startup)
        } else if frame < active_end {
            Some(DuelAttackPhase::Active)
        } else if frame < active_end + u16::from(self.recovery) {
            Some(DuelAttackPhase::Recovery)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelRules {
    pub max_health: u16,
    pub arena_half_width: i32,
    pub spawn_distance: i32,
    pub walk_speed: i32,
    pub push_half_width: u16,
    pub hurtbox: DuelBox,
    pub input_buffer_ticks: u8,
    pub round_ticks: u32,
    pub strike: DuelStrike,
}

impl DuelRules {
    pub fn validate(&self) -> Result<(), DuelError> {
        if !(1..=MAX_STAGE_UNITS).contains(&self.arena_half_width) {
            return Err(DuelError::Setting("arena_half_width"));
        }
        for (field, valid) in [
            ("max_health", self.max_health > 0),
            ("push_half_width", self.push_half_width > 0),
            (
                "spawn_distance",
                (i32::from(self.push_half_width)..=self.center_limit())
                    .contains(&self.spawn_distance),
            ),
            (
                "walk_speed",
                (0..=self.arena_half_width).contains(&self.walk_speed),
            ),
            (
                "round_ticks",
                (1..=MAX_ROUND_TICKS).contains(&self.round_ticks),
            ),
            ("hurtbox", self.hurtbox.is_supported()),
            ("strike.active", self.strike.active > 0),
            ("strike.damage", self.strike.damage > 0),
            (
                "strike.hitbox",
                self.strike.hitbox.x > 0 && self.strike.hitbox.is_supported(),
            ),
        ] {
            if !valid {
                return Err(DuelError::Setting(field));
            }
        }
        Ok(())
    }

    pub(super) fn center_limit(self) -> i32 {
        self.arena_half_width - i32::from(self.push_half_width)
    }

    pub(super) fn push_gap(self) -> i32 {
        i32::from(self.push_half_width) * 2
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DuelError {
    Setting(&'static str),
    SnapshotVersion(u32),
    SnapshotRules,
    SnapshotState(&'static str),
    TickOverflow,
}

impl fmt::Display for DuelError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setting(field) => write!(out, "invalid duel setting: {field}"),
            Self::SnapshotVersion(version) => {
                write!(out, "unsupported duel snapshot version {version}")
            }
            Self::SnapshotRules => write!(out, "duel snapshot rules differ from the current rules"),
            Self::SnapshotState(field) => write!(out, "invalid duel snapshot field: {field}"),
            Self::TickOverflow => write!(out, "duel tick counter exhausted"),
        }
    }
}

impl std::error::Error for DuelError {}
