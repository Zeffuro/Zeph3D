use zeph_input::{ActionMap, Control, Device, DeviceKind, Event, Key, Router};

use super::*;
use crate::{Project, SceneRenderer};

fn press(router: &mut Router, key: Key, pressed: bool) -> Result<()> {
    router.event(Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 0,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Default::default(),
    })
}

fn tap(router: &mut Router, key: Key) -> Result<()> {
    press(router, key, true)?;
    press(router, key, false)?;
    Ok(())
}

#[test]
fn traveling_pulses_stop_at_cover_or_range_and_reuse_bounded_slots() -> Result<()> {
    use serde_json::json;
    for (cover_x, expected_tick, expected_z) in [(0.0, 6, 1.92), (3.0, 21, 0.4)] {
        let project = Project::read_manifest(
            json!({
                "version":1,"title":"Pulse","default_scene":"trial","scenes":[{
                    "id":"trial","title":"Pulse","background":[0,0,0],"geometry":{
                        "type":"entities","entities":[
                            {"id":"actor","name":"Actor","transform":{"translation":[0,0.02,2.4]}},
                            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.25,0],"scale":[4,0.25,4]},"visual":{"type":"cube"}},
                            {"id":"cover","name":"Cover","transform":{"translation":[cover_x,0.61,1.6],"scale":[0.55,0.61,0.32]},"visual":{"type":"cube"}},
                            {"id":"enemy","name":"Enemy","transform":{"translation":[0,0.8,-1]}}
                        ],
                        "character":{"actor":"actor","colliders":[{"entity":"floor"},{"entity":"cover"}],"trial":{
                            "ability":{"targeting":{"kind":"ray","range":2.0},"damage":6,"cooldown_ticks":10},
                            "delivery":{"kind":"projectile","speed":6.0},
                            "team":1,"health":100,"targets":[{"entity":"enemy","team":2,"health":6,"radius":0.25}]
                        }}
                    }
                }]
            })
            .to_string()
            .as_bytes(),
        )?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(&ActionMap::default())?;
        for tick in 1..=expected_tick {
            if matches!(tick, 1 | 11 | 21) {
                tap(&mut router, Key::F)?;
            }
            scene.apply_input(&router.next_tick().players[0])?;
            let trial = scene.character_snapshot().unwrap().trial.unwrap();
            assert_eq!(trial.hits, 0);
            assert_eq!(trial.targets[0].health, 6);
            let count = if tick == expected_tick {
                usize::from(cover_x > 0.0) * 2
            } else {
                1 + usize::from(tick >= 11)
            };
            assert_eq!(trial.projectiles.len(), count, "tick {tick}");
            if tick < expected_tick {
                assert!(trial.last_impact_tick.is_none());
            } else {
                assert_eq!(trial.last_impact_tick, Some(tick));
                assert!(trial.last_hit.is_none());
                assert!((trial.last_endpoint.unwrap()[2] - expected_z).abs() < 1e-4);
                if cover_x > 0.0 {
                    assert_eq!(trial.projectiles[0].launch_tick, 11);
                    assert_eq!(trial.projectiles[1].launch_tick, 21);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn traveling_pulse_settings_reject_unbounded_slots_and_burst_delivery() {
    let delivery = TrialDelivery::Projectile { speed: 15.0 };
    let config = AbilityConfig {
        targeting: Targeting::Ray { range: 2.0 },
        damage: 6,
        cooldown_ticks: 1,
    };
    assert_eq!(delivery.capacity(config).unwrap(), 8);
    assert!(
        delivery
            .capacity(AbilityConfig {
                targeting: Targeting::Ray { range: 2.01 },
                ..config
            })
            .is_err()
    );
    assert!(
        delivery
            .capacity(AbilityConfig {
                targeting: Targeting::Burst { radius: 2.0 },
                ..config
            })
            .is_err()
    );
    assert!(
        TrialDelivery::Projectile { speed: 0.0 }
            .capacity(config)
            .is_err()
    );
}

#[test]
fn hostile_contact_uses_fixed_cooldown_and_reset_clears_the_round() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
            "version":1,"title":"Contact","default_scene":"trial","scenes":[{
                "id":"trial","title":"Trial","background":[0,0,0],"geometry":{
                    "type":"entities","entities":[{"id":"actor","name":"Actor"},
                    {"id":"friend","name":"Friend","transform":{"translation":[-0.4,0.8,0]}},
                    {"id":"enemy","name":"Enemy","transform":{"translation":[0.4,0.8,0]}}],
                    "character":{"actor":"actor","colliders":[],"trial":{
                        "ability":{"targeting":{"kind":"burst","radius":2},"damage":6,"cooldown_ticks":3},
                        "team":1,"health":6,"targets":[
                            {"entity":"friend","team":1,"health":6,"radius":0.25,
                            "contact":{"damage":6,"cooldown_ticks":3}},
                            {"entity":"enemy","team":2,"health":6,"radius":0.25,
                            "contact":{"damage":3,"cooldown_ticks":3}}
                        ]
                    }}
                }
            }]
        }"#
        .as_slice(),
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(&ActionMap::default())?;
    let tick = |scene: &mut SceneRenderer, router: &mut Router| {
        scene.apply_input(&router.next_tick().players[0])
    };
    let inspect = |scene: &SceneRenderer| -> Result<_> {
        let state = scene
            .character_snapshot()
            .and_then(|state| state.trial)
            .context("missing trial snapshot")?;
        Ok((state.summary, state.activations, state.restarts))
    };
    for health in [3, 3, 3, 0] {
        tick(&mut scene, &mut router)?;
        let (summary, _, _) = inspect(&scene)?;
        assert_eq!(summary.health, health);
        assert_eq!(summary.lost, health == 0);
    }
    press(&mut router, Key::F, true)?;
    tick(&mut scene, &mut router)?;
    assert_eq!(inspect(&scene)?.1, 0);

    press(&mut router, Key::R, true)?;
    tick(&mut scene, &mut router)?;
    let (summary, activations, restarts) = inspect(&scene)?;
    assert_eq!(summary.health, 6);
    assert!(!summary.lost);
    assert_eq!((activations, restarts), (0, 1));

    tick(&mut scene, &mut router)?;
    assert_eq!(inspect(&scene)?.0.health, 3);
    Ok(())
}

#[test]
fn character_motor_shape_changes_trial_contact_at_the_box_edges() -> Result<()> {
    use serde_json::json;

    for (position, capsule_health, box_health) in
        [([0.49, 0.45, 0.24], 6, 3), ([0.0, 0.45, 0.33], 3, 6)]
    {
        for (shape, expected) in [
            (json!({"type":"capsule"}), capsule_health),
            (json!({"type":"box", "width":1.0, "depth":0.5}), box_health),
        ] {
            let project = Project::read_manifest(json!({
                "version":1,"title":"Contact shape","default_scene":"trial","scenes":[{
                    "id":"trial","title":"Trial","background":[0,0,0],"geometry":{
                        "type":"entities","entities":[{"id":"actor","name":"Actor"},
                        {"id":"enemy","name":"Enemy","transform":{"translation":position}}],
                        "character":{"actor":"actor","colliders":[],"motor":{"shape":shape,"height":0.9,"gravity":0.0},"trial":{
                            "ability":{"targeting":{"kind":"burst","radius":2},"damage":6,"cooldown_ticks":3},
                            "team":1,"health":6,"targets":[
                                {"entity":"enemy","team":2,"health":6,"radius":0.04,
                                 "contact":{"damage":3,"cooldown_ticks":3}}]
                        }}
                    }
                }]
            }).to_string().as_bytes())?;
            let mut scene = SceneRenderer::new(&project, 0)?;
            scene.apply_input(&Router::new(&ActionMap::default())?.next_tick().players[0])?;
            let trial = scene
                .character_snapshot()
                .and_then(|state| state.trial)
                .context("missing trial snapshot")?;
            assert_eq!(
                trial.summary.health, expected,
                "shape {shape}, target {position:?}"
            );
        }
    }
    Ok(())
}
