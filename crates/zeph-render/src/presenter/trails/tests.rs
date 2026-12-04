use std::{path::Path, time::Duration};

use anyhow::Result;
use serde_json::{Value, json};
use zeph_rhi::{AlphaMode, DrawTexture, Extent, TextureSlots};
use zeph_scene::{LocalTransform, Spin};

use crate::{Project, SceneRenderer, SceneTextureCache};

use super::*;

fn entities(trail: Value) -> Vec<Value> {
    vec![
        json!({"id":"body","name":"Body","visual":{"type":"cube"}}),
        json!({"id":"emitter","name":"Emitter","parent":"body",
            "transform":{"translation":[0.5,0.0,0.0]},
            "components":[{"type":"zeph/movement-trail","version":1,"fields":trail}]}),
    ]
}

fn project(trail: Value, hdr: bool, indexed: bool) -> Result<Project> {
    let mut entities = entities(trail);
    if indexed {
        entities.extend((0..120).map(|index| {
            json!({"id":format!("prop-{index}"),"name":"Prop",
                "transform":{"translation":[20+index,0,0]},"visual":{"type":"cube"}})
        }));
    }
    let mut scene = json!({"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":entities}});
    if hdr {
        scene["hdr"] = json!({});
    }
    let manifest = json!({"version":1,"title":"Trail","default_scene":"main","scenes":[scene]});
    Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

#[test]
fn movement_trail_samples_a_parent_on_each_catch_up_tick() -> Result<()> {
    let project = project(json!({"min_distance":0.001}), false, false)?;
    let scene = project.scenes[0].entities().unwrap();
    let sample = |steps: &[u64]| -> Result<Vec<(Vec3, f32)>> {
        let mut runtime = Runtime::default();
        let base = runtime.spawn(
            None,
            LocalTransform::default(),
            Some(Spin {
                yaw: 0.0,
                pitch: 0.0,
                yaw_rate: 1.0,
                pitch_rate: 0.0,
            }),
            None,
        )?;
        let emitter = runtime.spawn(
            Some(base),
            LocalTransform {
                translation: Vec3::X,
                ..Default::default()
            },
            None,
            None,
        )?;
        runtime.insert_component(emitter, scene.movement_trails().next().unwrap().1)?;
        install(&mut runtime);
        let mut previous = 0;
        for &milliseconds in steps {
            runtime.advance_current_pose(Duration::from_millis(milliseconds - previous))?;
            previous = milliseconds;
        }
        let trails = runtime.fixed_pose_state::<Trails>().unwrap();
        Ok(trails.tracks[0].faded_points(trails.tick).collect())
    };
    let coarse = sample(&[100])?;
    assert_eq!(coarse, sample(&[17, 34, 50, 67, 84, 100])?);
    assert_eq!(coarse.len(), 7);
    assert!(coarse.last().unwrap().0.z.abs() > 0.05);
    Ok(())
}

#[test]
fn movement_trail_caps_expires_and_breaks_its_history() -> Result<()> {
    let project = project(json!({"max_segments":2,"lifetime_ticks":6}), false, false)?;
    let renderer = SceneRenderer::new(&project, 0)?;
    let runtime = renderer.runtime.as_ref().unwrap();
    let state = runtime.fixed_pose_state::<Trails>().unwrap();
    let mut trail = Trail {
        entity: state.tracks[0].entity,
        settings: state.tracks[0].settings,
        points: VecDeque::new(),
        last_sample: 0,
    };
    for tick in 0..5 {
        trail.sample(Some(Vec3::X * (tick as f32 * 0.1)), tick);
    }
    assert_eq!(trail.points.len(), 3);
    assert_eq!(trail.points.front().unwrap().1, 2);
    trail.sample(Some(Vec3::X * 0.4), 10);
    assert_eq!(trail.points.len(), 1);
    trail.sample(Some(Vec3::X * 0.51), 11);
    assert_eq!(trail.points.len(), 2);
    trail.sample(Some(Vec3::X * 20.0), 12);
    assert_eq!(trail.points.len(), 1);
    trail.sample(None, 13);
    assert!(trail.points.is_empty());
    Ok(())
}

#[test]
fn movement_trail_submits_depth_tested_blends_on_all_entity_paths() -> Result<()> {
    for hdr in [false, true] {
        for indexed in [false, true] {
            let project = project(json!({"camera_facing":hdr}), hdr, indexed)?;
            let mut renderer = SceneRenderer::new(&project, 0)?;
            assert!(renderer.requires_input_tick_simulation());
            assert_eq!(renderer.uses_indexed_entities(), indexed);
            let entity = renderer
                .authored_geometry
                .as_ref()
                .unwrap()
                .entities()
                .find_map(|(id, name)| (name == "body").then_some(id))
                .unwrap();
            let mut cache = SceneTextureCache::default();
            let mut slots = TextureSlots::default();
            renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
            let extent = Extent {
                width: 640,
                height: 480,
            };
            for tick in 0..5 {
                renderer
                    .runtime
                    .as_mut()
                    .unwrap()
                    .publish_translation(entity, Vec3::X * (tick as f32 * 0.15))?;
                let elapsed = Duration::from_millis(17 * tick);
                renderer
                    .frame_at_current_pose(&project, extent, elapsed)?
                    .with_textures(&cache, None, |frame| {
                        frame.validate()?;
                        let ribbons: usize = frame
                            .stream_draws()
                            .iter()
                            .filter(|draw| draw.alpha == AlphaMode::Blend)
                            .map(|draw| {
                                assert!(match draw.texture {
                                    Some(DrawTexture::WorldSprite(_)) => hdr,
                                    Some(DrawTexture::Sprite(_)) => !hdr,
                                    _ => false,
                                });
                                draw.vertex_count as usize / 6
                            })
                            .sum();
                        assert_eq!(ribbons, tick as usize);
                        Ok(())
                    })?;
            }
        }
    }
    Ok(())
}

#[test]
fn movement_trail_reserves_indexed_hdr_composition_vertices() -> Result<()> {
    let mut entities = entities(json!({"max_segments":16}));
    entities.extend((0..670).map(|index| {
        json!({"id":format!("sprite-{index}"),"name":"Sprite",
            "visual":{"type":"sprite","texture":"texture/checker","size":[1,1]}})
    }));
    let mut manifest = json!({"version":1,"title":"Trail budget","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"hdr":{},
            "geometry":{"type":"entities","entities":entities}}]});
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let load = |manifest: &Value| {
        Project::read_with_assets(&root, serde_json::to_vec(manifest)?.as_slice())
    };
    let Err(error) = load(&manifest) else {
        panic!("sprites and trail exceed the streamed budget");
    };
    assert!(format!("{error:#}").contains("4096"), "{error:#}");
    manifest["scenes"][0]["geometry"]["entities"][1]["components"] = json!([]);
    load(&manifest)?;
    Ok(())
}
