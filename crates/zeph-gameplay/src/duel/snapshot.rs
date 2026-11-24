use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};

use super::{
    Duel, DuelAttackPhase, DuelBox, DuelError, DuelFighter, DuelInput, DuelOutcome, DuelRules,
    neutral_facings, round_outcome,
};

pub const DUEL_SNAPSHOT_VERSION: u32 = 1;
pub const DUEL_HISTORY_CAPACITY: usize = 32;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelInputFrame {
    pub tick: u64,
    pub inputs: [DuelInput; 2],
    pub reset: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelSnapshot {
    pub version: u32,
    pub rules: DuelRules,
    pub outcome: DuelOutcome,
    pub tick: u64,
    pub round_tick: u32,
    pub hitstop: u8,
    pub frozen_hitboxes: [Option<DuelBox>; 2],
    pub fighters: [DuelFighter; 2],
    #[serde(deserialize_with = "bounded_history")]
    pub history: Vec<DuelInputFrame>,
}

impl DuelSnapshot {
    pub(super) fn validate(&self, rules: DuelRules) -> Result<(), DuelError> {
        if self.version != DUEL_SNAPSHOT_VERSION {
            return Err(DuelError::SnapshotVersion(self.version));
        }
        if self.rules != rules {
            return Err(DuelError::SnapshotRules);
        }
        self.validate_history()?;
        if self.round_tick > rules.round_ticks
            || u64::from(self.round_tick) > self.tick
            || self.hitstop > rules.strike.hitstop
            || self.outcome != round_outcome(self.fighters, self.round_tick, rules.round_ticks)
        {
            return Err(DuelError::SnapshotState("round"));
        }
        let limit = rules.center_limit() as u32;
        if self.fighters[0].x.abs_diff(self.fighters[1].x) < rules.push_gap() as u32 {
            return Err(DuelError::SnapshotState("push overlap"));
        }
        for (fighter, neutral) in self
            .fighters
            .into_iter()
            .zip(neutral_facings(self.fighters))
        {
            if fighter.x.unsigned_abs() > limit
                || !matches!(fighter.facing, -1 | 1)
                || (fighter.attack.is_none() && fighter.facing != neutral)
                || fighter.health > rules.max_health
                || (fighter.health != 0
                    && !(rules.max_health - fighter.health).is_multiple_of(rules.strike.damage))
                || fighter.hitstun > rules.strike.hitstun
                || (fighter.hitstun > 0 && fighter.health == rules.max_health)
            {
                return Err(DuelError::SnapshotState("fighter"));
            }
            if let Some(attack) = fighter.attack {
                let phase = rules.strike.phase(attack.frame);
                if phase.is_none()
                    || u32::from(attack.frame) >= self.round_tick
                    || (attack.connected && phase == Some(DuelAttackPhase::Startup))
                    || fighter.health == 0
                    || fighter.hitstun > 0
                {
                    return Err(DuelError::SnapshotState("attack"));
                }
            }
            if let Some(until) = fighter.buffered_until
                && (self.outcome != DuelOutcome::Running
                    || until <= self.round_tick
                    || until > self.round_tick + u32::from(rules.input_buffer_ticks))
            {
                return Err(DuelError::SnapshotState("input buffer"));
            }
        }
        self.validate_frozen_hitboxes()?;
        self.validate_reachable_suffix()
    }

    fn validate_frozen_hitboxes(&self) -> Result<(), DuelError> {
        if (self.hitstop > 0) != self.frozen_hitboxes.iter().any(Option::is_some) {
            return Err(DuelError::SnapshotState("frozen hitboxes"));
        }
        for (box_at_contact, fighter) in self.frozen_hitboxes.into_iter().zip(self.fighters) {
            if let Some(hitbox) = box_at_contact
                && ![-1, 1].into_iter().any(|facing| {
                    hitbox
                        == self
                            .rules
                            .strike
                            .hitbox
                            .at(DuelFighter { facing, ..fighter })
                })
            {
                return Err(DuelError::SnapshotState("frozen hitboxes"));
            }
        }
        Ok(())
    }

    fn validate_history(&self) -> Result<(), DuelError> {
        let expected = self.tick.min(DUEL_HISTORY_CAPACITY as u64);
        if self.history.len() as u64 != expected
            || (self.tick - expected + 1..=self.tick)
                .zip(&self.history)
                .any(|(tick, frame)| tick != frame.tick)
        {
            return Err(DuelError::SnapshotState("input history"));
        }
        Ok(())
    }

    fn validate_reachable_suffix(&self) -> Result<(), DuelError> {
        let reset = self.history.iter().rposition(|frame| frame.reset);
        let suffix = if let Some(reset) = reset {
            &self.history[reset..]
        } else if self.tick <= DUEL_HISTORY_CAPACITY as u64 {
            &self.history[..]
        } else if self.round_tick == 0 {
            return Err(DuelError::SnapshotState("round start"));
        } else {
            return Ok(());
        };
        let mut replay = Duel::new(self.rules)?;
        replay.tick = suffix.first().map_or(0, |frame| frame.tick - 1);
        for frame in suffix {
            replay.step(frame.inputs, frame.reset)?;
        }
        if replay.round_tick != self.round_tick
            || replay.outcome != self.outcome
            || replay.hitstop != self.hitstop
            || replay.frozen_hitboxes != self.frozen_hitboxes
            || replay.fighters != self.fighters
        {
            return Err(DuelError::SnapshotState("input replay"));
        }
        Ok(())
    }
}

fn bounded_history<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<DuelInputFrame>, D::Error> {
    struct HistoryVisitor;

    impl<'de> Visitor<'de> for HistoryVisitor {
        type Value = Vec<DuelInputFrame>;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(out, "at most {DUEL_HISTORY_CAPACITY} duel input frames")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut frames =
                Vec::with_capacity(seq.size_hint().unwrap_or(0).min(DUEL_HISTORY_CAPACITY));
            while let Some(frame) = seq.next_element()? {
                if frames.len() == DUEL_HISTORY_CAPACITY {
                    return Err(de::Error::invalid_length(frames.len() + 1, &self));
                }
                frames.push(frame);
            }
            Ok(frames)
        }
    }

    deserializer.deserialize_seq(HistoryVisitor)
}
