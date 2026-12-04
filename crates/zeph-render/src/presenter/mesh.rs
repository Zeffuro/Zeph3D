use std::{collections::HashMap, ops::Range};

use anyhow::{Context, Result};
use glam::{Mat4, Vec3};
use zeph_asset::{AssetId, MeshPrimitive, MeshSidedness, MeshUvSets};
use zeph_rhi::{AlphaMode, MaterialDetailVertex, MaterialUvVertex, Vertex};
use zeph_scene::{DrawInstance, Visual};

use crate::{
    AuthoredMaterial, Project, ViewStyle,
    animation_machine_runtime::AnimationMachines,
    material_detail::{self, DrawTangents},
    material_library::SurfaceMaterial,
    materials::{self, RetainedFace, SidedMeshView},
    sprite_facing::SpritePlacement,
};

use super::{
    motion::MotionCorners,
    submit::{SurfaceKind, SurfaceRange},
};

mod hdr;
mod outline;
mod sprites;
pub(super) use hdr::HdrMeshes;
#[cfg(any(feature = "luau", feature = "wasm"))]
use sprites::SpawnedSprites;
use sprites::SpriteFrames;

#[derive(Default)]
pub(crate) struct MeshSurfaces {
    pub(crate) materials: Vec<SurfaceMaterial>,
    pub(super) sprites: Vec<Option<EntitySprite>>,
    sprite_machines: AnimationMachines,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    spawned_sprites: SpawnedSprites,
    imported: HashMap<u32, Vec<Option<PrimitiveSurface>>>,
    pub(super) frame: SurfaceFrame,
    retained: Vec<RetainedFace>,
    outlines: outline::Outlines,
    pub(crate) project_shaders: super::project_shader::Assignments,
}

#[derive(Clone)]
pub(super) struct EntitySprite {
    texture: AssetId,
    placement: SpritePlacement,
    frames: Option<SpriteFrames>,
}

struct PrimitiveSurface {
    material: usize,
    tangent_range: Range<usize>,
    blend_center: Option<Vec3>,
}

#[derive(Default)]
pub(super) struct SurfaceFrame {
    pub(super) ranges: Vec<SurfaceRange>,
    pub(super) blend_order: Vec<(usize, f32)>,
    pub(super) details: Vec<MaterialDetailVertex>,
    pub(super) uvs: Vec<MaterialUvVertex>,
    pub(super) project_shaders: Vec<super::project_shader::Span>,
}

impl MeshSurfaces {
    pub(crate) fn register_imported(&mut self, project: &Project, mesh: u32) {
        self.register_imported_variant(project, mesh);
        if let Some(lods) = project.mesh_lods.get(mesh as usize) {
            for level in lods.meshes() {
                self.register_imported_variant(project, level);
            }
        }
    }

    fn register_imported_variant(&mut self, project: &Project, mesh: u32) {
        if self.imported.contains_key(&mesh) {
            return;
        }
        let geometry = &project.meshes[mesh as usize];
        let Some(imported) = geometry.imported_materials() else {
            return;
        };
        let material_start = self.materials.len();
        self.materials
            .extend(imported.materials.iter().map(SurfaceMaterial::imported));
        let (center, scale) = materials::mesh_normalization(geometry);
        let mut start = 0;
        let mut needs_tangents = false;
        let primitives = geometry
            .primitives()
            .iter()
            .zip(&imported.primitive_materials)
            .map(|(primitive, slot)| {
                let end = start + primitive.indices.len();
                let tangent_range = start..end;
                start = end;
                let material = material_start + usize::from((*slot)?);
                let definition = &self.materials[material].definition;
                needs_tangents |= definition.uses_normal_map();
                let blend_center = (definition.alpha_mode == AlphaMode::Blend)
                    .then(|| (indexed_center(primitive) - center) * scale);
                Some(PrimitiveSurface {
                    material,
                    tangent_range,
                    blend_center,
                })
            })
            .collect();
        if needs_tangents {
            project.imported_tangents(mesh as usize);
        }
        self.imported.insert(mesh, primitives);
    }

