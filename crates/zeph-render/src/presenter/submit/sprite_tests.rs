use std::{f32::consts::FRAC_PI_2, fs, path::Path};

use serde_json::json;
use zeph_input::{Action, PlayerActions};
use zeph_rhi::{Extent, TextureSlots};

use crate::{CameraPose, EditorCamera, EditorProjection, SceneRenderer};

use super::*;

#[test]
fn indexed_entity_sprites_share_picking_depth_and_keep_their_texture() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let mut entities = vec![
        json!({"id":"grove","name":"Grove","transform":{"translation":[0,1.2,0]}}),
        json!({"id":"tree","name":"Tree","parent":"grove","visual":{
            "type":"sprite","texture":"texture/checker","size":[2,2],"facing":"face_camera_upright"
        }, "components":[{"type":"zeph/outline","version":1,"fields":{"on_hover":true}}]}),
        json!({"id":"occluder","name":"Occluder","visual":{"type":"cube"},
               "transform":{"translation":[0,1.2,1.2],"scale":[0.4,0.4,0.4]}}),
    ];
    let count = zeph_rhi::MAX_VERTICES / crate::geometry::CUBE_VERTICES + 1;
    entities.extend((0..count).map(|index| {
        json!({"id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},
               "transform":{"translation":[40.0 + index as f32,0,0]}})
    }));
    let camera = json!({"target":[0,1.2,0],"yaw":0,"pitch":0,"distance":5,
                       "projection":"perspective","orthographic_depth":0,"fov_y_degrees":44});
    for hdr in [false, true] {
        let mut scene = json!({
            "id":"main","title":"Main","projection":"perspective","background":[0,0,0],
            "cameras":{"play":"front","views":[{"id":"front","name":"Front","pose":camera}]},
            "geometry":{"type":"entities","entities":entities},
        });
        if hdr {
            scene["hdr"] = json!({});
        }
        let manifest = json!({"version":1,"title":"Mixed","default_scene":"main","scenes":[scene]});
        let project = Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
        let mut renderer = SceneRenderer::new(&project, 0)?;
        assert!(renderer.uses_indexed_entities());
        let mut cache = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
        renderer
            .frame_at_current_pose(&project, extent, Duration::ZERO)?
            .with_textures(&cache, None, |frame| {
                frame.validate()?;
                assert_eq!(frame.visibility.unwrap().instances().len(), count + 1);
                assert_eq!(frame.vertices.len(), 6);
                let [draw] = frame.stream_draws() else {
                    panic!("expected one authored sprite");
                };
                assert_eq!(draw.alpha, AlphaMode::Opaque);
                let texture = cache.resolve(Some(&AssetId::parse("texture/checker")?))?;
                assert_eq!(
                    draw.texture,
                    Some(if hdr {
                        DrawTexture::WorldCutoutSprite(texture)
                    } else {
                        DrawTexture::Sprite(texture)
                    })
                );
                Ok(())
            })?;
        let pick = renderer.authored_pick_frame(extent).unwrap();
        let center = pick.view().project([0.0, 1.2, 0.0]).unwrap();
        let side = pick.view().project([0.75, 1.2, 0.0]).unwrap();
        assert_eq!(pick.overlapping(center), ["occluder", "tree"]);
        assert_eq!(pick.pick(side), Some("tree"));
        assert!(renderer.uses_pointer_outlines());
        assert!(!renderer.update_pointer_outline(extent, Some(center)));
        assert!(renderer.update_pointer_outline(extent, Some(side)));
        renderer
            .frame_at_current_pose(&project, extent, Duration::ZERO)?
            .with_textures(&cache, None, |frame| {
                frame.validate()?;
                assert_eq!(frame.vertices.len(), 12);
                Ok(())
            })?;
        assert!(renderer.update_pointer_outline(extent, None));
        renderer
            .frame_at_current_pose(&project, extent, Duration::ZERO)?
            .with_textures(&cache, None, |frame| {
                assert_eq!(frame.vertices.len(), 6);
                Ok(())
            })?;
    }
    Ok(())
}

