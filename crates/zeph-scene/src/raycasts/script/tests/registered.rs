use super::{Cell, Result, Runtime, TICK, TestWorld, Vec3, outline, test_pose, with_ray_source};
use crate::{LocalTransform, NativeScriptFields, Pose};
use zeph_gameplay::{
    properties::{
        PropertyValue,
        references::{NativeField, NativeKind},
    },
    script_properties::{Field, Instance, Rule, Value},
};

struct Patrol {
    speed: f32,
    enabled: bool,
}

impl NativeScriptFields for Patrol {
    type Component = Self;

    fn fields() -> impl Iterator<Item = NativeField> {
        [
            ("speed", NativeKind::Number { min: 0., max: 5. }, true),
            (
                "distance",
                NativeKind::Number {
                    min: -10.,
                    max: 10.,
                },
                false,
            ),
            ("enabled", NativeKind::Bool, true),
        ]
        .into_iter()
        .map(|(id, kind, writable)| NativeField {
            component: "test/patrol",
            id,
            kind,
            writable,
        })
    }

    fn read(value: &Self, member: usize, translation: [f32; 3]) -> PropertyValue {
        match member {
            0 => PropertyValue::Number(value.speed),
            1 => PropertyValue::Number(translation[0] - 2.),
            2 => PropertyValue::Bool(value.enabled),
            _ => unreachable!(),
        }
    }

    fn write(value: &mut Self, member: usize, next: PropertyValue) {
        match (member, next) {
            (0, PropertyValue::Number(speed)) => value.speed = speed,
            (2, PropertyValue::Bool(enabled)) => value.enabled = enabled,
            _ => unreachable!(),
        }
    }
}

fn patrol(speed: f32) -> Patrol {
    Patrol {
        speed,
        enabled: true,
    }
}

#[test]
fn runtime_ray_reads_and_controls_registered_fields_across_generations() -> Result<()> {
    let mut scene = Runtime::default();
    scene.register_native_script_fields::<Patrol>()?;
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let target = scene.world.spawn((test_pose(5.), patrol(1.)));
    scene.attach_luau(owner, "live patrol", r#"
        local id = "test/patrol"
        local saved, component
        local function scan()
            return assert(physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4).entity)
        end
        return function(tick)
            if tick == 1 then
                saved = scan()
                component = assert(saved:component(id))
                assert(component.speed == 1 and component.distance == 3 and component.enabled)
                assert(component.missing == nil)
                component.speed = 4
                component.enabled = false
                assert(component.speed == 4 and component.distance == 3 and component.enabled == false)
            elseif tick == 2 then
                assert(component.speed == 4 and component.distance == 6 and component.enabled == false)
            elseif tick == 3 then
                local replacement = scan()
                assert(replacement ~= saved and saved:component(id) == nil)
                assert(component.speed == nil)
                assert(replacement:component(id).speed == 2)
                component.speed = 5
            end
            return {}
        end"#, 0.)?;
    let source = TestWorld(Cell::new(Some(target)));
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    assert_eq!(scene.component::<Patrol>(target).unwrap().speed, 4.);
    assert!(!scene.component::<Patrol>(target).unwrap().enabled);
    scene
        .world
        .get_mut::<Pose>(target)?
        .set_fixed_translation(Vec3::X * 8.)?;
    scene.advance_current_pose(TICK)?;
    assert_eq!(scene.luau_fault(owner), None);
    scene.world.despawn(target)?;
    let replacement = scene.world.spawn((test_pose(5.), patrol(2.)));
    source.0.set(Some(replacement));
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    assert_eq!(scene.component::<Patrol>(replacement).unwrap().speed, 2.);
    let fault = scene
        .luau_fault(owner)
        .expect("retired component rejected a write");
    assert!(fault.contains("runtime entity is unavailable"), "{fault}");
    Ok(())
}

#[test]
fn runtime_ray_registered_alias_conflict_and_guest_fault_roll_back_core_writes() -> Result<()> {
    for (reject, message) in [
        ("assigned.speed = 5", "same native component field"),
        ("dynamic.distance = 5", "read-only"),
        (
            "dynamic.speed = true",
            "invalid value for native component field",
        ),
        (
            "dynamic.speed = 6",
            "invalid value for native component field",
        ),
        (
            "dynamic.enabled = 1",
            "invalid value for native component field",
        ),
    ] {
        let mut scene = Runtime::default();
        scene.register_native_script_fields::<Patrol>()?;
        let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
        let target = scene.spawn(None, LocalTransform::default(), None, None)?;
        scene.insert_component(target, patrol(1.))?;
        scene.bind_script_outline(target, outline())?;
        let fields = Instance::new(
            [Field {
                name: "target".into(),
                rule: Rule::Entity,
            }]
            .into(),
            vec![Value::Entity(Some("target".into()))],
        )
        .unwrap();
        let script = r#"
            local id = "test/patrol"
            return function(tick)
                local hit = assert(physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4).entity)
                local dynamic = assert(hit:component(id))
                local assigned = assert(entities.target:component(id))
                if tick == 1 then
                    dynamic.speed = 3
                    assigned.enabled = false
                    return {}
                end
                assert(dynamic.speed == 3 and assigned.speed == 3 and dynamic.enabled == false)
                dynamic.speed = 4
                hit.outline.width = 5
                -- REJECT
                return {{1,9,0,0}}
            end"#
            .replace("-- REJECT", reject);
        scene.attach_luau_with_declared_properties(
            owner,
            "patrol alias",
            &script,
            0.,
            Some(fields),
        )?;
        scene
            .bind_script_entity_references(|name| (name == "target").then_some((target, false)))?;
        let source = TestWorld(Cell::new(Some(target)));
        with_ray_source(&source, || scene.advance_current_pose(TICK))?;
        assert_eq!(scene.luau_fault(owner), None);
        assert_eq!(scene.component::<Patrol>(target).unwrap().speed, 3.);
        assert!(!scene.component::<Patrol>(target).unwrap().enabled);
        with_ray_source(&source, || scene.advance_current_pose(TICK))?;
        let fault = scene.luau_fault(owner).expect("rejected fixed callback");
        assert!(fault.contains(message), "{fault}");
        assert_eq!(scene.component::<Patrol>(target).unwrap().speed, 3.);
        assert_eq!(scene.local_translation(owner), Some(Vec3::ZERO));
        scene.drain_script_outline_changes(|_, _| panic!("rejected callback changed an outline"));
    }
    Ok(())
}
