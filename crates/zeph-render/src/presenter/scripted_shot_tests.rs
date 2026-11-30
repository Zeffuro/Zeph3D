use std::path::Path;

use anyhow::Result;
use glam::Vec3;
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};

use crate::{Project, SceneRenderer, action_replay::advance_replay_tick};

#[test]
fn scripted_chest_reveal_faces_target_and_releases_control() -> Result<()> {
    let project = Project::load_manifest(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase/chest-reveal.project.json"),
    )?;
    for recovery in [None, Some(Key::E), Some(Key::R)] {
        let mut scene = SceneRenderer::new(&project, 0)?;
        scene.toggle_projection();
        assert_eq!(scene.camera.projection, crate::Projection::Perspective);
        let mut router = Router::new(project.input_map())?;
        let entity = |scene: &SceneRenderer, name: &str| {
            scene
                .authored_geometry
                .as_ref()
                .unwrap()
                .entities()
                .find_map(|(id, label)| (label == name).then_some(id))
                .unwrap()
        };
        let actor = entity(&scene, "scout");
        let chest = entity(&scene, "relic-chest");
        let mesh = entity(&scene, "chest-base");
        let mut step =
            |scene: &mut SceneRenderer, tick: u32, events: &[(Key, bool)]| -> Result<()> {
                for &(key, pressed) in events {
                    router.event(Event::Button {
                        device: Device {
                            kind: DeviceKind::Keyboard,
                            id: 0,
                        },
                        control: Control::Keyboard(key),
                        pressed,
                        modifiers: Modifiers::default(),
                    })?;
                }
                scene.apply_action_input(&router.next_tick())?;
                advance_replay_tick(scene, tick - 1)
            };

        step(&mut scene, 1, &[])?;
        assert!(
            scene
                .runtime
                .as_ref()
                .unwrap()
                .extracted_transform(mesh)
                .is_none()
        );
        step(&mut scene, 2, &[(Key::E, true)])?;
        assert!(scene.character_snapshot().unwrap().scripted_shot.is_none());
        let before = Vec3::from_array(scene.character_snapshot().unwrap().feet);
        step(&mut scene, 3, &[(Key::E, false), (Key::D, true)])?;
        let runtime = scene.runtime.as_ref().unwrap();
        assert!(runtime.extracted_transform(mesh).is_some());
        let (feet, rotation) = runtime.fixed_rigid_transform(actor).unwrap();
        let (target, _) = runtime.fixed_rigid_transform(chest).unwrap();
        let facing = (target - feet).with_y(0.0).normalize();
        assert!(facing.dot(rotation * Vec3::NEG_Z) > 0.9999);
        assert!((feet.x - before.x).abs() < 1e-4);
        assert_eq!(
            scene.character_snapshot().unwrap().scripted_shot,
            Some("chest-wide")
        );
        let shot = scene.character_snapshot().unwrap().camera_eye;
        scene.toggle_projection();
        assert_eq!(scene.camera.projection, crate::Projection::Perspective);
        let end = match recovery {
            None => 123,
            Some(Key::E) => 59,
            Some(Key::R) => 10,
            _ => unreachable!(),
        };
        for tick in 4..=end {
            let events: &[_] = match (tick, recovery) {
                (10, Some(Key::R)) => &[(Key::R, true), (Key::E, true)],
                (10, Some(Key::E)) => &[(Key::E, true)],
                _ => &[],
            };
            step(&mut scene, tick, events)?;
            let snapshot = scene.character_snapshot().unwrap();
            assert_eq!(snapshot.scripted_shot.is_some(), tick < end, "tick {tick}");
            if tick == end - 1 && recovery != Some(Key::R) {
                assert_ne!(snapshot.camera_eye, shot);
            }
        }
        if recovery == Some(Key::R) {
            let (_, rotation) = scene
                .runtime
                .as_ref()
                .unwrap()
                .fixed_rigid_transform(actor)
                .unwrap();
            assert!((rotation * Vec3::NEG_Z).distance(Vec3::NEG_Z) < 1e-4);
        }
        step(&mut scene, end + 1, &[])?;
        assert!(scene.character_snapshot().unwrap().scripted_shot.is_none());
        assert!(scene.character_snapshot().unwrap().feet[0] > before.x);
    }
    Ok(())
}