#[test]
fn hover_uses_the_visible_sprite_through_cutout_holes() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let extent = Extent {
        width: 640,
        height: 480,
    };
    for hdr in [false, true] {
        for hover_ring in [false, true] {
            let mut entities = [
                json!({"id":"back","name":"Panel","visual":{"type":"sprite","texture":"texture/checker","size":[3,3]}}),
                json!({"id":"ring","name":"Ring","transform":{"translation":[0,0,0.5]},
                       "visual":{"type":"sprite","texture":"texture/signal-ring","size":[2,2]}}),
            ];
            entities[usize::from(hover_ring)]["components"] =
                json!([{"type":"zeph/outline","version":1,"fields":{"on_hover":true}}]);
            let mut scene = json!({"id":"main","title":"Ring","background":[0,0,0],
                "geometry":{"type":"entities","entities":entities},
                "cameras":{"play":"front","views":[{"id":"front","name":"Front","pose":{
                    "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":"perspective","orthographic_depth":0,"fov_y_degrees":44}}]}});
            if hdr {
                scene["hdr"] = json!({});
            }
            let manifest =
                json!({"version":1,"title":"Cutout","default_scene":"main","scenes":[scene]});
            let project =
                Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
            let mut renderer = SceneRenderer::new(&project, 0)?;
            renderer.frame_at_current_pose(&project, extent, Duration::ZERO)?;
            let frame = renderer.authored_pick_frame(extent).unwrap();
            let hole = frame.view().project([0.0, 0.0, 0.5]).unwrap();
            let rim = frame.view().project([0.62, 0.0, 0.5]).unwrap();
            assert_eq!(frame.pick(hole), Some("ring"));
            assert_eq!(
                renderer.update_pointer_outline(extent, Some(hole)),
                !hover_ring
            );
            assert!(renderer.update_pointer_outline(extent, Some(rim)));
            assert_eq!(renderer.update_pointer_outline(extent, None), hover_ring);
        }
    }
    Ok(())
}

#[test]
fn sprite_facing_editor_and_play_pick_the_rendered_quad_in_standard_and_hdr() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let extent = Extent {
        width: 400,
        height: 320,
    };
    let camera = CameraPose {
        target: [0.0, 0.9, 0.0],
        yaw: FRAC_PI_2,
        pitch: -0.3,
        roll: 0.25,
        distance: 5.0,
        projection: EditorProjection::Perspective,
        orthographic_depth: 0.0,
        fov_y_degrees: Some(50.0),
        orthographic_height: None,
    };
    let editor_camera = EditorCamera::from_pose(camera)?;
    for hdr in [false, true] {
        let mut scene = json!({
            "id":"main","title":"Main","background":[0,0,0],
            "cameras":{"play":"side","views":[{"id":"side","name":"Side","pose":camera}]},
            "geometry":{"type":"entities","entities":[
                {"id":"parent","name":"Parent","transform":{"scale":[-1.5,0.75,2]}},
                {"id":"tree","name":"Tree","parent":"parent","transform":{
                    "translation":[0,1.2,0],"rotation_degrees":[0,0,20]},
                    "visual":{"type":"sprite","texture":"texture/checker","size":[2,2],"facing":"face_camera_upright"}}
            ]}
        });
        if hdr {
            scene["hdr"] = json!({});
        }
        let manifest =
            json!({"version":1,"title":"Facing","default_scene":"main","scenes":[scene]});
        let project = Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
        let entities = project.scenes[0].entities().unwrap();
        let transform = entities.world_transforms("tree")?.unwrap().world;
        let center = transform.w_axis.truncate();
        let mut previous_positions = None;
        for edit in [true, false] {
            let mut renderer = if edit {
                SceneRenderer::authored(&project, 0)?
            } else {
                SceneRenderer::new(&project, 0)?
            };
            let mut cache = SceneTextureCache::default();
            let mut slots = TextureSlots::default();
            renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
            let frame = if edit {
                renderer.frame_at_current_pose_with_camera(
                    &project,
                    extent,
                    Duration::ZERO,
                    &editor_camera,
                )?
            } else {
                renderer.frame_at_current_pose(&project, extent, Duration::ZERO)?
            };
            let positions = frame.with_textures(&cache, None, |frame| {
                frame.validate()?;
                assert_eq!(frame.vertices.len(), 6);
                Ok(frame
                    .vertices
                    .iter()
                    .map(|vertex| vertex.clip_position)
                    .collect::<Vec<_>>())
            })?;
            if let Some(previous) = &previous_positions {
                assert_eq!(previous, &positions);
            }
            let pick = renderer.authored_pick_frame(extent).unwrap();
            let view = pick.view();
            let width = transform.x_axis.truncate().length();
            let on_card = center + 0.75 * width * Vec3::Z;
            let outside = center + 1.25 * width * Vec3::Z;
            assert_eq!(
                pick.pick(view.project(on_card.to_array()).unwrap()),
                Some("tree")
            );
            assert_eq!(pick.pick(view.project(outside.to_array()).unwrap()), None);
            let hit = Vec3::from_array(
                pick.surface_hit(view.project(on_card.to_array()).unwrap())
                    .unwrap(),
            );
            assert!(hit.abs_diff_eq(on_card, 2e-5), "{hit:?} vs {on_card:?}");

            let unproject = Mat4::from_cols_array_2d(&view.clip_from_world()).inverse();
            let world_position = |i: usize| {
                let point = unproject * Vec4::from_array(positions[i]);
                point.truncate() / point.w
            };
            let vertical = world_position(0) - world_position(1);
            let horizontal = world_position(2) - world_position(1);
            assert!(vertical.normalize().abs_diff_eq(Vec3::Y, 1e-5));
            assert!(horizontal.normalize().abs_diff_eq(Vec3::Z, 1e-5));
            assert!(
                world_position(0)
                    .lerp(world_position(2), 0.5)
                    .abs_diff_eq(center, 1e-5)
            );
            previous_positions = Some(positions);
        }
    }
    Ok(())
}

