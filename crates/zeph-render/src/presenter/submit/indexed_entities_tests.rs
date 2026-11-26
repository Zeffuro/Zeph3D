use serde_json::json;
use zeph_rhi::{Extent, TextureSlots};

use crate::{
    SceneRenderer,
    editing::{EditCommand, EditSession},
    settings::{FoliageDensityMode, SettingsLayers, SettingsPatch},
};

use super::*;

#[test]
fn authored_foliage_density_changes_camera_membership_without_changing_slots() -> Result<()> {
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut manifest = json!({
        "version": 1, "title": "Meadow", "default_scene": "meadow", "scenes": [{
            "id": "meadow", "title": "Meadow", "background": [0,0,0], "hdr": {},
            "geometry": {"type": "entities", "entities": [
                {"id": "grass", "name": "Grass", "visual": {"type": "cube"},
                 "components": [
                    {"type": "zeph/foliage-wind", "version": 1},
                    {"type": "zeph/foliage-density", "version": 1,
                        "fields": {"near": 1.0, "far": 2.0, "far_density": 0.0}}
                 ]}
            ]}
        }]
    });
    let load = |manifest: &serde_json::Value| {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    };
    let project = load(&manifest)?;
    let mut scene = SceneRenderer::authored(&project, 0)?;
    let mut visible = Vec::new();
    let mut rest = None;
    for tick in [0, 250, 500] {
        let frame = scene.frame_at_current_pose(&project, extent, Duration::from_millis(tick))?;
        let mut batch = frame.visibility.unwrap();
        assert_eq!(batch.instance_count(), 1);
        assert!(batch.view.contains(&batch.instances()[0]));
        batch.select_camera(&mut visible);
        assert!(visible.is_empty());
        let slots = batch.resident_instances().unwrap();
        if let Some(old) = &rest {
            assert!(slots.same_motion_slots(old));
        } else {
            rest = Some(slots.clone());
        }
        batch.view = VisibilityView::with_eye(*batch.view.clip_from_world(), [0.0, 0.0, 0.0, 1.0])?;
        batch.select_camera(&mut visible);
        assert_eq!(visible, [0]);
    }
    assert!(
        scene
            .authored_pick_frame(extent)
            .unwrap()
            .pick([480.0, 300.0])
            .is_none()
    );
    let held = Duration::from_millis(750);
    let density_slots = scene
        .frame_at_current_pose(&project, extent, held)?
        .visibility
        .unwrap()
        .resident_instances()
        .unwrap()
        .clone();
    let caster_bounds = scene.authored_indexed.as_ref().unwrap().caster_bounds();
    let full = SettingsPatch {
        foliage_density: Some(FoliageDensityMode::Full),
        ..Default::default()
    };
    let full_settings = SettingsLayers {
        session: Some(&full),
        ..Default::default()
    }
    .effective();
    assert!(scene.supports_foliage_density());
    assert!(scene.apply_runtime_effects(full_settings));
    assert!(!scene.apply_runtime_effects(full_settings));
    let batch = scene
        .frame_at_current_pose(&project, extent, held)?
        .visibility
        .unwrap();
    batch.select_camera(&mut visible);
    assert_eq!(visible, [0]);
    let restored = batch.resident_instances().unwrap();
    assert!(!restored.has_camera_distances());
    assert!(!restored.same_allocation(&density_slots));
    assert!(!restored.same_motion_slots(&density_slots));
    assert_eq!(
        restored.as_slice()[0].center_half_size,
        density_slots.as_slice()[0].center_half_size
    );
    assert_eq!(
        scene.authored_indexed.as_ref().unwrap().caster_bounds(),
        caster_bounds
    );
    let next = held + Duration::from_millis(100);
    let moved = scene.frame_at_current_pose(&project, extent, next)?;
    moved.visibility.unwrap().select_camera(&mut visible);
    assert_eq!(visible, [0]);
    assert!(scene.apply_runtime_effects(SettingsLayers::default().effective()));
    let limited = scene
        .frame_at_current_pose(&project, extent, next)?
        .visibility
        .unwrap();
    limited.select_camera(&mut visible);
    assert!(visible.is_empty());

    let mut full_manifest = manifest.clone();
    full_manifest["settings"] = json!({"foliage_density":"full"});
    let full_project = load(&full_manifest)?;
    let mut full_scene = SceneRenderer::authored(&full_project, 0)?;
    full_scene
        .frame_at_current_pose(&full_project, extent, held)?
        .visibility
        .unwrap()
        .select_camera(&mut visible);
    assert_eq!(visible, [0]);
    assert!(full_scene.supports_foliage_density());

    let density = &mut manifest["scenes"][0]["geometry"]["entities"][0]["components"][1];
    density["fields"]["far_density"] = json!(1.0);
    let project = load(&manifest)?;
    let mut scene = SceneRenderer::authored(&project, 0)?;
    let frame = scene.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    frame.visibility.unwrap().select_camera(&mut visible);
    assert_eq!(visible, [0]);
    assert_eq!(
        scene
            .authored_pick_frame(extent)
            .unwrap()
            .pick([480.0, 300.0]),
        Some("grass")
    );
    manifest["scenes"][0]["geometry"]["entities"][0]["components"][1]["fields"]["far"] = json!(1.0);
    let error = load(&manifest).unwrap_err();
    assert!(format!("{error:#}").contains("near distance to be below the far distance"));
    Ok(())
}

