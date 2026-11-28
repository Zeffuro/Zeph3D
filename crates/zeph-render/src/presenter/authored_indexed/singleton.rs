use zeph_rhi::{AuthoredVertexStream, ResidentVisibilityInstances, VisibilityMesh};

use super::{
    AuthoredIndexed, Bounds, DrawInstance, Geometry, Mat3, Project, Result, Shape, SurfaceMaterial,
    SurfaceRange, Vec3, basis_key, reuse::GroupKey,
};

pub(super) struct Singleton {
    draw: usize,
    key: GroupKey,
    fixed_bounds: Bounds,
}

pub(super) struct SingletonUpdate {
    key: GroupKey,
    mesh: VisibilityMesh,
    center: Vec3,
    half_size: f32,
    rest: ResidentVisibilityInstances,
    instances: ResidentVisibilityInstances,
    bounds: Bounds,
}

impl Singleton {
    pub(super) fn new(
        batch: &AuthoredIndexed,
        draw: usize,
        original: DrawInstance,
    ) -> Result<Option<Self>> {
        let Some(pick) = batch
            .picks
            .get(draw)
            .filter(|pick| pick.entity == original.entity)
        else {
            return Ok(None);
        };
        let slot = pick.slot;
        let rest = &batch.wind.rest;
        let group = rest.group_for_slot(slot as u32);
        let ends = rest.group_ends();
        if ends.get(group) != Some(&(slot as u32 + 1))
            || (group > 0 && ends[group - 1] != slot as u32)
        {
            return Ok(None);
        }
        let key = (
            Shape::try_from(original.visual)?,
            basis_key(Mat3::from_mat4(original.transform)),
        );
        let mut fixed_bounds = Bounds::empty();
        for other in batch.picks.iter().filter(|other| other.slot != slot) {
            let [x, y, z, half] = rest.as_slice()[other.slot].center_half_size;
            fixed_bounds
                .include_instance(Vec3::new(x, y, z), Vec3::splat(half) + other.sway_extent)?;
        }
        Ok(Some(Self {
            draw,
            key,
            fixed_bounds,
        }))
    }

    pub(super) fn prepare(
        &self,
        batch: &AuthoredIndexed,
        project: &Project,
        materials: &[SurfaceMaterial],
        source_mesh_coordinates: bool,
        draws: &[DrawInstance],
    ) -> Result<Option<SingletonUpdate>> {
        zeph_profile::scope!("Replace singleton indexed geometry");
        let pick = &batch.picks[self.draw];
        let draw = draws[self.draw];
        let linear = Mat3::from_mat4(draw.transform);
        let key = (Shape::try_from(draw.visual)?, basis_key(linear));
        let bake = batch.bake.as_ref().expect("authored deformation bake");
        if draw.entity != pick.entity
            || key.0 != self.key.0
            || (key != self.key && bake.groups.contains_key(&key))
        {
            return Ok(None);
        }
        let Some(prior) = bake.groups.get(&self.key) else {
            return Ok(None);
        };
        let mut builder = Geometry::default();
        let group =
            builder.append_group(project, materials, key.0, linear, source_mesh_coordinates)?;
        let indices = batch
            .mesh
            .wide_indices()
            .expect("authored deformation indices");
        if builder.vertices.len() != prior.vertices.len()
            || !builder
                .indices
                .matches_rebased(&indices[pick.indices.clone()], prior.vertices.start as u32)
            || !batch.ranges[prior.draws.clone()]
                .iter()
                .map(|range| draw_layout(range, &bake.material_keys, &batch.materials))
                .eq(builder
                    .ranges
                    .iter()
                    .map(|range| draw_layout(range, &builder.material_keys, &builder.materials)))
        {
            return Ok(None);
        }
        let mut vertices = AuthoredVertexStream::default();
        vertices.append_from_mesh(&batch.mesh, 0..prior.vertices.start)?;
        for &vertex in builder.vertices.tail_mut(0)?.iter() {
            vertices.push(vertex)?;
        }
        vertices.append_from_mesh(
            &batch.mesh,
            prior.vertices.end..batch.mesh.material_vertex_count().unwrap(),
        )?;
        let mesh = batch.mesh.with_authored_vertices(vertices)?;
        let center = draw.transform.w_axis.truncate() + group.center;
        let mut bounds = self.fixed_bounds;
        bounds.include_instance(center, Vec3::splat(group.half_size) + pick.sway_extent)?;
        let rest = batch
            .wind
            .rest
            .with_rest_bounds(pick.slot, center.extend(group.half_size).to_array())?;
        let instances = batch
            .wind
            .relocated_instances(&rest, &batch.instances, [pick.slot])?;
        Ok(Some(SingletonUpdate {
            key,
            mesh,
            center: group.center,
            half_size: group.half_size,
            rest,
            instances,
            bounds,
        }))
    }

    pub(super) fn apply(&mut self, batch: &mut AuthoredIndexed, update: SingletonUpdate) {
        let groups = &mut batch
            .bake
            .as_mut()
            .expect("authored deformation bake")
            .groups;
        let mut group = groups.remove(&self.key).expect("prior singleton group");
        group.center = update.center;
        group.half_size = update.half_size;
        groups.insert(update.key, group);
        self.key = update.key;
        batch.mesh = update.mesh;
        batch.instances = update.instances;
        batch.wind.rest = update.rest;
        batch.picks[self.draw].geometry_center = update.center;
        batch.caster_bounds = [update.bounds.min, update.bounds.max];
    }
}

fn draw_layout<'a>(
    range: &SurfaceRange,
    keys: &[super::MaterialKey],
    materials: &'a [SurfaceMaterial],
) -> (u32, bool, bool, super::MaterialKey, &'a SurfaceMaterial) {
    let material = range.kind.material();
    (
        range.end - range.start,
        range.separate_uvs,
        range.indexed_solid,
        keys[material],
        &materials[material],
    )
}
