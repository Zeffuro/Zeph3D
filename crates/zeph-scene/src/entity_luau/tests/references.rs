use super::*;
use zeph_gameplay::{
    OutlineStyle,
    script_properties::{Field, Instance, Rule, Value},
};

#[test]
fn failed_scene_reference_rebind_preserves_previous_targets() -> Result<()> {
    let mut scene = Runtime::default();
    let door = scene.spawn(None, LocalTransform::default(), None, None)?;
    let other = scene.spawn(None, LocalTransform::default(), None, None)?;
    for (name, value) in [("plate", "door"), ("switch", "other")] {
        let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
        let field = Field {
            name: "target".into(),
            rule: Rule::Entity,
        };
        let instance =
            Instance::new([field].into(), vec![Value::Entity(Some(value.into()))]).unwrap();
        let script = if name == "plate" {
            "return function() entities.target.transform.translation = {x=2,y=0,z=0}; return {} end"
        } else {
            "return function() return {} end"
        };
        scene.attach_luau_with_declared_properties(owner, name, script, 0.0, Some(instance))?;
    }
    scene.bind_script_entity_references(|name| {
        Some((if name == "door" { door } else { other }, true))
    })?;
    assert!(
        scene
            .bind_script_entity_references(|name| (name == "door").then_some((other, true)))
            .is_err()
    );
    scene.advance_current_pose(FRAME)?;
    assert_eq!(scene.local_translation(door), Some(Vec3::X * 2.0));
    assert_eq!(scene.local_translation(other), Some(Vec3::ZERO));
    Ok(())
}

#[test]
fn entity_references_apply_related_poses_together_and_reject_a_partial_tick() -> Result<()> {
    let mut scene = Runtime::default();
    let plate = scene.spawn(None, LocalTransform::default(), None, None)?;
    let door = scene.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
    let handle = scene.spawn(
        Some(door),
        LocalTransform::default(),
        None,
        Some(Visual::Cube),
    )?;
    scene.bind_script_outline(
        door,
        OutlineStyle {
            enabled: false,
            width: 1.0,
            color: [0.2; 3],
            pixelated: false,
            on_hover: false,
        },
    )?;
    let fields = ["handle", "door"].map(|name| Field {
        name: name.into(),
        rule: Rule::Entity,
    });
    let instance = Instance::new(
        fields.into(),
        ["handle", "door"]
            .map(|name| Value::Entity(Some(name.into())))
            .into(),
    )
    .unwrap();
    scene.attach_luau_with_declared_properties(
        plate,
        "plate",
        r#"
        local door, handle = entities.door, entities.handle
        return function(tick)
            if tick == 1 then
                handle.transform.scale = {x=0.125,y=1,z=1}
                door.transform.scale = {x=128,y=1,z=1}
                door.outline.enabled = true
                return {{1,1,0,0}}
            elseif tick == 2 then
                handle.transform.scale = {x=50000,y=1,z=1}
                door.outline.enabled = false
                return {{1,2,0,0}}
            end
            return {}
        end"#,
        0.0,
        Some(instance),
    )?;
    scene.bind_script_entity_references(|name| match name {
        "handle" => Some((handle, true)),
        "door" => Some((door, true)),
        _ => None,
    })?;
    scene.advance_current_pose(FRAME)?;
    assert_eq!(scene.luau_fault(plate), None);
    assert_eq!(scene.local_translation(plate), Some(Vec3::X));
    assert_eq!(
        scene.extracted_visual_transform(handle).unwrap().x_axis.x,
        16.0
    );
    let mut styles = Vec::new();
    scene.drain_script_outline_changes(|id, style| styles.push((id, style.enabled)));
    assert_eq!(styles, [(door, true)]);
    scene.advance_current_pose(FRAME)?;
    assert!(scene.luau_fault(plate).unwrap().contains("world transform"));
    assert_eq!(scene.local_translation(plate), Some(Vec3::X));
    assert_eq!(
        scene.extracted_visual_transform(handle).unwrap().x_axis.x,
        16.0
    );
    scene.drain_script_outline_changes(|_, _| panic!("partial outline write"));
    Ok(())
}