#[test]
fn authored_foliage_reuses_paused_slots_and_keeps_caster_envelope() -> Result<()> {
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut manifest = json!({
        "version": 1, "title": "Meadow", "default_scene": "meadow", "scenes": [{
            "id": "meadow", "title": "Meadow", "background": [0,0,0], "hdr": {},
            "geometry": {"type": "entities", "entities": [
                {"id": "grass-a", "name": "A", "visual": {"type": "cube"},
                 "components": [{"type": "zeph/foliage-wind", "version": 1,
                                 "fields": {"x": 0.125, "z": -0.25, "frequency": 1.0}}]},
                {"id": "stone", "name": "Stone", "visual": {"type": "cube"},
                 "transform": {"scale": [0.5, 0.5, 0.5]}},
                {"id": "grass-b", "name": "B", "visual": {"type": "cube"},
                 "components": [{"type": "zeph/foliage-wind", "version": 1,
                                 "fields": {"x": 0.125, "z": -0.25, "frequency": 1.0}}]}
            ]}
        }]
    });
    let load = |manifest: &serde_json::Value| {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    };
    let project = load(&manifest)?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    let sample = |renderer: &mut SceneRenderer, elapsed| {
        let frame = renderer.frame_at_current_pose(&project, extent, elapsed)?;
        let visible = frame.visibility.unwrap();
        visible.validate()?;
        Ok::<_, anyhow::Error>(visible.resident_instances().unwrap().clone())
    };
    let rest = sample(&mut renderer, Duration::ZERO)?;
    assert_eq!(rest.group_ends(), [2, 3]);
    assert_eq!(rest.as_slice()[2].center_half_size, [0.0, 0.0, 0.0, 0.5]);
    assert_ne!(
        rest.as_slice()[0].center_half_size,
        rest.as_slice()[1].center_half_size
    );
    let batch = renderer.authored_indexed.as_ref().unwrap();
    let [min, max] = batch.caster_bounds();
    assert_eq!(min, Vec3::new(-1.125, -1.0, -1.25));
    assert_eq!(max, Vec3::new(1.125, 1.0, 1.25));

    let time = Duration::from_millis(250);
    let next = sample(&mut renderer, time)?;
    assert!(next.same_motion_slots(&rest));
    assert!(!next.same_allocation(&rest));
    assert!(next.same_allocation(&sample(&mut renderer, time)?));
    assert_ne!(
        next.as_slice()[0].center_half_size,
        rest.as_slice()[0].center_half_size
    );
    assert_eq!(
        next.as_slice()[2].center_half_size,
        rest.as_slice()[2].center_half_size
    );
    let mut reopened = SceneRenderer::authored(&project, 0)?;
    let repeated = sample(&mut reopened, time)?;
    for (a, b) in next.as_slice().iter().zip(repeated.as_slice()) {
        assert_eq!(a.center_half_size, b.center_half_size);
        let [x, y, z, half] = a.center_half_size;
        let center = Vec3::new(x, y, z);
        assert!((center - half).cmpge(min).all());
        assert!((center + half).cmple(max).all());
    }

    let scene = &mut manifest["scenes"][0];
    scene.as_object_mut().unwrap().remove("hdr");
    let error = load(&manifest).unwrap_err();
    assert!(
        error
            .chain()
            .any(|cause| cause.to_string().contains("foliage wind")),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn oversized_authored_world_stays_pickable_and_keeps_hdr_on_rejected_edit() -> Result<()> {
    let extent = Extent {
        width: 1920,
        height: 1080,
    };
    let entities: Vec<_> = (0..120)
        .map(|i| {
            json!({
                "id": format!("cube-{i}"),
                "name": format!("Cube {i}"),
                "visual": {"type": "cube"},
                "transform": {"translation": [i as f32 * 25.0, 0.0, 0.0]}
            })
        })
        .collect();
    let mut manifest = json!({
        "version": 1, "title": "Static world", "default_scene": "world",
        "scenes": [{
            "id": "world", "title": "World", "background": [0.02,0.03,0.05],
            "hdr": {"shadow_cascades": {}, "sun_direction": [0.0, 1.0, 0.0]},
            "geometry": {"type": "entities", "entities": entities}
        }]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let project = session.project();
    let mut renderer = SceneRenderer::authored(project, 0)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(project, &mut textures, |_| Ok(slots.insert(())))?;
    renderer
        .frame(project, extent, Duration::ZERO)?
        .with_textures(&textures, None, |frame| {
            frame.validate()?;
            let lighting = frame.lighting.unwrap();
            assert_eq!(lighting.uniforms.sun[..3], [0.0, 1.0, 0.0]);
            assert!(
                lighting
                    .uniforms
                    .light_matrix
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite())
            );
            let batch = frame.visibility.unwrap();
            assert_eq!(batch.instance_count(), 120);
            assert_eq!(batch.mesh().unwrap().index_count(), 36);
            assert!(batch.mesh().unwrap().wide_indices().is_some());
            assert_eq!(
                batch
                    .instances()
                    .iter()
                    .filter(|instance| batch.view.contains(instance))
                    .count(),
                1
            );
            assert!(frame.vertices.is_empty());
            Ok(())
        })?;
    assert_eq!(
        renderer
            .authored_pick_frame(extent)
            .unwrap()
            .pick([960.0, 540.0]),
        Some("cube-0")
    );
    let before = session.revision();
    assert!(
        session
            .execute(EditCommand::SetEntityHdr {
                scene: "world".into(),
                hdr: None
            })
            .is_err()
    );
    assert_eq!(session.revision(), before);
    manifest["scenes"][0].as_object_mut().unwrap().remove("hdr");
    let bytes = serde_json::to_vec(&manifest)?;
    assert!(Project::read_manifest(bytes.as_slice()).is_err());
    manifest["scenes"][0]["hdr"] = json!({"sun_direction": [0.0, 0.0, 0.0]});
    let bytes = serde_json::to_vec(&manifest)?;
    assert!(Project::read_manifest(bytes.as_slice()).is_err());
    Ok(())
}
