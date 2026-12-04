use glam::{Quat, Vec3};
use rapier::math::Pose;
use rapier::parry::{
    query::{ShapeCastOptions, cast_shapes},
    shape::{Ball, Cuboid},
};
use rapier::pipeline::{QueryFilter, QueryPipeline};

use super::world::{in_query_mask, query_direction};
use super::{PhysicsWorld3d, RayHit3d, from_backend, rapier, to_backend};
use crate::PhysicsError;

/// A finite face of a solid box, selected by a ray hit.
#[derive(Clone, Copy, Debug)]
pub struct BoxFace3d {
    center: Vec3,
    normal: Vec3,
    tangents: [(Vec3, f32); 2],
}

impl BoxFace3d {
    /// Project onto the same face without extending its edges.
    pub fn project_vertical(self, point: Vec3) -> Option<Vec3> {
        if self.normal.y <= f32::EPSILON {
            return None;
        }
        let height =
            self.center.y + self.normal.dot((self.center - point).with_y(0.0)) / self.normal.y;
        let projected = point.with_y(height);
        self.bounded(projected).then_some(projected)
    }

    fn bounded(self, point: Vec3) -> bool {
        let offset = point - self.center;
        self.tangents
            .iter()
            .all(|(axis, extent)| axis.dot(offset).abs() <= extent + 0.00001)
    }
}

/// Return the fraction of a sphere sweep before it contacts a stationary box.
pub fn sphere_cast_box(
    origin: Vec3,
    delta: Vec3,
    radius: f32,
    box_center: Vec3,
    box_rotation: Quat,
    half_extents: Vec3,
) -> Option<f32> {
    if !origin.is_finite()
        || !delta.is_finite()
        || !radius.is_finite()
        || radius <= 0.0
        || !box_center.is_finite()
        || !box_rotation.is_normalized()
        || !half_extents.is_finite()
        || half_extents.min_element() <= 0.0
    {
        return None;
    }
    let local_center = box_rotation.conjugate() * (origin - box_center);
    let local_delta = box_rotation.conjugate() * delta;
    let local_end = local_center + local_delta;
    let expanded = half_extents + Vec3::splat(radius);
    if local_center.min(local_end).cmpgt(expanded).any()
        || local_center.max(local_end).cmplt(-expanded).any()
    {
        return None;
    }
    let hit = cast_shapes(
        &Pose::from_translation(to_backend(local_center)),
        to_backend(local_delta),
        &Ball::new(radius),
        &Pose::IDENTITY,
        rapier::math::Vector::ZERO,
        &Cuboid::new(to_backend(half_extents)),
        ShapeCastOptions::with_max_time_of_impact(1.0),
    )
    .ok()??;
    (0.0..=1.0)
        .contains(&hit.time_of_impact)
        .then_some(hit.time_of_impact)
}

