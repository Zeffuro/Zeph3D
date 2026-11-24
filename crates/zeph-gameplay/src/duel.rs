mod settings;
mod snapshot;

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

pub use settings::{DuelAttackPhase, DuelBox, DuelError, DuelRules, DuelStrike};
pub use snapshot::{DUEL_HISTORY_CAPACITY, DUEL_SNAPSHOT_VERSION, DuelInputFrame, DuelSnapshot};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelInput {
    pub left: bool,
    pub right: bool,
    pub attack_pressed: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DuelOutcome {
    Running,
    PlayerOne,
    PlayerTwo,
    Draw,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelAttack {
    pub frame: u16,
    pub connected: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelFighter {
    pub x: i32,
    pub facing: i8,
    pub health: u16,
    pub hitstun: u8,
    pub attack: Option<DuelAttack>,
    pub buffered_until: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelBoxes {
    pub push: DuelBox,
    pub hurt: DuelBox,
    pub hit: Option<DuelBox>,
}

pub struct Duel {
    rules: DuelRules,
    outcome: DuelOutcome,
    tick: u64,
    round_tick: u32,
    hitstop: u8,
    frozen_hitboxes: [Option<DuelBox>; 2],
    fighters: [DuelFighter; 2],
    history: VecDeque<DuelInputFrame>,
}

impl Duel {
    pub fn new(rules: DuelRules) -> Result<Self, DuelError> {
        rules.validate()?;
        Ok(Self {
            fighters: starting_fighters(rules),
            rules,
            outcome: DuelOutcome::Running,
            tick: 0,
            round_tick: 0,
            hitstop: 0,
            frozen_hitboxes: [None; 2],
            history: VecDeque::with_capacity(DUEL_HISTORY_CAPACITY),
        })
    }

    pub fn step(&mut self, inputs: [DuelInput; 2], reset: bool) -> Result<(), DuelError> {
        self.tick = self.tick.checked_add(1).ok_or(DuelError::TickOverflow)?;
        if self.history.len() == DUEL_HISTORY_CAPACITY {
            self.history.pop_front();
        }
        self.history.push_back(DuelInputFrame {
            tick: self.tick,
            inputs,
            reset,
        });

        if reset {
            self.fighters = starting_fighters(self.rules);
            self.outcome = DuelOutcome::Running;
            self.round_tick = 0;
            self.hitstop = 0;
            self.frozen_hitboxes = [None; 2];
        } else if self.hitstop > 0 {
            if self.outcome == DuelOutcome::Running && self.rules.input_buffer_ticks != 0 {
                self.queue_attacks(inputs);
            }
            self.hitstop -= 1;
            if self.hitstop == 0 {
                self.frozen_hitboxes = [None; 2];
            }
        } else if self.outcome == DuelOutcome::Running {
            self.round_tick += 1;
            self.queue_attacks(inputs);
            self.advance_fighters(inputs);
            self.resolve_contacts();
            self.outcome = round_outcome(self.fighters, self.round_tick, self.rules.round_ticks);
            for fighter in &mut self.fighters {
                if self.outcome != DuelOutcome::Running
                    || fighter.buffered_until == Some(self.round_tick)
                {
                    fighter.buffered_until = None;
                }
            }
        }
        Ok(())
    }

    pub fn fighter(&self, player: usize) -> DuelFighter {
        self.fighters[player]
    }

    pub fn outcome(&self) -> DuelOutcome {
        self.outcome
    }

    pub fn round_tick(&self) -> u32 {
        self.round_tick
    }

    pub fn hitstop(&self) -> u8 {
        self.hitstop
    }

    pub fn status(&self) -> (DuelOutcome, u32, u32, u8) {
        (
            self.outcome,
            self.round_tick,
            self.rules.round_ticks,
            self.hitstop,
        )
    }

    pub fn history(&self) -> impl DoubleEndedIterator<Item = &DuelInputFrame> + ExactSizeIterator {
        self.history.iter()
    }

    pub fn boxes(&self, player: usize) -> DuelBoxes {
        let mut boxes = self.live_boxes(player);
        if self.hitstop > 0 {
            boxes.hit = self.frozen_hitboxes[player];
        }
        boxes
    }

    fn live_boxes(&self, player: usize) -> DuelBoxes {
        let fighter = self.fighters[player];
        let hurt = self.rules.hurtbox.at(fighter);
        DuelBoxes {
            push: DuelBox {
                x: fighter.x,
                half_width: self.rules.push_half_width,
                ..hurt
            },
            hurt,
            hit: fighter
                .attack
                .filter(|attack| {
                    self.rules.strike.phase(attack.frame) == Some(DuelAttackPhase::Active)
                })
                .map(|_| self.rules.strike.hitbox.at(fighter)),
        }
    }

    pub fn snapshot(&self) -> DuelSnapshot {
        DuelSnapshot {
            version: DUEL_SNAPSHOT_VERSION,
            rules: self.rules,
            outcome: self.outcome,
            tick: self.tick,
            round_tick: self.round_tick,
            hitstop: self.hitstop,
            frozen_hitboxes: self.frozen_hitboxes,
            fighters: self.fighters,
            history: self.history().copied().collect(),
        }
    }

    pub fn restore(&mut self, snapshot: DuelSnapshot) -> Result<(), DuelError> {
        snapshot.validate(self.rules)?;
        self.outcome = snapshot.outcome;
        self.tick = snapshot.tick;
        self.round_tick = snapshot.round_tick;
        self.hitstop = snapshot.hitstop;
        self.frozen_hitboxes = snapshot.frozen_hitboxes;
        self.fighters = snapshot.fighters;
        self.history.clear();
        self.history.extend(snapshot.history);
        Ok(())
    }

    fn queue_attacks(&mut self, inputs: [DuelInput; 2]) {
        for (fighter, input) in self.fighters.iter_mut().zip(inputs) {
            if input.attack_pressed {
                fighter.buffered_until =
                    Some(self.round_tick + u32::from(self.rules.input_buffer_ticks));
            }
        }
    }

    fn advance_fighters(&mut self, inputs: [DuelInput; 2]) {
        let previous = self.fighters.map(|fighter| fighter.x);
        let limit = self.rules.center_limit();
        for (fighter, input) in self.fighters.iter_mut().zip(inputs) {
            if fighter.hitstun > 0 {
                fighter.hitstun -= 1;
                continue;
            }
            if let Some(attack) = &mut fighter.attack {
                attack.frame += 1;
                if self.rules.strike.phase(attack.frame).is_some() {
                    continue;
                }
                fighter.attack = None;
            }
            if fighter.buffered_until.take().is_some() {
                fighter.attack = Some(DuelAttack::default());
            } else {
                let direction = i32::from(input.right) - i32::from(input.left);
                fighter.x = (fighter.x + direction * self.rules.walk_speed).clamp(-limit, limit);
            }
        }

        let gap = self.rules.push_gap();
        if self.fighters[0].x.abs_diff(self.fighters[1].x) < gap as u32 {
            // Partial overlap keeps the prior order. A move that clears both push boxes can cross.
            let left = usize::from(previous[1] < previous[0]);
            let right = 1 - left;
            let twice_left = self.fighters[left].x + self.fighters[right].x - gap;
            let floor = twice_left.div_euclid(2);
            let rounded = floor + i32::from(twice_left % 2 != 0 && previous[left] > floor);
            self.fighters[left].x = rounded.clamp(-limit, limit - gap);
            self.fighters[right].x = self.fighters[left].x + gap;
        }
        self.face_opponent();
    }

    fn face_opponent(&mut self) {
        let facing = neutral_facings(self.fighters);
        for (fighter, direction) in self.fighters.iter_mut().zip(facing) {
            if fighter.attack.is_none() {
                fighter.facing = direction;
            }
        }
    }

    fn resolve_contacts(&mut self) {
        let boxes = [self.live_boxes(0), self.live_boxes(1)];
        let hits = [0, 1].map(|player| {
            boxes[player].hit.filter(|_| {
                self.fighters[player]
                    .attack
                    .is_some_and(|attack| !attack.connected)
            })
        });
        let landed = [0, 1]
            .map(|player| hits[player].is_some_and(|hit| hit.overlaps(boxes[1 - player].hurt)));
        // Hurtbox contacts take priority. Two otherwise whiffing active strikes can clash once.
        let clash = landed == [false, false]
            && hits[0]
                .zip(hits[1])
                .is_some_and(|(first, second)| first.overlaps(second));
        if !clash && landed == [false, false] {
            return;
        }

        self.hitstop = self.rules.strike.hitstop;
        if self.hitstop > 0 {
            self.frozen_hitboxes = hits;
        }
        for (player, fighter) in self.fighters.iter_mut().enumerate() {
            if (clash || landed[player])
                && let Some(attack) = &mut fighter.attack
            {
                attack.connected = true;
            }
            if landed[1 - player] {
                fighter.health = fighter.health.saturating_sub(self.rules.strike.damage);
                fighter.hitstun = self.rules.strike.hitstun;
                fighter.attack = None;
            }
        }
        self.face_opponent();
    }
}

fn starting_fighters(rules: DuelRules) -> [DuelFighter; 2] {
    [1, -1].map(|facing| DuelFighter {
        x: -i32::from(facing) * rules.spawn_distance,
        facing,
        health: rules.max_health,
        hitstun: 0,
        attack: None,
        buffered_until: None,
    })
}

fn neutral_facings(fighters: [DuelFighter; 2]) -> [i8; 2] {
    if fighters[0].x < fighters[1].x {
        [1, -1]
    } else {
        [-1, 1]
    }
}

fn round_outcome(fighters: [DuelFighter; 2], tick: u32, limit: u32) -> DuelOutcome {
    use std::cmp::Ordering;

    let [first, second] = fighters.map(|fighter| fighter.health);
    if first > 0 && second > 0 && tick < limit {
        return DuelOutcome::Running;
    }
    match first.cmp(&second) {
        Ordering::Greater => DuelOutcome::PlayerOne,
        Ordering::Less => DuelOutcome::PlayerTwo,
        Ordering::Equal => DuelOutcome::Draw,
    }
}

#[cfg(test)]
mod tests;
