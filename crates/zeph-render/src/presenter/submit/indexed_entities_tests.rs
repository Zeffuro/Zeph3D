use serde_json::json;
use zeph_rhi::{Extent, TextureSlots};

use crate::{
    SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

#[test]
fn oversized_authored_world_stays_pickable_and_keeps_hdr_on_rejected_edit() -> Result<()> {
    let extent = Extent {
        width: 1920,
        height: 1080,
    };
    let entities: Vec<_> = (0..120)
        .map(|i| {
            json!({
                "id": format!("cube-{i}"),
                "name": format!("Cube {i}"),
                "visual": {"type": "cube"},
                "transform": {"translation": [i as f32 * 25.0, 0.0, 0.0]}
            })
        })
        .collect();
    let mut manifest = json!({
        "version": 1, "title": "Static world", "default_scene": "world",
        "scenes": [{
            "id": "world", "title": "World", "background": [0.02,0.03,0.05],
            "hdr": {"shadow_cascades": {}, "sun_direction": [0.0, 1.0, 0.0]},
            "geometry": {"type": "entities", "entities": entities}
        }]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let project = session.project();
    let mut renderer = SceneRenderer::authored(project, 0)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(project, &mut textures, |_| Ok(slots.insert(())))?;
    renderer
        .frame(project, extent, Duration::ZERO)?
        .with_textures(&textures, None, |frame| {
            frame.validate()?;
            let lighting = frame.lighting.unwrap();
            assert_eq!(lighting.uniforms.sun[..3], [0.0, 1.0, 0.0]);
            assert!(
                lighting
                    .uniforms
                    .light_matrix
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite())
            );
            let batch = frame.visibility.unwrap();
            assert_eq!(batch.instance_count(), 120);
            assert_eq!(batch.mesh().unwrap().index_count(), 36);
            assert!(batch.mesh().unwrap().wide_indices().is_some());
            assert_eq!(
                batch
                    .instances()
                    .iter()
                    .filter(|instance| batch.view.contains(instance))
                    .count(),
                1
            );
            assert!(frame.vertices.is_empty());
            Ok(())
        })?;
    assert_eq!(
        renderer
            .authored_pick_frame(extent)
            .unwrap()
            .pick([960.0, 540.0]),
        Some("cube-0")
    );
    let before = session.revision();
    assert!(
        session
            .execute(EditCommand::SetEntityHdr {
                scene: "world".into(),
                hdr: None
            })
            .is_err()
    );
    assert_eq!(session.revision(), before);
    manifest["scenes"][0].as_object_mut().unwrap().remove("hdr");
    let bytes = serde_json::to_vec(&manifest)?;
    assert!(Project::read_manifest(bytes.as_slice()).is_err());
    manifest["scenes"][0]["hdr"] = json!({"sun_direction": [0.0, 0.0, 0.0]});
    let bytes = serde_json::to_vec(&manifest)?;
    assert!(Project::read_manifest(bytes.as_slice()).is_err());
    Ok(())
}
