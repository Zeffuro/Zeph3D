use super::*;
use rapier::parry::shape::Ball;

impl CharacterMotor3d {
    pub(super) fn ground_below(
        &self,
        queries: QueryPipeline<'_>,
        pose: &Pose,
        range: f32,
    ) -> Option<Ground> {
        // Near a vertical slope limit, roundoff in a wall normal must not permit a jump.
        let min_up = (self.config.max_slope_angle.cos() - CONTACT_EPSILON).max(f32::EPSILON.sqrt());
        let Some((handle, hit)) = queries.cast_shape(
            pose,
            -Vector::Y,
            self.hull.as_shape(),
            self.cast_options(range),
        ) else {
            return self.resting_capsule(queries, pose, min_up);
        };
        let normal = from_backend(hit.normal1);
        if !normal.is_finite() || !(0.0..=range).contains(&hit.time_of_impact) {
            return None;
        }
        if normal.y < min_up {
            return self.resting_capsule(queries, pose, min_up).or_else(|| {
                self.ground_near_contact(queries, pose, range, hit.time_of_impact, min_up)
            });
        }
        Some(Ground {
            handle,
            normal,
            distance: hit.time_of_impact,
        })
    }

    fn resting_capsule(
        &self,
        queries: QueryPipeline<'_>,
        pose: &Pose,
        min_up: f32,
    ) -> Option<Ground> {
        let MotorHull::Capsule(capsule) = &self.hull else {
            return None;
        };
        // A capsule sweep can miss a box already within the skin. Test the lower
        // hemisphere directly, without authorizing any extra downward travel.
        let foot = Ball::new(capsule.radius);
        let center = Pose::from_translation(pose.translation + capsule.segment.a);
        let skin = self.config.skin;
        let bounds = foot.compute_aabb(&center).loosened(skin);
        queries
            .intersect_aabb_conservative(bounds)
            .filter_map(|(handle, collider)| {
                let base = collider.position();
                let cuboid = collider.shape().as_cuboid()?;
                let hit = queries
                    .dispatcher
                    .contact(&base.inv_mul(&center), cuboid, &foot, skin)
                    .ok()??;
                let normal = from_backend(base.rotation * hit.normal1);
                (hit.dist <= skin && normal.is_finite() && normal.y >= min_up).then_some((
                    hit.dist,
                    collider.user_data,
                    handle,
                    normal,
                ))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, _, handle, normal)| Ground {
                handle,
                normal,
                distance: 0.0,
            })
    }

    fn ground_near_contact(
        &self,
        queries: QueryPipeline<'_>,
        pose: &Pose,
        range: f32,
        blocked_at: f32,
        min_up: f32,
    ) -> Option<Ground> {
        // A wall at the skin distance can hide a simultaneous floor contact. Keep the
        // nearest impact as the limit for translation, even when a different shape supports us.
        let range = range.min(blocked_at + self.contact_probe());
        let shape = self.hull.as_shape();
        let mut aabb = shape.compute_aabb(pose).loosened(self.config.skin);
        aabb.mins.y -= range;
        let options = self.cast_options(range);
        queries
            .intersect_aabb_conservative(aabb)
            .filter_map(|(handle, collider)| {
                let base = collider.position();
                let hit = queries
                    .dispatcher
                    .cast_shapes(
                        &base.inv_mul(pose),
                        base.rotation.inverse() * -Vector::Y,
                        collider.shape(),
                        shape,
                        options,
                    )
                    .ok()??;
                let normal = from_backend(base.rotation * hit.normal1);
                (normal.is_finite()
                    && normal.y >= min_up
                    && (0.0..=range).contains(&hit.time_of_impact))
                .then_some((hit.time_of_impact, collider.user_data, handle, normal))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, _, handle, normal)| Ground {
                handle,
                normal,
                distance: blocked_at,
            })
    }
}
