use super::*;
use zeph_render::Project;
use zeph_rhi::Extent;

#[test]
fn live_camera_yaw_interleaves_held_input_with_each_follow_tick() -> Result<()> {
    let project = Project::read_manifest(br#"{
        "version":1,"title":"Follow input","default_scene":"main","scenes":[{
            "id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"actor","name":"Actor","transform":{"translation":[0,0.03,0]}},
                {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[10,0.2,10]}},
                {"id":"aim","name":"Aim","transform":{"translation":[0,1,-1]}}
            ],"character":{"actor":"actor","movement_basis":"camera_yaw","colliders":[{"entity":"floor"}]}},
            "cameras":{"play":"follow","views":[{"id":"follow","name":"Follow","pose":{
                "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,
                "projection":"perspective","orthographic_depth":0,"fov_y_degrees":60
            }}],"motion":{"follow":{"type":"follow","follow":"actor","look_at":"aim",
                "offset":[4,2,1],"position_damping":0.1,"aim_damping":0.05}}}
        }]
    }"#.as_slice())?;
    let extent = Extent {
        width: 640,
        height: 360,
    };
    let sample = |redraws: Vec<u64>| -> Result<_> {
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut input = LiveInput::new(project.input_map(), false)?;
        input.set_active(true, Duration::ZERO);
        input.key(PhysicalKey::Code(KeyCode::KeyD), true)?;
        for tick in redraws {
            let time = input.advance(&mut scene, fixed_time(tick), false)?;
            scene.frame_at_current_pose(&project, extent, time)?;
        }
        let actor = scene.character_snapshot().unwrap();
        Ok((actor.tick, actor.feet, scene.simulation_elapsed()))
    };
    let stepped = sample((1..=40).collect())?;
    assert_eq!(stepped.0, 40);
    assert!(stepped.1[2] < -1.0, "{stepped:?}");
    assert_eq!(stepped, sample((4..=40).step_by(4).collect())?);
    let hitch = sample(vec![20])?;
    assert_eq!(hitch.0, 4);
    assert_eq!(hitch, sample(vec![1, 2, 3, 4])?);

    let mut scene = SceneRenderer::new(&project, 0)?;
    let menu_frame = InputFrame {
        context: zeph_input::Context::Menu,
        ..InputFrame::default()
    };
    assert!(apply_replay_frame(&menu_frame, &mut scene)?);
    assert_eq!(scene.character_snapshot().unwrap().tick, 1);
    Ok(())
}
