use std::{cell::Cell, collections::BTreeMap, time::Duration};

use anyhow::Result;
use glam::Vec3;
use zeph_gameplay::{
    OutlineStyle,
    properties::{AnimationInputValue, EntityAnimationProperties},
    runtime_entities::{RayQuery3d, TriggerPhase},
    script_properties::{Field, Instance, Rule, Value},
};
use zeph_physics::PhysicsError;

use super::{RaycastSource3d, with_ray_source};
use crate::{
    EntityId, LocalTransform, Runtime, raycasts::SceneRayHit3d, trigger_events::SceneTriggerEvent,
};

const TICK: Duration = Duration::from_millis(17);

mod registered;
mod transforms;

#[test]
fn spawned_handle_retirement_drops_the_owners_handles_as_well_as_incoming_handles() -> Result<()> {
    let mut scene = Runtime::default();
    let mut create = || scene.spawn(None, LocalTransform::default(), None, None);
    let retired = create()?;
    let survivor = create()?;
    let target = create()?;
    let mut state = super::RuntimeEntityState::default();
    let token = super::allocate_runtime_entity().unwrap();
    state.bind_handle(retired, target, token);
    state.bind_handle(survivor, retired, super::allocate_runtime_entity().unwrap());
    let kept = super::allocate_runtime_entity().unwrap();
    state.bind_handle(survivor, target, kept);
    state.retire_handles(retired);
    assert!(!state.handles.contains_key(&retired));
    assert_eq!(state.handles[&survivor].by_handle.len(), 1);
    assert_eq!(state.handles[&survivor].by_id[&target], kept);
    Ok(())
}

struct TestWorld(Cell<Option<EntityId>>);

impl RaycastSource3d for TestWorld {
    fn cast(&self, _: RayQuery3d, _: EntityId) -> Result<Option<SceneRayHit3d>, PhysicsError> {
        Ok(Some(SceneRayHit3d {
            entity: self.0.get(),
            position: [1., 0., 0.],
            normal: [-1., 0., 0.],
            distance: 1.,
        }))
    }
}

fn outline() -> OutlineStyle {
    OutlineStyle {
        enabled: false,
        width: 3.,
        color: [0.25, 0.5, 0.75],
        pixelated: false,
        on_hover: false,
    }
}

fn test_pose(x: f32) -> crate::Pose {
    let local = LocalTransform {
        translation: x * Vec3::X,
        ..LocalTransform::default()
    };
    crate::Pose {
        node_index: usize::MAX,
        previous: local,
        current: local,
        offset: glam::Quat::IDENTITY,
        has_spin: false,
    }
}

#[test]
fn runtime_ray_retained_handle_rejects_recycled_entity_and_anonymous_hits() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let target = scene.world.spawn((test_pose(0.),));
    scene.bind_script_outline(target, outline())?;
    scene.attach_luau(
        owner,
        "scan",
        r#"
        local saved
        local origin, direction = {x=0,y=0,z=0}, {x=1,y=0,z=0}
        return function(tick)
            local hit = assert(physics.raycast3d(origin, direction, 4))
            if tick == 1 then
                saved = assert(hit.entity)
                assert(saved:translation().x == 0)
                assert(saved:set_outline_enabled(true))
                assert(saved == physics.raycast3d(origin, direction, 4).entity)
                return {{1,1,0,0}}
            elseif tick == 2 then
                assert(hit.entity ~= saved)
                assert(hit.entity:translation().x == 2)
                assert(saved:translation() == nil)
                assert(not saved:set_outline_enabled(true))
            else
                assert(hit.entity == nil and hit.normal.x == -1 and hit.distance == 1)
            end
            return {}
        end"#,
        0.,
    )?;
    let source = TestWorld(Cell::new(Some(target)));
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    assert_eq!(scene.local_translation(owner), Some(Vec3::X));
    let mut changes = Vec::new();
    scene.drain_script_outline_changes(|id, style| changes.push((id, style.enabled)));
    assert_eq!(changes, [(target, true)]);

    scene.world.despawn(target)?;
    let replacement = scene.world.spawn((test_pose(2.),));
    scene.bind_script_outline(replacement, outline())?;
    source.0.set(Some(replacement));
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    source.0.set(None);
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    assert_eq!(scene.luau_fault(owner), None);
    scene.drain_script_outline_changes(|_, _| panic!("stale handle changed an outline"));
    Ok(())
}

