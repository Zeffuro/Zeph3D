use glam::{Mat3, Mat4};

use crate::{
    character::CharacterScene,
    presenter::skinning::{EntitySkins, IndexedSkinKey, IndexedSkinPrimitive, SkinDrawInput},
};

use super::{
    AuthoredVertexStream, Basis, Context, Geometry, Group, MaterialKey, Range, Result,
    SurfaceMaterial, Vec3, VertexMaterial, VisibilityMaterialVertex, VisibilityMesh, ensure,
    normalize_group,
};

#[cfg(test)]
mod tests;

pub(in crate::presenter) struct SkinInput<'a> {
    pub sampler: &'a mut EntitySkins,
    pub sampled_seconds: f64,
    pub cursor_seconds: f64,
    pub character: Option<&'a CharacterScene>,
}

impl SkinInput<'_> {
    fn sample(&mut self, binding: u32, model: Mat4) -> Result<SkinDrawInput<'_>> {
        self.sampler.sample(
            binding,
            model,
            self.sampled_seconds,
            self.cursor_seconds,
            self.character,
        )
    }
}

pub(super) struct SkinPlacement {
    binding: u32,
    vertices: Range<usize>,
    indices: Range<usize>,
    materials: Vec<usize>,
    pub(super) pose: SkinPose,
}

pub(super) struct SkinPose {
    key: IndexedSkinKey,
    linear: Mat3,
    center: Vec3,
    half: f32,
}

impl SkinPose {
    pub(super) fn bounds(&self, model: Mat4) -> [f32; 4] {
        (self.center + model.w_axis.truncate())
            .extend(self.half)
            .to_array()
    }
}

impl Geometry<'_> {
    pub(super) fn append_skin(
        &mut self,
        authored: &[SurfaceMaterial],
        input: &mut SkinInput<'_>,
        binding: u32,
        model: Mat4,
    ) -> Result<(Group, SkinPlacement)> {
        let sample = input.sample(binding, model)?;
        let key = sample.indexed_key();
        let pose = sample.indexed_pose()?;
        let linear = Mat3::from_mat4(model);
        let basis = Basis::new(linear)?;
        let start = self.vertices.len();
        let indices = self.indices.len();
        let draws = self.ranges.len();
        let mut materials = Vec::new();
        for surface in pose.primitives() {
            let slot = if let Some(index) = surface.material {
                let source = authored
                    .get(index)
                    .context("missing indexed skin material")?;
                self.material(MaterialKey::Skin(index), || source.clone())
            } else {
                self.constant(surface.factors)
            };
            materials.push(slot);
            let material = &self.materials[slot].definition;
            let solid = material.alpha_mode == zeph_rhi::AlphaMode::Opaque
                && surface.sidedness != zeph_asset::MeshSidedness::Front
                && material.texture_ids().next().is_none();
            let vertex_material = VertexMaterial::new(material, surface.sidedness);
            let draw = self.prepare_draw(surface.indices.len())?;
            let first = self.vertices.len() as u32;
            append_vertices(
                &mut self.vertices,
                pose.vertices,
                &surface,
                &vertex_material,
                basis,
            )?;
            for triangle in triangles(surface.indices, basis, first) {
                self.indices.extend(triangle);
            }
            self.finish_draw(draw, slot, solid);
        }
        let group = self.finish_group(start, indices, draws)?;
        let placement = SkinPlacement {
            binding,
            vertices: start..self.vertices.len(),
            indices: group.indices.clone(),
            materials,
            pose: SkinPose {
                key,
                linear,
                center: group.center,
                half: group.half_size,
            },
        };
        Ok((group, placement))
    }
}

fn append_vertices(
    vertices: &mut AuthoredVertexStream,
    deformed: &[zeph_asset::MeshVertex],
    surface: &IndexedSkinPrimitive<'_>,
    material: &VertexMaterial,
    basis: Basis,
) -> Result<()> {
    for bound in surface.vertices {
        let vertex = deformed[bound.source as usize];
        let coords = surface.coordinates(bound.source, vertex.uv);
        vertices.push(material.vertex(basis, vertex, bound.tangent, coords))?;
    }
    Ok(())
}

