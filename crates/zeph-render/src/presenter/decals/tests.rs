use super::*;

mod wind;

#[test]
fn cached_projector_regains_budget_after_skin_retires() -> anyhow::Result<()> {
    use crate::{SceneRenderer, editing::EditSession, materials::IndexedSurface};
    use zeph_asset::{MeshMaterial, MeshSidedness, MeshVertex};

    let edit = EditSession::read_manifest(
        br#"{
          "version":1,"title":"Decal budget","default_scene":"main",
          "scenes":[{"id":"main","title":"Decal budget","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
              {"id":"near","name":"Near","components":[
                {"type":"zeph/projected-decal","version":1,"fields":{"texture":"texture/stencil"}}
              ]},
              {"id":"far","name":"Far","transform":{"translation":[4,0,0]},"components":[
                {"type":"zeph/projected-decal","version":1,"fields":{"texture":"texture/stencil"}}
              ]}
            ]}}]
        }"#
        .as_slice(),
    )?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let decals = renderer.decals.as_mut().unwrap();
    let poses = [
        Some(Mat4::IDENTITY),
        Some(Mat4::from_translation(Vec3::X * 4.0)),
    ];
    let points = [
        Vec3::new(-0.5, -0.5, 0.0),
        Vec3::new(0.5, -0.5, 0.0),
        Vec3::new(-0.5, 0.5, 0.0),
    ];
    decals.poses.extend(poses);
    decals.streamed_skins.begin(&poses);
    decals.reclip_base(None, None, |index, emit| {
        let x = Vec3::X * (index as f32 * 4.0);
        emit(points.map(|point| point + x), 1.0, false);
    });

    let vertices = points.map(|point| MeshVertex {
        position: point.to_array(),
        normal: Vec3::Z.to_array(),
        color: [1.0; 4],
        uv: [0.0; 2],
    });
    let indices = [0, 1, 2].repeat(DECAL_VERTEX_RESERVE / 3 - 1);
    decals.streamed_skins.record(
        Mat4::IDENTITY,
        &vertices,
        std::iter::once_with(|| IndexedSurface {
            vertices: &vertices,
            indices: &indices,
            material: MeshMaterial::default(),
            sidedness: MeshSidedness::Front,
            pose_frames: None,
        }),
    );
    assert!(decals.streamed_skins.finish());
    decals.compose();
    assert_eq!((decals.ranges.len(), decals.skipped_budget), (1, 1));
    assert_eq!(decals.triangles.len(), DECAL_VERTEX_RESERVE / 3);

    decals.poses.extend(poses);
    decals.streamed_skins.begin(&poses);
    assert!(decals.streamed_skins.finish());
    decals.compose();
    assert_eq!((decals.ranges.len(), decals.skipped_budget), (2, 0));
    assert_eq!(decals.triangles.len(), 2);
    Ok(())
}

