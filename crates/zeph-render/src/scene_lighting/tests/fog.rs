use glam::{Vec3, Vec4};

use super::*;
use crate::{EditorCamera, EditorProjection};

const FOG: FogSettings = FogSettings {
    enabled: true,
    color: [0.3, 0.6, 0.8],
    near: 4.0,
    far: 11.0,
    strength: 1.0,
};

fn set_fog(fog: Option<FogSettings>) -> EditCommand {
    EditCommand::SetFog {
        scene: SCENE.into(),
        fog,
    }
}

#[test]
fn fog_edits_preserve_preview_history_and_the_saved_manifest() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let initial = session.manifest_json()?;
    let serialized: Value = serde_json::from_slice(&initial)?;
    assert!(serialized["scenes"][0]["geometry"].get("fog").is_none());
    assert!(session.project().scenes[0].is_lighting());
    assert_eq!(session.project().scenes[0].fog(), None);
    assert!(!session.project().scenes[1].is_lighting());

    let command: EditCommand = serde_json::from_value(json!({
        "command": "set_fog", "scene": SCENE,
        "fog": {"color": FOG.color, "near": FOG.near, "far": FOG.far}
    }))?;
    let disabled = FogSettings {
        enabled: false,
        ..FOG
    };
    let invalid = FogSettings {
        near: f32::NAN,
        ..FOG
    };
    session.begin_transaction()?;
    session.preview_transaction([command.clone(), set_fog(Some(disabled))])?;
    let preview = session.manifest_json()?;
    assert_eq!(session.project().scenes[0].fog(), Some(disabled));
    assert!(
        session
            .preview_transaction([command.clone(), set_fog(Some(invalid))])
            .is_err()
    );
    assert_eq!(session.manifest_json()?, preview);
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, initial);

    session.begin_transaction()?;
    session.preview_transaction([set_fog(Some(disabled)), command.clone()])?;
    assert!(session.commit_transaction()?);
    assert_eq!(session.project().scenes[0].fog(), Some(FOG));
    let committed = session.manifest_json()?;
    let reopened = EditSession::read_manifest(committed.as_slice())?;
    assert_eq!(reopened.manifest_json()?, committed);
    assert_eq!(reopened.project().scenes[0].fog(), Some(FOG));

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(session.execute(set_fog(Some(invalid))).is_err());
    assert!(
        session
            .execute(EditCommand::SetFog {
                scene: "triangle".into(),
                fog: None
            })
            .is_err()
    );
    session.execute(set_fog(None))?;
    assert!(!session.is_dirty());
    assert!(!session.can_undo());
    assert!(session.can_redo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, committed);
    let revision = session.revision();
    session.execute(command)?;
    assert_eq!(session.revision(), revision);

    session.execute(set_fog(None))?;
    assert_eq!(session.manifest_json()?, initial);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, committed);
    Ok(())
}

#[test]
fn fog_manifest_rejects_malformed_and_out_of_range_values() -> Result<()> {
    let mut valid = manifest();
    valid["scenes"][0]["geometry"]["fog"] = json!({
        "color": [0.0, 0.5, 1.0], "near": 0.0, "far": 0.001
    });
    let project = Project::read_manifest(serde_json::to_vec(&valid)?.as_slice())?;
    assert_eq!(
        project.scenes[0].fog(),
        Some(FogSettings {
            color: [0.0, 0.5, 1.0],
            near: 0.0,
            far: 0.001,
            ..FOG
        })
    );
    for (field, invalid) in [
        ("color", json!([0.0, 0.0, 1.01])),
        ("near", json!(-0.1)),
        ("far", json!(10_001.0)),
        ("far", json!(0.0)),
        ("far", json!(0.0009)),
        ("strength", json!(-0.1)),
        ("strength", json!(1.1)),
        ("extra", json!(true)),
    ] {
        let mut draft = valid.clone();
        draft["scenes"][0]["geometry"]["fog"][field] = invalid;
        assert!(
            Project::read_manifest(serde_json::to_vec(&draft)?.as_slice()).is_err(),
            "{field}"
        );
    }
    let mut wrong_geometry = manifest();
    wrong_geometry["scenes"][1]["geometry"]["fog"] = serde_json::to_value(FOG)?;
    assert!(Project::read_manifest(serde_json::to_vec(&wrong_geometry)?.as_slice()).is_err());
    Ok(())
}

fn sample_fog(
    project: &Project,
    scene: &mut SceneRenderer,
    camera: &EditorCamera,
    extent: Extent,
) -> Result<FogUniform> {
    let frame = scene.frame_at_current_pose_with_camera(project, extent, Duration::ZERO, camera)?;
    frame.with_frame(None, |frame| {
        frame.validate()?;
        Ok(frame
            .lighting
            .context("missing scene lighting")?
            .uniforms
            .fog)
    })
}

#[test]
fn fog_depth_tracks_the_camera_in_both_projections() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    session.execute(set_fog(Some(FOG)))?;
    let project = session.project();
    let index = project.scene_index(Some(SCENE))?;
    let mut scene = SceneRenderer::new(project, index)?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    for projection in [
        EditorProjection::Perspective,
        EditorProjection::Orthographic,
    ] {
        let mut camera = EditorCamera::for_scene(&project.scenes[index]);
        camera.set_projection(projection)?;
        let eye = Vec3::from_array(camera.eye());
        let front = (Vec3::from_array(camera.target()) - eye).normalize();
        let point = eye + 7.0 * front + 2.0 * front.cross(Vec3::Y).normalize();

        let uniforms = sample_fog(project, &mut scene, &camera, extent)?;
        assert_eq!(uniforms.color_strength, [0.3, 0.6, 0.8, 1.0]);
        assert_eq!(uniforms.distance, [4.0, 11.0, 0.0, 0.0]);
        let plane = Vec4::from_array(uniforms.view_depth);
        assert!(plane.truncate().abs_diff_eq(front, 1e-6));
        assert!(plane.dot(eye.extend(1.0)).abs() < 1e-5);
        assert!((plane.dot(point.extend(1.0)) - 7.0).abs() < 1e-5);

        camera.fly([0.0; 2], [0.0, 0.0, 2.0])?;
        let moved = sample_fog(
            project,
            &mut scene,
            &camera,
            Extent {
                width: 481,
                height: 331,
            },
        )?;
        let plane = Vec4::from_array(moved.view_depth);
        assert!(plane.truncate().abs_diff_eq(front, 1e-6));
        assert!((plane.dot(point.extend(1.0)) - 5.0).abs() < 1e-5);
    }
    Ok(())
}

#[test]
fn inactive_fog_packs_as_zero() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    for fog in [
        None,
        Some(FogSettings {
            enabled: false,
            ..FOG
        }),
        Some(FogSettings {
            strength: 0.0,
            ..FOG
        }),
    ] {
        session.execute(set_fog(fog))?;
        let project = session.project();
        let mut scene = SceneRenderer::new(project, project.scene_index(Some(SCENE))?)?;
        let (uniforms, _, _) = sample(project, &mut scene, 0)?;
        assert_eq!(uniforms.fog.view_depth, [0.0; 4]);
        assert_eq!(uniforms.fog.color_strength, [0.0; 4]);
        assert_eq!(uniforms.fog.distance, [0.0; 4]);
    }
    Ok(())
}