impl PhysicsWorld3d {
    /// Get the bounded box face from a hit on one of this world's solid colliders.
    pub fn box_face_at_hit(&self, hit: RayHit3d) -> Option<BoxFace3d> {
        if !hit.position.is_finite() || !hit.normal.is_normalized() {
            return None;
        }
        let handle = self.resolve_shape(hit.shape).ok()?;
        let collider = &self.backend.colliders[handle];
        if !collider.is_enabled() || collider.is_sensor() || self.shape_body(hit.shape)? != hit.body
        {
            return None;
        }
        let half = from_backend(collider.shape().as_cuboid()?.half_extents);
        let position = collider.position();
        let rotation = Quat::from_array(position.rotation.to_array());
        let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| rotation * axis);
        let axis = (0..3).max_by(|&a, &b| {
            axes[a]
                .dot(hit.normal)
                .abs()
                .total_cmp(&axes[b].dot(hit.normal).abs())
        })?;
        let sign = axes[axis].dot(hit.normal);
        if sign.abs() < 0.999 {
            return None;
        }
        let normal = axes[axis] * sign.signum();
        let face = BoxFace3d {
            center: from_backend(position.translation) + normal * half[axis],
            normal,
            tangents: [
                (axes[(axis + 1) % 3], half[(axis + 1) % 3]),
                (axes[(axis + 2) % 3], half[(axis + 2) % 3]),
            ],
        };
        (face.normal.dot(hit.position - face.center).abs() <= 0.0005 && face.bounded(hit.position))
            .then_some(face)
    }

    /// Sweep a sphere against the given membership mask. The hit position is the sphere center.
    /// Distance uses world units. Starting inside a shape hits at zero.
    pub fn sphere_cast(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        radius: f32,
        mask: u32,
    ) -> Result<Option<RayHit3d>, PhysicsError> {
        let direction = query_direction(origin, direction, max_distance)
            .filter(|_| radius.is_finite() && radius > 0.0)
            .ok_or(PhysicsError::InvalidShapeCast)?;
        let end = origin + direction * max_distance;
        let extents = Vec3::splat(radius);
        let reach = origin.abs().max(end.abs()) + extents;
        if !reach.length_squared().is_finite() {
            return Err(PhysicsError::InvalidShapeCast);
        }
        Ok(self.with_queries(mask, |queries| {
            let (handle, hit) = queries.cast_shape(
                &Pose::from_translation(to_backend(origin)),
                to_backend(direction),
                &Ball::new(radius),
                ShapeCastOptions {
                    // Parry's BVH search excludes hits equal to its upper bound.
                    max_time_of_impact: max_distance.next_up(),
                    compute_impact_geometry_on_penetration: true,
                    ..ShapeCastOptions::default()
                },
            )?;
            let normal = from_backend(hit.normal1);
            if !(0.0..=max_distance).contains(&hit.time_of_impact) || !normal.is_finite() {
                return None;
            }
            let (shape, body) = self.query_participant(handle)?;
            Some(RayHit3d {
                body,
                shape,
                distance: hit.time_of_impact,
                position: origin + direction * hit.time_of_impact,
                normal,
            })
        }))
    }

    pub(super) fn with_queries<T>(
        &self,
        mask: u32,
        query: impl FnOnce(QueryPipeline<'_>) -> T,
    ) -> T {
        let included = |_, collider: &_| in_query_mask(collider, mask);
        let filter = QueryFilter::default()
            .exclude_sensors()
            .predicate(&included);
        self.with_query_filter(filter, query)
    }

    pub(super) fn with_sensor_queries<T>(
        &self,
        mask: u32,
        query: impl FnOnce(QueryPipeline<'_>) -> T,
    ) -> T {
        let included = |_, collider: &_| in_query_mask(collider, mask);
        self.with_query_filter(
            QueryFilter::default().exclude_solids().predicate(&included),
            query,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BodyDesc3d, CollisionLayers, Shape3d};

    #[test]
    fn ray_hit_box_face_projection_respects_the_rotated_tread_edge() -> Result<(), PhysicsError> {
        let mut world = PhysicsWorld3d::new(Vec3::NEG_Y, 1.0 / 60.0)?;
        let center = Vec3::new(1.0, 0.4, -2.0);
        let rotation = Quat::from_rotation_y(0.35) * Quat::from_rotation_x(0.20);
        let body = world.insert_body(BodyDesc3d {
            position: center,
            rotation,
            ..Default::default()
        })?;
        let shape = world.insert_shape(
            body,
            Shape3d::Box {
                half_extents: Vec3::new(0.8, 0.05, 0.3),
            },
            CollisionLayers::default(),
        )?;
        let inside = center + rotation * Vec3::new(0.2, 0.05, 0.295);
        let outside = center + rotation * Vec3::new(0.2, 0.05, 0.315);
        let hit = world
            .raycast_solids(inside + Vec3::Y, Vec3::NEG_Y, 2.0, u32::MAX)?
            .unwrap();
        let face = world.box_face_at_hit(hit).unwrap();
        assert!(
            face.project_vertical(inside - Vec3::Y)
                .unwrap()
                .abs_diff_eq(inside, 1e-5)
        );
        assert!(face.project_vertical(outside).is_none());
        world.set_body_pose(body, center + Vec3::Y, rotation)?;
        assert!(world.box_face_at_hit(hit).is_none());
        world.remove_shape(shape)?;
        assert!(world.box_face_at_hit(hit).is_none());
        Ok(())
    }
}