#[test]
fn indexed_decal_follows_receiver_preview_and_cancel() -> anyhow::Result<()> {
    use crate::{
        CameraPose, EditorCamera, EditorProjection, EntityTransform, SceneRenderer,
        editing::{EditCommand, EditSession},
    };
    use std::time::Duration;
    use zeph_rhi::Extent;

    let mut edit = EditSession::read_manifest(
        br#"{
      "version":1,"title":"Indexed stencil","default_scene":"main",
      "scenes":[{"id":"main","title":"Indexed stencil","background":[0,0,0],
        "hdr":{"sun_direction":[0.3,1.0,0.2]},
        "source_mesh_coordinates":true,"geometry":{"type":"entities","entities":[
          {"id":"anchor","name":"Anchor","visual":{"type":"cube"},
            "transform":{"translation":[8,0,0],"scale":[-0.4,0.5,0.5]}},
          {"id":"wall","name":"Wall","visual":{"type":"cube"},
            "transform":{"scale":[-0.5,0.5,0.5]},"components":[
              {"type":"zeph/foliage-density","version":1,"fields":{"near":6,"far":7,"far_density":0}}
            ]},
          {"id":"spare","name":"Spare","visual":{"type":"cube"},
            "transform":{"translation":[4,0,0],"scale":[-0.4,0.5,0.5]}},
          {"id":"stencil","name":"Stencil","transform":{"translation":[0,0,0.5],
            "scale":[0.25,0.25,0.1]},"components":[
              {"type":"zeph/projected-decal","version":1,"fields":{"texture":"texture/stencil"}}
            ]}
        ]}}]
    }"#
        .as_slice(),
    )?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let projected = |renderer: &mut SceneRenderer,
                     edit: &EditSession,
                     camera: Option<&EditorCamera>|
     -> anyhow::Result<_> {
        let extent = Extent {
            width: 640,
            height: 400,
        };
        let frame = if let Some(camera) = camera {
            renderer.frame_at_current_pose_with_camera(
                edit.project(),
                extent,
                Duration::ZERO,
                camera,
            )?
        } else {
            renderer.frame_at_current_pose(edit.project(), extent, Duration::ZERO)?
        };
        assert_eq!(frame.visibility_instances().unwrap().len(), 3);
        let vertices = frame.indexed_sprite_ranges.iter().find_map(|range| {
            matches!(range.kind, SurfaceKind::Decal(0)).then_some(range.end - range.start)
        });
        Ok((vertices, renderer.decals.as_ref().unwrap().rebuilds))
    };
    let (initial, rebuilds) = projected(&mut renderer, &edit, None)?;
    assert!(initial.is_some_and(|count| count >= 6));
    assert_eq!(rebuilds, 1);
    let resident = |renderer: &SceneRenderer| {
        renderer
            .authored_indexed
            .as_ref()
            .unwrap()
            .decal_instances()
            .clone()
    };
    let move_entity = |renderer: &mut SceneRenderer,
                       edit: &mut EditSession,
                       entity: &str,
                       translation|
     -> anyhow::Result<()> {
        edit.preview_transaction([EditCommand::SetEntityTransform {
            scene: "main".into(),
            entity: entity.into(),
            transform: EntityTransform {
                translation,
                scale: [if entity == "spare" { -0.4 } else { -0.5 }, 0.5, 0.5],
                ..EntityTransform::default()
            },
        }])?;
        renderer.update_indexed_translation(edit.project())?;
        Ok(())
    };
    let preview =
        |renderer: &mut SceneRenderer, edit: &mut EditSession, entity: &str, translation| {
            move_entity(renderer, edit, entity, translation)?;
            projected(renderer, edit, None)
        };

    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["spare"])?);
    assert_eq!(
        preview(&mut renderer, &mut edit, "spare", [5.0, 0.0, 0.0])?,
        (initial, 1)
    );
    let previous = resident(&renderer);
    assert_eq!(
        preview(&mut renderer, &mut edit, "spare", [6.0, 0.0, 0.0])?,
        (initial, 1)
    );
    let current = resident(&renderer);
    assert!(!current.same_allocation(&previous));
    assert!(current.shares_static_poses(&previous));
    assert!(current.shares_authored_slot_order(&previous));
    let (entered, rebuilds) = preview(&mut renderer, &mut edit, "spare", [0.1, 0.0, 0.02])?;
    assert!(entered > initial);
    assert_eq!(rebuilds, 2);
    let decals = renderer.decals.as_ref().unwrap();
    let receivers = &decals.indexed_receivers.as_ref().unwrap().projectors[0];
    assert!(
        receivers
            .in_order()
            .map(|receiver| receiver.slot)
            .eq([2, 1])
    );
    assert!(
        decals.triangles.first().unwrap().vertices[0].position.z
            < decals.triangles.last().unwrap().vertices[0].position.z
    );
    let mut cold = SceneRenderer::authored(edit.project(), 0)?;
    assert_eq!(projected(&mut cold, &edit, None)?, (entered, 1));
    assert!(
        decals
            .triangles
            .iter()
            .map(|triangle| (&triangle.vertices, triangle.front_only))
            .eq(cold
                .decals
                .as_ref()
                .unwrap()
                .triangles
                .iter()
                .map(|triangle| (&triangle.vertices, triangle.front_only)))
    );
    assert_eq!(
        preview(&mut renderer, &mut edit, "spare", [0.1, 0.0, 0.04])?,
        (entered, 3)
    );
    assert_eq!(
        preview(&mut renderer, &mut edit, "spare", [5.0, 0.0, 0.0])?,
        (initial, 4)
    );
    edit.cancel_transaction()?;
    renderer.finish_indexed_translation(edit.project())?;
    assert_eq!(projected(&mut renderer, &edit, None)?, (initial, 4));

    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["wall"])?);
    assert_eq!(
        preview(&mut renderer, &mut edit, "wall", [3.0, 0.0, 0.0])?,
        (None, 5)
    );

    edit.cancel_transaction()?;
    renderer.finish_indexed_translation(edit.project())?;
    assert_eq!(projected(&mut renderer, &edit, None)?, (initial, 6));
    let camera = |distance| {
        EditorCamera::from_pose(CameraPose {
            target: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            distance,
            projection: EditorProjection::Perspective,
            orthographic_depth: 0.0,
            fov_y_degrees: None,
            orthographic_height: None,
        })
    };
    for (distance, expected) in [
        (5.0, (initial, 6)),
        (5.25, (initial, 6)),
        (8.0, (None, 7)),
        (8.25, (None, 7)),
        (5.0, (initial, 8)),
    ] {
        assert_eq!(
            projected(&mut renderer, &edit, Some(&camera(distance)?))?,
            expected
        );
    }
    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["spare"])?);
    assert_eq!(
        preview(&mut renderer, &mut edit, "spare", [5.0, 0.0, 0.0])?,
        (initial, 8)
    );
    let fixed_wall = resident(&renderer);
    for (x, distance, expected) in [
        (6.0, 8.0, (None, 9)),
        (7.0, 8.25, (None, 9)),
        (6.0, 5.0, (initial, 10)),
    ] {
        let previous = resident(&renderer);
        move_entity(&mut renderer, &mut edit, "spare", [x, 0.0, 0.0])?;
        assert_eq!(
            projected(&mut renderer, &edit, Some(&camera(distance)?))?,
            expected
        );
        let current = resident(&renderer);
        assert!(!current.same_allocation(&previous));
        assert!(current.shares_static_poses(&fixed_wall));
        assert!(current.shares_authored_slot_order(&fixed_wall));
    }
    Ok(())
}