#[test]
fn runtime_ray_failed_guest_does_not_apply_staged_outline() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let target = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.bind_script_outline(target, outline())?;
    scene.attach_luau(
        owner,
        "scan",
        r#"
        return function()
            local hit = physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4)
            assert(hit.entity:set_outline_enabled(true))
            error("discard staged ray writes")
        end"#,
        0.,
    )?;
    with_ray_source(&TestWorld(Cell::new(Some(target))), || {
        scene.advance_current_pose(TICK)
    })?;
    assert!(
        scene
            .luau_fault(owner)
            .unwrap()
            .contains("discard staged ray writes")
    );
    scene.drain_script_outline_changes(|_, _| panic!("failed guest changed an outline"));
    Ok(())
}

#[test]
fn runtime_animation_properties_commit_before_animation_and_reject_failed_guest_writes()
-> Result<()> {
    let mut scene = Runtime::default();
    let root = scene.spawn(None, LocalTransform::default(), None, None)?;
    let indicator = scene.spawn(Some(root), LocalTransform::default(), None, None)?;
    scene.spawn(Some(root), LocalTransform::default(), None, None)?;
    scene.bind_script_outline(indicator, outline())?;
    for (name, source) in [
        (
            "writer",
            r#"
            local animator
            return function(tick)
                if tick == 1 then
                    local hit = assert(physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4).entity)
                    local child = assert(hit:child(1))
                    assert(child == hit:child(1))
                    assert(hit:child(2) and hit:child(2) ~= child and hit:child(3) == nil)
                    assert(hit:child(2):component("zeph/animation-state-machine") == nil)
                    animator = assert(child:component("zeph/animation-state-machine"))
                    assert(animator.state == "Éteint" and animator.armed == false and animator.power == 0)
                    animator.armed = true
                    animator.power = 1.25
                    assert(animator.armed and animator.power == 1.25 and animator.state == "Éteint")
                else
                    assert(animator.state == "Allumé" and animator.armed and animator.power == 1.25)
                end
                return {{1,tick,0,0}}
            end"#,
        ),
        (
            "invalid",
            r#"
            return function()
                local hit = physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4)
                local target = hit.entity:child(1)
                local animator = target:component("zeph/animation-state-machine")
                assert(animator.state == "Éteint" and animator.power == 1.25)
                animator.power = 3.5
                target.outline.enabled = true
                animator.armed = 1
                return {{1,9,0,0}}
            end"#,
        ),
    ] {
        let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
        scene.attach_luau(owner, name, source, 0.)?;
    }
    scene.track_fixed_animation(
        "test animation",
        indicator,
        [(indicator, animation_properties())].into(),
        |id, _, _, _, properties| {
            let animator = properties.get_mut(id).unwrap();
            assert_eq!(
                animator.input("power"),
                Some(AnimationInputValue::Number(1.25))
            );
            assert_eq!(
                animator.input("armed"),
                Some(AnimationInputValue::Toggle(true))
            );
            animator.state = "Allumé".into();
        },
    );
    with_ray_source(&TestWorld(Cell::new(Some(root))), || {
        scene.advance_current_pose(TICK)
    })?;
    let faults: Vec<_> = scene.luau_faults().collect();
    assert_eq!(faults.len(), 1);
    assert!(faults[0].1.contains("invalid value for animation input"));
    scene.drain_script_outline_changes(|_, _| panic!("failed guest changed an outline"));
    scene.advance_current_pose(TICK)?;
    assert_eq!(
        scene.luau_faults().count(),
        1,
        "the retained handle needs no new ray"
    );
    Ok(())
}