#[test]
fn sprite_facing_follows_local_rotation_from_a_settling_rigid_body() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let extent = Extent {
        width: 400,
        height: 400,
    };
    for hdr in [false, true] {
        for facing in ["face_camera", "face_camera_upright"] {
            let mut scene = json!({
                "id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
                "geometry":{"type":"entities","entities":[
                    {"id":"floor","name":"Floor","components":[
                        {"type":"zeph/box-collider-2d","version":1,"fields":{"width":20,"height":1}}]},
                    {"id":"box","name":"Box","transform":{"translation":[0,3,0],"rotation_degrees":[0,0,28]},
                        "components":[{"type":"zeph/rigid-body-2d","version":1},
                                      {"type":"zeph/box-collider-2d","version":1,"fields":{"width":2,"height":0.5}}],
                        "visual":{"type":"sprite","texture":"texture/checker","size":[2,0.5],"facing":facing}}
                ]}
            });
            if hdr {
                scene["hdr"] = json!({});
            }
            let manifest = json!({"version":1,"title":"Falling Sprite","default_scene":"main","scenes":[scene]});
            let project =
                Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
            let mut renderer = SceneRenderer::new(&project, 0)?;
            let mut cache = SceneTextureCache::default();
            let mut slots = TextureSlots::default();
            renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
            let entity = renderer
                .authored_geometry
                .as_ref()
                .unwrap()
                .entities()
                .find(|(_, id)| *id == "box")
                .unwrap()
                .0;
            let sample = |renderer: &mut SceneRenderer, elapsed| -> Result<(Vec3, Vec3)> {
                let drawn = renderer
                    .frame_at_current_pose(&project, extent, elapsed)?
                    .with_textures(&cache, None, |frame| {
                        frame.validate()?;
                        assert_eq!(frame.vertices.len(), 6);
                        let point =
                            |index: usize| Vec4::from_array(frame.vertices[index].clip_position);
                        Ok((point(2) - point(1)).truncate().normalize())
                    })?;
                let body = renderer
                    .runtime
                    .as_ref()
                    .unwrap()
                    .extracted_transform(entity)
                    .unwrap();
                Ok((drawn, body.x_axis.truncate().normalize()))
            };

            let (before, before_body) = sample(&mut renderer, Duration::ZERO)?;
            for tick in 0..180 {
                renderer.apply_input(&Default::default())?;
                crate::action_replay::advance_replay_tick(&mut renderer, tick)?;
            }
            let (after, after_body) = sample(&mut renderer, Duration::from_secs(3))?;
            assert!(before_body.y.abs() > 0.4 && after_body.y.abs() < 0.02);
            if facing == "face_camera" {
                assert!(before.abs_diff_eq(before_body, 1e-5));
                assert!(after.abs_diff_eq(after_body, 1e-5));
            } else {
                assert!(before.abs_diff_eq(Vec3::X, 1e-5));
                assert!(after.abs_diff_eq(Vec3::X, 1e-5));
            }
        }
    }
    Ok(())
}

