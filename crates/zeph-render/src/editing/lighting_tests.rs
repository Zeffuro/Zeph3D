use anyhow::Result;
use serde_json::{Value, json};

use super::{EditCommand, EditSession};
use crate::{FogSettings, HdrSettings, ParticleEmitterSettings, Project, ScreenEdgeSettings};

const SCENE: &str = "assembly";
const LEGACY_GEOMETRY: &str = concat!(
    r#"{"type":"hdr_lighting","asset":"mesh/sample","exposure_ev":-0.4,"#,
    r#""environment":"studio","sun_intensity":8.5,"#,
    r#""fog":{"enabled":true,"color":[0.0,0.5,1.0],"near":0.0,"far":8.0,"strength":1.0},"#,
    r#""swatch_emission":[1.0,2.0]}"#,
);

fn manifest() -> Value {
    json!({
        "version": 1,
        "title": "Assembly",
        "default_scene": SCENE,
        "scenes": [{
            "id": SCENE, "title": "Assembly", "background": [0, 0, 0],
            "geometry": {
                "type": "entities",
                "entities": [{"id": "cube", "name": "Cube", "visual": {"type": "cube"}}]
            }
        }]
    })
}

fn read(manifest: &Value) -> Result<Project> {
    Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
}

fn set_hdr(settings: Option<HdrSettings>) -> EditCommand {
    EditCommand::SetEntityHdr {
        scene: SCENE.into(),
        hdr: settings.map(Box::new),
    }
}

fn set_particles(settings: Option<ParticleEmitterSettings>) -> EditCommand {
    EditCommand::SetParticleEmitter {
        scene: SCENE.into(),
        entity: "cube".into(),
        emitter: settings,
    }
}

#[test]
fn screen_edges_are_optional_and_validate_before_scene_history() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let edges: EditCommand = serde_json::from_value(json!({
        "command": "set_screen_edges", "scene": SCENE, "screen_edges": {"width": 3}
    }))?;
    assert!(session.execute(edges.clone()).is_err());
    session.execute(set_hdr(Some(HdrSettings::default())))?;
    let off = session.manifest_json()?;
    assert!(session.project().scenes[0].screen_edges().is_none());
    let revision = session.revision();
    assert!(
        session
            .execute(EditCommand::SetScreenEdges {
                scene: SCENE.into(),
                screen_edges: Some(ScreenEdgeSettings {
                    crease_angle: f32::NAN,
                    ..Default::default()
                }),
            })
            .is_err()
    );
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, off);
    session.execute(edges)?;
    let on = session.manifest_json()?;
    assert_eq!(
        read(&serde_json::from_slice(&on)?)?.scenes[0]
            .screen_edges()
            .unwrap()
            .width,
        3
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, off);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, on);
    let mut invalid: Value = serde_json::from_slice(&on)?;
    invalid["scenes"][0]["hdr"]["screen_edges"]["width"] = json!(5);
    assert!(read(&invalid).is_err());
    Ok(())
}

