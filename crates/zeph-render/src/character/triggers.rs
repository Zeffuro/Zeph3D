use std::{collections::HashMap, sync::Arc};

use serde::Serialize;
use zeph_physics::{BodyHandle, CharacterMotor3d, PhysicsError, PhysicsWorld3d};
use zeph_scene::{EntityId, trigger_events::SceneTriggerEvent};

#[cfg(test)]
mod tests;

pub use zeph_gameplay::runtime_entities::TriggerPhase as CharacterTriggerPhase;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CharacterTriggerEvent {
    pub trigger: Box<str>,
    pub phase: CharacterTriggerPhase,
}

impl CharacterTriggerEvent {
    pub(crate) fn script_event(&self, entity: EntityId, actor: EntityId) -> SceneTriggerEvent<'_> {
        SceneTriggerEvent {
            trigger: &self.trigger,
            phase: self.phase,
            trigger_entity: Some(entity),
            actor: Some(actor),
        }
    }
}

#[derive(Default)]
pub(crate) struct TriggerAreas {
    by_body: HashMap<BodyHandle, TriggerArea>,
    next_row: usize,
    first_hierarchy: usize,
    bone_count: usize,
}

#[derive(Clone)]
struct TriggerArea {
    body: BodyHandle,
    row: usize,
    name: Arc<str>,
    entity: EntityId,
    bone_trigger: bool,
    scene_character_only: bool,
}

impl TriggerArea {
    fn event(&self, phase: CharacterTriggerPhase) -> CharacterTriggerEvent {
        CharacterTriggerEvent {
            trigger: self.name.as_ref().into(),
            phase,
        }
    }
}

impl TriggerAreas {
    pub(crate) fn insert(
        &mut self,
        body: BodyHandle,
        id: &str,
        entity: EntityId,
        scene_character_only: bool,
    ) {
        self.insert_area(body, id, entity, false, scene_character_only);
    }

    pub(crate) fn insert_bone_trigger(&mut self, body: BodyHandle, id: &str, entity: EntityId) {
        self.insert_area(body, id, entity, true, false);
        self.bone_count += 1;
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn remove_bone_trigger(
        &mut self,
        body: BodyHandle,
    ) -> (CharacterTriggerEvent, EntityId) {
        let area = self
            .by_body
            .remove(&body)
            .expect("registered Bone Trigger 3D");
        debug_assert!(area.bone_trigger);
        self.bone_count -= 1;
        (area.event(CharacterTriggerPhase::Exited), area.entity)
    }

    fn insert_area(
        &mut self,
        body: BodyHandle,
        id: &str,
        entity: EntityId,
        bone_trigger: bool,
        scene_character_only: bool,
    ) {
        self.by_body.insert(
            body,
            TriggerArea {
                body,
                row: self.next_row,
                name: id.into(),
                entity,
                bone_trigger,
                scene_character_only,
            },
        );
        self.next_row += 1;
    }

    pub(crate) fn has_triggers(&self) -> bool {
        !self.by_body.is_empty()
    }

    pub(crate) fn event_for_body(
        &self,
        body: BodyHandle,
        phase: CharacterTriggerPhase,
        scripts_enabled: bool,
    ) -> Option<(CharacterTriggerEvent, EntityId, bool)> {
        let area = self.by_body.get(&body)?;
        (!area.scene_character_only && (scripts_enabled || area.bone_trigger))
            .then(|| (area.event(phase), area.entity, area.bone_trigger))
    }

    pub(crate) fn has_bone_triggers(&self) -> bool {
        self.bone_count != 0
    }

    pub(crate) fn finish_legacy_areas(&mut self) {
        self.first_hierarchy = self.next_row;
    }

    pub(crate) fn hierarchy_tracker(&self) -> Triggers {
        Triggers {
            mask: u32::MAX,
            first_row: self.first_hierarchy,
            ..Default::default()
        }
    }
}

#[derive(Default)]
pub(crate) struct Triggers {
    mask: u32,
    first_row: usize,
    include_scene_character_only: bool,
    previous: Vec<TriggerArea>,
    current: Vec<TriggerArea>,
    events: Vec<CharacterTriggerEvent>,
    participants: Vec<EntityId>,
}

impl Triggers {
    pub fn scene_character(mask: u32) -> Self {
        Self {
            mask,
            include_scene_character_only: true,
            ..Default::default()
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
        self.participants.clear();
        if self.mask == 0 || (areas.by_body.len() == self.first_row && self.previous.is_empty()) {
            return Ok(());
        }
        self.current.clear();
        motor.visit_sensor_overlaps(world, self.mask, |body| {
            if let Some(area) = areas.by_body.get(&body).filter(|area| {
                area.row >= self.first_row
                    && (self.include_scene_character_only || !area.scene_character_only)
            }) {
                self.current.push(area.clone());
            }
        })?;
        // Report exits before entries and keep each group ordered by the authored colliders.
        self.current.sort_unstable_by_key(|area| area.row);
        self.current.dedup_by_key(|area| area.row);
        for area in &self.previous {
            if self
                .current
                .binary_search_by_key(&area.row, |area| area.row)
                .is_err()
            {
                self.events.push(area.event(CharacterTriggerPhase::Exited));
                self.participants.push(area.entity);
            }
        }
        for area in &self.current {
            if self
                .previous
                .binary_search_by_key(&area.row, |area| area.row)
                .is_err()
            {
                self.events.push(area.event(CharacterTriggerPhase::Entered));
                self.participants.push(area.entity);
            }
            if interact {
                self.events
                    .push(area.event(CharacterTriggerPhase::Interacted));
                self.participants.push(area.entity);
            }
        }
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
        Ok(())
    }

    pub fn events(&self) -> &[CharacterTriggerEvent] {
        &self.events
    }

    pub(crate) fn script_events(
        &self,
        actor: EntityId,
    ) -> impl Iterator<Item = SceneTriggerEvent<'_>> {
        self.events
            .iter()
            .zip(&self.participants)
            .map(move |(event, &entity)| event.script_event(entity, actor))
    }

    pub fn overlapping(&self, areas: &TriggerAreas) -> Vec<&str> {
        self.previous
            .iter()
            .filter(|area| areas.by_body.contains_key(&area.body))
            .map(|area| area.name.as_ref())
            .collect()
    }
}
