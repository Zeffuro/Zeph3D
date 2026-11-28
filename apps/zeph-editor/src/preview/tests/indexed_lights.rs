use super::*;
use zeph_render::EntityTransform;

const SCENE: &str = "attached-light-workshop";

#[test]
#[ignore = "requires a native wgpu adapter"]
fn indexed_light_move_reseeds_native_temporal_preview() -> Result<()> {
    let mut manifest: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../../../projects/showcase/project.json"
    ))?;
    let mut scene = manifest["scenes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|scene| scene["id"] == SCENE)
        .unwrap()
        .take();
    scene["source_mesh_coordinates"] = true.into();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "version": 1, "title": "Indexed lighting", "default_scene": SCENE, "scenes": [scene],
    }))?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let extent = Extent {
        width: 480,
        height: 300,
    };
    let mut preview = ScenePreview::new(OffscreenTarget {
        gpu: WgpuOffscreen::new_with_options(
            extent,
            zeph_rhi::Options {
                anti_aliasing: AntiAliasing::Taa,
                ..Default::default()
            },
        )?,
        extent,
    });
    println!("Indexed light TAA on {}", preview.target.gpu.adapter_name());
    preview.select(session.project(), 0)?;
    preview.set_motion_mode(Some(MotionMode::Temporal));
    let initial = preview.render(session.project(), 0)?.pixels;
    preview.render(session.project(), 0)?;
    assert_eq!(preview.temporal_samples(), Some(2));
    session.begin_transaction()?;
    assert!(
        preview
            .scene_renderer_mut()
            .unwrap()
            .begin_indexed_translation(session.project(), &["light-rig"])?
    );
    session.preview_transaction([EditCommand::SetEntityTransform {
        scene: SCENE.into(),
        entity: "light-rig".into(),
        transform: EntityTransform {
            translation: [1.35, 0.0, 0.0],
            ..Default::default()
        },
    }])?;
    preview.update_indexed_translation(session.project(), false)?;
    let moved = preview.render(session.project(), 0)?.pixels;
    assert_eq!(preview.temporal_samples(), Some(1));
    assert_ne!(moved, initial);
    preview.render(session.project(), 0)?;
    assert_eq!(preview.temporal_samples(), Some(2));

    session.cancel_transaction()?;
    preview.update_indexed_translation(session.project(), true)?;
    assert_eq!(preview.render(session.project(), 0)?.pixels, initial);
    assert_eq!(preview.temporal_samples(), Some(1));
    Ok(())
}
