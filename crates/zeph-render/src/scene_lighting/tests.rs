use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use zeph_rhi::Extent;

use super::*;
use crate::{
    SceneRenderer,
    editing::{EditCommand, EditSession},
};

mod fog;
mod grade;

const SCENE: &str = "hdr-lighting";

fn showcase() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

fn point(name: &str) -> LocalLight {
    LocalLight {
        name: name.into(),
        attached_to: None,
        position: [-2.0, 3.0, 4.0],
        color: [1.0, 0.4, 0.2],
        intensity: 30.0,
        range: 8.0,
        enabled: true,
        casts_shadows: false,
        spot: None,
    }
}

fn set_lights(lights: Vec<LocalLight>) -> EditCommand {
    EditCommand::SetLocalLights {
        scene: SCENE.into(),
        lights,
    }
}

fn sample(
    project: &Project,
    scene: &mut SceneRenderer,
    seconds: u64,
) -> Result<(LightingUniforms, *const LightingVertex, usize)> {
    let frame = scene.frame_at_current_pose(
        project,
        Extent {
            width: 960,
            height: 600,
        },
        Duration::from_secs(seconds),
    )?;
    frame.with_frame(None, |frame| {
        frame.validate()?;
        let lighting = frame.lighting.context("missing scene lighting")?;
        Ok((
            lighting.uniforms,
            lighting.vertices.as_ptr(),
            lighting.vertices.len(),
        ))
    })
}

#[test]
fn moving_sun_and_overrides_reuse_the_same_world_geometry() -> Result<()> {
    let project = Project::load(&showcase())?;
    let index = project.scene_index(Some(SCENE))?;
    let mut scene = SceneRenderer::new(&project, index)?;
    let (initial, geometry, count) = sample(&project, &mut scene, 0)?;
    scene.configure_lighting(LightingOverrides {
        exposure_ev: Some(1.0),
        environment: Some(LightingEnvironment::Courtyard),
        view: Some(LightingView::Shadow),
    })?;
    let (advanced, current, current_count) = sample(&project, &mut scene, 2)?;
    assert_eq!((current, current_count), (geometry, count));
    assert_eq!(advanced.camera_matrix, initial.camera_matrix);
    assert_ne!(advanced.light_matrix, initial.light_matrix);
    assert_eq!(advanced.settings, [1.0, 1.0, 1.0, 0.0]);
    Ok(())
}

#[test]
fn local_lights_pack_once_in_order_while_cycling_lighting_views() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let spot = SpotCone {
        direction: [0.0, -f32::from_bits(1), 0.0],
        inner_degrees: 20.0,
        outer_degrees: 30.0,
    };
    session.execute(set_lights(vec![
        LocalLight {
            enabled: false,
            ..point("Disabled")
        },
        point("Warm point"),
        LocalLight {
            intensity: 0.0,
            ..point("Off")
        },
        LocalLight {
            position: [1.0, 2.0, 3.0],
            spot: Some(spot.clone()),
            ..point("Down spot")
        },
    ]))?;
    let project = session.project();
    let mut scene = SceneRenderer::new(project, project.scene_index(Some(SCENE))?)?;
    for (seconds, expected_view) in [
        0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 0.0,
    ]
    .into_iter()
    .enumerate()
    {
        let (uniforms, _, _) = sample(project, &mut scene, seconds as u64)?;
        assert_eq!(uniforms.settings[2], expected_view);
        assert_eq!(uniforms.local_light_count, [2, 0, 0, 0]);
        let [point, spot_light, unused @ ..] = uniforms.local_lights;
        assert_eq!(point.position_range, [-2.0, 3.0, 4.0, 8.0]);
        assert_eq!(point.color_intensity, [1.0, 0.4, 0.2, 30.0]);
        assert_eq!(point.cone, [0.0; 4]);
        assert_eq!(spot_light.position_range, [1.0, 2.0, 3.0, 8.0]);
        let [inner, outer] = spot.cosines();
        assert_eq!(spot_light.direction_inner_cos, [0.0, -1.0, 0.0, inner]);
        assert_eq!(spot_light.cone, [outer, 1.0, 0.0, 0.0]);
        assert!(unused.iter().all(|light| light.position_range == [0.0; 4]));
        scene.cycle_lighting_view();
    }
    Ok(())
}

fn manifest() -> Value {
    json!({
        "version": 1,
        "title": "Light contract",
        "default_scene": SCENE,
        "scenes": [
            {
                "id": SCENE,
                "title": "Lighting",
                "background": [0.0, 0.0, 0.0],
                "geometry": {
                    "type": "hdr_lighting",
                    "asset": "mesh/beacon",
                    "exposure_ev": 0.0,
                    "sun_intensity": 2.0
                }
            },
            {
                "id": "triangle",
                "title": "Triangle",
                "background": [0.0, 0.0, 0.0],
                "geometry": { "type": "triangle" }
            }
        ]
    })
}

