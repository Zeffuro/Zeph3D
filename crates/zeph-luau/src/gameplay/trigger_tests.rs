use std::cell::Cell;

use zeph_gameplay::{
    properties::{ANIMATION_COMPONENT_ID, PropertyKey, PropertyValue},
    runtime_entities::{
        RayError, RayHit3d, RayQuery3d, RuntimeEntity, TriggerEvent as NativeTriggerEvent,
        TriggerPhase, host,
    },
};

use crate::{Capabilities, GameplayInput, Script, TriggerEvent};

struct Queries {
    actor: RuntimeEntity,
    active: Cell<bool>,
    outlined: Cell<bool>,
    lit: Cell<bool>,
}

impl host::QueryContext for Queries {
    fn cast_ray_3d(&self, _: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        Ok(Some(RayHit3d {
            entity: Some(self.actor),
            position: [1.0, 0.0, 0.0],
            normal: [-1.0, 0.0, 0.0],
            distance: 1.0,
        }))
    }

    fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]> {
        (self.active.get() && entity == self.actor).then_some([1.0, 0.0, 0.0])
    }

    fn set_outline_enabled(&self, entity: RuntimeEntity, enabled: bool) -> bool {
        if !self.active.get() || entity != self.actor {
            return false;
        }
        self.outlined.set(enabled);
        true
    }

    fn property(&self, entity: RuntimeEntity, key: PropertyKey) -> Option<PropertyValue> {
        match key {
            PropertyKey::Translation => self.translation(entity).map(PropertyValue::Vector3),
            PropertyKey::OutlineEnabled if self.translation(entity).is_some() => {
                Some(PropertyValue::Bool(self.outlined.get()))
            }
            _ => None,
        }
    }

    fn set_property(
        &self,
        entity: RuntimeEntity,
        key: PropertyKey,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if let (PropertyKey::OutlineEnabled, PropertyValue::Bool(enabled)) = (key, value)
            && self.set_outline_enabled(entity, enabled)
        {
            return Ok(());
        }
        Err("unavailable test property")
    }

    fn has_component(&self, entity: RuntimeEntity, component: &str) -> bool {
        self.active.get() && entity == self.actor && component == ANIMATION_COMPONENT_ID
    }

    fn component_property(
        &self,
        entity: RuntimeEntity,
        component: &str,
        field: &str,
    ) -> Option<PropertyValue> {
        (self.has_component(entity, component) && field == "lit")
            .then(|| PropertyValue::Bool(self.lit.get()))
    }

    fn component_text(&self, entity: RuntimeEntity, component: &str, field: &str) -> Option<&str> {
        (self.has_component(entity, component) && field == "state").then_some("Lumé")
    }

    fn set_component_property(
        &self,
        entity: RuntimeEntity,
        component: &str,
        field: &str,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if self.has_component(entity, component)
            && field == "lit"
            && let PropertyValue::Bool(lit) = value
        {
            self.lit.set(lit);
            return Ok(());
        }
        Err("unavailable test component field")
    }

    fn child(&self, entity: RuntimeEntity, index: usize) -> Option<RuntimeEntity> {
        (self.active.get() && entity.opaque() == 1 && index == 0).then_some(self.actor)
    }

    fn has_trigger_source(&self) -> bool {
        true
    }

    fn trigger_event_count(&self) -> usize {
        if self.active.get() { 2 } else { 0 }
    }

    fn trigger_event(&self, index: usize) -> Option<NativeTriggerEvent> {
        match index {
            0 => Some(NativeTriggerEvent {
                phase: TriggerPhase::Entered,
                trigger_entity: RuntimeEntity::from_opaque(1),
                actor: Some(self.actor),
            }),
            1 => Some(NativeTriggerEvent {
                phase: TriggerPhase::Interacted,
                trigger_entity: None,
                actor: None,
            }),
            _ => None,
        }
    }

    fn trigger_id(&self, index: usize) -> Option<&str> {
        ["finish", "checkpoint"].get(index).copied()
    }
}

fn run(vm: &mut Script, tick: u64, triggers: &[TriggerEvent]) -> Result<(), crate::Error> {
    vm.step_with_gameplay(
        tick,
        &[],
        1.0,
        GameplayInput {
            triggers,
            values: &Default::default(),
            ui: &Default::default(),
            ui_events: &[],
            actions: None,
        },
    )
    .map(|_| ())
}

