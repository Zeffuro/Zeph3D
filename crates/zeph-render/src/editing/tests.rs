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
        EditCommand::SetProjectSettings {
            settings: crate::settings::SettingsPatch {
                window_mode: Some(crate::settings::WindowMode::Borderless),
                ..Default::default()
            },
        },
        EditCommand::SetDefaultScene {
            scene: "beacon".into(),
        },
        EditCommand::SetSceneTitle {
            scene: "beacon".into(),
            title: "Edited Beacon".into(),
        },
        EditCommand::SetSceneFolder {
            scene: "beacon".into(),
            folder: Some("Worlds/City".into()),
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
            mode: ReparentMode::KeepLocal,
        },
        EditCommand::ReparentEntity {
            scene: scene(),
            entity: "beacon".into(),
            parent: Some("missing".into()),
            mode: ReparentMode::KeepLocal,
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
                material: None,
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
        mode: ReparentMode::KeepLocal,
    })?;
    session.execute(EditCommand::SetEntityVisual {
        scene: scene(),
        entity: "right-marker".into(),
        visual: Some(EntityVisual::Mesh {
            asset: AssetId::parse("mesh/beacon")?,
            material: None,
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

fn workshop_transform(entity: &str, transform: EntityTransform) -> EditCommand {
    EditCommand::SetEntityTransform {
        scene: "entity-workshop".into(),
        entity: entity.into(),
        transform,
    }
}

fn workshop_delete(entity: &str) -> EditCommand {
    EditCommand::DeleteEntity {
        scene: "entity-workshop".into(),
        entity: entity.into(),
    }
}

#[test]
fn drag_previews_replace_the_previous_batch_and_commit_one_revision() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let original = session.manifest_json()?;
    let original_title = session.project().title.clone();
    let original_revision = session.revision();

    session.begin_transaction()?;
    session.preview_transaction([
        EditCommand::SetProjectTitle {
            title: "Preview".into(),
        },
        workshop_transform(
            "assembly",
            EntityTransform {
                translation: [2.0, -0.0, 0.0],
                ..Default::default()
            },
        ),
    ])?;
    assert_eq!(session.project().title, "Preview");
    assert_eq!(session.revision(), original_revision);
    assert!(!session.is_dirty());
    assert!(session.mark_saved().is_err());

    session.preview_transaction([workshop_transform(
        "assembly",
        EntityTransform {
            translation: [5.0, -0.0, 0.0],
            ..Default::default()
        },
    )])?;
    assert_eq!(session.project().title, original_title);
    let edited = session.manifest_json()?;
    assert!(session.commit_transaction()?);
    assert!(session.is_dirty());
    let edited_revision = session.revision();
    session.mark_saved()?;
    assert_eq!(session.saved_revision(), edited_revision);
    assert!(!session.is_dirty());

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    assert_eq!(session.revision(), original_revision);
    assert!(session.is_dirty());
    assert!(!session.can_undo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, edited);
    assert_eq!(session.revision(), edited_revision);
    assert!(!session.is_dirty());
    Ok(())
}

#[test]
fn rejected_compound_preview_keeps_the_last_preview_and_cancel_preserves_redo() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Redo me".into(),
    })?;
    let redo_manifest = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    let original = session.manifest_json()?;

    assert!(session.cancel_transaction().is_err());
    assert!(session.commit_transaction().is_err());
    assert!(session.preview_transaction([]).is_err());
    session.begin_transaction()?;
    session.preview_transaction([
        workshop_delete("left-marker"),
        workshop_transform(
            "right-marker",
            EntityTransform {
                translation: [3.0, 0.0, 0.0],
                ..Default::default()
            },
        ),
    ])?;
    let preview = session.manifest_json()?;
    assert!(session.begin_transaction().is_err());
    assert!(!session.can_redo());
    assert!(session.execute(EditCommand::Redo {}).is_err());
    let rejected = session
        .preview_transaction([
            EditCommand::SetProjectTitle {
                title: "Rejected".into(),
            },
            workshop_transform(
                "assembly",
                EntityTransform {
                    translation: [999_999.0, 0.0, 0.0],
                    ..Default::default()
                },
            ),
            workshop_transform(
                "left-marker",
                EntityTransform {
                    translation: [2.0, 0.0, 0.0],
                    ..Default::default()
                },
            ),
        ])
        .unwrap_err();
    assert!(rejected.to_string().contains("out-of-range"));
    assert_eq!(session.manifest_json()?, preview);
    assert!(
        session
            .preview_transaction([workshop_delete("right-marker"), EditCommand::Undo {},])
            .is_err()
    );
    assert_eq!(session.manifest_json()?, preview);
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.is_dirty());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, redo_manifest);
    Ok(())
}

#[test]
fn no_op_compound_preserves_history_and_a_new_committed_branch_clears_redo() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let original = session.manifest_json()?;
    let original_revision = session.revision();
    let title = session.project().title.clone();
    let last_entity = session
        .inspect_scene("entity-workshop")?
        .scene
        .entities()
        .context("missing authored entities")?
        .entities
        .last()
        .context("empty authored scene")?
        .clone();
    session.execute(EditCommand::SetProjectTitle {
        title: "Saved branch".into(),
    })?;
    session.mark_saved()?;
    let saved_revision = session.saved_revision();
    session.execute(EditCommand::Undo {})?;

    session.begin_transaction()?;
    session.preview_transaction([
        EditCommand::SetProjectTitle {
            title: "Intermediate".into(),
        },
        workshop_delete(&last_entity.id),
        EditCommand::CreateEntity {
            scene: "entity-workshop".into(),
            entity: last_entity,
        },
        EditCommand::SetProjectTitle { title },
    ])?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, original);
    assert_eq!(session.revision(), original_revision);
    assert!(!session.can_undo());
    assert!(session.can_redo());

    session.begin_transaction()?;
    session.preview_transaction([
        workshop_transform("right-marker", Default::default()),
        workshop_delete("right-marker"),
        workshop_transform(
            "left-marker",
            EntityTransform {
                translation: [4.0, 0.0, 0.0],
                ..Default::default()
            },
        ),
        EditCommand::SetProjectTitle {
            title: "New branch".into(),
        },
    ])?;
    let edited = session.manifest_json()?;
    assert!(session.commit_transaction()?);
    assert_eq!(session.saved_revision(), saved_revision);
    assert_ne!(session.revision(), saved_revision);
    assert!(session.is_dirty());
    assert!(!session.can_redo());
    assert_eq!(session.manifest_json()?, edited);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, edited);
    Ok(())
}

#[test]
fn transaction_distinguishes_signed_zero_without_affecting_direct_no_op_history() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let original = session.manifest_json()?;
    let rotation = [0.0, -18.0, 0.0];
    session.begin_transaction()?;
    session.preview_transaction([workshop_transform(
        "assembly",
        EntityTransform {
            translation: [0.0, -0.0, 0.0],
            rotation_degrees: rotation,
            ..Default::default()
        },
    )])?;
    assert!(session.commit_transaction()?);
    assert!(session.is_dirty());
    let edited = session.manifest_json()?;
    assert_ne!(edited, original);
    session.execute(EditCommand::Undo {})?;
    assert!(!session.is_dirty());
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, edited);
    session.mark_saved()?;
    let title = session.project().title.clone();
    session.execute(EditCommand::SetProjectTitle { title })?;
    assert!(!session.is_dirty());
    session.execute(EditCommand::Undo {})?;
    assert!(!session.is_dirty());
    assert_eq!(session.manifest_json()?, edited);
    Ok(())
}
