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
    pub(crate) fn as_str(self) -> &'static str {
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

#[derive(Default)]
pub(crate) struct TriggerAreas {
    ids: Vec<Box<str>>,
    by_body: HashMap<BodyHandle, usize>,
    first_hierarchy: usize,
}

impl TriggerAreas {
    pub(crate) fn insert(&mut self, body: BodyHandle, id: &str) {
        self.by_body.insert(body, self.ids.len());
        self.ids.push(id.into());
    }

    pub(crate) fn finish_legacy_areas(&mut self) {
        self.first_hierarchy = self.ids.len();
    }

    pub(crate) fn hierarchy_tracker(&self) -> Triggers {
        Triggers::new(u32::MAX, self.first_hierarchy)
    }
}

pub(crate) struct Triggers {
    mask: u32,
    first_row: usize,
    previous: Vec<usize>,
    current: Vec<usize>,
    events: Vec<CharacterTriggerEvent>,
}

impl Triggers {
    pub fn new(mask: u32, first_row: usize) -> Self {
        Self {
            mask,
            first_row,
            previous: Vec::new(),
            current: Vec::new(),
            events: Vec::new(),
        }
    }

    pub fn update(
        &mut self,
        world: &PhysicsWorld3d,
        motor: &CharacterMotor3d,
        interact: bool,
        areas: &TriggerAreas,
    ) -> Result<(), PhysicsError> {
        self.events.clear();
        if areas.ids.len() == self.first_row || self.mask == 0 {
            return Ok(());
        }
        self.current.clear();
        motor.visit_sensor_overlaps(world, self.mask, |body| {
            if let Some(&row) = areas
                .by_body
                .get(&body)
                .filter(|&&row| row >= self.first_row)
            {
                self.current.push(row);
            }
        })?;
        // Report exits before entries and keep each group ordered by the authored colliders.
        self.current.sort_unstable();
        self.current.dedup();
        for &row in &self.previous {
            if self.current.binary_search(&row).is_err() {
                self.events.push(CharacterTriggerEvent {
                    trigger: areas.ids[row].clone(),
                    phase: CharacterTriggerPhase::Exited,
                });
            }
        }
        for &row in &self.current {
            if self.previous.binary_search(&row).is_err() {
                self.events.push(CharacterTriggerEvent {
                    trigger: areas.ids[row].clone(),
                    phase: CharacterTriggerPhase::Entered,
                });
            }
            if interact {
                self.events.push(CharacterTriggerEvent {
                    trigger: areas.ids[row].clone(),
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

    pub fn overlapping<'a>(&self, areas: &'a TriggerAreas) -> Vec<&'a str> {
        self.previous.iter().map(|&row| &*areas.ids[row]).collect()
    }
}
