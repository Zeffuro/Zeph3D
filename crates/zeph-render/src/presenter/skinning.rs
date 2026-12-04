use std::ops::Range;

use anyhow::{Context, Result, bail};
use glam::{Mat4, Vec3};
use zeph_asset::{MeshSidedness, SkinAsset, SkinPrimitive, SkinTangentFrame};
use zeph_rhi::{AlphaMode, MaterialUvVertex, Vertex};
use zeph_scene::{DrawInstance, Visual};

use crate::{
    AuthoredMaterial, Geometry, Scene, ViewStyle,
    character::CharacterScene,
    material_detail::{self, DrawTangents},
    material_library::SurfaceMaterial,
    materials::{IndexedSurface, RetainedFace, SidedMeshView, View, deformed_mesh},
    skinned::{SkinSample, SkinnedGeometry},
};

use super::{MeshSurfaces, motion::MotionCorners};

mod avatar;
mod decals;
mod entities;
mod entity_events;
mod hdr;
mod indexed;
pub(super) mod outline;
pub(super) use avatar::Avatar;
pub(crate) use entities::EntitySkins;
pub(crate) use entity_events::EntityEventTracks;
pub(super) use indexed::{IndexedSkinKey, IndexedSkinPrimitive};

pub(super) struct SkinDrawInput<'a> {
    pub asset: &'a SkinAsset,
    pub draw: &'a mut SkinnedDraw,
    pub sample: SkinSample,
    pub model: Mat4,
}

pub(super) fn draw_input<'a>(
    scene: &'a Scene,
    (legacy, entities, avatar): (
        &'a mut Option<SkinnedDraw>,
        &'a mut EntitySkins,
        Option<&'a Avatar>,
    ),
    character: Option<&CharacterScene>,
    instance: &DrawInstance,
    seconds: f64,
    cursor_seconds: f64,
) -> Result<SkinDrawInput<'a>> {
    let model = instance.transform;
    if let Visual::SkinnedEntity(slot) = instance.visual {
        return entities.sample(slot, instance, seconds, cursor_seconds, character);
    }
    let draw = legacy.as_mut().context("missing animation sampler")?;
    if let Some(avatar) = avatar {
        let (sample, model) = avatar.pose(character, model);
        return Ok(SkinDrawInput {
            asset: &avatar.asset,
            draw,
            sample,
            model,
        });
    }
    let Geometry::Skinned(definition) = &scene.geometry else {
        bail!("skin instance outside an animated scene");
    };
    let asset = definition
        .loaded
        .as_deref()
        .context("missing cooked animation")?;
    Ok(SkinDrawInput {
        asset,
        draw,
        sample: SkinSample::Playback(definition.playback(), seconds),
        model,
    })
}

#[derive(Default)]
pub(super) struct SkinnedDraw {
    geometry: SkinnedGeometry,
    primitives: Vec<Primitive>,
    rest_tangents: Vec<[f32; 4]>,
    posed_tangents: Vec<[f32; 4]>,
    retained: Vec<RetainedFace>,
    needs_pose_frames: bool,
    indexed: indexed::IndexedSkinDraw,
    outline: Option<outline::Prepared>,
}

struct Primitive {
    vertex_start: u32,
    corners: Range<usize>,
    material: Option<usize>,
    tangents: Range<usize>,
}

impl SkinnedDraw {
    pub(super) fn for_scene(
        scene: &Scene,
        avatar: Option<&Avatar>,
        surfaces: &mut MeshSurfaces,
    ) -> Option<Self> {
        let asset = match &scene.geometry {
            Geometry::Skinned(skin) => skin.loaded.as_deref(),
            _ => Some(avatar?.asset.as_ref()),
        };
        Some(Self::new(
            asset,
            scene.style,
            scene.hdr().is_some(),
            surfaces,
        ))
    }

