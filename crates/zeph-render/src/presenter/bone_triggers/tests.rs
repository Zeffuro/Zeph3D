use std::{fs, path::Path, time::Duration};

use serde_json::json;
use zeph_asset::{
    AnimationClip, AssetId, AssetKind, JointKeyframe, JointTransform, MeshMaterial, MeshVertex,
    SkeletonJoint, SkinAsset, SkinVertex, encode,
};
use zeph_input::{Context, InputFrame};
use zeph_rhi::Extent;

use crate::{
    AnimationPlayback, CharacterTriggerPhase, Project,
    action_replay::advance_replay_tick,
    animation_machine::{AnimationMachineClip, AnimationMachinePose},
    character::LocomotionPose,
    skinned::SkinSample,
};

use super::*;

#[cfg(feature = "luau")]
mod spawned;

fn sliding_rig() -> Result<SkinAsset> {
    let bind = JointTransform {
        translation: [1., 0., 0.],
        ..Default::default()
    };
    let slide = AnimationClip {
        duration: 1.0,
        tracks: vec![vec![
            JointKeyframe {
                time: 0.0,
                transform: bind,
            },
            JointKeyframe {
                time: 1.0,
                transform: JointTransform {
                    translation: [7., 0., 0.],
                    ..bind
                },
            },
        ]],
    };
    let hold = AnimationClip {
        duration: 0.5,
        tracks: vec![vec![JointKeyframe {
            time: 0.0,
            transform: bind,
        }]],
    };
    let vertices = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
        .into_iter()
        .map(|position| SkinVertex {
            vertex: MeshVertex {
                position,
                normal: [0., 0., 1.],
                uv: [0.; 2],
                color: [1.; 4],
            },
            joints: [0; 4],
            weights: [1., 0., 0., 0.],
        })
        .collect();
    SkinAsset::new_imported(
        vec![SkeletonJoint {
            parent: None,
            rest: bind,
        }],
        vec![slide, hold],
        vertices,
        vec![0, 1, 2],
        MeshMaterial {
            metallic: 0.,
            roughness: 1.,
        },
        vec![Mat4::from_translation(-Vec3::X).to_cols_array_2d()],
        vec!["Slide".into(), "Hold".into()],
    )?
    .with_joint_names(vec![Some("Slide Joint".into())])
}

fn write_sliding_rig(root: &Path) -> Result<AssetId> {
    let id = AssetId::parse("anim/slide")?;
    let skin = sliding_rig()?;
    let path = root.join("assets").join(id.relative_path());
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(
        path,
        encode(
            &id,
            AssetKind::Animation,
            skin.schema_version(),
            &[],
            &skin.encode_payload(),
        )?,
    )?;
    Ok(id)
}

