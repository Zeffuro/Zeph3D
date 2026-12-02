use std::time::Duration;

use glam::{Mat4, Quat, Vec2};
use zeph_gameplay::{GameplayNumber, GameplayValue};

use super::*;
mod properties;
mod references;
use crate::{
    LocalTransform, Visual,
    physics::{BodyDesc2d, PhysicsWorld2d, STEP_SECONDS},
};

const FRAME: Duration = Duration::from_nanos(16_666_668);
const IDLE: &str = "return function() return {} end";
const TRANSLATE: &str = r#"
    local last_tick = 0
    return function(...)
        assert(select('#', ...) == 3)
        local tick, actors, speed = ...
        assert(tick == last_tick + 1 and #actors == 1 and actors[1][1] == 1)
        last_tick = tick
        local a = actors[1]
        return {{a[1], a[2] + speed / 60, a[3], a[4]}}
    end
"#;

#[test]
fn named_script_input_edges_survive_zero_ticks_and_reach_all_attachments_once() -> Result<()> {
    let mut runtime = Runtime::default();
    let mut observers = Vec::new();
    for name in ["first", "second"] {
        let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
        runtime.attach_luau(
            entity,
            name,
            r#"
            return function(tick, actors, _, _, gameplay)
                local signal = gameplay.actions[1].signal_beacon
                if tick == 1 then
                    assert(signal.held and signal.pressed and not signal.released)
                elseif tick == 2 then
                    assert(signal.held and not signal.pressed and not signal.released)
                elseif tick == 3 then
                    assert(not signal.held and not signal.pressed and signal.released)
                else
                    assert(signal == nil)
                end
                return {{actors[1].id, tick, 0, 0}}
            end
            "#,
            1.0,
        )?;
        observers.push(entity);
    }
    let frame = |held: bool| {
        let action = serde_json::json!([{"named": "signal_beacon"}]);
        let state = if held {
            serde_json::json!({"held": action, "pressed": action, "released": []})
        } else {
            serde_json::json!({"held": [], "pressed": [], "released": action})
        };
        let empty = serde_json::json!({"held": [], "pressed": [], "released": []});
        serde_json::from_value(serde_json::json!({
            "context": "gameplay",
            "players": [state, empty, empty, empty],
        }))
    };
    runtime.set_script_input(Some(frame(true)?));
    assert_eq!(runtime.advance_current_pose(Duration::ZERO)?.time.tick, 0);
    assert_eq!(runtime.advance_current_pose(FRAME * 2)?.time.tick, 2);
    for &entity in &observers {
        assert_eq!(runtime.luau_fault(entity), None);
        assert_eq!(runtime.local_translation(entity), Some(Vec3::X * 2.0));
    }
    runtime.set_script_input(Some(frame(false)?));
    assert_eq!(runtime.advance_current_pose(FRAME * 2)?.time.tick, 4);
    for entity in observers {
        assert_eq!(runtime.luau_fault(entity), None);
        assert_eq!(runtime.local_translation(entity), Some(Vec3::X * 4.0));
    }
    Ok(())
}

#[test]
fn script_widget_receives_trigger_without_gameplay_variables() -> Result<()> {
    let mut runtime = Runtime::default();
    runtime.set_initial_ui_widgets(
        [(
            "panel".into(),
            zeph_gameplay::UiWidgetState {
                visible: false,
                enabled: true,
            },
        )]
        .into(),
    )?;
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(
        entity,
        "gate",
        r#"
        return function(_, _, _, _, gameplay)
            for _, event in ipairs(gameplay.triggers) do
                if event.trigger == "gate" and event.phase == "entered" then
                    return {}, {ui = {panel = {visible = true}}}
                end
            end
            return {}
        end
    "#,
        1.0,
    )?;
    runtime.publish_script_trigger_events([("gate", "entered")]);
    runtime.advance_current_pose(FRAME)?;
    let (revision, state) = runtime.ui_widget_states().unwrap();
    assert_eq!(revision, 2);
    assert!(state["panel"].visible);
    assert!(runtime.gameplay_values().is_none());
    assert_eq!(runtime.luau_fault(entity), None);
    Ok(())
}

#[test]
fn entity_luau_gameplay_delivers_events_once_and_shares_checked_writes() -> Result<()> {
    let mut runtime = Runtime::default();
    runtime
        .set_initial_gameplay_values([("score".to_owned(), GameplayValue::Integer(0))].into())?;
    let mut pickups = Vec::new();
    for (name, amount) in [("first", 1), ("second", 2)] {
        let entity = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
        runtime.attach_luau(entity, name, r#"
            return function(_, actors, increment, properties, gameplay)
                assert(properties == nil)
                for _, event in ipairs(gameplay.triggers) do
                    if event.trigger == "gate" and event.phase == "entered" then
                        return {}, {integers = {score = gameplay.integers.score + increment}, visible = false}
                    end
                end
                return {}
            end
        "#, amount as f32)?;
        pickups.push(entity);
    }
    let invalid = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
    runtime.attach_luau(
        invalid,
        "invalid",
        r#"
        return function()
            return {{1, 1, 0, 0}}, {integers = {score = 99, undeclared = 1}, visible = false}
        end
    "#,
        1.0,
    )?;
    let mutator = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(
        mutator,
        "mutator",
        r#"
        return function(_, _, _, _, gameplay)
            gameplay.triggers[1].phase = "exited"
            return {}
        end
    "#,
        1.0,
    )?;

    runtime.publish_script_trigger_events([("gate", "entered")]);
    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.gameplay_integer("score"), Some(3));
    for pickup in pickups {
        assert!(runtime.extracted_transform(pickup).is_none());
        assert_eq!(runtime.luau_fault(pickup), None);
    }
    assert!(runtime.extracted_transform(invalid).is_some());
    assert_eq!(runtime.local_translation(invalid), Some(Vec3::ZERO));
    assert!(
        runtime
            .luau_fault(invalid)
            .unwrap()
            .contains("has not been declared")
    );
    assert!(runtime.luau_fault(mutator).unwrap().contains("readonly"));
    runtime.advance_current_pose(FRAME * 2)?;
    assert_eq!(runtime.gameplay_integer("score"), Some(3));
    Ok(())
}

#[test]
fn typed_gameplay_writes_are_read_only_in_context_and_atomic_on_failure() -> Result<()> {
    let mut runtime = Runtime::default();
    runtime.set_scoped_gameplay_values(
        [
            ("ready".into(), GameplayValue::Toggle(false)),
            ("status".into(), GameplayValue::Text("Waiting".into())),
            ("score".into(), GameplayValue::Integer(0)),
            ("speed".into(), GameplayValue::Number(GameplayNumber::ONE)),
        ]
        .into(),
        &[("score".into(), GameplayValue::Integer(10))].into(),
    )?;
    let writer = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(
        writer,
        "writer",
        r#"
        return function(_, _, _, _, gameplay)
            assert(gameplay.values.ready == false)
            assert(gameplay.values.status == "Waiting" and gameplay.integers.status == nil)
            assert(gameplay.values.speed == 1 and gameplay.integers.speed == nil)
            return {}, {values = {
                ready = true, status = "Ready", score = 2, speed = 1.25,
                ["game/score"] = gameplay.values["game/score"] + 5,
            }}
        end
    "#,
        1.0,
    )?;
    let reader = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(
        reader,
        "reader",
        r#"
        return function(_, _, _, _, gameplay)
            assert(gameplay.values.ready and gameplay.values.status == "Ready")
            assert(gameplay.values.speed == 1.25)
            assert(gameplay.values["game/score"] == 15)
            return {}, {integers = {score = gameplay.values.score + 1}}
        end
    "#,
        1.0,
    )?;
    let long_text = format!(
        "return {{{{1, 1, 0, 0}}}}, {{values = {{ready = false, status = '{}'}}, visible = false}}",
        "x".repeat(65)
    );
    let bad = [
        (
            "wrong type",
            "return {{1, 1, 0, 0}}, {values = {ready = 0, status = 'Wrong'}, visible = false}",
            "declared type",
        ),
        ("long text", long_text.as_str(), "64 printable"),
        (
            "infinite number",
            "return {{1, 1, 0, 0}}, {values = {ready = false, speed = math.huge}, visible = false}",
            "number must be finite",
        ),
        (
            "twice",
            "return {{1, 1, 0, 0}}, {values = {score = 7}, integers = {score = 9}, visible = false}",
            "written twice",
        ),
        (
            "mutation",
            "gameplay.values.ready = false; return {}",
            "readonly",
        ),
    ];
    let mut invalid = Vec::new();
    for (name, body, message) in bad {
        let entity = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
        runtime.attach_luau(
            entity,
            name,
            &format!("return function(_, _, _, _, gameplay) {body} end"),
            1.0,
        )?;
        invalid.push((entity, name, message));
    }

    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.luau_fault(writer), None);
    assert_eq!(runtime.luau_fault(reader), None);
    assert_eq!(runtime.gameplay_integer("score"), Some(3));
    assert_eq!(runtime.gameplay_integer("game/score"), Some(15));
    assert_eq!(
        runtime.gameplay_value("speed").unwrap().number(),
        Some(1.25)
    );
    assert_eq!(
        runtime.gameplay_value("ready"),
        Some(GameplayValue::Toggle(true))
    );
    assert_eq!(
        runtime.gameplay_value("status"),
        Some(GameplayValue::Text("Ready".into()))
    );
    for (entity, name, message) in invalid {
        let error = runtime.luau_fault(entity).unwrap();
        assert!(error.contains(message), "{name}: {error}");
        assert_eq!(runtime.local_translation(entity), Some(Vec3::ZERO));
        assert!(runtime.extracted_transform(entity).is_some());
    }
    Ok(())
}

