use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zeph_physics::{BodyHandle, CharacterMotor3d, PhysicsError, PhysicsWorld3d};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterTriggerPhase {
    Entered,
    Exited,
    Interacted,
}

#[cfg(feature = "luau")]
impl CharacterTriggerPhase {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Entered => "entered",
            Self::Exited => "exited",
            Self::Interacted => "interacted",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CharacterTriggerEvent {
    pub trigger: Box<str>,
    pub phase: CharacterTriggerPhase,
}

pub(super) struct Triggers {
    mask: u32,
    ids: Vec<Box<str>>,
    by_body: HashMap<BodyHandle, usize>,
    previous: Vec<usize>,
    current: Vec<usize>,
    events: Vec<CharacterTriggerEvent>,
}

impl Triggers {
    pub fn new(mask: u32) -> Self {
        Self {
            mask,
            ids: Vec::new(),
            by_body: HashMap::new(),
            previous: Vec::new(),
            current: Vec::new(),
            events: Vec::new(),
        }
    }

    pub fn insert(&mut self, body: BodyHandle, id: &str) {
        self.by_body.insert(body, self.ids.len());
        self.ids.push(id.into());
    }

    pub fn update(
        &mut self,
        world: &PhysicsWorld3d,
        motor: &CharacterMotor3d,
        interact: bool,
    ) -> Result<(), PhysicsError> {
        self.events.clear();
        if self.ids.is_empty() || self.mask == 0 {
            return Ok(());
        }
        self.current.clear();
        motor.visit_sensor_overlaps(world, self.mask, |body| {
            if let Some(&row) = self.by_body.get(&body) {
                self.current.push(row);
            }
        })?;
        // Report exits before entries and keep each group ordered by the authored colliders.
        self.current.sort_unstable();
        self.current.dedup();
        for &row in &self.previous {
            if self.current.binary_search(&row).is_err() {
                self.events.push(CharacterTriggerEvent {
                    trigger: self.ids[row].clone(),
                    phase: CharacterTriggerPhase::Exited,
                });
            }
        }
        for &row in &self.current {
            if self.previous.binary_search(&row).is_err() {
                self.events.push(CharacterTriggerEvent {
                    trigger: self.ids[row].clone(),
                    phase: CharacterTriggerPhase::Entered,
                });
            }
            if interact {
                self.events.push(CharacterTriggerEvent {
                    trigger: self.ids[row].clone(),
                    phase: CharacterTriggerPhase::Interacted,
                });
            }
        }
        std::mem::swap(&mut self.previous, &mut self.current);
        Ok(())
    }

    pub fn events(&self) -> &[CharacterTriggerEvent] {
        &self.events
    }

    pub fn overlapping(&self) -> Vec<&str> {
        self.previous.iter().map(|&row| &*self.ids[row]).collect()
    }
}
