use std::{path::Path, time::Duration};

use serde_json::Value;
use zeph_rhi::Extent;

use super::*;
use crate::SceneRenderer;

fn showcase() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

#[test]
fn showcase_round_trips_semantic_geometry_without_runtime_state() -> Result<()> {
    let session = EditSession::load(&showcase())?;
    let bytes = session.manifest_json()?;
    let manifest: Value = serde_json::from_slice(&bytes)?;
    assert!(manifest.get("mesh_ids").is_none());
    assert!(manifest.get("meshes").is_none());
    assert!(manifest.get("textures").is_none());
    assert!(manifest.get("audio_paths").is_none());
    let restored = EditSession::read_manifest(bytes.as_slice())?;
    assert_eq!(restored.manifest_json()?, bytes);
    assert_eq!(restored.inspect().assets, session.inspect().assets);
    assert!(
        restored
            .inspect()
            .scenes
            .iter()
            .any(|scene| scene.id == "hybrid")
    );
    let hybrid = restored.inspect_scene("hybrid")?;
    assert_eq!(
        hybrid.camera_projection(),
        Some(CameraProjection::Isometric)
    );
    assert_eq!(hybrid.assets.len(), 2);
    let audio = restored.inspect_scene("spatial-audio")?;
    assert_eq!(audio.assets.len(), 1);
    assert_eq!(audio.assets[0].as_str(), "audio/showcase-chime");
    assert_eq!(
        restored.inspect_scene("bitmap-text")?.camera_projection(),
        None
    );
    Ok(())
}

#[test]
fn undo_and_redo_preserve_exact_values_and_edit_runtime() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let before = session.manifest_json()?;
    let commands = [
        EditCommand::SetProjectTitle {
            title: "Test Project".into(),
        },
        EditCommand::SetDefaultScene {
            scene: "beacon".into(),
        },
        EditCommand::SetSceneTitle {
            scene: "beacon".into(),
            title: "Edited Beacon".into(),
        },
        EditCommand::SetSceneBackground {
            scene: "beacon".into(),
            color: [0.2, 0.3, -0.0],
        },
        EditCommand::SetSceneProjection {
            scene: "beacon".into(),
            projection: CameraProjection::Isometric,
        },
    ];
    let count = commands.len();
    for command in commands {
        session.execute(command)?;
    }
    let after = session.manifest_json()?;
    let project = session.project();
    let mut renderer = SceneRenderer::new(project, project.scene_index(None)?)?;
    let frame = renderer.frame(
        project,
        Extent {
            width: 960,
            height: 600,
        },
        Duration::ZERO,
    )?;
    assert!(!frame.vertices.is_empty());
    assert_eq!(frame.vertices[0].clip_position[3], 1.0);
    assert_eq!(
        session.inspect_scene("beacon")?.background()[2].to_bits(),
        (-0.0_f32).to_bits()
    );
    for _ in 0..count {
        session.execute(EditCommand::Undo {})?;
    }
    assert_eq!(session.manifest_json()?, before);
    assert!(session.execute(EditCommand::Undo {}).is_err());
    for _ in 0..count {
        session.execute(EditCommand::Redo {})?;
    }
    assert_eq!(session.manifest_json()?, after);
    assert!(session.execute(EditCommand::Redo {}).is_err());
    Ok(())
}