#[test]
fn entity_luau_replays_local_motion_in_independent_instances() -> Result<()> {
    let replay = |parts| -> Result<_> {
        let mut runtime = Runtime::default();
        let parent_pose = LocalTransform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_y(0.7),
            ..Default::default()
        };
        let child_pose = LocalTransform {
            rotation: Quat::from_rotation_z(0.3),
            scale: Vec3::new(0.5, 2.0, 3.0),
            ..Default::default()
        };
        let parent = runtime.spawn(None, parent_pose, None, None)?;
        let first = runtime.spawn(Some(parent), child_pose, None, Some(Visual::Cube))?;
        let second = runtime.spawn(Some(parent), child_pose, None, None)?;
        runtime.attach_luau(first, "translation", TRANSLATE, 7.5)?;
        runtime.attach_luau(second, "translation", TRANSLATE, -15.0)?;
        let mut samples = Vec::new();
        for tick in 1..=24 {
            for _ in 1..parts {
                assert_eq!(runtime.advance(FRAME / parts)?.fixed_steps, 0);
            }
            assert_eq!(runtime.advance_current_pose(FRAME / parts)?.time.tick, tick);
            let first_local = Vec3::X * (tick as f32 * 0.125);
            let second_local = Vec3::X * (tick as f32 * -0.25);
            assert_eq!(runtime.local_translation(first), Some(first_local));
            assert_eq!(runtime.local_translation(second), Some(second_local));
            assert_eq!(
                runtime.local_translation(parent),
                Some(parent_pose.translation)
            );
            assert_eq!(runtime.luau_fault(first), None);
            assert_eq!(runtime.luau_fault(second), None);
            let expected =
                Mat4::from_rotation_translation(parent_pose.rotation, parent_pose.translation)
                    * Mat4::from_scale_rotation_translation(
                        child_pose.scale,
                        child_pose.rotation,
                        first_local,
                    );
            let extracted = runtime.extracted_transform(first).unwrap();
            assert!(extracted.abs_diff_eq(expected, 1e-6));
            samples.push(extracted);
        }
        Ok(samples)
    };
    assert_eq!(replay(1)?, replay(3)?);
    Ok(())
}

