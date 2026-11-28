use glam::{Quat, Vec3};
use zeph_rhi::Extent;

use super::*;

#[test]
fn rendering_multiple_views_of_a_sample_does_not_consume_pending_ticks() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
          "version":1,"title":"Preview","default_scene":"main",
          "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"cube","spin_radians_per_second":1}}]
        }"#
        .as_slice(),
    )?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    let extent = Extent {
        width: 640,
        height: 360,
    };
    let tick = |renderer: &SceneRenderer| {
        renderer
            .runtime
            .as_ref()
            .unwrap()
            .with_render_world(|world| world.tick())
    };
    let elapsed = Duration::from_millis(300);
    assert!(
        renderer
            .frame_from_sampled_pose(&project, extent, elapsed, None)
            .is_err()
    );
    renderer.measure_frame_updates();
    renderer.sample_current_pose(elapsed)?;
    let update = renderer.frame_update_time();
    assert!(update.is_some());
    assert_eq!(tick(&renderer), 8);

    let first = renderer.frame_from_sampled_pose(&project, extent, elapsed, None)?;
    let first = first.vertices[0].clip_position;
    let mut history = crate::MotionHistory::default();
    let (main, _) = renderer.frame_from_sampled_pose_with_motion(
        &project,
        extent,
        elapsed,
        None,
        &mut history,
    )?;
    assert_eq!(main.vertices[0].clip_position, first);
    assert_eq!(tick(&renderer), 8);
    assert_eq!(renderer.frame_update_time(), update);
    assert!(
        renderer
            .frame_from_sampled_pose(&project, extent, elapsed + Duration::from_millis(17), None)
            .is_err()
    );
    assert_ne!(
        renderer
            .frame_at_current_pose(&project, extent, elapsed)?
            .vertices[0]
            .clip_position,
        first
    );
    assert_eq!(tick(&renderer), 16);
    assert!(
        renderer
            .frame_from_sampled_pose(&project, extent, elapsed, None)
            .is_err()
    );
    Ok(())
}

#[test]
fn play_uses_sampled_parent_motion_for_bound_camera() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Tracked camera","default_scene":"stage",
        "scenes":[{"id":"stage","title":"Stage","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"rig","name":"Rig","transform":{"scale":[2,1,-1]}},
                {"id":"camera","name":"Camera","parent":"rig","transform":{"translation":[0,0,-6]}},
                {"id":"subject","name":"Subject","visual":{"type":"cube"}}
            ]},
            "cameras":{"play":"mounted","views":[{"id":"mounted","name":"Mounted","attached_to":"camera",
                "pose":{"target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":"perspective",
                    "orthographic_depth":0,"fov_y_degrees":60}
            }]}
        }]
    }"#;
    let project = Project::read_manifest(manifest.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("mounted").unwrap();
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let extent = Extent {
        width: 640,
        height: 360,
    };
    let first = renderer.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    let first = first.vertices[0].clip_position;
    assert_eq!(renderer.sampled_camera(scene, view)?.eye(), [0.0, 0.0, 6.0]);

    let parent = renderer
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find_map(|(id, name)| (name == "rig").then_some(id))
        .unwrap();
    let runtime = renderer.runtime.as_mut().unwrap();
    let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
    runtime.publish_rigid_pose(parent, Vec3::new(1.0, 2.0, 3.0), rotation)?;
    runtime.set_subtree_visible(parent, false)?;
    let at = Duration::from_millis(17);
    let moved = renderer.frame_at_current_pose(&project, extent, at)?;
    let moved = moved.vertices[0].clip_position;
    assert_ne!(first, moved);
    let sampled = renderer.sampled_camera(scene, view)?;
    assert_eq!(sampled.eye(), [1.0, 2.0, 9.0]);
    assert!(sampled.rotation().dot(rotation).abs() > 0.99999);
    assert_eq!(view.authored_camera(scene)?.eye(), [0.0, 0.0, 6.0]);

    let explicit = renderer.frame_at_current_pose_with_camera(&project, extent, at, &sampled)?;
    assert_eq!(moved, explicit.vertices[0].clip_position);
    Ok(())
}