#[test]
fn rejected_changes_keep_history_and_successful_branch_cuts_redo() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Draft".into(),
    })?;
    session.execute(EditCommand::Undo {})?;
    let before = session.manifest_json()?;
    for command in [
        EditCommand::SetProjectTitle { title: " ".into() },
        EditCommand::SetSceneTitle {
            scene: "beacon".into(),
            title: " ".into(),
        },
        EditCommand::SetDefaultScene {
            scene: "missing".into(),
        },
        EditCommand::SetSceneTitle {
            scene: "missing".into(),
            title: "New".into(),
        },
        EditCommand::SetSceneBackground {
            scene: "beacon".into(),
            color: [0.0, f32::NAN, 1.0],
        },
        EditCommand::SetSceneProjection {
            scene: "bitmap-text".into(),
            projection: CameraProjection::Isometric,
        },
    ] {
        assert!(session.execute(command).is_err());
        assert_eq!(session.manifest_json()?, before);
        assert!(!session.inspect().can_undo);
        assert!(session.inspect().can_redo);
    }
    session.execute(EditCommand::SetProjectTitle {
        title: "Different branch".into(),
    })?;
    assert!(session.execute(EditCommand::Redo {}).is_err());
    assert!(session.inspect().can_undo);
    Ok(())
}

#[test]
fn rejects_unknown_fields_and_corrupt_commands_or_manifests() {
    for command in [
        r#"{"command":"set_scene_title","scene":"cube","title":"Edited","extra":0}"#,
        r#"{"command":"undo","extra":0}"#,
        r#"{"command":"unrecognized"}"#,
        r#"{"command":"set_default_scene","scene":0}"#,
        r#"{"command":"redo""#,
    ] {
        assert!(
            serde_json::from_str::<EditCommand>(command).is_err(),
            "{command}"
        );
    }
    for manifest in [
        r#"{"version":1,"title":"Project","default_scene":"triangle","scenes":["#,
        r#"{"version":2,"title":"Project","default_scene":"triangle","scenes":[]}"#,
        r#"{"version":1,"title":"Project","default_scene":"triangle","scenes":[],"unknown":0}"#,
    ] {
        assert!(EditSession::read_manifest(manifest.as_bytes()).is_err());
    }
}

#[test]
fn authored_entity_edits_preserve_order_and_reject_invalid_hierarchies() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let scene = || "entity-workshop".to_owned();
    let original = session.manifest_json()?;
    session.execute(EditCommand::DeleteEntity {
        scene: scene(),
        entity: "left-marker".into(),
    })?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);

    for rejected in [
        EditCommand::ReparentEntity {
            scene: scene(),
            entity: "assembly".into(),
            parent: Some("left-marker".into()),
        },
        EditCommand::ReparentEntity {
            scene: scene(),
            entity: "beacon".into(),
            parent: Some("missing".into()),
        },
        EditCommand::DeleteEntity {
            scene: scene(),
            entity: "assembly".into(),
        },
        EditCommand::SetEntityTransform {
            scene: scene(),
            entity: "assembly".into(),
            transform: EntityTransform {
                scale: [1e-32; 3],
                ..Default::default()
            },
        },
        EditCommand::SetEntityVisual {
            scene: scene(),
            entity: "beacon".into(),
            visual: Some(EntityVisual::Mesh {
                asset: AssetId::parse("mesh/missing")?,
            }),
        },
    ] {
        assert!(session.execute(rejected).is_err());
        assert_eq!(session.manifest_json()?, original);
        assert!(!session.inspect().can_undo);
        assert!(session.inspect().can_redo);
    }

    session.execute(EditCommand::ReparentEntity {
        scene: scene(),
        entity: "right-marker".into(),
        parent: Some("assembly".into()),
    })?;
    session.execute(EditCommand::SetEntityVisual {
        scene: scene(),
        entity: "right-marker".into(),
        visual: Some(EntityVisual::Mesh {
            asset: AssetId::parse("mesh/beacon")?,
        }),
    })?;
    let edited = session.manifest_json()?;
    let restored = EditSession::read_manifest(edited.as_slice())?;
    let scene = restored.inspect_scene("entity-workshop")?;
    let entities = scene
        .scene
        .entities()
        .context("missing authored entities")?;
    assert_eq!(entities.entities[3].parent.as_deref(), Some("assembly"));
    assert!(matches!(
        entities.entities[3].visual,
        Some(EntityVisual::Mesh { .. })
    ));
    assert_eq!(scene.assets.len(), 1);
    assert_eq!(restored.manifest_json()?, edited);
    Ok(())
}
