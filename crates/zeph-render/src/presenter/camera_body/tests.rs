use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use zeph_rhi::Extent;

use crate::{EditorCamera, Project, SceneRenderer, geometry::CUBE_VERTICES};

const SIZE: Extent = Extent {
    width: 640,
    height: 480,
};

#[test]
fn live_strafe_turn_tracks_each_frame_across_fixed_tick_boundaries() -> Result<()> {
    use zeph_input::{Key, Router};
    for interpolate in [false, true] {
        let project = Project::read_manifest_bytes(&serde_json::to_vec(&json!({
            "version":1,"title":"Orbit","default_scene":"walk","scenes":[{
              "id":"walk","title":"Walk","background":[0,0,0],"geometry":{
                "type":"entities","entities":[
                    {"id":"actor","name":"Walker","transform":{"translation":[0,1,0]}},
                    {"id":"floor","name":"Floor","visual":{"type":"cube"},
                     "transform":{"translation":[0,-0.2,0],"scale":[20,0.2,20]}}],
                "character":{"actor":"actor","colliders":[{"entity":"floor"}],
                  "movement_basis":"camera_yaw","camera":{"pitch":0,"look":{
                  "perspective":"first_person","interpolate_movement":interpolate}}}
              }
            }]
        }))?)?;
        for fps in [120_u64, 144, 240] {
            let mut game = SceneRenderer::new(&project, 0)?;
            let mut router = Router::new(project.input_map())?;
            router.keyboard_button(Key::D, true, Default::default())?;
            let mut current = game.character.as_ref().unwrap().camera().eye();
            let mut previous = current;
            let mut last_tick = 0;
            for frame in 1..=fps * 2 {
                let ns = frame * 1_000_000_000 / fps;
                let tick = ns * 60 / 1_000_000_000;
                game.orbit(-2.0 / fps as f32, 0.0);
                if tick != last_tick {
                    game.apply_action_input(&router.next_tick())?;
                    previous = current;
                    current = game.character.as_ref().unwrap().camera().eye();
                    last_tick = tick;
                }
                game.sample_live_camera(Some(Duration::from_nanos(ns)));
                let view = game.character.as_ref().unwrap().display_camera();
                let phase = (ns * 60 % 1_000_000_000) as f32 / 1e9;
                let expected = if interpolate {
                    previous.lerp(current, phase)
                } else {
                    current
                };
                assert!(
                    view.eye().abs_diff_eq(expected, 1e-5),
                    "{fps} Hz frame {frame}"
                );
                let angle = frame as f32 * 2.0 / fps as f32;
                assert!((view.yaw() - angle).cos() > 0.999999);
            }
            assert!((current - previous).with_y(0.0).length() > 0.01);
        }
    }
    Ok(())
}

#[test]
fn live_first_person_previews_mouse_once_and_only_blends_opted_in_translation() -> Result<()> {
    use zeph_input::{Control, Device, DeviceKind, Event, Key, Router};
    for interpolate in [false, true] {
        let project = Project::read_manifest_bytes(&serde_json::to_vec(&json!({
            "version":1,"title":"Walk","default_scene":"walk","scenes":[{
                "id":"walk","title":"Walk","background":[0,0,0],"geometry":{
                    "type":"entities","entities":[{"id":"actor","name":"Walker"}],
                    "character":{"actor":"actor","colliders":[],"camera":{"pitch":0,
                        "look":{"perspective":"first_person","sensitivity":2,
                                "interpolate_movement":interpolate}}}
                }
            }]
        }))?)?;
        let mut game = SceneRenderer::new(&project, 0)?;
        assert!(!game.camera_auto_capture(&project));
        let mut router = Router::new(project.input_map())?;
        router.event(Event::Button {
            device: Device {
                kind: DeviceKind::Keyboard,
                id: 0,
            },
            control: Control::Keyboard(Key::W),
            pressed: true,
            modifiers: Default::default(),
        })?;
        let previous = game.character.as_ref().unwrap().camera().eye();
        game.apply_input(&router.next_tick().players[0])?;
        let fixed = *game.character.as_ref().unwrap().camera();
        assert!(fixed.eye().z < previous.z);
        game.orbit(-0.15, 0.025);
        for ms in [5, 10, 15] {
            game.sample_live_camera(Some(Duration::from_millis(ms)));
            let actor = game.character.as_ref().unwrap();
            let live = actor.display_camera();
            let expected = if interpolate {
                previous.lerp(fixed.eye(), ms as f32 * 0.06)
            } else {
                fixed.eye()
            };
            assert!(live.eye().abs_diff_eq(expected, 1e-5));
            assert!((live.yaw() - 0.3).abs() < 1e-5);
            assert!((live.pitch() + 0.05).abs() < 1e-5);
            assert_eq!(actor.display_camera(), live);
            assert_eq!(*actor.camera(), fixed);
        }
        let before_pause = game.character.as_ref().unwrap().display_camera();
        game.sample_live_camera(Some(Duration::ZERO));
        assert_eq!(
            before_pause,
            game.character.as_ref().unwrap().display_camera()
        );
        game.sample_live_camera(None);
        assert_eq!(game.character.as_ref().unwrap().display_camera(), fixed);
        game.apply_input(&router.next_tick().players[0])?;
        game.sample_live_camera(Some(Duration::from_millis(20)));
        let actor = game.character.as_ref().unwrap();
        assert!((actor.display_camera().yaw() - 0.3).abs() < 1e-5);
        assert_eq!(actor.camera().yaw(), actor.display_camera().yaw());
    }
    Ok(())
}