#[test]
fn trigger_rows_share_runtime_entities_and_allow_missing_participants() {
    let queries = Queries {
        actor: RuntimeEntity::from_opaque(2).unwrap(),
        active: Cell::new(true),
        outlined: Cell::new(false),
        lit: Cell::new(false),
    };
    let legacy = [TriggerEvent {
        trigger: "legacy".into(),
        phase: "exited",
    }];
    let mut vm = Script::new(
        "trigger-participants",
        r#"
        local retained, transform, outline, animation, idle
        return function(tick, _, _, _, gameplay)
            local rows = gameplay.triggers
            if tick == 1 then
                assert(#rows == 3 and rows[1].trigger == "finish" and rows[1].phase == "entered")
                assert(rows[1].trigger_entity ~= nil and rows[1].trigger_entity ~= rows[1].actor)
                assert(rows[2].trigger == "checkpoint" and rows[2].phase == "interacted")
                assert(rows[2].trigger_entity == nil and rows[2].actor == nil)
                assert(rows[3].trigger == "legacy" and rows[3].phase == "exited")
                assert(rows[3].trigger_entity == nil and rows[3].actor == nil)
                local hit = physics.raycast3d({x=0, y=0, z=0}, {x=1, y=0, z=0}, 2)
                assert(hit.entity == rows[1].actor and hit.entity ~= rows[1].trigger_entity)
                retained = rows[1].actor
                assert(retained:translation().x == 1 and retained:set_outline_enabled(true))
                assert(rows[1].trigger_entity:child(1) == retained)
                assert(rows[1].trigger_entity:child(0) == nil and rows[1].trigger_entity:child(1.5) == nil)
                assert(rows[1].trigger_entity:child(2) == nil)
                transform = retained.transform
                assert(transform.translation.x == 1)
                outline = retained.outline
                assert(outline.enabled)
                outline.enabled = false
                assert(not outline.enabled)
                outline.enabled = true
                local component = "compo" .. "nent"
                animation = retained[component](retained, "zeph/animation-state-machine")
                assert(animation.state == "Lumé" and animation.lit == false and animation.unknown == nil)
                assert(retained:component("unknown") == nil)
                animation.lit = true
                assert(animation.lit)
            else
                assert(#rows == 0)
                assert(retained:translation() == nil and not retained:set_outline_enabled(true))
                assert(retained.transform == nil and retained.outline == nil)
                assert(retained:component("zeph/animation-state-machine") == nil)
                assert(transform.translation == nil and outline.enabled == nil)
                assert(animation.state == nil and animation.lit == nil)
                assert(idle == nil or idle == gameplay)
                idle = gameplay
            end
            return {}
        end
        "#,
        Capabilities::default(),
    )
    .unwrap();
    host::with_queries(&queries, || run(&mut vm, 1, &legacy)).unwrap();
    assert!(queries.outlined.get());
    assert!(queries.lit.get());
    queries.active.set(false);
    host::with_queries(&queries, || {
        run(&mut vm, 2, &[]).unwrap();
        run(&mut vm, 3, &[]).unwrap();
    });
}

#[test]
fn trigger_rows_and_list_remain_read_only() {
    let queries = Queries {
        actor: RuntimeEntity::from_opaque(2).unwrap(),
        active: Cell::new(true),
        outlined: Cell::new(false),
        lit: Cell::new(false),
    };
    for mutation in ["[1] = nil", "[1].actor = nil", "[1].trigger_entity = nil"] {
        let source = format!("return function(_, _, _, _, g) g.triggers{mutation} return {{}} end");
        let mut vm = Script::new("trigger-readonly", &source, Capabilities::default()).unwrap();
        let error = host::with_queries(&queries, || run(&mut vm, 1, &[])).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }
}

#[test]
fn legacy_trigger_rows_keep_their_shape_without_a_host() {
    let events = [TriggerEvent {
        trigger: "legacy".into(),
        phase: "exited",
    }];
    let mut vm = Script::new(
        "legacy-trigger",
        r#"
        return function(_, _, _, _, gameplay)
            local rows = gameplay.triggers
            assert(#rows == 1 and rows[1].trigger == "legacy" and rows[1].phase == "exited")
            assert(rows[1].actor == nil and rows[1].trigger_entity == nil)
            return {}
        end
        "#,
        Capabilities::default(),
    )
    .unwrap();
    run(&mut vm, 1, &events).unwrap();
}