#[test]
fn shared_graph_draws_image_sequence_frames_with_their_own_textures() -> Result<()> {
    check_shared_sprite_frames(false)
}

#[test]
fn hdr_sprite_graph_preserves_parent_transform_picking_and_frame_bindings() -> Result<()> {
    check_shared_sprite_frames(true)
}

fn check_shared_sprite_frames(hdr: bool) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let base = "texture/checker";
    let image = "texture/canvas-font";
    let graph = "animation-graph/walker";
    let mut manifest = json!({
        "version":1,"title":"Frame sequence","default_scene":"main",
        "animation_graphs":{(graph):{"initial":"Ready","states":[
            {"name":"Ready","clip":"Start","looping":false},
            {"name":"Walking","clip":"Motion","looping":true}
        ],"transitions":[{"from":"Ready","to":"Walking","when":{"type":"finished"}}]}},
        "scenes":[{"id":"main","title":"Main","projection":"orthographic","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"group","name":"Group","transform":{"translation":[0.5,-0.25,0],
                    "rotation_degrees":[0,0,90],"scale":[2,1,1]}},
                {"id":"walker","name":"Walker","parent":"group","transform":{"translation":[0.25,0,0]},
                "visual":{"type":"sprite","texture":base,"size":[1,1]},"components":[
                    {"type":"zeph/sprite-animation","version":1,"fields":{"initial":"Idle","clips":[
                        {"name":"Idle","fps":10,"frames":[[0,0,1,1]]},
                        {"name":"Steps","fps":10,"frames":[{"texture":image},{"texture":base}]}
                    ]}},
                    {"type":"zeph/animation-state-machine","version":1,
                     "fields":{"graph":graph,"clips":{"Start":"Idle","Motion":"Steps"}}}
                ]}]}}]
    });
    if hdr {
        manifest["scenes"][0]["hdr"] = json!({});
    }
    let project = Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut cache = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    play.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
    let base = cache.resolve(Some(&AssetId::parse(base)?))?;
    let image = cache.resolve(Some(&AssetId::parse(image)?))?;
    assert_ne!(base, image);
    let atlas = if hdr {
        DrawTexture::WorldAtlasSprite(base)
    } else {
        DrawTexture::AtlasSprite(base)
    };
    let full_image = |handle| {
        if hdr {
            DrawTexture::WorldCutoutSprite(handle)
        } else {
            DrawTexture::Sprite(handle)
        }
    };
    for (tick, name, binding) in [
        (0, "Ready", atlas),
        (8, "Walking", full_image(image)),
        (15, "Walking", full_image(base)),
        (20, "Walking", full_image(image)),
    ] {
        let time = Duration::from_nanos((tick * 1_000_000_000_u64).div_ceil(60));
        play.advance_simulation(time)?;
        assert_eq!(play.animation_machine_state("walker").unwrap().0, name);
        let extent = Extent {
            width: 320,
            height: 240,
        };
        play.frame_at_current_pose(&project, extent, time)?
            .with_textures(&cache, None, |frame| {
                frame.validate()?;
                assert_eq!(frame.draws.len(), 1);
                assert_eq!(frame.draws[0].texture, Some(binding));
                if name == "Walking" {
                    assert!(frame.vertices.iter().any(|v| v.uv == [0.0, 0.0]));
                    assert!(frame.vertices.iter().any(|v| v.uv == [1.0, 1.0]));
                }
                Ok(())
            })?;
        let pick = play
            .authored_pick_frame(extent)
            .expect("authored Sprite world");
        let center = pick
            .view()
            .project([0.5, 0.25, 0.0])
            .expect("visible center");
        assert_eq!(pick.pick(center), Some("walker"));
    }
    Ok(())
}

