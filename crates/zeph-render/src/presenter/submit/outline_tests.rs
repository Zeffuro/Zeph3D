use std::{path::Path, time::Duration};

use anyhow::Result;
use serde_json::json;
use zeph_rhi::{
    Extent, FrameOutput, SPRITE_OUTLINE, TextureSlots, lighting_plan_for_frame,
    raster_plan_for_frame,
};

use crate::{Project, SceneRenderer, SceneTextureCache};

#[test]
fn skinned_outline_moves_with_the_pose_and_preserves_depth_submission() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let extent = Extent {
        width: 640,
        height: 480,
    };
    for hdr in [false, true] {
        let render = |enabled| -> Result<_> {
            let mut scene = json!({
                "id":"main","title":"Main","projection":"orthographic","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"shape","name":"Shape","visual":{"type":"skinned","asset":"anim/gltf-signal-arm"},
                     "components":[{"type":"zeph/outline","version":1,"fields":{"enabled":enabled}}]}
                ]}
            });
            if hdr {
                scene["hdr"] = json!({});
            }
            let manifest =
                json!({"version":1,"title":"Skin outline","default_scene":"main","scenes":[scene]});
            let project =
                Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
            let mut renderer = SceneRenderer::new(&project, 0)?;
            let mut cache = SceneTextureCache::default();
            let mut slots = TextureSlots::default();
            renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
            [Duration::ZERO, Duration::from_millis(450)]
                .into_iter()
                .map(|elapsed| {
                    renderer.frame(&project, extent, elapsed)?.with_textures(
                        &cache,
                        None,
                        |frame| {
                            frame.validate()?;
                            Ok(frame.vertices.to_vec())
                        },
                    )
                })
                .collect::<Result<Vec<_>>>()
        };
        let off = render(false)?;
        let on = render(true)?;
        for (off, on) in off.iter().zip(&on) {
            assert_eq!(on.get(..off.len()), Some(off.as_slice()));
            let outline = &on[off.len()..];
            assert!(!outline.is_empty() && outline.len().is_multiple_of(6));
            assert!(
                outline
                    .iter()
                    .all(|v| v.clip_position.iter().all(|v| v.is_finite()))
            );
        }
        assert_ne!(&on[0][off[0].len()..], &on[1][off[1].len()..]);
    }
    Ok(())
}

#[test]
fn entity_outline_raster_submission_preserves_base_geometry() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    for (kind, visual) in [
        (
            "sprite",
            json!({"type":"sprite", "texture":"texture/checker", "size":[2,2]}),
        ),
        ("cube", json!({"type":"cube"})),
    ] {
        for hdr in [false, true] {
            let mut off = None;
            for enabled in [false, true] {
                let mut scene = json!({
                    "id":"main","title":"Main","projection":"orthographic","background":[0,0,0],
                    "geometry":{"type":"entities","entities":[
                        {"id":"shape","name":"Shape","visual":visual,
                         "components":[{"type":"zeph/outline","version":1,"fields":{"enabled":enabled}}]}
                    ]}
                });
                if hdr {
                    scene["hdr"] = json!({});
                }
                let manifest =
                    json!({"version":1,"title":"Outline","default_scene":"main","scenes":[scene]});
                let project =
                    Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
                let mut renderer = SceneRenderer::new(&project, 0)?;
                let mut cache = SceneTextureCache::default();
                let mut slots = TextureSlots::default();
                renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
                renderer
                    .frame_at_current_pose(&project, Extent { width: 640, height: 480 }, Duration::ZERO)?
                    .with_textures(&cache, None, |frame| {
                        frame.validate()?;
                        let passes = if hdr {
                            lighting_plan_for_frame(FrameOutput::Readback, frame, None).graph().passes().len()
                        } else {
                            raster_plan_for_frame(frame, false, FrameOutput::Readback).graph().passes().len()
                        };
                        let draw_count = frame.stream_draws().len();
                        let extra_draws = usize::from(hdr && kind == "cube");
                        if let Some((before, previous_draws, previous_passes)) = off.take() {
                            let before: Vec<zeph_rhi::Vertex> = before;
                            assert_eq!(&frame.vertices[..before.len()], &before);
                            assert!(frame.vertices.len() > before.len());
                            if kind == "sprite" {
                                assert_eq!(frame.vertices.len(), before.len() + 6);
                                assert!(frame.vertices[before.len()..]
                                    .iter().all(|v| v.normal_roughness[3] == SPRITE_OUTLINE));
                            }
                            assert_eq!(draw_count, previous_draws + extra_draws);
                            assert_eq!(passes, previous_passes);
                            eprintln!("{kind} HDR={hdr}: draws {previous_draws}->{draw_count}, passes {previous_passes}->{passes}");
                        } else {
                            off = Some((frame.vertices.to_vec(), draw_count, passes));
                        }
                        Ok(())
                    })?;
            }
        }
    }
    Ok(())
}
