use anyhow::Result;
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};

use crate::{Project, SceneRenderer, action_replay::advance_replay_tick};

#[test]
fn fitted_character_keeps_its_visual_pivot_while_walking_and_jumping() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
            "version":1,"title":"Centered character","default_scene":"main","scenes":[{
                "id":"main","title":"Main","background":[0,0,0],"geometry":{
                    "type":"entities","entities":[
                        {"id":"actor","name":"Actor","visual":{"type":"cube"},
                            "transform":{"translation":[0,1.25,0]}},
                        {"id":"floor","name":"Floor","transform":{"translation":[0,-0.1,0],"scale":[10,0.1,10]}}
                    ],
                    "character":{"actor":"actor","feet_offset":-1.25,"colliders":[{"entity":"floor"}]}
                }
            }]
        }"#
        .as_slice(),
    )?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let actor = renderer
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find_map(|(id, name)| (name == "actor").then_some(id))
        .unwrap();
    let mut input = Router::new(project.input_map())?;
    let button = |key| Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 0,
        },
        control: Control::Keyboard(key),
        pressed: true,
        modifiers: Modifiers::default(),
    };
    input.event(button(Key::W))?;
    let mut moved = false;
    let mut jumped = false;
    for tick in 0..30 {
        if tick == 15 {
            input.event(button(Key::Space))?;
        }
        renderer.apply_action_input(&input.next_tick())?;
        advance_replay_tick(&mut renderer, tick)?;
        let character = renderer.character_snapshot().unwrap();
        let (pivot, _) = renderer
            .runtime
            .as_ref()
            .unwrap()
            .fixed_rigid_transform(actor)
            .unwrap();
        assert!((pivot.y - character.feet[1] - 1.25).abs() < 1e-5);
        if tick < 15 {
            assert!(character.grounded);
            assert!(character.feet[1].abs() < 0.05);
            moved |= character.feet[2] < -0.25;
        } else {
            jumped |= !character.grounded && character.feet[1] > 0.1;
        }
    }
    assert!(moved && jumped);
    assert_eq!(
        project.scenes[0].entities().unwrap().entities[0]
            .transform
            .translation[1],
        1.25
    );
    Ok(())
}