#[test]
fn authored_sprites_draw_with_their_own_textures_and_pick_inherited_positions() -> Result<()> {
    let project_root = tempfile::tempdir()?;
    let project_root = project_root.path();
    let assets = project_root.join("assets/texture");
    fs::create_dir_all(&assets)?;
    let showcase =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets/texture");
    for name in ["checker.zasset", "canvas-font.zasset"] {
        fs::copy(showcase.join(name), assets.join(name))?;
    }
    fs::write(project_root.join("project.json"), br#"{
        "version":1,"title":"Sprites","default_scene":"main",
        "scenes":[{
            "id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
            "geometry":{"type":"entities","entities":[
                {"id":"group","name":"Group","transform":{"translation":[0.5,-0.25,0],"rotation_degrees":[0,0,90],"scale":[1.5,1.25,1]}},
                {"id":"one","name":"One","parent":"group","transform":{"translation":[-0.75,0,0]},"visual":{"type":"sprite","texture":"texture/checker","size":[0.5,0.6]}},
                {"id":"two","name":"Two","parent":"group","transform":{"translation":[0.75,0,0.1]},"visual":{"type":"sprite","texture":"texture/canvas-font","size":[0.8,0.6]}}
            ]}
        }]
    }"#)?;
    let project = Project::load(project_root)?;
    let scene = &project.scenes[0];
    let extent = Extent {
        width: 640,
        height: 480,
    };
    assert_eq!(
        EditorCamera::for_scene(scene).orientation(),
        glam::Quat::IDENTITY
    );
    for mut renderer in [
        SceneRenderer::new(&project, 0)?,
        SceneRenderer::authored(&project, 0)?,
    ] {
        renderer.capture_viewport_projection(true);
        let mut cache = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
        let checker = cache.resolve(Some(&AssetId::parse("texture/checker")?))?;
        let font = cache.resolve(Some(&AssetId::parse("texture/canvas-font")?))?;
        assert_ne!(checker, font);
        renderer.frame(&project, extent, Duration::ZERO)?.with_textures(&cache, scene.texture_id(), |frame| {
            frame.validate()?;
            assert_eq!(frame.vertices.len(), 12);
            assert_eq!(frame.draws.len(), 2);
            assert!(frame.draws.iter().any(|draw| matches!(draw.texture, Some(DrawTexture::Sprite(texture)) if texture == checker)));
            assert!(frame.draws.iter().any(|draw| matches!(draw.texture, Some(DrawTexture::Sprite(texture)) if texture == font)));
            Ok(())
        })?;
        let pick = renderer
            .authored_pick_frame(extent)
            .expect("authored pick frame");
        for (id, center) in [("one", [0.5, -1.375, 0.0]), ("two", [0.5, 0.875, 0.1])] {
            assert_eq!(pick.pick(pick.view().project(center).unwrap()), Some(id));
        }
        assert_eq!(
            pick.pick(pick.view().project([-1.0, 0.0, 0.0]).unwrap()),
            None
        );
    }
    Ok(())
}

