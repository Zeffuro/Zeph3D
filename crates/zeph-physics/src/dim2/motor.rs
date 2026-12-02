use glam::Vec2;
use rapier::math::{Pose, Vector};
use rapier::parry::{query::ShapeCastOptions, shape::Shape};
use rapier::pipeline::{QueryFilter, QueryPipeline};
use rapier::prelude::ActiveCollisionTypes;

use super::{PhysicsWorld2d, Shape2d, collider, from_backend, rapier, to_backend};
use crate::{BodyHandle, CollisionLayers, PhysicsError, ShapeHandle};

const MAX_SLIDE_CASTS: usize = 4;

impl PhysicsWorld2d {
    /// Attach a shape using a body-local offset. Sensors report fixed-to-kinematic overlaps.
    pub fn insert_shape_at(
        &mut self,
        body: BodyHandle,
        shape: Shape2d,
        layers: CollisionLayers,
        offset: Vec2,
        sensor: bool,
    ) -> Result<ShapeHandle, PhysicsError> {
        let parent = self.resolve_body(body)?;
        let offset = super::pose(offset, 0.0)?;
        let mut shape = collider(shape)?.position(offset).sensor(sensor);
        if sensor {
            shape = shape.active_collision_types(
                ActiveCollisionTypes::default() | ActiveCollisionTypes::KINEMATIC_FIXED,
            );
        }
        Ok(self.attach_shape(parent, shape, layers))
    }

    /// Sweep the selected solid shape and apply the accepted displacement immediately.
    /// A blocking overlap returns an error and preserves the pose. Assigned velocity is separate.
    pub fn move_and_slide(
        &mut self,
        body: BodyHandle,
        shape: ShapeHandle,
        translation: Vec2,
    ) -> Result<Vec2, PhysicsError> {
        self.slide_with_filter(body, shape, translation, QueryFilter::new())
    }

    /// Sweep fixed and kinematic obstacles. The subsequent solver step resolves dynamic contacts.
    pub fn move_character(
        &mut self,
        body: BodyHandle,
        shape: ShapeHandle,
        translation: Vec2,
    ) -> Result<Vec2, PhysicsError> {
        self.slide_with_filter(body, shape, translation, QueryFilter::exclude_dynamic())
    }

    fn slide_with_filter(
        &mut self,
        body: BodyHandle,
        shape: ShapeHandle,
        translation: Vec2,
        filter: QueryFilter<'_>,
    ) -> Result<Vec2, PhysicsError> {
        let body_handle = self.resolve_body(body)?;
        let shape_handle = self.resolve_shape(shape)?;
        let rigid_body = &self.backend.bodies[body_handle];
        if !rigid_body.is_kinematic() {
            return Err(PhysicsError::NonKinematicBody(body));
        }
        let collider = &self.backend.colliders[shape_handle];
        let local_pose = collider
            .position_wrt_parent()
            .filter(|_| collider.parent() == Some(body_handle) && !collider.is_sensor())
            .ok_or(PhysicsError::InvalidMotorShape(shape))?;
        let initial = *rigid_body.position();
        let start = initial * *local_pose;
        let shape = collider.shape();
        let translation = to_backend(translation);
        let aabb = shape.compute_aabb(&start);
        let reach = aabb.mins.abs().max(aabb.maxs.abs()) + translation.abs();
        if !reach.length_squared().is_finite() {
            return Err(PhysicsError::InvalidMotorIntent);
        }
        let margin = (aabb.half_extents().min_element() * 0.01).min(0.001);
        let filter = filter
            .exclude_rigid_body(body_handle)
            .exclude_sensors()
            .groups(collider.collision_groups());
        let end = self.with_query_filter(filter, |queries| {
            if overlaps(queries, &start, shape) {
                return Err(PhysicsError::MotionOverlap);
            }
            let mut end = initial;
            end.translation += slide(queries, start, shape, translation, margin);
            if !end.translation.is_finite() {
                return Err(PhysicsError::InvalidMotorIntent);
            }
            if overlaps(queries, &(end * *local_pose), shape) {
                return Err(PhysicsError::MotionOverlap);
            }
            Ok(end)
        })?;
        let displacement = end.translation - initial.translation;
        if displacement != Vector::ZERO {
            self.set_resolved_body_pose(body_handle, end);
        }
        Ok(from_backend(displacement))
    }
}

fn overlaps(queries: QueryPipeline<'_>, pose: &Pose, shape: &dyn Shape) -> bool {
    queries
        .intersect_aabb_conservative(shape.compute_aabb(pose))
        .any(|(_, other)| {
            queries
                .dispatcher
                .contact(&pose.inv_mul(other.position()), shape, other.shape(), 0.0)
                .is_ok_and(|hit| hit.is_some_and(|hit| hit.dist < -f32::EPSILON))
        })
}

fn slide(
    queries: QueryPipeline<'_>,
    mut pose: Pose,
    shape: &dyn Shape,
    mut remaining: Vector,
    margin: f32,
) -> Vector {
    let mut applied = Vector::ZERO;
    for _ in 0..MAX_SLIDE_CASTS {
        let length = remaining.length();
        if length == 0.0 {
            break;
        }
        let direction = remaining / length;
        let options = ShapeCastOptions {
            max_time_of_impact: length.next_up(),
            target_distance: margin,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: true,
        };
        let blocking = |handle, other: &rapier::prelude::Collider| {
            queries
                .filter
                .predicate
                .is_none_or(|include| include(handle, other))
                && !stays_separated(queries, &pose, shape, other, remaining, margin)
        };
        let sweep = QueryPipeline {
            filter: queries.filter.predicate(&blocking),
            ..queries
        };
        let Some((handle, hit)) = sweep.cast_shape(&pose, direction, shape, options) else {
            return applied + remaining;
        };
        if !hit.time_of_impact.is_finite() {
            break;
        }
        let distance = hit.time_of_impact.clamp(0.0, length);
        let advance = direction * distance;
        applied += advance;
        pose.translation += advance;
        // Nearby uninflated shapes give a more stable normal than the swept margin.
        let other = &queries.colliders[handle];
        let base = other.position();
        let normal = queries
            .dispatcher
            .contact(&base.inv_mul(&pose), other.shape(), shape, margin * 2.0)
            .ok()
            .flatten()
            .map_or(hit.normal1, |contact| base.rotation * contact.normal1);
        let inward = direction.dot(normal);
        if !inward.is_finite() || inward >= 0.0 {
            break;
        }
        let tangent = normal.perp();
        remaining = tangent * (direction.dot(tangent) * (length - distance));
    }
    applied
}

fn stays_separated(
    queries: QueryPipeline<'_>,
    pose: &Pose,
    shape: &dyn Shape,
    other: &rapier::prelude::Collider,
    remaining: Vector,
    margin: f32,
) -> bool {
    let base = other.position();
    let Some(contact) = queries
        .dispatcher
        .contact(&base.inv_mul(pose), other.shape(), shape, margin * 2.0)
        .ok()
        .flatten()
    else {
        return false;
    };
    // A separating plane for these convex shapes rules out grazing hits from the margin.
    let delta = remaining.dot(base.rotation * contact.normal1);
    contact.dist + delta.min(0.0) > f32::EPSILON || (contact.dist >= 0.0 && delta >= 0.0)
}