    pub(super) fn new(
        asset: Option<&SkinAsset>,
        style: ViewStyle,
        hdr: bool,
        surfaces: &mut MeshSurfaces,
    ) -> Self {
        let mut draw = Self::default();
        let Some((asset, skin)) = asset.and_then(|asset| Some((asset, asset.surfaces()?))) else {
            return draw;
        };
        let material_start = surfaces.materials.len();
        if let Some(materials) = &skin.materials {
            surfaces
                .materials
                .extend(materials.materials.iter().map(SurfaceMaterial::imported));
        }
        let mut vertex_start = 0;
        let mut corner_start = 0;
        for (index, primitive) in skin.primitives.iter().enumerate() {
            let corners = corner_start..corner_start + primitive.index_count;
            let material = skin
                .materials
                .as_ref()
                .and_then(|materials| {
                    materials.primitive_materials[index]
                        .map(|slot| material_start + usize::from(slot))
                })
                .or_else(|| {
                    (hdr && primitive.sidedness != MeshSidedness::Legacy).then(|| {
                        let slot = surfaces.materials.len();
                        surfaces
                            .materials
                            .push(SurfaceMaterial::constant(primitive.material));
                        slot
                    })
                });
            let tangent_start = draw.rest_tangents.len();
            draw.needs_pose_frames |= primitive.sidedness != MeshSidedness::Legacy;
            if (style == ViewStyle::Standard || hdr)
                && material
                    .is_some_and(|index| surfaces.materials[index].definition.uses_normal_map())
            {
                append_rest_tangents(
                    asset,
                    primitive,
                    vertex_start,
                    &asset.indices()[corners.clone()],
                    &mut draw.rest_tangents,
                );
                draw.needs_pose_frames = true;
            }
            draw.primitives.push(Primitive {
                vertex_start,
                corners: corners.clone(),
                material,
                tangents: tangent_start..draw.rest_tangents.len(),
            });
            vertex_start += primitive.vertex_count as u32;
            corner_start = corners.end;
        }
        draw
    }

    pub(super) fn append<const MOTION: bool>(
        &mut self,
        asset: &SkinAsset,
        sample: SkinSample,
        (view, model): (View, Mat4),
        surfaces: &mut MeshSurfaces,
        (output, mut motion): (&mut Vec<Vertex>, Option<&mut MotionCorners>),
    ) -> Result<()> {
        let (deformed, frames) = self
            .geometry
            .sample(asset, sample, self.needs_pose_frames)?;
        let Some(skin) = asset.surfaces() else {
            deformed_mesh(
                view,
                model,
                deformed,
                asset.indices(),
                asset.material(),
                output,
            );
            return Ok(());
        };
        let sided = SidedMeshView::new(view, model, (Vec3::ZERO, 1.0));
        for (primitive, prepared) in skin.primitives.iter().zip(&self.primitives) {
            let material = prepared
                .material
                .map(|index| &surfaces.materials[index].definition);
            let textured = view.style == ViewStyle::Standard
                && material.is_some_and(AuthoredMaterial::uses_material_pipeline);
            let uv_sets = primitive.uv_sets.as_ref().filter(|_| textured);
            let has_tangents = textured && !prepared.tangents.is_empty();
            let blended = textured
                && material.is_some_and(|definition| definition.alpha_mode == AlphaMode::Blend);
            let corners = &asset.indices()[prepared.corners.clone()];
            let keep_faces =
                uv_sets.is_some() || has_tangents || blended || (MOTION && motion.is_some());
            let start = output.len();
            self.retained.clear();
            sided.append(
                IndexedSurface {
                    vertices: deformed,
                    indices: corners,
                    material: primitive.material,
                    sidedness: primitive.sidedness,
                    pose_frames: (!frames.is_empty()).then_some(frames),
                },
                material,
                keep_faces.then_some(&mut self.retained),
                output,
            );
            if MOTION && let Some(motion) = &mut motion {
                motion.append(prepared.corners.start, corners.len(), Some(&self.retained));
            }
            let end = output.len();
            if material.is_none() {
                for vertex in &mut output[start..end] {
                    vertex.color[3] = 1.0;
                }
            }
            if start == end || !textured {
                continue;
            }
            if let Some(sets) = uv_sets {
                surfaces
                    .frame
                    .uvs
                    .resize(start, MaterialUvVertex::default());
                surfaces.frame.uvs.extend(
                    self.retained
                        .iter()
                        .flat_map(|face| &corners[face.corner..face.corner + 3])
                        .map(|&index| {
                            material_detail::coordinates(
                                index - prepared.vertex_start,
                                deformed[index as usize].uv,
                                Some(sets),
                            )
                        }),
                );
            }
            let tangents = has_tangents.then(|| {
                pose_tangents(
                    &mut self.posed_tangents,
                    corners,
                    &self.rest_tangents[prepared.tangents.clone()],
                    frames,
                );
                DrawTangents {
                    source: &self.posed_tangents,
                    faces: Some(&self.retained),
                }
            });
            let definition = material.expect("a textured skin primitive has a material");
            let blend_depth =
                blended.then(|| posed_depth(view, model, deformed, corners, &self.retained));
            surfaces.frame.append(
                start..end,
                model,
                (
                    prepared.material.expect("textured skin material"),
                    definition,
                ),
                tangents,
                blend_depth,
                uv_sets.is_some(),
            );
        }
        Ok(())
    }
}

