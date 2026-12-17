use std::time::Duration;

use anyhow::Result;
use glam::{Quat, Vec3};
use serde_json::json;
use zeph_rhi::{Extent, IndexedShadowCasters};

use crate::{
    EditorCamera, EntityTransform, Project, SceneRenderer,
    editing::{EditCommand, EditSession},
};

const EXTENT: Extent = Extent {
    width: 960,
    height: 540,
};

fn scene() -> serde_json::Value {
    json!({
        "version":1,"title":"Wall","default_scene":"court","scenes":[{
            "id":"court","title":"Court","background":[0,0,0],
            "occlusion_culling":true,"hdr":{"sun_direction":[0.5,1.0,0.2]},
            "geometry":{"type":"entities","entities":[
                {"id":"wall","name":"Wall","visual":{"type":"cube"},
                 "transform":{"translation":[0,0,-4],"scale":[1,1.3,0.12]}},
                {"id":"behind","name":"Behind","visual":{"type":"cube"},
                 "transform":{"translation":[0,0,-8],"scale":[0.2,0.2,0.2]}},
                {"id":"edge","name":"Edge","visual":{"type":"cube"},
                 "transform":{"translation":[2.1,0,-8],"scale":[0.2,0.2,0.2]}},
                {"id":"front","name":"Front","visual":{"type":"cube"},
                 "transform":{"translation":[0.5,0,-3],"scale":[0.2,0.2,0.2]}},
                {"id":"intersecting","name":"Intersecting","visual":{"type":"cube"},
                 "transform":{"translation":[0.65,0,-4.05],"scale":[0.2,0.2,0.2]}}
            ]}
        }]
    })
}

fn camera(project: &Project, x: f32) -> Result<EditorCamera> {
    EditorCamera::for_scene(&project.scenes[0])
        .with_mount_pose(Vec3::X * x, Quat::from_rotation_y((x / 8.0).atan()))
}

#[test]
fn corner_rejects_only_covered_bounds_and_keeps_casters_through_camera_cuts() -> Result<()> {
    let project = Project::read_manifest(serde_json::to_vec(&scene())?.as_slice())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let mut casters = IndexedShadowCasters::default();
    let mut visible = Vec::new();
    for x in [0.0, 4.0, 0.0, -4.0, 0.0] {
        let frame = renderer.frame_at_current_pose_with_camera(
            &project,
            EXTENT,
            Duration::ZERO,
            &camera(&project, x)?,
        )?;
        let batch = frame.visibility.unwrap();
        batch.validate()?;
        batch.select_camera(&mut visible);
        assert!(batch.view.contains(batch.instance(1)));
        assert_eq!(visible.contains(&1), x != 0.0);
        assert_eq!(batch.camera_contains(1), x != 0.0);
        if x == 0.0 {
            assert_eq!(visible, [0, 2, 3, 4]);
            assert_eq!(batch.camera_occlusion(), [false, true, false, false, false]);
        }
        let resident = batch.resident_instances().unwrap();
        casters.prepare(resident, &frame.lighting.unwrap());
        let tile = casters.tile(0).expect("directional shadow");
        assert!(tile.all_resident || tile.source_slots.unwrap().contains(&1));
    }
    Ok(())
}

#[test]
fn moving_the_blocker_reveals_static_slots_without_a_camera_change() -> Result<()> {
    let mut edit = EditSession::read_manifest(&serde_json::to_vec(&scene())?[..])?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let camera = camera(edit.project(), 0.0)?;
    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["wall"])?);
    for x in [0.0, 8.0, 0.0] {
        edit.preview_transaction([EditCommand::SetEntityTransform {
            scene: "court".into(),
            entity: "wall".into(),
            transform: EntityTransform {
                translation: [x, 0.0, -4.0],
                scale: [1.0, 1.3, 0.12],
                ..Default::default()
            },
        }])?;
        renderer.update_indexed_translation(edit.project())?;
        let frame = renderer.frame_at_current_pose_with_camera(
            edit.project(),
            EXTENT,
            Duration::ZERO,
            &camera,
        )?;
        let batch = frame.visibility.unwrap();
        assert_eq!(batch.camera_contains(1), x != 0.0);
        if x != 0.0 {
            assert!(batch.camera_occlusion().is_empty());
        }
    }
    Ok(())
}

