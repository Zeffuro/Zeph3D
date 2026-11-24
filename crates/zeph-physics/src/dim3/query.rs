use glam::Vec3;
use rapier::geometry::BroadPhaseBvh;
use rapier::math::Pose;
use rapier::parry::{query::ShapeCastOptions, shape::Ball};
use rapier::pipeline::{QueryFilter, QueryPipeline};

use super::world::{in_query_mask, query_direction};
use super::{PhysicsWorld3d, RayHit3d, from_backend, rapier, to_backend};
use crate::PhysicsError;

impl PhysicsWorld3d {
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
        if !self.query_dirty {
            return query(self.backend.query_pipeline_with_filter(filter));
        }

        // Edits can precede the next fixed step, which normally updates Rapier's broad phase.
        let mut broad_phase = BroadPhaseBvh::new();
        for (handle, collider) in self.backend.colliders.iter_enabled() {
            let aabb = collider.compute_aabb();
            if aabb.mins.is_finite() && aabb.maxs.is_finite() {
                broad_phase.set_aabb(&self.backend.integration_parameters, handle, aabb);
            }
        }
        query(broad_phase.as_query_pipeline(
            self.backend.narrow_phase.query_dispatcher(),
            &self.backend.bodies,
            &self.backend.colliders,
            filter,
        ))
    }
}
