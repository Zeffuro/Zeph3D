use std::collections::HashMap;
use zeph_asset::{AssetId, ImportedAlphaMode, Mesh};
use zeph_rhi::TextureFormat;

use crate::Project;

impl Project {
    /// Only static HDR imports with one unambiguous channel interpretation are eligible.
    pub fn compact_mesh_formats(&self) -> HashMap<AssetId, TextureFormat> {
        if self
            .scenes
            .iter()
            .any(|scene| scene.hdr().is_none() || scene.skin_id().is_some())
            || !self.entity_skins.is_empty()
            || !self.project_shaders.is_empty()
        {
            return HashMap::new();
        }
        let mut roles = HashMap::new();
        for m in self
            .meshes
            .iter()
            .filter_map(Mesh::imported_materials)
            .flat_map(|data| &data.materials)
        {
            let opaque = m.alpha_mode == ImportedAlphaMode::Opaque
                || (m.alpha_mode == ImportedAlphaMode::Mask
                    && m.base_color_texture
                        .as_ref()
                        .and_then(|id| self.textures.get(id))
                        .is_some_and(|texture| texture.opaque_basis_color()));
            for (id, format) in [
                (
                    m.base_color_texture.as_ref(),
                    opaque.then_some(TextureFormat::Bc1Srgb),
                ),
                (m.normal_texture.as_ref(), Some(TextureFormat::Bc5Unorm)),
                (m.occlusion_texture.as_ref(), Some(TextureFormat::Bc4Unorm)),
                (m.metallic_roughness_texture.as_ref(), None),
                (m.emissive_texture.as_ref(), None),
            ] {
                if let Some(id) = id {
                    record(&mut roles, id, format);
                }
            }
        }
        for id in self.cooked_asset_ids() {
            roles.remove(id);
        }
        roles
            .into_iter()
            .filter_map(|(id, format)| Some((id.clone(), format?)))
            .collect()
    }
}

fn record<'a>(
    roles: &mut HashMap<&'a AssetId, Option<TextureFormat>>,
    id: &'a AssetId,
    format: Option<TextureFormat>,
) {
    roles
        .entry(id)
        .and_modify(|prior| {
            if *prior != format {
                *prior = None
            }
        })
        .or_insert(format);
}

#[test]
fn shared_maps_never_regain_a_lossy_role() {
    let id = AssetId::parse("texture/common").unwrap();
    let mut roles = HashMap::new();
    for format in [
        Some(TextureFormat::Bc1Srgb),
        None,
        Some(TextureFormat::Bc1Srgb),
    ] {
        record(&mut roles, &id, format);
    }
    assert_eq!(roles[&id], None);
    roles.clear();
    for format in [
        TextureFormat::Bc4Unorm,
        TextureFormat::Bc5Unorm,
        TextureFormat::Bc5Unorm,
    ] {
        record(&mut roles, &id, Some(format));
    }
    assert_eq!(roles[&id], None);
}