#[test]
fn mirrored_wall_panels_leave_the_opening_visible() -> Result<()> {
    let mut manifest = scene();
    manifest["scenes"][0].as_object_mut().unwrap().remove("hdr");
    manifest["scenes"][0]["geometry"]["entities"] = json!([
        {"id":"left","name":"Left","visual":{"type":"cube"},
         "transform":{"translation":[-1,0,-4],"scale":[-0.8,1,0.12]}},
        {"id":"right","name":"Right","visual":{"type":"cube"},
         "transform":{"translation":[1,0,-4],"scale":[0.8,1,0.12]}},
        {"id":"through","name":"Through","visual":{"type":"cube"},
         "transform":{"translation":[0,0,-8],"scale":[0.2,0.2,0.2]}},
        {"id":"covered","name":"Covered","visual":{"type":"cube"},
         "transform":{"translation":[-2,0,-8],"scale":[0.2,0.2,0.2]}}
    ]);
    let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let frame = renderer.frame_at_current_pose_with_camera(
        &project,
        EXTENT,
        Duration::ZERO,
        &camera(&project, 0.0)?.with_perspective_far(25.0)?,
    )?;
    let batch = frame.visibility.unwrap();
    assert_eq!(batch.camera_occlusion(), [false, false, false, true]);
    Ok(())
}

#[test]
fn only_complete_faces_and_strictly_interior_bounds_can_reject() {
    use super::{DMat4, DVec3, DVec4, Projection, VisibilityInstance};

    let projection = Projection {
        clip: DMat4::IDENTITY,
        magnitude: DMat4::IDENTITY,
        inset: 0.01,
    };
    let diamond = [
        DVec3::new(0.0, -0.8, 0.7),
        DVec3::new(0.8, 0.0, 0.6),
        DVec3::new(0.0, 0.8, 0.6),
        DVec3::new(-0.8, 0.0, 0.7),
    ];
    let faces = [projection.face(diamond, DVec4::ZERO).unwrap()];
    let hidden = |x, y, z| {
        projection.hidden(
            &VisibilityInstance {
                center_half_size: [x, y, z, 0.1],
                color: [1.0; 4],
            },
            &faces,
        )
    };
    assert!(hidden(0.0, 0.0, 0.4));
    assert!(!hidden(0.31, 0.31, 0.4));
    assert!(!hidden(0.0, 0.0, 0.5));
    assert!(!hidden(0.0, 0.0, 0.05));
    for z in [0.0, 1.0, f64::NAN] {
        let mut clipped = diamond;
        clipped[0].z = z;
        assert!(projection.face(clipped, DVec4::ZERO).is_none());
    }
}

#[test]
fn occlusion_requires_opt_in_and_an_indexed_entity_scene() -> Result<()> {
    let mut manifest = scene();
    let definition = &mut manifest["scenes"][0];
    definition
        .as_object_mut()
        .unwrap()
        .remove("occlusion_culling");
    definition["source_mesh_coordinates"] = json!(true);
    let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let frame = renderer.frame_at_current_pose_with_camera(
        &project,
        EXTENT,
        Duration::ZERO,
        &camera(&project, 0.0)?,
    )?;
    let batch = frame.visibility.unwrap();
    assert!(batch.camera_occlusion().is_empty());
    assert!(batch.camera_contains(1));
    assert!(
        serde_json::to_value(&project.scenes[0])?
            .get("occlusion_culling")
            .is_none()
    );
    let mut manifest = scene();
    manifest["scenes"][0]["geometry"] = json!({"type":"triangle"});
    let error = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("occlusion culling requires an authored entity scene"));
    Ok(())
}