#[test]
fn environment_intensity_is_independent_of_direct_light_and_exposure() -> Result<()> {
    let mut definition = manifest();
    for (intensity, offset) in [(0.0, -1.0), (1.0, 0.0), (4.0, 3.0)] {
        definition["scenes"][0]["geometry"]["environment_intensity"] = json!(intensity);
        let project =
            Project::read_with_assets(&showcase(), serde_json::to_vec(&definition)?.as_slice())?;
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some(SCENE))?)?;
        let (initial, _, _) = sample(&project, &mut scene, 0)?;
        assert_eq!(initial.environment_irradiance[0], [0.0, 0.0, 0.0, offset]);
        assert_eq!(initial.settings, [0.0; 4]);
        assert_eq!(initial.sun[3], 2.0);
        scene.configure_lighting(LightingOverrides {
            environment: Some(LightingEnvironment::Courtyard),
            view: Some(LightingView::Environment),
            ..Default::default()
        })?;
        let (changed, _, _) = sample(&project, &mut scene, 0)?;
        assert_eq!(changed.settings, [0.0, 1.0, 4.0, 0.0]);
        assert_eq!(
            changed.environment_irradiance,
            initial.environment_irradiance
        );
        assert_eq!(changed.sun, initial.sun);
    }
    definition["scenes"][0]["geometry"]["environment_intensity"] = json!(4.1);
    assert!(Project::read_manifest(serde_json::to_vec(&definition)?.as_slice()).is_err());
    Ok(())
}

#[test]
fn runtime_effect_overrides_restore_authored_gpu_uniforms() -> Result<()> {
    use crate::settings::{SceneEffect, SettingsLayers, SettingsPatch};

    let mut definition = manifest();
    let geometry = &mut definition["scenes"][0]["geometry"];
    geometry["fog"] = json!({"color": [0.2, 0.3, 0.4], "near": 1.0, "far": 10.0, "strength": 0.4});
    geometry["bloom"] = json!({"threshold": 1.2, "intensity": 0.5});
    geometry["ambient_occlusion"] = json!({"radius": 1.0, "intensity": 1.2, "multi_bounce": true});
    let project =
        Project::read_with_assets(&showcase(), serde_json::to_vec(&definition)?.as_slice())?;
    let index = project.scene_index(Some(SCENE))?;
    let mut scene = SceneRenderer::new(&project, index)?;
    let (active, geometry, _) = sample(&project, &mut scene, 0)?;
    assert!(
        active.fog.color_strength[3] > 0.0 && active.bloom[1] > 0.0 && active.ao.settings[1] > 0.0
    );
    assert_eq!(active.ao.settings, [1.0, 1.2, 1.0, 0.0]);
    let off = SettingsPatch {
        fog: Some(SceneEffect::Off),
        bloom: Some(SceneEffect::Off),
        ambient_occlusion: Some(SceneEffect::Off),
        ..SettingsPatch::default()
    };
    scene.apply_runtime_effects(
        SettingsLayers {
            session: Some(&off),
            ..Default::default()
        }
        .effective(),
    );
    let (disabled, same_geometry, _) = sample(&project, &mut scene, 0)?;
    assert_eq!(geometry, same_geometry);
    assert_eq!(disabled.fog.color_strength, [0.0; 4]);
    assert_eq!(disabled.bloom, [0.0; 4]);
    assert_eq!(disabled.ao.settings, [0.0; 4]);
    scene.apply_runtime_effects(SettingsLayers::default().effective());
    let (restored, _, _) = sample(&project, &mut scene, 0)?;
    assert_eq!(restored.fog.color_strength, active.fog.color_strength);
    assert_eq!(restored.bloom, active.bloom);
    assert_eq!(restored.ao.settings, active.ao.settings);
    Ok(())
}