#[test]
fn runtime_animation_properties_reject_an_assigned_alias_atomically() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let target = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.bind_script_outline(target, outline())?;
    let instance = Instance::new(
        [Field {
            name: "target".into(),
            rule: Rule::Entity,
        }]
        .into(),
        vec![Value::Entity(Some("target".into()))],
    )
    .unwrap();
    scene.attach_luau_with_declared_properties(
        owner,
        "aliases",
        r#"
        local id = "zeph/animation-state-machine"
        return function(tick)
            local hit = physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4).entity
            local dynamic, assigned = hit:component(id), entities.target:component(id)
            if tick == 1 then
                dynamic.power = 1.25
                assigned.armed = true
            else
                assert(assigned.power == 1.25 and dynamic.armed)
                dynamic.power = 2
                assigned.power = 3
                hit.outline.width = 5
                return {{1,9,0,0}}
            end
            return {}
        end"#,
        0.,
        Some(instance),
    )?;
    scene.bind_script_entity_references(|name| (name == "target").then_some((target, true)))?;
    scene.track_fixed_animation(
        "test animation",
        target,
        [(target, animation_properties())].into(),
        |id, _, _, _, properties| {
            let animator = &properties[id];
            assert_eq!(
                animator.input("power"),
                Some(AnimationInputValue::Number(1.25))
            );
            assert_eq!(
                animator.input("armed"),
                Some(AnimationInputValue::Toggle(true))
            );
        },
    );
    with_ray_source(&TestWorld(Cell::new(Some(target))), || {
        scene.advance_current_pose(TICK)?;
        assert_eq!(scene.luau_fault(owner), None);
        scene.advance_current_pose(TICK)
    })?;
    assert!(
        scene
            .luau_fault(owner)
            .unwrap()
            .contains("same animation input")
    );
    assert_eq!(scene.local_translation(owner), Some(Vec3::ZERO));
    scene.drain_script_outline_changes(|_, _| panic!("conflict changed an outline"));
    Ok(())
}

fn animation_properties() -> EntityAnimationProperties {
    EntityAnimationProperties::new(
        "Éteint".into(),
        &BTreeMap::from([
            ("armed".into(), AnimationInputValue::Toggle(false)),
            ("power".into(), AnimationInputValue::Number(0.)),
        ]),
    )
}

#[test]
fn runtime_trigger_events_expire_and_retained_handles_reject_recycled_participants() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let sensor = scene.spawn(None, LocalTransform::default(), None, None)?;
    let target = scene.world.spawn((test_pose(0.),));
    let failed = scene.world.spawn((test_pose(7.),));
    scene.bind_script_outline(target, outline())?;
    scene.bind_script_outline(failed, outline())?;
    scene.attach_luau(owner, "observe", r#"
        local retained
        return function(tick, _, _, _, gameplay)
            local events = gameplay.triggers
            if tick == 1 then
                assert(#events == 3 and events[1].phase == "exited" and events[2].phase == "entered")
                assert(events[1].trigger == "toll-gate" and events[1].trigger_entity == events[2].trigger_entity)
                assert(events[3].trigger == "legacy" and events[3].actor == nil)
                retained = events[1].actor
                assert(retained ~= events[2].actor and retained:translation().x == 0)
                assert(retained:set_outline_enabled(true))
            elseif tick == 2 then
                assert(#events == 0 and retained:translation() == nil)
                assert(not retained:set_outline_enabled(true))
            elseif tick == 3 then
                assert(#events == 1 and events[1].actor ~= retained)
                assert(events[1].actor:translation().x == 2)
            end
            return {{1,tick,0,0}}
        end"#, 0.)?;
    let fault_owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.attach_luau(
        fault_owner,
        "reject",
        r#"
        return function(_, _, _, _, gameplay)
            if #gameplay.triggers == 3 then
                assert(gameplay.triggers[2].actor:set_outline_enabled(true))
                error("discard contact changes")
            end
            return {}
        end"#,
        0.,
    )?;
    scene.enable_script_trigger_events();
    let row = |phase, actor| SceneTriggerEvent {
        trigger: "toll-gate",
        phase,
        trigger_entity: Some(sensor),
        actor: Some(actor),
    };
    scene.publish_runtime_trigger_events([
        row(TriggerPhase::Exited, target),
        row(TriggerPhase::Entered, failed),
    ]);
    scene.publish_script_trigger_events([("legacy", "interacted")]);
    scene.advance_current_pose(TICK)?;
    let mut changes = Vec::new();
    scene.drain_script_outline_changes(|id, style| changes.push((id, style.enabled)));
    assert_eq!(changes, [(target, true)]);
    assert!(
        scene
            .luau_fault(fault_owner)
            .unwrap()
            .contains("discard contact changes")
    );
    scene.world.despawn(target)?;
    let replacement = scene.world.spawn((test_pose(2.),));
    scene.bind_script_outline(replacement, outline())?;
    scene.advance_current_pose(TICK)?;
    scene.publish_runtime_trigger_events([row(TriggerPhase::Entered, replacement)]);
    scene.advance_current_pose(TICK)?;
    assert_eq!(scene.local_translation(owner), Some(3. * Vec3::X));
    assert_eq!(scene.luau_fault(owner), None);
    scene.drain_script_outline_changes(|_, _| panic!("stale handle changed an outline"));
    Ok(())
}
