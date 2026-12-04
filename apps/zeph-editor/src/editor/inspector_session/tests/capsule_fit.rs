use serde_json::json;
use zeph_render::components::{CHARACTER_MOTOR_3D_ID, MotorShape3d};

use super::*;
use crate::editor::character::capsule_fit::LABEL;

fn setup(controller: bool, accessory: bool) -> Result<Replay> {
    let mut entities = vec![
        json!({"id":"actor","name":"Walker"}),
        json!({"id":"body","name":"Body mesh","parent":"actor","visual":{"type":"cube"},
               "transform":{"translation":[0,1.25,0],"scale":[0.4,1.0,0.3]}}),
        json!({"id":"wall","name":"Unrelated wall","visual":{"type":"cube"}}),
    ];
    if accessory {
        entities.push(
            json!({"id":"hat","name":"Hat mesh","parent":"actor","visual":{"type":"cube"},
                      "transform":{"translation":[0,2.4,0],"scale":[0.25,0.2,0.25]}}),
        );
    }
    if !controller {
        entities[0]["components"] =
            json!([{"type":CHARACTER_MOTOR_3D_ID,"version":1,"fields":{"speed":3.0}}]);
    }
    let mut geometry = json!({"type":"entities","entities":entities});
    if controller {
        geometry["character"] = json!({"actor":"actor","colliders":[]});
    }
    let data = json!({"version":1,"title":"Fit from child","default_scene":SCENE,
        "scenes":[{"id":SCENE,"title":"Room","background":[0,0,0],"geometry":geometry}]});
    let session = EditSession::read_manifest(serde_json::to_vec(&data)?.as_slice())?;
    let mut replay = Replay {
        editor: Editor::from_session(session, Path::new("."), None),
        context: egui::Context::default(),
        time: 0.0,
    };
    replay
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    replay.editor.select(SCENE.into());
    replay.editor.refresh_entities(Some("actor"));
    Ok(replay)
}

#[test]
fn character_capsule_fit_inspector_uses_only_child_in_one_click() -> Result<()> {
    let mut replay = setup(true, false)?;
    let before = replay.editor.session.manifest_json()?;
    let old = replay.scene().character.clone().unwrap();
    replay.click(LABEL);
    let new = replay.scene().character.as_ref().unwrap();
    assert_eq!(
        (new.feet_offset, new.motor.height, new.motor.radius),
        (0.25, 2.0, old.motor.radius)
    );
    assert_eq!(new.actor, old.actor);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, before);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn character_motor_box_shape_is_undoable_in_both_inspectors() -> Result<()> {
    for controller in [false, true] {
        let mut replay = setup(controller, false)?;
        let before = replay.editor.session.manifest_json()?;
        replay.click("Capsule");
        replay.click("Box");
        let scene = replay.scene();
        let motor = if controller {
            scene.character.as_ref().unwrap().motor
        } else {
            scene.entities[0]
                .components
                .character_motor_3d()
                .unwrap()
                .motor
        };
        assert_eq!(
            motor.shape,
            MotorShape3d::Box {
                width: 0.7,
                depth: 0.7
            }
        );
        if !controller {
            let error = replay
                .editor
                .fit_motor_capsule("actor".into(), "body")
                .unwrap_err();
            assert!(error.to_string().contains("Choose Capsule"));
        }
        replay.editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(replay.editor.session.manifest_json()?, before);
    }
    Ok(())
}

#[test]
fn character_capsule_fit_inspector_multi_visual_choice_preserves_motor_fields() -> Result<()> {
    let mut replay = setup(false, true)?;
    let before = replay.editor.session.manifest_json()?;
    replay.click(LABEL);
    assert_eq!(before, replay.editor.session.manifest_json()?);
    replay.click("Hat mesh");
    let motor = replay.scene().entities[0]
        .components
        .character_motor_3d()
        .unwrap();
    assert!((motor.feet_offset - 2.2).abs() < 1e-5);
    assert!((motor.motor.height - 0.4).abs() < 1e-5);
    assert!((motor.motor.radius - 0.2).abs() < 1e-5);
    assert_eq!(motor.motor.speed, 3.0);
    let changed = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    replay.click(LABEL);
    replay.click("Hat mesh");
    assert_eq!(replay.editor.session.revision(), revision);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, before);
    assert!(!replay.editor.session.can_undo());
    replay.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, changed);
    Ok(())
}