#[test]
fn entity_luau_properties_are_fixed_per_attachment() -> Result<()> {
    let source = r#"
        local previous
        return function(...)
            assert(select('#', ...) == 4)
            local _, actors, speed, properties = ...
            assert(previous == nil or properties == previous)
            previous = properties
            assert(type(properties.reverse) == "boolean")
            local a = actors[1]
            assert(#actors == 1 and #a == 4 and a.id == a[1] and a.x == a[2])
            local offset = speed * properties.distance
            if properties.reverse then offset = -offset end
            return {{a.id, a.x + offset, a.y, a.z}}
        end
    "#;
    let mut runtime = Runtime::default();
    let first = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let second = runtime.spawn(None, LocalTransform::default(), None, None)?;
    for (entity, distance, reverse) in [(first, 1.5, false), (second, 2.5, true)] {
        runtime.attach_luau_with_properties(
            entity,
            "configured motion",
            source,
            2.0,
            Some(&[
                ("distance".into(), LuauPropertyValue::Number(distance)),
                ("reverse".into(), LuauPropertyValue::Bool(reverse)),
            ]),
        )?;
    }
    for tick in 1..=3 {
        assert_eq!(runtime.advance_current_pose(FRAME)?.time.tick, tick);
        assert_eq!(
            runtime.local_translation(first),
            Some(Vec3::X * (3.0 * tick as f32))
        );
        assert_eq!(
            runtime.local_translation(second),
            Some(Vec3::X * (-5.0 * tick as f32))
        );
        assert!(runtime.luau_faults().next().is_none());
    }
    Ok(())
}

#[test]
fn entity_luau_faults_reject_entire_batches_and_preserve_interpolated_motion() -> Result<()> {
    let mut runtime = Runtime::default();
    let faulty = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let healthy = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let vm_error = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let source = r#"
        return function(tick, actors)
            local a = actors[1]
            if tick == 2 then return {} end
            if tick == 4 then return {{a[1], 9, 0, 0}, {2, 0, 0, 0}} end
            return {{a[1], a[2] + 1, 0, 0}}
        end
    "#;
    runtime.attach_luau(faulty, "faulty", source, 0.0)?;
    runtime.attach_luau(healthy, "healthy", TRANSLATE, 60.0)?;
    runtime.attach_luau(
        vm_error,
        "throwing",
        "return function(tick) if tick == 4 then error('script stopped') end return {} end",
        0.0,
    )?;
    for (tick, current_x, rendered_x) in [(1, 1.0, 0.0), (2, 1.0, 1.0), (3, 2.0, 1.0)] {
        assert_eq!(runtime.advance(FRAME)?.time.tick, tick);
        assert_eq!(runtime.local_translation(faulty), Some(Vec3::X * current_x));
        let rendered = runtime.extracted_transform(faulty).unwrap().w_axis.x;
        assert!((rendered - rendered_x).abs() < 1e-6);
        assert_eq!(runtime.luau_fault(faulty), None);
    }

    for tick in [4, 5] {
        assert_eq!(runtime.advance(FRAME)?.time.tick, tick);
        assert_eq!(runtime.local_translation(faulty), Some(Vec3::X * 2.0));
        assert_eq!(runtime.extracted_transform(faulty).unwrap().w_axis.x, 2.0);
        assert_eq!(
            runtime.luau_fault(faulty),
            Some("Luau script cannot move actor 2")
        );
        assert_eq!(
            runtime.local_translation(healthy),
            Some(Vec3::X * tick as f32)
        );
        assert_eq!(runtime.luau_fault(healthy), None);
        assert_eq!(runtime.local_translation(vm_error), Some(Vec3::ZERO));
        assert!(
            runtime
                .luau_fault(vm_error)
                .unwrap()
                .contains("script stopped")
        );
    }
    Ok(())
}

#[test]
fn entity_luau_rejects_invalid_attachments_without_consuming_a_slot() -> Result<()> {
    let mut runtime = Runtime::default();
    let mut other = Runtime::default();
    let foreign = other.spawn(None, LocalTransform::default(), None, None)?;
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    assert!(runtime.attach_luau(foreign, "foreign", IDLE, 0.0).is_err());
    assert!(
        runtime
            .attach_luau(entity, "infinite", IDLE, f32::INFINITY)
            .is_err()
    );
    assert!(
        runtime
            .attach_luau(entity, "invalid", "return 3", 0.0)
            .is_err()
    );
    assert!(runtime.resources.get::<ScriptState>().is_none());
    runtime.advance(Duration::ZERO)?;
    runtime.attach_luau(entity, "idle", IDLE, 0.0)?;
    assert!(runtime.attach_luau(entity, "duplicate", IDLE, 0.0).is_err());
    for _ in 1..MAX_ENTITY_SCRIPTS {
        let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
        runtime.attach_luau(entity, "idle", IDLE, 0.0)?;
    }
    let overflow = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let error = runtime
        .attach_luau(overflow, "overflow", IDLE, 0.0)
        .unwrap_err();
    assert!(error.to_string().contains("at most"));
    runtime.advance_current_pose(FRAME)?;
    let error = runtime
        .attach_luau(overflow, "late", IDLE, 0.0)
        .unwrap_err();
    assert!(error.to_string().contains("first fixed update"));
    assert!(!runtime.has_attached_luau(overflow));
    Ok(())
}

#[test]
fn entity_luau_cannot_attach_after_an_interrupted_first_fixed_update() -> Result<()> {
    let mut runtime = Runtime::default();
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.add_fixed_system("abort", Access::new(), |_| {
        Err(SystemError::Execution(
            std::io::Error::other("abort").into(),
        ))
    });
    assert!(runtime.advance(FRAME).is_err());
    assert_eq!(runtime.with_render_world(|world| world.tick()), 0);
    assert!(runtime.attach_luau(entity, "late", IDLE, 0.0).is_err());
    Ok(())
}

#[test]
fn entity_luau_and_physics_cannot_share_a_translation_driver() -> Result<()> {
    for attach_first in [true, false] {
        let mut runtime = Runtime::default();
        let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
        let mut physics = PhysicsWorld2d::new(Vec2::ZERO, STEP_SECONDS)?;
        let body = physics.insert_body(BodyDesc2d::default())?;
        if attach_first {
            runtime.attach_luau(entity, "idle", IDLE, 0.0)?;
            assert!(
                runtime
                    .bind_physics_2d(physics, vec![(entity, body)])
                    .is_err()
            );
        } else {
            runtime.bind_physics_2d(physics, vec![(entity, body)])?;
            assert!(runtime.attach_luau(entity, "idle", IDLE, 0.0).is_err());
        }
        assert_eq!(runtime.has_attached_luau(entity), attach_first);
        runtime.advance_current_pose(FRAME)?;
    }
    Ok(())
}
