use crate::presenter::decals::StreamedSkins;

use super::{SkinDrawInput, SkinnedDraw};
use crate::material_library::SurfaceMaterial;
use crate::materials::IndexedSurface;
use glam::Mat4;
use zeph_asset::{MeshSidedness, SkinAsset};
use zeph_rhi::AlphaMode;

impl SkinDrawInput<'_> {
    pub(in crate::presenter) fn record_decals(
        &self,
        decals: &mut StreamedSkins,
        materials: &[SurfaceMaterial],
    ) {
        self.draw
            .record_decals(self.asset, self.model, decals, materials);
    }
}

impl SkinnedDraw {
    pub(super) fn record_decals(
        &self,
        asset: &SkinAsset,
        model: Mat4,
        decals: &mut StreamedSkins,
        materials: &[SurfaceMaterial],
    ) {
        let (vertices, frames) = self.geometry.sampled_vertices();
        if let Some(skin) = asset.surfaces() {
            let opaque =
                skin.primitives
                    .iter()
                    .zip(&self.primitives)
                    .filter_map(|(primitive, prepared)| {
                        if prepared.material.is_some_and(|slot| {
                            materials[slot].definition.alpha_mode != AlphaMode::Opaque
                        }) {
                            return None;
                        }
                        Some(IndexedSurface {
                            vertices,
                            indices: &asset.indices()[prepared.corners.clone()],
                            material: primitive.material,
                            sidedness: primitive.sidedness,
                            pose_frames: (!frames.is_empty()).then_some(frames),
                        })
                    });
            decals.record(model, vertices, opaque);
        } else {
            decals.record(
                model,
                vertices,
                std::iter::once_with(|| IndexedSurface {
                    vertices,
                    indices: asset.indices(),
                    material: asset.material(),
                    sidedness: MeshSidedness::Legacy,
                    pose_frames: None,
                }),
            );
        }
    }
}
