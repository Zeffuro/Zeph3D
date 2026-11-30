use std::time::Duration;

use anyhow::Result;
use glam::Vec3;
use zeph_gameplay::{GameplayValue, UiWidgetState};

use super::*;
use crate::{LocalTransform, Visual};

const FRAME: Duration = Duration::from_nanos(16_666_668);

#[test]
fn script_camera_keeps_first_request_until_the_host_takes_it() -> Result<()> {
    let mut runtime = Runtime::default();
    let target = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let first = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let second = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
    assert!(!runtime.script_camera_enabled());
    runtime.configure_script_camera(vec!["overlook".into()], [("marker".into(), target)].into());
    assert!(runtime.script_camera_enabled());
    runtime.attach_luau(
        first,
        "first",
        r#"
        return function(tick, _, _, _, gameplay)
            local camera = gameplay.camera
            if tick == 1 then
                assert(not camera.active and not camera.scripted and camera.can_request)
                return {}, {camera = {
                    action = "play", view = "overlook", face = "marker",
                    hold_ticks = 30, return_ticks = 12,
                }}
            elseif tick == 2 then
                assert(camera.active and camera.scripted and not camera.can_request)
                return {}
            end
            assert(camera.active and camera.scripted and camera.can_request)
            return {}, {camera = {action = "return"}}
        end
    "#,
        0.0,
    )?;
    runtime.attach_luau(
        second,
        "second",
        r#"
        return function(_, _, _, _, gameplay)
            local camera = gameplay.camera
            assert(not camera.active and not camera.scripted and not camera.can_request)
            return {{1, 1, 0, 0}}, {visible = false, camera = {
                action = "play", view = "overlook",
            }}
        end
    "#,
        0.0,
    )?;

    assert_eq!(runtime.advance_current_pose(Duration::ZERO)?.time.tick, 0);
    assert_eq!(runtime.take_script_camera_command(), None);
    runtime.advance_current_pose(FRAME)?;
    assert!(
        runtime
            .luau_fault(second)
            .unwrap()
            .contains("disabled for this update")
    );
    assert_eq!(runtime.local_translation(second), Some(Vec3::ZERO));
    assert!(runtime.extracted_transform(second).is_some());
    runtime.set_script_camera_status(true, true, true);
    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.luau_fault(first), None);
    assert_eq!(
        runtime.take_script_camera_command(),
        Some(CameraRequest::Play {
            view: "overlook".into(),
            hold_ticks: 30,
            return_ticks: 12,
            face: Some(target),
        }),
    );
    assert_eq!(runtime.take_script_camera_command(), None);
    runtime.advance_current_pose(FRAME)?;
    assert_eq!(runtime.luau_fault(first), None);
    assert_eq!(
        runtime.take_script_camera_command(),
        Some(CameraRequest::Return)
    );
    Ok(())
}

#[test]
fn script_camera_rejects_invalid_mixed_batches_without_claiming_the_mailbox() -> Result<()> {
    let mut runtime = Runtime::default();
    runtime.configure_script_camera(vec!["overlook".into()], HashMap::new());
    runtime.set_initial_gameplay_values([("score".into(), GameplayValue::Integer(0))].into())?;
    runtime.set_initial_ui_widgets(
        [(
            "panel".into(),
            UiWidgetState {
                visible: true,
                enabled: true,
            },
        )]
        .into(),
    )?;
    let mut rejected = Vec::new();
    for (name, output, expected_fault) in [
        (
            "bad target",
            r#"return {{1, 1, 0, 0}}, {visible = false,
            integers = {score = 1}, ui = {panel = {visible = false}},
            camera = {action = "play", view = "overlook", face = "ungranted"}}"#,
            "ungranted",
        ),
        (
            "bad movement",
            r#"return {{1, 1, 0, 0}, {2, 1, 0, 0}}, {visible = false,
            integers = {score = 2}, ui = {panel = {visible = false}},
            camera = {action = "play", view = "overlook"}}"#,
            "cannot move actor 2",
        ),
    ] {
        let entity = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
        runtime.attach_luau(
            entity,
            name,
            &format!("return function() {output} end"),
            0.0,
        )?;
        rejected.push((entity, expected_fault));
    }
    let accepted = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(accepted, "accepted", r#"
        return function(_, _, _, _, gameplay)
            assert(gameplay.camera.can_request and gameplay.integers.score == 0)
            assert(gameplay.ui.panel.visible)
            return {}, {camera = {action = "play", view = "overlook", hold_ticks = 5, return_ticks = 0}}
        end
    "#, 0.0)?;

    runtime.advance_current_pose(FRAME)?;
    for (entity, expected_fault) in rejected {
        assert!(runtime.luau_fault(entity).unwrap().contains(expected_fault));
        assert_eq!(runtime.local_translation(entity), Some(Vec3::ZERO));
        assert!(runtime.extracted_transform(entity).is_some());
    }
    assert_eq!(runtime.gameplay_integer("score"), Some(0));
    assert!(runtime.ui_widget_states().unwrap().1["panel"].visible);
    assert_eq!(runtime.luau_fault(accepted), None);
    assert_eq!(
        runtime.take_script_camera_command(),
        Some(CameraRequest::Play {
            view: "overlook".into(),
            hold_ticks: 5,
            return_ticks: 0,
            face: None,
        }),
    );
    Ok(())
}