#[test]
fn entity_hdr_manifest_defaults_preserve_legacy_lighting_shape_and_validation() -> Result<()> {
    let mut entity = manifest();
    entity["scenes"][0]["hdr"] = json!({});
    let project = read(&entity)?;
    let scene = &project.scenes[0];
    assert_eq!(scene.hdr(), Some(&HdrSettings::default()));
    assert!(scene.is_lighting());
    assert!(scene.supports_entity_hdr());
    entity["scenes"][0]["hdr"] = json!({"sun_intensity": 3.0});
    assert_eq!(
        read(&entity)?.scenes[0].hdr(),
        Some(&HdrSettings {
            sun_intensity: 3.0,
            ..HdrSettings::default()
        })
    );
    entity["scenes"][0]["hdr"]["unknown"] = json!(true);
    assert!(read(&entity).is_err());

    let mut legacy = manifest();
    let geometry: Value = serde_json::from_str(LEGACY_GEOMETRY)?;
    legacy["scenes"][0]["geometry"] = geometry.clone();
    let project = read(&legacy)?;
    let scene = &project.scenes[0];
    assert!(scene.hdr().is_none());
    assert!(scene.is_lighting());
    assert!(!scene.supports_entity_hdr());
    assert_eq!(serde_json::to_string(&scene.geometry)?, LEGACY_GEOMETRY);
    for field in ["asset", "exposure_ev", "sun_intensity"] {
        let mut missing = legacy.clone();
        missing["scenes"][0]["geometry"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(read(&missing).is_err(), "missing {field}");
    }
    legacy["scenes"][0]["geometry"]["unknown"] = json!(true);
    assert!(read(&legacy).is_err());
    legacy["scenes"][0]["geometry"] = geometry;
    legacy["scenes"][0]["hdr"] = json!({});
    assert!(
        format!("{:#}", read(&legacy).unwrap_err())
            .contains("requires an entity, hybrid, skinned or indexed mesh scene")
    );
    Ok(())
}

#[test]
fn environment_intensity_and_sun_direction_have_independent_history() -> Result<()> {
    let mut document = manifest();
    document["scenes"][0]["hdr"] = json!({});
    let mut session = EditSession::read_manifest(serde_json::to_vec(&document)?.as_slice())?;
    let original = session.manifest_json()?;
    let serialized: Value = serde_json::from_slice(&original)?;
    assert!(
        serialized["scenes"][0]["hdr"]
            .get("environment_intensity")
            .is_none()
    );
    assert_eq!(
        session.project().scenes[0]
            .hdr()
            .unwrap()
            .environment_intensity,
        1.0
    );

    let fill = HdrSettings {
        environment_intensity: 0.25,
        ..Default::default()
    };
    session.begin_transaction()?;
    session.preview_transaction([set_hdr(Some(fill.clone()))])?;
    assert!(session.commit_transaction()?);
    let saved = session.manifest_json()?;
    assert_eq!(
        Project::read_manifest(saved.as_slice())?.scenes[0].hdr(),
        Some(&fill)
    );

    let turned = HdrSettings {
        sun_direction: Some([-1.0, 0.5, 0.0]),
        ..fill
    };
    session.execute(set_hdr(Some(turned.clone())))?;
    assert_eq!(session.project().scenes[0].hdr(), Some(&turned));
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);

    for environment_intensity in [-0.01, 4.01, f32::NAN, f32::INFINITY] {
        let invalid = HdrSettings {
            environment_intensity,
            ..Default::default()
        };
        assert!(session.execute(set_hdr(Some(invalid))).is_err());
        assert_eq!(session.manifest_json()?, original);
    }
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project().scenes[0].hdr(), Some(&turned));
    Ok(())
}

#[test]
fn entity_hdr_preview_recovers_and_coalesces_effects_with_enable_and_disable() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let initial = session.manifest_json()?;
    let enable: EditCommand = serde_json::from_value(json!({
        "command": "set_entity_hdr", "scene": SCENE, "hdr": {"exposure_ev": -0.0}
    }))?;
    let fog = FogSettings {
        color: [0.0, 0.5, 1.0],
        near: 2.0,
        far: 8.0,
        strength: 1.0,
        enabled: true,
    };
    let set_fog = EditCommand::SetFog {
        scene: SCENE.into(),
        fog: Some(fog),
    };

    session.begin_transaction()?;
    session.preview_transaction([enable.clone(), set_fog.clone()])?;
    let preview = session.manifest_json()?;
    assert!(
        session
            .preview_transaction([
                enable.clone(),
                set_particles(Some(ParticleEmitterSettings {
                    rate: 0,
                    ..ParticleEmitterSettings::default()
                }))
            ])
            .is_err()
    );
    assert_eq!(session.manifest_json()?, preview);
    assert!(session.commit_transaction()?);
    assert_eq!(session.project().scenes[0].fog(), Some(fog));
    assert_eq!(
        session.project().scenes[0]
            .hdr()
            .unwrap()
            .exposure_ev
            .to_bits(),
        (-0.0f32).to_bits()
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    session.begin_transaction()?;
    session.preview_transaction([enable, set_fog, set_hdr(None)])?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, initial);
    assert!(session.can_redo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, preview);

    let previous_revision = session.revision();
    let mut settings = session.project().scenes[0].hdr().unwrap().clone();
    settings.exposure_ev = 0.0;
    session.execute(set_hdr(Some(settings)))?;
    assert_ne!(session.revision(), previous_revision);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, preview);
    Ok(())
}