#[test]
fn bone_trigger_follows_the_sampled_joint_in_edit_and_fixed_play() -> Result<()> {
    let root = tempfile::tempdir()?;
    let id = write_sliding_rig(root.path())?;
    let manifest = json!({
        "version":1,"title":"Bone Trigger","default_scene":"room",
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"rig","name":"Rig", "transform":{"translation":[3,2,0],"rotation_degrees":[0,0,90],"scale":[2,1,1]},
                  "visual":{"type":"skinned","asset":id,"playback":{"looping":false}}},
                {"id":"sensor","name":"Sensor","parent":"rig", "transform":{"translation":[0.25,0,0],"scale":[0.2,0.3,0.4]},
                  "components":[{"type":"zeph/bone-trigger-3d","version":1,"fields":{"joint":"Slide Joint"}}]},
                {"id":"off","name":"Unassigned","parent":"rig",
                  "components":[{"type":"zeph/bone-trigger-3d","version":1}]}
            ]}}]
    });
    let project = Project::read_with_assets(root.path(), manifest.to_string().as_bytes())?;
    let exact_y = |sample_seconds: f32| 2. + 2. * (1.25 + 6. * sample_seconds);
    let verify_guide = |renderer: &SceneRenderer, y: f32| {
        let guide = renderer
            .bone_trigger_debug_transform("sensor")
            .expect("bound trigger");
        assert!(
            guide
                .w_axis
                .truncate()
                .abs_diff_eq(Vec3::new(3., y, 0.), 1e-4)
        );
        assert!(
            guide
                .transform_vector3(Vec3::X)
                .abs_diff_eq(Vec3::Y * 0.4, 1e-4)
        );
        assert!(renderer.bone_trigger_debug_transform("off").is_none());
    };
    let mut edit = SceneRenderer::authored(&project, 0)?;
    edit.frame_at_current_pose(
        &project,
        Extent {
            width: 240,
            height: 180,
        },
        Duration::from_millis(500),
    )?;
    verify_guide(&edit, exact_y(0.5));

    let mut play = SceneRenderer::new(&project, 0)?;
    assert!(play.has_fixed_actor_input() && play.requires_synchronized_actor_ticks());
    verify_guide(&play, exact_y(0.));
    for tick in 0..15 {
        let context = if tick % 2 == 0 {
            Context::Gameplay
        } else {
            Context::Menu
        };
        play.apply_action_input(&InputFrame {
            context,
            ..Default::default()
        })?;
        advance_replay_tick(&mut play, tick)?;
        let y = exact_y(tick as f32 / 60.);
        verify_guide(&play, y);
        let world = &play.standalone_physics_3d.as_ref().unwrap().world;
        let hit = world
            .raycast(Vec3::new(3., y, 2.), -Vec3::Z, 4., u32::MAX)?
            .expect("native sensor hit");
        assert!((hit.distance - 1.6).abs() < 1e-4);
        assert!(
            world
                .raycast_solids(Vec3::new(3., y, 2.), -Vec3::Z, 4., u32::MAX)?
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn timed_bone_trigger_rearms_on_loop_and_exits_once_for_a_held_overlap() -> Result<()> {
    use CharacterTriggerPhase::{Entered, Exited};

    let root = tempfile::tempdir()?;
    let id = write_sliding_rig(root.path())?;
    for looping in [false, true] {
        let manifest = json!({
            "version":1,"title":"Timed Bone Trigger","default_scene":"room",
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
                "type":"entities","gameplay_values":{"score":0},"entities":[
                    {"id":"rig","name":"Rig",
                      "visual":{"type":"skinned","asset":id,"playback":{"looping":looping}}},
                    {"id":"sensor","name":"Sensor","parent":"rig","transform":{"scale":[0.5,0.5,0.5]},
                      "components":[{"type":"zeph/bone-trigger-3d","version":1,"fields":{
                        "joint":"Slide Joint","window":{"clip":"Slide","start_seconds":0.25,"end_seconds":0.5},
                        "connections":[
                          {"event":"entered","variable":"score","action":{"type":"add_integer","amount":1}},
                          {"event":"exited","variable":"score","action":{"type":"add_integer","amount":10}}
                        ]
                      }}]},
                    {"id":"pickup","name":"Pickup","transform":{"translation":[3,0,0],"scale":[2,0.25,0.25]},
                      "components":[{"type":"zeph/box-collider-3d","version":1},
                        {"type":"zeph/rigid-body-3d","version":1,"fields":{"gravity_scale":0}}]}
                ]}}]
        });
        let project = Project::read_with_assets(root.path(), manifest.to_string().as_bytes())?;
        let mut edit = SceneRenderer::authored(&project, 0)?;
        for (millis, active) in [(249, false), (250, true), (500, false)] {
            edit.frame_at_current_pose(
                &project,
                Extent {
                    width: 240,
                    height: 180,
                },
                Duration::from_millis(millis),
            )?;
            assert!(edit.bone_trigger_transform("sensor").is_some());
            assert!(edit.bone_trigger_debug_transform("sensor").is_some());
            assert_eq!(edit.bone_trigger_debug_active("sensor"), Some(active));
        }

        let new_play = || -> Result<SceneRenderer> {
            let play = SceneRenderer::new(&project, 0)?;
            assert!(play.has_bone_trigger("sensor"));
            assert!(play.bone_trigger_debug_transform("sensor").is_none());
            assert_eq!(play.gameplay_integer_snapshot().unwrap()["score"], 0);
            Ok(play)
        };
        let mut play = new_play()?;
        let mut events = Vec::new();
        for tick in 0..105 {
            play.apply_action_input(&InputFrame::default())?;
            advance_replay_tick(&mut play, tick)?;
            let phase = if looping { tick % 60 } else { tick };
            let active = (15..30).contains(&phase);
            assert_eq!(
                play.bone_trigger_debug_active("sensor"),
                active.then_some(true),
                "tick {tick}"
            );
            let physics = play.standalone_physics_3d.as_ref().unwrap();
            events.extend(physics.rigid_bone_trigger_events().map(|(id, event)| {
                assert_eq!(id, "sensor");
                (tick, event)
            }));
            let x = 1.0 + 6.0 * (phase.min(60) as f32 / 60.0);
            let hit = physics
                .world
                .raycast(Vec3::new(x, 0.4, 2.), -Vec3::Z, 4., u32::MAX)?;
            assert_eq!(hit.is_some(), active, "tick {tick}");
        }
        let expected = if looping {
            &[(15, Entered), (30, Exited), (75, Entered), (90, Exited)][..]
        } else {
            &[(15, Entered), (30, Exited)][..]
        };
        assert_eq!(events, expected);
        assert_eq!(
            play.gameplay_integer_snapshot().unwrap()["score"],
            if looping { 22 } else { 11 }
        );
        let mut restarted = new_play()?;
        for tick in 0..=15 {
            restarted.apply_action_input(&InputFrame::default())?;
            advance_replay_tick(&mut restarted, tick)?;
        }
        assert_eq!(restarted.gameplay_integer_snapshot().unwrap()["score"], 1);
    }
    Ok(())
}