fn triangles(
    indices: &[u32],
    basis: Basis,
    first: u32,
) -> impl Iterator<Item = [u32; 3]> + Clone + '_ {
    indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(move |triangle| basis.winding.map(|i| first + triangle[i]))
}

#[derive(Default)]
pub(super) struct VertexUpdates {
    vertices: AuthoredVertexStream,
    end: usize,
    index_updates: Vec<(Range<usize>, Vec<u32>)>,
}

impl VertexUpdates {
    pub(super) fn stage(
        &mut self,
        mesh: &VisibilityMesh,
        materials: &[SurfaceMaterial],
        skin: &SkinPlacement,
        input: &mut SkinInput<'_>,
        model: Mat4,
    ) -> Result<Option<SkinPose>> {
        let sample = input.sample(skin.binding, model)?;
        let key = sample.indexed_key();
        let linear = Mat3::from_mat4(model);
        if key == skin.pose.key && linear == skin.pose.linear {
            return Ok(None);
        }
        let basis = Basis::new(linear)?;
        let pose = sample.indexed_pose()?;
        let index_data = mesh
            .wide_indices()
            .context("missing authored skin indices")?;
        self.vertices
            .append_from_mesh(mesh, self.end..skin.vertices.start)?;
        let mut index_start = skin.indices.start;
        for (surface, &slot) in pose.primitives().zip(&skin.materials) {
            let material = &materials[slot].definition;
            let vertex_material = VertexMaterial::new(material, surface.sidedness);
            let first = self.vertices.len() as u32;
            append_vertices(
                &mut self.vertices,
                pose.vertices,
                &surface,
                &vertex_material,
                basis,
            )?;
            let index_end = index_start + surface.indices.len();
            let range = index_start..index_end;
            let previous = index_data
                .get(range.clone())
                .context("invalid skin index span")?;
            let posed = triangles(surface.indices, basis, first).flatten();
            if !posed.clone().eq(previous.iter().copied()) {
                self.index_updates.push((range, posed.collect()));
            }
            index_start = index_end;
        }
        ensure!(
            self.vertices.len() == skin.vertices.end && index_start == skin.indices.end,
            "indexed skin topology changed during playback"
        );
        self.end = skin.vertices.end;
        let (center, half) = normalize_group(self.vertices.tail_mut(skin.vertices.start)?)?;
        Ok(Some(SkinPose {
            key,
            linear,
            center,
            half,
        }))
    }

    pub(super) fn append_rigid(
        &mut self,
        mesh: &VisibilityMesh,
        range: Range<usize>,
        vertices: impl Iterator<Item = VisibilityMaterialVertex>,
    ) -> Result<(Vec3, f32)> {
        self.vertices
            .append_from_mesh(mesh, self.end..range.start)?;
        for vertex in vertices {
            self.vertices.push(vertex)?;
        }
        ensure!(
            self.vertices.len() == range.end,
            "invalid indexed rigid vertex span"
        );
        self.end = range.end;
        normalize_group(self.vertices.tail_mut(range.start)?)
    }

    pub(super) fn finish(mut self, mesh: &VisibilityMesh) -> Result<VisibilityMesh> {
        if self.end == 0 {
            return Ok(mesh.clone());
        }
        let count = mesh
            .material_vertex_count()
            .context("missing authored skin vertices")?;
        self.vertices.append_from_mesh(mesh, self.end..count)?;
        let mesh = mesh.with_authored_vertices(self.vertices)?;
        if self.index_updates.is_empty() {
            return Ok(mesh);
        }
        mesh.with_authored_triangle_updates(
            self.index_updates
                .iter()
                .map(|(range, values)| (range.clone(), values.as_slice())),
        )
    }
}