#[test]
fn entity_hdr_accepts_particle_emitters_in_both_edit_orders() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let particles = set_particles(Some(ParticleEmitterSettings::default()));
    let enable = set_hdr(Some(HdrSettings::default()));
    session.execute(particles.clone())?;
    assert!(session.project().scenes[0].supports_entity_hdr());
    session.execute(enable.clone())?;
    let before = session.manifest_json()?;
    read(&serde_json::from_slice(&before)?)?;
    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Undo {})?;
    session.execute(enable)?;
    session.execute(particles)?;
    assert_eq!(session.manifest_json()?, before);
    assert!(
        session
            .execute(set_hdr(Some(HdrSettings {
                sun_intensity: f32::NAN,
                ..HdrSettings::default()
            })))
            .is_err()
    );
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}

#[test]
fn environment_only_hdr_edit_validates_the_asset_and_records_history() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let scene = "hdr-entity-workshop";
    let index = session.project().scene_index(Some(scene))?;
    let settings = session.project().scenes[index].hdr().unwrap().clone();
    let original = session.manifest_json()?;
    let edit = |asset| -> Result<_> {
        Ok(EditCommand::SetEntityHdr {
            scene: scene.into(),
            hdr: Some(Box::new(HdrSettings {
                environment_map: Some(zeph_asset::AssetId::parse(asset)?),
                ..settings.clone()
            })),
        })
    };
    assert!(session.execute(edit("environment/missing")?).is_err());
    assert_eq!(session.manifest_json()?, original);
    session.begin_transaction()?;
    session.preview_transaction([edit("environment/dawn")?])?;
    assert!(session.commit_transaction()?);
    let saved = session.manifest_json()?;
    assert_ne!(saved, original);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}

#[test]
fn gameplay_scenes_round_trip_typed_hdr_edits() -> Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut project: Value =
        serde_json::from_slice(&std::fs::read(root.join(crate::PROJECT_MANIFEST))?)?;
    let scene_files = project
        .as_object_mut()
        .unwrap()
        .remove("scene_files")
        .unwrap();
    for id in [
        "navigation-course",
        "lane-battle",
        "baked-navigation",
        "duel-lab",
        "arcade-range",
        "ability-trial",
    ] {
        let path = scene_files
            .as_array()
            .unwrap()
            .iter()
            .find(|scene| scene["id"] == id)
            .unwrap()["path"]
            .as_str()
            .unwrap();
        let mut scene: Value = serde_json::from_slice(&std::fs::read(root.join(path))?)?;
        scene.as_object_mut().unwrap().remove("hdr");
        let mut document = project.clone();
        document["default_scene"] = json!(id);
        document["scenes"] = json!([scene]);
        let mut edits = EditSession::read_manifest(serde_json::to_vec(&document)?.as_slice())?;
        assert!(edits.project().scenes[0].supports_scene_hdr());
        let settings = HdrSettings {
            exposure_ev: 0.75,
            ..Default::default()
        };
        edits.execute(EditCommand::SetEntityHdr {
            scene: id.into(),
            hdr: Some(Box::new(settings.clone())),
        })?;
        let reopened = Project::read_manifest(edits.manifest_json()?.as_slice())?;
        assert_eq!(reopened.scenes[0].hdr(), Some(&settings), "{id}");
        edits.execute(EditCommand::Undo {})?;
        assert!(edits.project().scenes[0].hdr().is_none(), "{id}");
    }
    Ok(())
}
