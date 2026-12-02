use super::*;
use zeph_gameplay::OutlineStyle;

#[test]
fn property_handles_drive_live_pose_and_outline_and_reject_a_partial_tick() -> Result<()> {
    let mut runtime = Runtime::default();
    let entity = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
    let style = OutlineStyle {
        enabled: false,
        width: 2.0,
        color: [0.5; 3],
        pixelated: false,
        on_hover: false,
    };
    runtime.bind_script_outline(entity, style)?;
    runtime.attach_luau(
        entity,
        "style",
        r#"
        local size = property("zeph/transform", "scale")
        local rotation = property("zeph/transform", "rotation_degrees")
        local highlight = property("zeph/outline", "enabled")
        local width = property("zeph/outline", "width")
        return function(tick)
            if tick == 1 then
                assert(size:get().x == 1 and not highlight:get())
                size:set({x=2,y=3,z=4})
                rotation:set({x=0,y=0,z=90})
                highlight:set(true)
                assert(size:get().z == 4 and highlight:get())
            elseif tick == 2 then
                assert(math.abs(rotation:get().z - 90) < 0.001)
                size:set({x=5,y=5,z=5})
                width:set(90)
            end
            return {}
        end"#,
        0.0,
    )?;
    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.luau_fault(entity), None);
    let expected = Mat4::from_scale_rotation_translation(
        Vec3::new(2.0, 3.0, 4.0),
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        Vec3::ZERO,
    );
    assert!(
        runtime
            .extracted_visual_transform(entity)
            .unwrap()
            .abs_diff_eq(expected, 1e-5)
    );
    let mut changes = vec![];
    runtime.drain_script_outline_changes(|id, value| changes.push((id, value)));
    assert_eq!(
        changes,
        [(
            entity,
            OutlineStyle {
                enabled: true,
                ..style
            }
        )]
    );
    runtime.advance_current_pose(FRAME)?;
    assert!(
        runtime
            .luau_fault(entity)
            .unwrap()
            .contains("outline width")
    );
    assert!(
        runtime
            .extracted_visual_transform(entity)
            .unwrap()
            .abs_diff_eq(expected, 1e-5)
    );
    runtime.drain_script_outline_changes(|_, _| panic!("faulted property update reached renderer"));
    Ok(())
}

#[test]
fn property_translation_cannot_also_use_a_move_command() -> Result<()> {
    let mut runtime = Runtime::default();
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(
        entity,
        "conflict",
        r#"
        local position = property("zeph/transform","translation")
        local outline = property("zeph/outline","enabled")
        return function()
            assert(outline:get() == nil)
            position:set({x=1,y=2,z=3})
            return {{1,4,5,6}}
        end"#,
        0.0,
    )?;
    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.local_translation(entity), Some(Vec3::ZERO));
    assert!(
        runtime
            .luau_fault(entity)
            .unwrap()
            .contains("already written")
    );
    Ok(())
}

#[test]
fn property_scale_validates_the_composed_branch_before_applying_any_writes() -> Result<()> {
    let mut runtime = Runtime::default();
    let root = runtime.spawn(
        None,
        LocalTransform {
            scale: Vec3::new(-1.0, 1.0, 1.0),
            ..Default::default()
        },
        None,
        Some(Visual::Cube),
    )?;
    runtime.attach_luau(
        root,
        "scale",
        r#"
        local scale = property("zeph/transform","scale")
        return function(tick)
            scale:set({x=if tick == 1 then -2 else -40, y=1, z=1})
            return {}, {visible=false}
        end"#,
        0.0,
    )?;
    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.luau_fault(root), None);
    runtime.set_subtree_visible(root, true)?;
    let child = runtime.spawn(
        Some(root),
        LocalTransform {
            scale: Vec3::splat(50000.0),
            ..Default::default()
        },
        None,
        Some(Visual::Cube),
    )?;
    runtime.advance_current_pose(FRAME)?;
    assert!(
        runtime
            .luau_fault(root)
            .unwrap()
            .contains("world transform")
    );
    let child_world = runtime.extracted_visual_transform(child).unwrap();
    assert_eq!(child_world.x_axis.x, -100000.0);
    Ok(())
}

#[test]
fn property_scale_cannot_interpolate_a_mirrored_axis_through_zero() -> Result<()> {
    let mut runtime = Runtime::default();
    let actor = runtime.spawn(
        None,
        LocalTransform {
            scale: Vec3::new(-1.0, 1.0, 1.0),
            ..Default::default()
        },
        None,
        Some(Visual::Cube),
    )?;
    runtime.attach_luau(
        actor,
        "scale",
        r#"
        local scale = property("zeph/transform","scale")
        return function()
            scale:set({x=1,y=1,z=1})
            return {}
        end"#,
        0.0,
    )?;
    runtime.advance_current_pose(FRAME)?;
    assert!(
        runtime
            .luau_fault(actor)
            .unwrap()
            .contains("preserve each axis sign")
    );
    assert_eq!(
        runtime.extracted_visual_transform(actor).unwrap().x_axis.x,
        -1.0
    );
    Ok(())
}