#[test]
fn ambient_occlusion_multi_bounce_edit_is_saved_and_undoable() -> Result<()> {
    let mut definition = manifest();
    definition["scenes"][0]["geometry"]["ambient_occlusion"] =
        json!({"radius": 1.0, "intensity": 1.2});
    let mut session = EditSession::read_manifest(serde_json::to_vec(&definition)?.as_slice())?;
    let current = |session: &EditSession| -> Result<AmbientOcclusionSettings> {
        let document: Value = serde_json::from_slice(&session.manifest_json()?)?;
        Ok(serde_json::from_value(
            document["scenes"][0]["geometry"]["ambient_occlusion"].clone(),
        )?)
    };
    let original = current(&session)?;
    assert!(!original.multi_bounce);
    let enabled = AmbientOcclusionSettings {
        multi_bounce: true,
        ..original
    };
    session.execute(EditCommand::SetAmbientOcclusion {
        scene: SCENE.to_owned(),
        ambient_occlusion: Some(enabled),
    })?;
    assert_eq!(current(&session)?, enabled);
    let reopened = EditSession::read_manifest(session.manifest_json()?.as_slice())?;
    assert_eq!(current(&reopened)?, enabled);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(current(&session)?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(current(&session)?, enabled);
    Ok(())
}

#[test]
fn local_light_edits_round_trip_and_rejected_batches_keep_preview_and_redo() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let initial = session.manifest_json()?;
    let serialized: Value = serde_json::from_slice(&initial)?;
    assert!(
        serialized["scenes"][0]["geometry"]
            .get("local_lights")
            .is_none()
    );
    assert_eq!(
        session.project().scenes[0].local_lights(),
        Some([].as_slice())
    );
    assert_eq!(session.project().scenes[1].local_lights(), None);

    let command: EditCommand = serde_json::from_value(json!({
        "command": "set_local_lights",
        "scene": SCENE,
        "lights": [{
            "name": "Fill",
            "position": [-2.0, 3.0, 4.0],
            "color": [1.0, 0.4, 0.2],
            "intensity": 30.0,
            "range": 8.0
        }]
    }))?;
    session.begin_transaction()?;
    session.preview_transaction([set_lights(vec![point("First preview")]), command.clone()])?;
    let preview = session.manifest_json()?;
    assert_eq!(
        session.project().scenes[0].local_lights(),
        Some([point("Fill")].as_slice())
    );
    let invalid = set_lights(vec![point("Duplicate"), point("Duplicate")]);
    assert!(
        session
            .preview_transaction([set_lights(vec![point("Other")]), invalid.clone()])
            .is_err()
    );
    assert_eq!(session.manifest_json()?, preview);
    assert!(session.commit_transaction()?);
    let serialized: Value = serde_json::from_slice(&preview)?;
    let light = &serialized["scenes"][0]["geometry"]["local_lights"][0];
    assert!(light.get("spot").is_none());
    assert!(light.get("attached_to").is_none());
    let reopened = EditSession::read_manifest(preview.as_slice())?;
    assert_eq!(reopened.manifest_json()?, preview);

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(session.execute(invalid).is_err());
    assert!(
        session
            .execute(EditCommand::SetLocalLights {
                scene: "triangle".into(),
                lights: Vec::new(),
            })
            .is_err()
    );
    session.execute(set_lights(Vec::new()))?;
    assert!(!session.is_dirty());
    assert!(!session.can_undo());
    assert!(session.can_redo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, preview);
    let revision = session.revision();
    session.execute(command)?;
    assert_eq!(session.revision(), revision);
    Ok(())
}

#[test]
fn manifest_rejects_invalid_light_records_and_geometry() -> Result<()> {
    let point = serde_json::to_value(point("Fill"))?;
    let mut valid = manifest();
    valid["scenes"][0]["geometry"]["local_lights"] = json!([point.clone()]);
    Project::read_manifest(serde_json::to_vec(&valid)?.as_slice())?;
    for (field, invalid) in [
        ("name", json!("  ")),
        ("name", json!("x".repeat(65))),
        ("position", json!([0.0, 0.0, 10001.0])),
        ("color", json!([0.0, -0.01, 1.0])),
        ("intensity", json!(10001.0)),
        ("range", json!(0.0)),
        (
            "spot",
            json!({"direction":[0.0,0.0,0.0],"inner_degrees":10.0,"outer_degrees":20.0}),
        ),
        (
            "spot",
            json!({"direction":[0.0,0.0,1.0],"inner_degrees":0.0,"outer_degrees":0.00001}),
        ),
        (
            "spot",
            json!({"direction":[0.0,0.0,1.0],"inner_degrees":20.0,"outer_degrees":90.0}),
        ),
        (
            "spot",
            json!({"direction":[0.0,0.0,1.0],"inner_degrees":10.0,"outer_degrees":20.0,"extra":false}),
        ),
        ("extra", json!(false)),
    ] {
        let mut draft = valid.clone();
        draft["scenes"][0]["geometry"]["local_lights"][0][field] = invalid;
        assert!(
            Project::read_manifest(serde_json::to_vec(&draft)?.as_slice()).is_err(),
            "{field}"
        );
    }
    let too_many = (0..=MAX_LOCAL_LIGHTS)
        .map(|id| {
            let mut light = point.clone();
            light["name"] = json!(format!("Point {id}"));
            light
        })
        .collect();
    valid["scenes"][0]["geometry"]["local_lights"] = Value::Array(too_many);
    assert!(Project::read_manifest(serde_json::to_vec(&valid)?.as_slice()).is_err());
    let mut wrong_geometry = manifest();
    wrong_geometry["scenes"][1]["geometry"]["local_lights"] = json!([point]);
    assert!(Project::read_manifest(serde_json::to_vec(&wrong_geometry)?.as_slice()).is_err());
    Ok(())
}
