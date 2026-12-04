use std::time::Duration;

use glam::Vec3;
use zeph_gameplay::script_properties::{Field, Instance, Rule, Value};

use super::*;
use crate::{LocalTransform, script_state::ScriptState};

const TICK: Duration = Duration::from_nanos(16_666_668);

fn make_copy(runtime: &mut Runtime, recipe: &SpawnedLuauRecipe) -> Result<(EntityId, EntityId)> {
    let owner = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let target = runtime.spawn(Some(owner), LocalTransform::default(), None, None)?;
    let attachment = recipe.stage(owner, None, |name| {
        (name == "target").then_some((target, true))
    })?;
    let mut state = runtime.resources.get_mut::<ScriptState>().unwrap();
    runtime
        .entity_luau
        .install_spawned(&mut state.luau, attachment);
    Ok((owner, target))
}

#[test]
fn spawned_luau_copies_keep_separate_closures_properties_references_and_faults() -> Result<()> {
    let mut runtime = Runtime::default();
    let fields = [
        Field {
            name: "count".into(),
            rule: Rule::Integer(None),
        },
        Field {
            name: "target".into(),
            rule: Rule::Entity,
        },
    ];
    let declared = Instance::new(
        fields.into(),
        vec![Value::Integer(10), Value::Entity(Some("target".into()))],
    )
    .map_err(anyhow::Error::msg)?;
    let recipe = SpawnedLuauRecipe::new(
        "pickup",
        Arc::from(
            r#"
            local age = 0
            local count = property("zeph/script-properties", "count")
            local target = entities.target
            return function()
                age += 1
                count:set(count:get() + 1)
                target.transform.translation = {x=count:get(),y=0,z=0}
                if age == 3 then error("retire this copy") end
                return {{1,age,0,0}}
            end
            "#,
        ),
        0.0,
        Some(declared),
    )?;
    runtime.prepare_spawned_luau(&recipe)?;
    assert!(runtime.has_luau_scripts());
    runtime.advance_current_pose(TICK)?;
    assert!(runtime.prepare_spawned_luau(&recipe).is_err());
    let unbound = runtime.spawn(None, LocalTransform::default(), None, None)?;
    assert!(recipe.stage(unbound, None, |_| None).is_err());
    assert!(!runtime.has_attached_luau(unbound));

    let (first, first_target) = make_copy(&mut runtime, &recipe)?;
    runtime.advance_current_pose(TICK)?;
    let (second, second_target) = make_copy(&mut runtime, &recipe)?;
    runtime.advance_current_pose(TICK)?;
    assert_eq!(runtime.local_translation(first), Some(Vec3::X * 2.0));
    assert_eq!(
        runtime.local_translation(first_target),
        Some(Vec3::X * 12.0)
    );
    assert_eq!(runtime.local_translation(second), Some(Vec3::X));
    assert_eq!(
        runtime.local_translation(second_target),
        Some(Vec3::X * 11.0)
    );
    runtime.advance_current_pose(TICK)?;
    assert!(
        runtime
            .luau_fault(first)
            .unwrap()
            .contains("retire this copy")
    );
    assert_eq!(
        runtime.local_translation(first_target),
        Some(Vec3::X * 12.0)
    );
    assert_eq!(runtime.luau_fault(second), None);
    assert_eq!(
        runtime.local_translation(second_target),
        Some(Vec3::X * 12.0)
    );
    {
        let mut state = runtime.resources.get_mut::<ScriptState>().unwrap();
        runtime.entity_luau.remove_spawned(&mut state.luau, first);
    }
    assert!(!runtime.has_attached_luau(first));
    assert_eq!(runtime.luau_fault(first), None);
    let (replacement, replacement_target) = make_copy(&mut runtime, &recipe)?;
    runtime.advance_current_pose(TICK)?;
    assert!(
        runtime
            .luau_fault(second)
            .unwrap()
            .contains("retire this copy")
    );
    assert_eq!(runtime.luau_fault(replacement), None);
    assert_eq!(runtime.local_translation(replacement), Some(Vec3::X));
    assert_eq!(
        runtime.local_translation(replacement_target),
        Some(Vec3::X * 11.0)
    );
    Ok(())
}
