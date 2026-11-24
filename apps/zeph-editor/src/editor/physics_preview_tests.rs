use std::path::Path;

use anyhow::Result;
use zeph_render::ConstraintMotion;

use super::*;

fn editor() -> Result<Editor> {
    let manifest = br#"{
        "version":1,"title":"Physics","default_scene":"lab","scenes":[{
            "id":"lab","title":"Lab","background":[0,0,0],"geometry":{
                "type":"physics_2d","gravity":[0,-9.81],"bodies":[
                    {"kind":"static","position":[0,0],"color":[0.2,0.3,0.4],"collider":{"type":"box","half_extents":[0.2,0.2]}},
                    {"position":[0.5,0],"color":[0.9,0.4,0.1],"collider":{"type":"box","half_extents":[0.5,0.1]}}
                ]
            }
        }]
    }"#;
    let mut editor = Editor::from_session(
        EditSession::read_manifest(&manifest[..])?,
        Path::new("."),
        None,
    );
    editor.restart_preview = None;
    Ok(editor)
}

#[test]
fn physics_edits_and_history_rebuild_the_preview_at_its_current_tick() -> Result<()> {
    let commands = [
        EditCommand::SetPhysicsCollider {
            scene: "lab".into(),
            body: 1,
            collider: PhysicsCollider::Ball { radius: 0.3 },
        },
        EditCommand::SetPhysicsHinges {
            scene: "lab".into(),
            joints: vec![PhysicsHinge {
                bodies: [0, 1],
                local_anchors: [[0.0; 3], [-0.5, 0.0, 0.0]],
                local_axes: None,
                contacts_enabled: false,
            }],
        },
        EditCommand::SetPhysicsConstraints {
            scene: "lab".into(),
            constraints: vec![PhysicsConstraint {
                bodies: [0, 1],
                local_anchors: [[0.0; 3], [-0.5, 0.0, 0.0]],
                local_euler_degrees: [[0.0; 3]; 2],
                motion: ConstraintMotion::Fixed,
                contacts_enabled: false,
            }],
        },
    ];
    for command in commands {
        let mut editor = editor()?;
        for edit in [command, EditCommand::Undo {}, EditCommand::Redo {}] {
            editor.apply_edit(edit)?;
            assert!(matches!(
                editor.restart_preview.take(),
                Some(PreviewRestart::PreserveTick)
            ));
        }
    }
    Ok(())
}

#[test]
fn unchanged_physics_keeps_the_current_preview() -> Result<()> {
    let mut editor = editor()?;
    for edit in [
        EditCommand::SetPhysicsHinges {
            scene: "lab".into(),
            joints: Vec::new(),
        },
        EditCommand::SetProjectTitle {
            title: "Renamed".into(),
        },
        EditCommand::Undo {},
        EditCommand::Redo {},
    ] {
        editor.apply_edit(edit)?;
        assert!(editor.restart_preview.is_none());
    }
    Ok(())
}
