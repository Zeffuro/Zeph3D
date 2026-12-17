use std::{path::Path, time::Duration};

use anyhow::Result;
use glam::{Quat, Vec3};
use serde_json::{Value, json};
use zeph_input::PlayerActions;

use crate::{Project, SceneRenderer};

fn assert_heading(play: &SceneRenderer, direction: Vec3) {
    let geometry = play.authored_geometry.as_ref().unwrap();
    let runtime = play.runtime.as_ref().unwrap();
    let actor = geometry
        .entities()
        .find_map(|(id, name)| (name == "actor").then_some(id))
        .unwrap();
    let visual = geometry
        .entities()
        .find_map(|(id, name)| (name == "visual").then_some(id))
        .unwrap();
    let (_, rotation) = runtime.fixed_rigid_transform(actor).unwrap();
    assert!((rotation * Vec3::NEG_Z).abs_diff_eq(direction, 1e-5));
    let model = runtime.fixed_visual_transform(visual).unwrap();
    let visual_direction =
        rotation * Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Vec3::NEG_Z;
    assert!(
        model
            .transform_vector3(Vec3::NEG_Z)
            .abs_diff_eq(visual_direction, 1e-5)
    );
}

#[test]
fn character_facing_turns_an_authored_animator_child_and_restores_heading_on_reset() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut manifest = json!({
        "version": 1, "title": "Character Facing", "default_scene": "main",
        "input_bindings": {"bindings": [], "named_actions": ["animate"]},
        "scenes": [{"id": "main", "title": "Main", "background": [0, 0, 0],
            "geometry": {
                "type": "entities",
                "entities": [
                    {"id": "actor", "name": "Actor", "transform": {
                        "translation": [0, 0.02, 0], "rotation_degrees": [0, 90, 0]
                    }},
                    {"id": "floor", "name": "Floor", "transform": {
                        "translation": [0, -0.25, 0], "scale": [8, 0.25, 8]
                    }},
                    {"id": "visual", "name": "Body", "parent": "actor",
                        "transform": {"rotation_degrees": [0, 90, 0]},
                        "visual": {"type": "skinned", "asset": "anim/gltf-signal-arm"},
                        "components": [{"type": "zeph/animation-state-machine", "version": 1,
                            "fields": {"initial": "Standby", "states": [
                                {"name": "Standby", "clip": "Wide Sweep", "looping": true},
                                {"name": "Turn", "clip": "Counter Signal", "looping": true}
                            ], "transitions": [
                                {"from": "Standby", "to": "Turn",
                                    "when": {"type": "pressed", "action": {"named": "animate"}}}
                            ]}
                        }]}
                ],
                "character": {"actor": "actor", "colliders": [{"entity": "floor"}]}
            }
        }]
    });
    let moving: PlayerActions = serde_json::from_value(json!({
        "held": ["move_right"], "pressed": [{"named": "animate"}], "released": [],
        "strengths": [{"action": "move_right", "magnitude": 32768}]
    }))?;
    let reset: PlayerActions = serde_json::from_value(json!({
        "held": [], "pressed": ["reset"], "released": []
    }))?;
    let time = |tick: u64| Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));

    for (policy, direction) in [
        (None, Vec3::NEG_X),
        (Some("movement"), Vec3::X),
        (Some("fixed"), Vec3::NEG_X),
        (
            Some("smooth_movement"),
            Quat::from_rotation_y(9.0_f32.to_radians()) * Vec3::NEG_X,
        ),
        (Some("camera_yaw"), Vec3::NEG_Z),
    ] {
        if let Some(policy) = policy {
            manifest["scenes"][0]["geometry"]["character"]["facing"] = json!(policy);
        }
        let project = Project::read_with_assets(&root, &serde_json::to_vec(&manifest)?[..])?;
        let settings = serde_json::to_value(project.scenes[0].character().unwrap())?;
        assert_eq!(settings.get("facing").and_then(Value::as_str), policy);
        let mut play = SceneRenderer::new(&project, 0)?;
        assert_heading(&play, Vec3::NEG_X);

        play.apply_input(&moving)?;
        play.advance_simulation(time(1))?;
        assert_heading(&play, direction);
        assert_eq!(play.animation_machine_state("visual").unwrap().0, "Turn");

        play.apply_input(&PlayerActions::default())?;
        play.advance_simulation(time(2))?;
        assert_heading(&play, direction);

        play.apply_input(&reset)?;
        play.advance_simulation(time(3))?;
        assert_heading(&play, Vec3::NEG_X);
        assert_eq!(play.character_snapshot().unwrap().respawns, 1);
    }
    Ok(())
}
