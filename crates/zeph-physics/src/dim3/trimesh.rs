use glam::Vec3;
use rapier::parry::shape::TriMeshFlags;
use rapier::prelude::{ColliderBuilder, MassProperties};

use super::{PhysicsWorld3d, rapier, to_backend};
use crate::{BodyHandle, CollisionLayers, PhysicsError, ShapeHandle};

const MAX_VERTICES: usize = 262_144;
const MAX_TRIANGLES: usize = 524_288;
const MAX_COORDINATE: f32 = 1.0e6;

impl PhysicsWorld3d {
    /// Attach a two-sided triangle surface in a static body's local space.
    /// Accepts up to 262,144 vertices and 524,288 triangles, with coordinates within ±1e6.
    pub fn insert_static_trimesh(
        &mut self,
        body: BodyHandle,
        vertices: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
        layers: CollisionLayers,
    ) -> Result<ShapeHandle, PhysicsError> {
        let parent = self.resolve_body(body)?;
        if !self.backend.bodies[parent].is_fixed() {
            return Err(PhysicsError::NonStaticMeshBody(body));
        }
        if vertices.len() > MAX_VERTICES
            || triangles.is_empty()
            || triangles.len() > MAX_TRIANGLES
            || vertices
                .iter()
                .any(|vertex| !vertex.is_finite() || vertex.abs().max_element() > MAX_COORDINATE)
        {
            return Err(PhysicsError::InvalidTriangleMesh);
        }
        for triangle in &triangles {
            let [Some(a), Some(b), Some(c)] = triangle.map(|index| vertices.get(index as usize))
            else {
                return Err(PhysicsError::InvalidTriangleMesh);
            };
            if (*b - *a).cross(*c - *a).length_squared() == 0.0 {
                return Err(PhysicsError::InvalidTriangleMesh);
            }
        }

        let builder = ColliderBuilder::trimesh_with_flags(
            vertices.into_iter().map(to_backend).collect(),
            triangles,
            TriMeshFlags::FIX_INTERNAL_EDGES_TWO_SIDED,
        )
        .map_err(|_| PhysicsError::InvalidTriangleMesh)?
        .mass_properties(MassProperties::default());
        Ok(self.attach_shape(parent, builder, layers))
    }
}