#[test]
fn timed_bone_trigger_uses_the_dominant_contributors_cooked_clip_and_phase() -> Result<()> {
    let asset = sliding_rig()?;
    let slide_window = Window {
        clip: 0,
        start_seconds: 0.25,
        end_seconds: 0.875,
    };
    let playback = AnimationPlayback {
        clip: 0,
        blend_to: Some(1),
        blend_weight: 0.49,
        ..Default::default()
    };
    let destination = AnimationPlayback {
        blend_weight: 0.5,
        ..playback
    };
    let sample = |sample: SkinSample| sample.dominant_clip(&asset);
    let outgoing = sample(SkinSample::Playback(playback, 1.8125));
    let incoming = sample(SkinSample::Playback(destination, 1.8125));
    assert_eq!(
        outgoing,
        SkinClipSample {
            clip: 0,
            seconds: 0.8125
        }
    );
    assert_eq!(
        incoming,
        SkinClipSample {
            clip: 1,
            seconds: 0.3125
        }
    );
    assert!(slide_window.is_active(Some(outgoing)));
    assert!(!slide_window.is_active(Some(incoming)));

    let previous = AnimationMachineClip {
        clip: 0,
        seconds: 0.75,
        looping: false,
    };
    let current = AnimationMachineClip {
        clip: 1,
        seconds: 0.25,
        looping: true,
    };
    let machine = AnimationMachinePose {
        previous: Some(previous),
        current,
        weight: 0.49,
    };
    let transition = AnimationMachinePose {
        weight: 0.5,
        ..machine
    };
    assert_eq!(
        sample(SkinSample::Machine(machine, None)),
        SkinClipSample {
            clip: 0,
            seconds: 0.75
        }
    );
    assert_eq!(
        sample(SkinSample::Machine(transition, None)),
        SkinClipSample {
            clip: 1,
            seconds: 0.25
        }
    );

    let ground = LocomotionPose {
        idle: 0,
        walk: 1,
        idle_seconds: 0.75,
        walk_seconds: 0.75,
        walk_weight: 0.5,
        jump: None,
        fall: None,
    };
    assert_eq!(
        sample(SkinSample::Locomotion(ground, None)),
        SkinClipSample {
            clip: 1,
            seconds: 0.25
        }
    );
    assert_eq!(
        sample(SkinSample::InPlace {
            clip: 1,
            joint: 0,
            seconds: 0.75,
            fixed_root_rotation: true
        }),
        SkinClipSample {
            clip: 1,
            seconds: 0.5
        }
    );
    Ok(())
}
