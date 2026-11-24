use std::path::Path;

use zeph_rhi::{Extent, TextureSlots};

use crate::{
    SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

#[test]
fn scene_coverage_edit_changes_only_masked_draws_in_existing_renderers() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    for id in [
        "imported-gltf-materials",
        "material-transparency",
        "hdr-entity-workshop",
        "hdr-signal-arm",
        "indexed-glass-workshop",
    ] {
        let index = session.project().scene_index(Some(id))?;
        let mut renderer = SceneRenderer::new(session.project(), index)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(session.project(), &mut textures, |_| Ok(slots.insert(())))?;
        let modes = |renderer: &mut SceneRenderer, session: &EditSession| {
            renderer
                .frame(session.project(), extent, Duration::ZERO)?
                .with_textures(&textures, None, |frame| {
                    frame.validate()?;
                    Ok(frame
                        .draws
                        .iter()
                        .map(|draw| draw.alpha)
                        .collect::<Vec<_>>())
                })
        };
        let original = modes(&mut renderer, &session)?;
        assert!(original.contains(&AlphaMode::Mask), "{id}");
        session.execute(EditCommand::SetSceneAlphaToCoverage {
            scene: id.into(),
            enabled: true,
        })?;
        let authored = modes(&mut renderer, &session)?;
        assert_eq!(authored.len(), original.len(), "{id}");
        for (&mode, previous) in authored.iter().zip(&original) {
            assert_eq!(
                mode,
                if previous.is_masked() {
                    AlphaMode::Coverage
                } else {
                    *previous
                },
                "{id}"
            );
        }
        session.execute(EditCommand::Undo {})?;
        assert_eq!(modes(&mut renderer, &session)?, original, "{id}");
        assert!(!session.is_dirty());
    }
    Ok(())
}

#[test]
fn authored_coverage_mode_preserves_mask_layout_and_binary_fallback() -> Result<()> {
    let material: AuthoredMaterial =
        serde_json::from_str(r#"{"version":1,"alpha_mode":"coverage","alpha_cutoff":0.6}"#)?;
    assert!(material.uses_material_pipeline() && material.needs_detail_vertices());
    assert_eq!(material.alpha_mode, AlphaMode::Coverage);
    assert_eq!(material.alpha_mode.for_samples(1), AlphaMode::Mask);
    assert_eq!(material.alpha_mode.for_samples(4), AlphaMode::Coverage);
    assert_eq!(serde_json::to_value(&material)?["alpha_mode"], "coverage");
    Ok(())
}
