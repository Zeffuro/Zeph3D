use glam::{Quat, Vec3};
use rapier::geometry::BroadPhaseBvh;
use rapier::math::Pose;
use rapier::parry::{
    query::{ShapeCastOptions, cast_shapes},
    shape::{Ball, Cuboid},
};
use rapier::pipeline::{QueryFilter, QueryPipeline};

use super::world::{in_query_mask, query_direction};
use super::{PhysicsWorld3d, RayHit3d, from_backend, rapier, to_backend};
use crate::PhysicsError;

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

    fn with_query_filter<T>(
        &self,
        filter: QueryFilter<'_>,
        query: impl FnOnce(QueryPipeline<'_>) -> T,
    ) -> T {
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
