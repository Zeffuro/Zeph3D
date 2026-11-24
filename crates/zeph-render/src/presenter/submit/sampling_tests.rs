use std::path::Path;

use zeph_rhi::{Extent, TextureSampler, TextureSlots};

use crate::{
    SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

#[test]
fn anisotropy_qualifies_each_trilinear_binding_without_reuploading() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let scene = "gltf-texture-samplers";
    let index = session.project().scene_index(Some(scene))?;
    let mut renderer = SceneRenderer::new(session.project(), index)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(session.project(), &mut textures, |_| Ok(slots.insert(())))?;
    let count = textures.resident_count();
    let setting = |anisotropy| EditCommand::SetMaterialAnisotropy {
        scene: scene.into(),
        anisotropy,
    };
    assert!(session.execute(setting(3)).is_err());
    assert!(!session.is_dirty());
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let bindings = |renderer: &mut SceneRenderer, session: &EditSession| {
        renderer
            .frame(session.project(), extent, Duration::ZERO)?
            .with_textures(&textures, None, |frame| {
                frame.validate()?;
                Ok(frame
                    .draws
                    .iter()
                    .map(|draw| draw.texture)
                    .collect::<Vec<_>>())
            })
    };
    let baseline = bindings(&mut renderer, &session)?;
    session.execute(setting(8))?;
    let filtered = bindings(&mut renderer, &session)?;
    let mut changed = 0;
    let mut unchanged = 0;
    assert_eq!(filtered.len(), baseline.len());
    for (before, after) in baseline.iter().zip(&filtered) {
        let Some(DrawTexture::Material {
            base_color,
            metallic_roughness,
            samplers,
            separate_uvs,
        }) = before
        else {
            assert_eq!(before, after);
            continue;
        };
        let [base, data] = samplers.map(|sampler| sampler.with_anisotropy(8));
        if base.anisotropy > 1 {
            changed += 1;
        } else {
            unchanged += 1;
        }
        assert_eq!(data, TextureSampler::default());
        assert_eq!(
            *after,
            Some(DrawTexture::Material {
                base_color: *base_color,
                metallic_roughness: *metallic_roughness,
                samplers: [base, data],
                separate_uvs: *separate_uvs,
            })
        );
    }
    assert!(changed > 0 && unchanged > 0);
    assert_eq!(textures.resident_count(), count);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(bindings(&mut renderer, &session)?, baseline);
    assert!(!session.is_dirty());
    Ok(())
}