fn visible_geometry(renderer: &SceneRenderer, vertices: usize) -> usize {
    renderer
        .authored_indexed
        .as_ref()
        .map_or(vertices / CUBE_VERTICES, |batch| {
            let instances = batch.resident_instances();
            (0..instances.len())
                .filter(|&slot| instances.slot_active(slot))
                .count()
        })
}

#[test]
fn first_person_body_hides_only_in_its_game_camera() -> Result<()> {
    for (hdr, indexed) in [(false, false), (true, false), (true, true)] {
        let mut entities = vec![
            json!({"id":"actor","name":"Actor","transform":{"translation":[0,1,0]}}),
            json!({"id":"body","name":"Body","parent":"actor","visual":{"type":"cube"}}),
            json!({"id":"nested","name":"Nested","parent":"body","visual":{"type":"cube"}}),
            json!({"id":"prop","name":"Prop","visual":{"type":"cube"}}),
        ];
        if indexed {
            entities.extend((0..zeph_rhi::MAX_VERTICES / CUBE_VERTICES).map(|index| {
                json!({"id":format!("prop-{index}"),"name":"Prop","visual":{"type":"cube"},
                       "transform":{"translation":[10.0 + index as f32,0,0]}})
            }));
        }
        let mut scene = json!({
            "id":"main","title":"Main","background":[0,0,0], "projection":"perspective",
            "geometry":{"type":"entities","character":{"actor":"actor", "colliders":[],
                "camera":{"look":{"perspective":"first_person"}},"first_person_body":"body"},
                "entities":entities}
        });
        if hdr {
            scene["hdr"] = json!({});
        }
        let manifest = serde_json::to_vec(&json!({"version":1,"title":"Camera Body",
                "default_scene":"main","scenes":[scene]}))?;
        let project = Project::read_manifest(manifest.as_slice())?;
        let mut game = SceneRenderer::new(&project, 0)?;
        let mut scene_view = SceneRenderer::authored(&project, 0)?;
        assert_eq!(game.uses_indexed_entities(), indexed);
        let authored = scene_view
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        let authored = visible_geometry(&scene_view, authored);
        let masked = game
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        assert_eq!(visible_geometry(&game, masked), authored - 2);
        let runtime = game.runtime.as_ref().unwrap();
        let body = game
            .authored_geometry
            .as_ref()
            .unwrap()
            .entities()
            .find_map(|(entity, id)| (id == "body").then_some(entity))
            .unwrap();
        assert!(runtime.extracted_visual_transform(body).is_some());
        assert!(runtime.with_render_world(|world| {
            world
                .instances()
                .iter()
                .any(|instance| instance.entity == body)
        }));

        let alternative = EditorCamera::for_scene(&project.scenes[0]);
        let other_view = game
            .frame_at_current_pose_with_camera(&project, SIZE, Duration::ZERO, &alternative)?
            .vertex_count();
        assert_eq!(visible_geometry(&game, other_view), authored);
        let masked_again = game
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        assert_eq!(visible_geometry(&game, masked_again), authored - 2);
    }
    Ok(())
}
