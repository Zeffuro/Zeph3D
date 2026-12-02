use std::{path::Path, time::Duration};

use serde_json::json;
use zeph_rhi::{
    DrawTexture, Extent, ResidentVisibilityInstances, TextureSlots, VisibilityMaterialVertex,
    VisibilityMesh,
};

use crate::{Project, SceneRenderer, SceneTextureCache};

#[test]
fn indexed_characters_seek_independently_and_retain_static_geometry() -> anyhow::Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut entities = vec![
        json!({"id":"still", "name":"Still", "visual":{"type":"skinned",
            "asset":"anim/textured-signal-arm", "playback":{"clip":0,"speed":0}},
            "transform":{"translation":[-1.3,0,0]}}),
        json!({"id":"animated", "name":"Animated", "visual":{"type":"skinned",
            "asset":"anim/textured-signal-arm", "playback":{"clip":1}},
            "transform":{"translation":[1.3,0,0]}}),
    ];
    entities.extend((0..115).map(|index| {
        json!({"id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},
            "transform":{"translation":[40.0 + index as f32,0.0,0.0]}})
    }));
    let size = Extent {
        width: 960,
        height: 600,
    };
    for hdr in [serde_json::Value::Null, json!({})] {
        let manifest = json!({"version":1,"title":"Indexed skins","default_scene":"main","scenes":[
            {"id":"main","title":"Main","background":[0,0,0],"hdr":hdr,
             "geometry":{"type":"entities","entities":entities}}
        ]});
        let project = Project::read_with_assets(&path, serde_json::to_vec(&manifest)?.as_slice())?;
        let mut renderer = SceneRenderer::authored(&project, 0)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
        let sample = |renderer: &mut SceneRenderer,
                      time|
         -> anyhow::Result<(VisibilityMesh, ResidentVisibilityInstances)> {
            renderer
                .frame_at_current_pose(&project, size, time)?
                .with_textures(&textures, None, |frame| {
                    frame.validate()?;
                    let visibility = frame.visibility.unwrap();
                    assert!(visibility.has_deforming_geometry());
                    assert!(frame.draws.iter().any(|draw| matches!(draw.texture,
                        Some(DrawTexture::DetailedMaterial { base_color, normal, .. }) if base_color != normal
                    )));
                    Ok((
                        visibility.mesh().unwrap().clone(),
                        visibility.resident_instances().unwrap().clone(),
                    ))
                })
        };
        let (start, positions) = sample(&mut renderer, Duration::ZERO)?;
        let time = Duration::from_millis(340);
        let (advanced, advanced_positions) = sample(&mut renderer, time)?;
        let (repeated, _) = sample(&mut renderer, time)?;
        assert!(advanced.same_allocation(&repeated));
        let batch = renderer.authored_indexed.as_ref().unwrap();
        assert_eq!(batch.skins.len(), 2);
        let still = &batch.skins[0];
        let animated = &batch.skins[1];
        let vertices = |data: &[VisibilityMaterialVertex]| {
            data.iter()
                .map(|vertex| {
                    (
                        vertex.position,
                        vertex.normal_roughness,
                        vertex.tangent,
                        vertex.color,
                        vertex.uv,
                        vertex.surface,
                        vertex.emissive_occlusion,
                        vertex.metal_normal_uv,
                        vertex.occlusion_emissive_uv,
                    )
                })
                .collect::<Vec<_>>()
        };
        let start_data = vertices(start.material_vertices().unwrap());
        let advanced_data = vertices(advanced.material_vertices().unwrap());
        assert_eq!(
            &start_data[still.vertices.clone()],
            &advanced_data[still.vertices.clone()]
        );
        assert_ne!(
            &start_data[animated.vertices.clone()],
            &advanced_data[animated.vertices.clone()]
        );
        assert_eq!(
            &start_data[animated.vertices.end..],
            &advanced_data[animated.vertices.end..]
        );
        assert_eq!(
            positions.as_slice()[0].center_half_size,
            advanced_positions.as_slice()[0].center_half_size
        );
        assert!(advanced.authored_vertex_copies(&start).is_some());
        assert_eq!(start.index_bytes(), advanced.index_bytes());
        let mut restarted = renderer.rebuild_authored(&project, 0)?;
        let (rewound, rewound_positions) = sample(&mut restarted, Duration::ZERO)?;
        assert_eq!(vertices(rewound.material_vertices().unwrap()), start_data);
        for (after, before) in rewound_positions
            .as_slice()
            .iter()
            .zip(positions.as_slice())
        {
            assert_eq!(after.center_half_size, before.center_half_size);
        }
    }
    Ok(())
}