#[test]
fn sprite_animation_uses_its_own_frame_uvs_and_resolved_2d_motion() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let id = "texture/checker";
    let [width, height] = Project::load(&root)?
        .texture_dimensions(&AssetId::parse(id)?)
        .unwrap();
    let w = width / 2;
    let h = height / 2;
    let atlas = |initial| {
        json!({
            "type": "zeph/sprite-animation", "version": 1, "fields": {"initial": initial, "clips": [
                {"name": "Idle", "fps": 12, "frames": [[w,0,w,h]]},
                {"name": "Walk", "fps": 12, "frames": [[0,h,w,h],[w,h,w,h]]}
            ]}
        })
    };
    let on_speed = |comparison| {
        json!({
            "type": "controller_speed", "speed": "horizontal", "comparison": comparison,
            "meters_per_second": 0.1
        })
    };
    let graph = json!({
        "type": "zeph/animation-state-machine", "version": 1, "fields": {"initial":"Rest", "states":[
            {"name":"Rest", "clip":"Idle", "looping":true},
            {"name":"Stride", "clip":"Walk", "looping":true}
        ], "transitions":[
            {"from":"Rest", "to":"Stride", "when":on_speed("above")},
            {"from":"Stride", "to":"Rest", "when":on_speed("at_or_below")}
        ]}
    });
    let sprite = json!({"type":"sprite", "texture":id, "size":[0.5,0.6]});
    let manifest = json!({
        "version":1,"title":"Sprite frames","default_scene":"main","scenes":[{
            "id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
            "geometry":{"type":"entities","entities":[
                {"id":"actor","name":"Actor","components":[
                    {"type":"zeph/character-body-2d","version":1},
                    {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.25}},
                    {"type":"zeph/top-down-movement","version":1}
                ]},
                {"id":"visual","name":"Visual","parent":"actor","visual":sprite,"components":[atlas("Idle"),graph]},
                {"id":"wall","name":"Wall","transform":{"translation":[1,0,0]},"components":[
                    {"type":"zeph/box-collider-2d","version":1,"fields":{"width":0.5,"height":3.0}}
                ]},
                {"id":"prop","name":"Prop","visual":sprite,"transform":{"translation":[-1,1,0]},"components":[atlas("Walk")]},
                {"id":"still","name":"Still","visual":sprite,"transform":{"translation":[1,1,0]}}
            ]}
        }]
    });
    let project = Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
    let time = |tick: u64| Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let uv = |renderer: &mut SceneRenderer, tick| -> Result<Vec<[f32; 2]>> {
        let mut quads: Vec<_> = renderer
            .frame_at_current_pose(&project, extent, time(tick))?
            .vertices
            .as_chunks::<6>()
            .0
            .iter()
            .map(|quad| (quad[0].clip_position[1], quad[0].uv))
            .filter(|(_, uv)| *uv != [0.0; 2])
            .collect();
        quads.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        Ok(quads.into_iter().map(|(_, uv)| uv).collect())
    };
    let [left, right] = [0.5 / width as f32, (w as f32 + 0.5) / width as f32];
    let [top, bottom] = [0.5 / height as f32, (h as f32 + 0.5) / height as f32];
    let mut authored = SceneRenderer::authored(&project, 0)?;
    assert_eq!(uv(&mut authored, 0)?, [[right, top], [left, bottom]]);
    let mut cache = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    authored.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
    authored
        .frame(&project, extent, Duration::ZERO)?
        .with_textures(&cache, None, |frame| {
            frame.validate()?;
            let mut animated = 0;
            let mut still = 0;
            for draw in frame.draws {
                match draw.texture {
                    Some(DrawTexture::AtlasSprite(_)) => {
                        assert_eq!(
                            draw.sprite_sampler().mip_filter,
                            zeph_rhi::TextureMipFilter::None
                        );
                        animated += 1;
                    }
                    Some(DrawTexture::Sprite(_)) => {
                        assert_eq!(
                            draw.sprite_sampler().mip_filter,
                            zeph_rhi::TextureMipFilter::Nearest
                        );
                        still += 1;
                    }
                    _ => {}
                }
            }
            assert_eq!((animated, still), (2, 1));
            Ok(())
        })?;

    let mut play = SceneRenderer::new(&project, 0)?;
    let movement: PlayerActions = serde_json::from_value(json!({
        "held":[Action::MoveRight],"pressed":[],"released":[]
    }))?;
    assert!(play.has_character_animation());
    play.apply_input(&PlayerActions::default())?;
    play.advance_simulation(time(1))?;
    assert_eq!(play.animation_machine_state("visual").unwrap().0, "Rest");
    play.apply_input(&movement)?;
    play.advance_simulation(time(2))?;
    assert_eq!(
        play.animation_machine_state("visual").unwrap(),
        ("Stride".into(), 0.0)
    );
    assert_eq!(uv(&mut play, 2)?, [[left, bottom], [left, bottom]]);
    for tick in 3..=6 {
        play.apply_input(&movement)?;
        play.advance_simulation(time(tick))?;
    }
    assert_eq!(uv(&mut play, 6)?, [[left, bottom], [right, bottom]]);
    assert_eq!(play.animation_machine_state("visual").unwrap().0, "Stride");
    assert!(
        play.animation_machine_state("prop").unwrap().1
            > play.animation_machine_state("visual").unwrap().1
    );
    for tick in 7..=8 {
        play.apply_input(&movement)?;
        play.advance_simulation(time(tick))?;
    }
    assert_eq!(uv(&mut play, 8)?, [[right, bottom], [right, bottom]]);
    for tick in 9..=40 {
        play.apply_input(&movement)?;
        play.advance_simulation(time(tick))?;
    }
    assert!((0.48..0.5).contains(&play.physics_2d_snapshot().unwrap().bodies[0].position[0]));
    assert_eq!(play.animation_machine_state("visual").unwrap().0, "Rest");
    assert_eq!(uv(&mut play, 40)?[0], [right, top]);
    Ok(())
}