    pub(super) fn append<const MOTION: bool>(
        &mut self,
        project: &Project,
        view: materials::View,
        instance: &DrawInstance,
        (vertices, mut motion): (&mut Vec<Vertex>, Option<&mut MotionCorners>),
    ) -> Result<()> {
        let (index, authored) = match instance.visual {
            Visual::Mesh(index) => (index, None),
            Visual::MaterialMesh { mesh, material } => (mesh, Some(material as usize)),
            _ => unreachable!("mesh instance expected"),
        };
        let mesh = project
            .meshes
            .get(index as usize)
            .context("missing cooked mesh")?;
        let model = instance.transform;
        let surfaces = self.imported.get(&index);
        if let Some(material) = authored {
            let definition = &self.materials[material].definition;
            let start = vertices.len();
            materials::mesh_with_material(view, model, mesh, Some(definition), vertices);
            if view.style == ViewStyle::Standard && definition.uses_material_pipeline() {
                self.frame.append(
                    start..vertices.len(),
                    model,
                    (material, definition),
                    definition.uses_normal_map().then(|| DrawTangents {
                        source: project.tangents(index as usize),
                        faces: None,
                    }),
                    (definition.alpha_mode == AlphaMode::Blend)
                        .then(|| blend_depth(view, model, Vec3::ZERO)),
                    false,
                );
            }
        } else if surfaces.is_some() || mesh.has_sidedness() {
            let normalization = materials::mesh_normalization(mesh);
            let sided_view = mesh
                .has_sidedness()
                .then(|| SidedMeshView::new(view, model, normalization));
            let track_corners = MOTION && sided_view.is_some() && motion.is_some();
            let mut corner_base = 0;
            for (primitive_index, primitive) in mesh.primitives().iter().enumerate() {
                let surface = surfaces.and_then(|rows| rows[primitive_index].as_ref());
                let start = vertices.len();
                let definition =
                    surface.map(|surface| &self.materials[surface.material].definition);
                let uses_tangents = view.style == ViewStyle::Standard
                    && definition.is_some_and(AuthoredMaterial::uses_normal_map);
                let uv_sets = primitive
                    .uv_sets
                    .as_ref()
                    .filter(|_| view.style == ViewStyle::Standard);
                let keeps_faces = uses_tangents || uv_sets.is_some() || track_corners;
                let sided = primitive.sidedness != MeshSidedness::Legacy;
                if sided {
                    self.retained.clear();
                    sided_view
                        .as_ref()
                        .expect("mesh sidedness was validated")
                        .append(
                            primitive.into(),
                            definition,
                            keeps_faces.then_some(&mut self.retained),
                            vertices,
                        );
                } else {
                    materials::mesh_primitive(
                        view,
                        model,
                        primitive,
                        normalization,
                        definition,
                        vertices,
                    );
                }
                if track_corners && let Some(motion) = &mut motion {
                    let count = primitive.indices.len();
                    motion.append(corner_base, count, sided.then_some(&self.retained));
                    corner_base += count;
                }
                if vertices.len() != start
                    && view.style == ViewStyle::Standard
                    && let (Some(surface), Some(definition)) = (surface, definition)
                    && definition.uses_material_pipeline()
                {
                    let faces = sided.then_some(self.retained.as_slice());
                    if let Some(sets) = uv_sets {
                        self.frame.uvs.resize(start, MaterialUvVertex::default());
                        append_uvs(&mut self.frame.uvs, primitive, sets, faces);
                    }
                    self.frame.append(
                        start..vertices.len(),
                        model,
                        (surface.material, definition),
                        uses_tangents.then(|| DrawTangents {
                            source: &project.imported_tangents(index as usize)
                                [surface.tangent_range.clone()],
                            faces,
                        }),
                        surface
                            .blend_center
                            .map(|center| blend_depth(view, model, center)),
                        uv_sets.is_some(),
                    );
                }
            }
        } else {
            materials::mesh_with_material(view, model, mesh, None, vertices);
        }
        Ok(())
    }
}

impl SurfaceFrame {
    pub(super) fn clear(&mut self) {
        self.ranges.clear();
        self.blend_order.clear();
        self.details.clear();
        self.uvs.clear();
        self.project_shaders.clear();
    }

    pub(super) fn append(
        &mut self,
        range: Range<usize>,
        model: Mat4,
        (material, definition): (usize, &AuthoredMaterial),
        tangents: Option<DrawTangents<'_>>,
        blend_depth: Option<f32>,
        separate_uvs: bool,
    ) {
        let start = range.start as u32;
        let end = range.end as u32;
        if definition.needs_detail_vertices() {
            material_detail::append(&mut self.details, range, model, definition, tangents);
        }
        self.push(
            SurfaceRange {
                start,
                end,
                kind: SurfaceKind::Material(material),
                separate_uvs,
                indexed_solid: false,
            },
            blend_depth,
        );
    }

    pub(super) fn push(&mut self, range: SurfaceRange, blend_depth: Option<f32>) {
        if let Some(depth) = blend_depth {
            self.blend_order.push((self.ranges.len(), depth));
        }
        self.ranges.push(range);
    }

    pub(super) fn finish(&mut self, vertices: &mut [Vertex], textured_start: usize) {
        if !self.details.is_empty() {
            self.details
                .resize(vertices.len(), MaterialDetailVertex::default());
        }
        if !self.uvs.is_empty() {
            self.uvs.resize(vertices.len(), MaterialUvVertex::default());
        }
        if !self.blend_order.is_empty() {
            // Legacy colored surfaces can carry alpha in otherwise opaque draws.
            let mut start = 0;
            for range in &self.ranges {
                opaque_alpha(&mut vertices[start..range.start as usize]);
                start = range.end as usize;
            }
            opaque_alpha(&mut vertices[start..textured_start]);
            self.blend_order
                .sort_unstable_by(|(left, near), (right, far)| {
                    far.total_cmp(near).then_with(|| left.cmp(right))
                });
        }
    }
}

fn append_uvs(
    output: &mut Vec<MaterialUvVertex>,
    primitive: &MeshPrimitive,
    sets: &MeshUvSets,
    faces: Option<&[RetainedFace]>,
) {
    let coordinates = |&index| {
        material_detail::coordinates(index, primitive.vertices[index as usize].uv, Some(sets))
    };
    if let Some(faces) = faces {
        output.extend(
            faces
                .iter()
                .flat_map(|face| primitive.indices[face.corner..face.corner + 3].iter())
                .map(coordinates),
        );
    } else {
        output.extend(primitive.indices.iter().map(coordinates));
    }
}

fn opaque_alpha(vertices: &mut [Vertex]) {
    for vertex in vertices {
        vertex.color[3] = 1.0;
    }
}

fn indexed_center(primitive: &MeshPrimitive) -> Vec3 {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for &index in &primitive.indices {
        let position = Vec3::from_array(primitive.vertices[index as usize].position);
        min = min.min(position);
        max = max.max(position);
    }
    min + (max - min) * 0.5
}

fn blend_depth(view: materials::View, model: Mat4, center: Vec3) -> f32 {
    view.blend_depth(model.transform_point3(center))
}

#[cfg(test)]
mod tests;
