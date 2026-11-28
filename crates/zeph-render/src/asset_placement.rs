use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use glam::Vec3;
use zeph_asset::{AssetId, Bounds, CookedAssetDir, Mesh, SkinAsset};

use crate::{
    AnimationPlayback, EntityVisual, Project,
    materials::mesh_normalization,
    skinned::{SkinSample, SkinnedGeometry},
};

const MAX_TRIANGLES: usize = 384;

pub enum AssetPlacementShape {
    Triangles(Vec<[[f32; 3]; 3]>),
    Bounds(Bounds),
}

pub struct LoadAssetPlacement {
    root: PathBuf,
    asset: AssetId,
    kind: Kind,
}

enum Kind {
    Mesh { source_coordinates: bool },
    Skinned { playback: AnimationPlayback },
}

impl Project {
    pub fn asset_placement(
        &self,
        scene: &str,
        visual: &EntityVisual,
    ) -> Result<LoadAssetPlacement> {
        let definition = &self.scenes[self.scene_index(Some(scene))?];
        let root = self
            .cooked_asset_root
            .as_ref()
            .context("project has no cooked asset directory")?;
        let (asset, kind) = match visual {
            EntityVisual::Mesh { asset, .. } => (
                asset,
                Kind::Mesh {
                    source_coordinates: definition.source_mesh_coordinates
                        && definition.entities().is_some_and(|entities| {
                            self.supports_authored_indexed(
                                entities,
                                definition.hdr(),
                                &crate::project_meshes::PendingEntityAssets::default(),
                                None,
                            )
                        }),
                },
            ),
            EntityVisual::Skinned {
                asset, playback, ..
            } => (
                asset,
                Kind::Skinned {
                    playback: *playback,
                },
            ),
            _ => bail!("visual has no cooked placement geometry"),
        };
        Ok(LoadAssetPlacement {
            root: root.clone(),
            asset: asset.clone(),
            kind,
        })
    }
}

impl LoadAssetPlacement {
    pub fn load(self) -> Result<AssetPlacementShape> {
        let assets = CookedAssetDir::open(&self.root)?;
        Ok(match self.kind {
            Kind::Mesh { source_coordinates } => {
                mesh_shape(&assets.load_mesh(&self.asset)?, source_coordinates)
            }
            Kind::Skinned { playback } => {
                let asset = assets.load_skin(&self.asset)?;
                playback.validate_asset(&self.asset, &asset)?;
                skin_shape(&asset, playback)?
            }
        })
    }
}

fn mesh_shape(mesh: &Mesh, source_coordinates: bool) -> AssetPlacementShape {
    let (center, scale) = if source_coordinates {
        (Vec3::ZERO, 1.0)
    } else {
        mesh_normalization(mesh)
    };
    let normalize = |point: [f32; 3]| ((Vec3::from_array(point) - center) * scale).to_array();
    let primitives = mesh.primitives();
    let count = primitives
        .iter()
        .map(|primitive| primitive.indices.len() / 3)
        .sum::<usize>();
    let bounds = mesh.bounds();
    if count > MAX_TRIANGLES {
        return AssetPlacementShape::Bounds(Bounds {
            min: normalize(bounds.min),
            max: normalize(bounds.max),
        });
    }
    AssetPlacementShape::Triangles(
        primitives
            .iter()
            .flat_map(|primitive| {
                primitive.indices.as_chunks::<3>().0.iter().map(|triangle| {
                    triangle.map(|index| normalize(primitive.vertices[index as usize].position))
                })
            })
            .collect(),
    )
}

fn skin_shape(asset: &SkinAsset, playback: AnimationPlayback) -> Result<AssetPlacementShape> {
    let mut geometry = SkinnedGeometry::default();
    let (vertices, _) = geometry.sample(asset, SkinSample::Playback(playback, 0.0), false)?;
    let triangles = asset.indices().as_chunks::<3>().0;
    if triangles.len() <= MAX_TRIANGLES {
        return Ok(AssetPlacementShape::Triangles(
            triangles
                .iter()
                .map(|triangle| triangle.map(|index| vertices[index as usize].position))
                .collect(),
        ));
    }
    let (min, max) = vertices.iter().map(|v| Vec3::from_array(v.position)).fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(min, max), point| (min.min(point), max.max(point)),
    );
    Ok(AssetPlacementShape::Bounds(Bounds {
        min: min.to_array(),
        max: max.to_array(),
    }))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_asset::MeshPrimitive;

    use super::*;

    #[test]
    fn asset_placement_mesh_uses_scene_units_and_bounds_large_geometry() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
        let assets = CookedAssetDir::open(&root)?;
        let beacon = assets.load_mesh(&AssetId::parse("mesh/beacon")?)?;
        let original = &beacon.primitives()[0];
        let mesh = Mesh::new(vec![MeshPrimitive {
            vertices: original
                .vertices
                .iter()
                .copied()
                .map(|mut vertex| {
                    vertex.position[0] += 10.0;
                    vertex
                })
                .collect(),
            indices: original.indices.clone(),
            material: original.material,
            sidedness: Default::default(),
            uv_sets: None,
        }])?;
        let AssetPlacementShape::Triangles(source) = mesh_shape(&mesh, true) else {
            bail!("expected a triangle preview for Beacon");
        };
        let AssetPlacementShape::Triangles(normalized) = mesh_shape(&mesh, false) else {
            bail!("expected a normalized triangle preview for Beacon");
        };
        let (center, scale) = mesh_normalization(&mesh);
        assert_eq!(source.len(), normalized.len());
        assert_ne!(source, normalized);
        for (raw, fitted) in source.iter().flatten().zip(normalized.iter().flatten()) {
            assert_eq!(
                ((Vec3::from_array(*raw) - center) * scale).to_array(),
                *fitted
            );
        }

        let primitive = &mesh.primitives()[0];
        let dense = Mesh::new(vec![MeshPrimitive {
            vertices: primitive.vertices.clone(),
            indices: primitive.indices[..3].repeat(MAX_TRIANGLES + 1),
            material: primitive.material,
            sidedness: Default::default(),
            uv_sets: None,
        }])?;
        let AssetPlacementShape::Bounds(bounds) = mesh_shape(&dense, true) else {
            bail!("expected bounds for dense geometry");
        };
        assert_eq!(bounds, dense.bounds());
        Ok(())
    }
}