#[test]
fn projection_clips_on_the_receiver_plane_and_rejects_backfaces() {
    let pose = Mat4::from_scale_rotation_translation(
        Vec3::new(1.5, 0.75, 0.4),
        glam::Quat::from_rotation_x(0.75),
        Vec3::new(2.0, 1.0, -3.0),
    );
    let projector = Projector::new(pose).unwrap();
    let world = |local: [[f32; 3]; 3]| local.map(|point| pose.transform_point3(Vec3::from(point)));
    let points = world([[-2.0, -1.0, -1.5], [2.0, -1.0, 1.5], [0.0, 2.0, 0.0]]);
    let mut triangles = Vec::new();
    projector.clip(points, 1.0, |face| triangles.push(face));
    assert!(triangles.len() >= 2);
    for vertex in triangles.iter().flatten() {
        let local = projector.local.transform_point3(vertex.position);
        assert!(local.abs().max_element() <= 1.00001);
        assert!((local.z - 0.75 * local.x).abs() < 1e-5);
        let [u, v] = vertex.uv;
        assert!((u - (0.5 + 0.5 * local.x)).abs() < 1e-5);
        assert!((v - (0.5 - 0.5 * local.y)).abs() < 1e-5);
    }
    let [a, b, c] = points;
    projector.clip([a, c, b], 1.0, |_| panic!("backface projected"));
    projector.clip(
        world([[-1.0, -1.0, -2.0], [1.0, -1.0, -2.0], [0.0, 1.0, -2.0]]),
        1.0,
        |_| panic!("receiver beyond the projection depth"),
    );
}