fn append_rest_tangents(
    asset: &SkinAsset,
    primitive: &SkinPrimitive,
    vertex_start: u32,
    indices: &[u32],
    output: &mut Vec<[f32; 4]>,
) {
    material_detail::append_indexed_tangents(
        indices,
        |index| asset.vertices()[index as usize].vertex,
        |index, primary| {
            primitive.uv_sets.as_ref().map_or(primary, |sets| {
                sets.coordinate(primary, (index - vertex_start) as usize, 2)
            })
        },
        output,
    );
}

fn pose_tangents(
    output: &mut Vec<[f32; 4]>,
    corners: &[u32],
    rest: &[[f32; 4]],
    frames: &[SkinTangentFrame],
) {
    output.clear();
    output.extend(
        corners
            .iter()
            .zip(rest)
            .map(|(&index, &tangent)| pose_tangent(tangent, &frames[index as usize])),
    );
}

fn pose_tangent([x, y, z, hand]: [f32; 4], frame: &SkinTangentFrame) -> [f32; 4] {
    (frame.linear * Vec3::new(x, y, z))
        .normalize_or_zero()
        .extend(hand * frame.orientation)
        .to_array()
}

fn posed_depth(
    view: View,
    model: Mat4,
    vertices: &[zeph_asset::MeshVertex],
    indices: &[u32],
    faces: &[RetainedFace],
) -> f32 {
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let local_depth = model.transpose() * view.view_depth;
    for &index in faces
        .iter()
        .flat_map(|face| &indices[face.corner..face.corner + 3])
    {
        let position = Vec3::from_array(vertices[index as usize].position);
        let depth = local_depth.dot(position.extend(1.0));
        min = min.min(depth);
        max = max.max(depth);
    }
    min + (max - min) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_depth_ignores_culled_skin_faces() {
        let view = View {
            clip: Mat4::IDENTITY,
            eye: Vec3::Z,
            view_depth: Vec3::Z.extend(0.0),
            level_back: Vec3::NEG_Z,
            style: ViewStyle::Standard,
            orthographic: true,
        };
        let vertices = [
            [0.0, 0.0, 2.0],
            [1.0, 0.0, 2.0],
            [0.0, 1.0, 2.0],
            [0.0, 0.0, 10.0],
            [0.0, 1.0, 10.0],
            [1.0, 0.0, 10.0],
        ]
        .map(|position| zeph_asset::MeshVertex {
            position,
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
            color: [1.0; 4],
        });
        let indices = [0, 1, 2, 3, 4, 5];
        let mut retained = Vec::new();
        let mut output = Vec::new();
        SidedMeshView::new(view, Mat4::IDENTITY, (Vec3::ZERO, 1.0)).append(
            IndexedSurface {
                vertices: &vertices,
                indices: &indices,
                material: Default::default(),
                sidedness: MeshSidedness::Front,
                pose_frames: None,
            },
            None,
            Some(&mut retained),
            &mut output,
        );
        assert_eq!(output.len(), 3);
        assert_eq!(
            posed_depth(view, Mat4::IDENTITY, &vertices, &indices, &retained),
            2.0
        );
    }
}
