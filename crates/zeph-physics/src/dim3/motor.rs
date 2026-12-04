use glam::{Vec2, Vec3};
use rapier::control::{CharacterLength, KinematicCharacterController};
use rapier::math::{Pose, Vector};
use rapier::parry::bounding_volume::BoundingVolume;
use rapier::parry::query::{Contact, ShapeCastOptions};
use rapier::parry::shape::{Capsule, Cuboid, Shape};
use rapier::pipeline::QueryPipeline;
use rapier::prelude::{Collider, ColliderHandle, RigidBodySet};

use super::{PhysicsWorld3d, from_backend, rapier, to_backend};
use crate::{BodyHandle, PhysicsError};

mod config;
pub use config::{MotorConfig3d, MotorShape3d};

const CONTACT_EPSILON: f32 = 1.0e-5;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MotorIntent3d {
    /// World-space XZ direction and analog magnitude. Lengths above one are clamped.
    pub movement: Vec3,
    /// Jump request for this tick.
    pub jump: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MotorState3d {
    pub feet: Vec3,
    /// Effective world-space velocity, including platform motion.
    pub velocity: Vec3,
    /// Planar displacement resolved by the movement cast, relative to the support.
    pub locomotion_delta: Vec2,
    pub grounded: bool,
    /// An unsupported character advancing toward the verified tread of an automatic step.
    pub auto_stepping: bool,
    pub ground: Option<BodyHandle>,
    pub ground_normal: Vec3,
    pub hit_ceiling: bool,
}

#[derive(Clone, Copy)]
struct Support {
    handle: ColliderHandle,
    body: BodyHandle,
    pose: Pose,
}

#[derive(Clone, Copy)]
struct Ground {
    handle: ColliderHandle,
    normal: Vec3,
    distance: f32,
}

#[derive(Clone, Copy)]
struct StepApproach {
    riser: Vector,
    axis: Vector,
    landing_probe: Pose,
    max_drop: f32,
    landing: ColliderHandle,
}

#[derive(Clone, Copy, Default)]
struct PlatformMomentum {
    planar: Vec2,
    pending_vertical: f32,
}

struct SolvedStep {
    state: MotorState3d,
    support: Option<Support>,
    vertical_speed: f32,
    step_approach: Option<StepApproach>,
    platform_momentum: PlatformMomentum,
}

#[derive(Default)]
struct MovementContact {
    hit_ceiling: bool,
    carried_velocity: Vec2,
}

enum MotorHull {
    Capsule(Capsule),
    Box(Cuboid),
}

impl MotorHull {
    fn as_shape(&self) -> &dyn Shape {
        match self {
            Self::Capsule(shape) => shape,
            Self::Box(shape) => shape,
        }
    }
}

/// A Y-up character driven by intent and physics queries at the world's fixed rate.
pub struct CharacterMotor3d {
    config: MotorConfig3d,
    hull: MotorHull,
    state: MotorState3d,
    vertical_speed: f32,
    support: Option<Support>,
    step_approach: Option<StepApproach>,
    platform_momentum: PlatformMomentum,
}

impl CharacterMotor3d {
    pub fn new(config: MotorConfig3d, feet: Vec3) -> Result<Self, PhysicsError> {
        config.validate()?;
        let hull = match config.shape {
            MotorShape3d::Capsule => MotorHull::Capsule(Capsule::new_y(
                config.height * 0.5 - config.radius,
                config.radius,
            )),
            MotorShape3d::Box { width, depth } => {
                MotorHull::Box(Cuboid::new(Vector::new(width, config.height, depth) * 0.5))
            }
        };
        let motor = Self {
            config,
            hull,
            state: MotorState3d {
                feet,
                ..MotorState3d::default()
            },
            vertical_speed: 0.0,
            support: None,
            step_approach: None,
            platform_momentum: PlatformMomentum::default(),
        };
        motor.hull_pose(feet)?;
        Ok(motor)
    }

    pub fn state(&self) -> MotorState3d {
        self.state
    }

    /// Signed vertical speed after collision resolution, excluding current support displacement.
    pub fn vertical_speed(&self) -> f32 {
        self.vertical_speed
    }

    /// Visit sensor shapes that overlap the current hull within the supplied layer mask.
    pub fn visit_sensor_overlaps(
        &self,
        world: &PhysicsWorld3d,
        mask: u32,
        mut visit: impl FnMut(BodyHandle),
    ) -> Result<(), PhysicsError> {
        let pose = self.hull_pose(self.state.feet)?;
        world.with_sensor_queries(mask, |queries| {
            for (handle, _) in queries.intersect_shape(pose, self.hull.as_shape()) {
                if let Some((_, body)) = world.query_participant(handle) {
                    visit(body);
                }
            }
        });
        Ok(())
    }

    /// Reset to a valid spawn pose. Slight overlaps are repaired within a fixed budget.
    pub fn respawn(
        &mut self,
        world: &PhysicsWorld3d,
        feet: Vec3,
    ) -> Result<MotorState3d, PhysicsError> {
        self.reset_pose(world, feet, false)
    }

    /// Reset in a running world, where a dynamic prop may have entered the spawn volume.
    pub fn respawn_during_simulation(
        &mut self,
        world: &PhysicsWorld3d,
        feet: Vec3,
    ) -> Result<MotorState3d, PhysicsError> {
        self.reset_pose(world, feet, true)
    }

    fn reset_pose(
        &mut self,
        world: &PhysicsWorld3d,
        feet: Vec3,
        retry_dynamic: bool,
    ) -> Result<MotorState3d, PhysicsError> {
        let pose = self.hull_pose(feet)?;
        let (state, support) = world.with_queries(self.config.collision_mask, |queries| {
            let resolve = |queries: QueryPipeline<'_>| {
                let pose = self.recover(queries, pose)?;
                let ground = self.ground_below(queries, &pose, self.contact_probe());
                Ok(self.resolve_state(world, queries, pose, ground))
            };
            match resolve(queries) {
                Err(PhysicsError::CharacterOverlap) if retry_dynamic => {
                    self.retry_dynamic_overlap(queries, pose, resolve)
                }
                result => result,
            }
        })?;
        self.state = state;
        self.support = support;
        self.vertical_speed = 0.0;
        self.step_approach = None;
        self.platform_momentum = PlatformMomentum::default();
        Ok(self.state)
    }

    /// Advance one tick using the world's current poses. Step the world first to follow moving bodies.
    pub fn step(
        &mut self,
        world: &PhysicsWorld3d,
        intent: MotorIntent3d,
    ) -> Result<MotorState3d, PhysicsError> {
        if !intent.movement.is_finite() {
            return Err(PhysicsError::InvalidMotorIntent);
        }
        let movement = Vec3::new(intent.movement.x, 0.0, intent.movement.z);
        let scale = movement.abs().max_element();
        let direction = (movement / scale.max(1.0)).clamp_length_max(1.0);
        let displacement = direction * (self.config.speed * world.fixed_dt());
        self.step_displacement(world, to_backend(displacement), intent.jump)
    }

    /// Advance one tick with a displacement in world-space X and Z.
    pub fn step_root_motion(
        &mut self,
        world: &PhysicsWorld3d,
        displacement: Vec2,
        jump: bool,
    ) -> Result<MotorState3d, PhysicsError> {
        if !displacement.length_squared().is_finite() {
            return Err(PhysicsError::InvalidMotorIntent);
        }
        self.step_displacement(
            world,
            Vector::new(displacement.x, 0.0, displacement.y),
            jump,
        )
    }

    fn step_displacement(
        &mut self,
        world: &PhysicsWorld3d,
        horizontal: Vector,
        jump: bool,
    ) -> Result<MotorState3d, PhysicsError> {
        let step = world.with_queries(self.config.collision_mask, |q| {
            match self.solve(world, q, horizontal, jump) {
                Err(PhysicsError::CharacterOverlap) => {
                    let pose = self.hull_pose(self.state.feet)?;
                    self.retry_dynamic_overlap(q, pose, |filtered| {
                        self.solve(world, filtered, horizontal, jump)
                    })
                }
                result => result,
            }
        })?;
        self.state = step.state;
        self.support = step.support;
        self.vertical_speed = step.vertical_speed;
        self.step_approach = step.step_approach;
        self.platform_momentum = step.platform_momentum;
        Ok(step.state)
    }

    fn retry_dynamic_overlap<T>(
        &self,
        queries: QueryPipeline<'_>,
        pose: Pose,
        solve: impl FnOnce(QueryPipeline<'_>) -> Result<T, PhysicsError>,
    ) -> Result<T, PhysicsError> {
        // The solver can move a prop through the query-only motor hull between ticks.
        let overlapping = queries
            .intersect_aabb_conservative(self.hull.as_shape().compute_aabb(&pose))
            .filter_map(|(handle, collider)| {
                let body = queries.bodies.get(collider.parent()?)?;
                (body.is_dynamic() && self.penetration(&queries, &pose, collider).is_some())
                    .then_some(handle)
            })
            .collect::<Vec<_>>();
        if overlapping.is_empty() {
            return Err(PhysicsError::CharacterOverlap);
        }
        let inherited = queries.filter.predicate;
        let include = |handle, collider: &Collider| {
            !overlapping.contains(&handle)
                && inherited.is_none_or(|filter| filter(handle, collider))
        };
        let queries = QueryPipeline {
            filter: queries.filter.predicate(&include),
            ..queries
        };
        solve(queries)
    }

    fn solve(
        &self,
        world: &PhysicsWorld3d,
        queries: QueryPipeline<'_>,
        horizontal: Vector,
        jump: bool,
    ) -> Result<SolvedStep, PhysicsError> {
        let dt = world.fixed_dt();
        let initial = self.hull_pose(self.state.feet)?;
        let mut pose = self.recover(queries, initial)?;
        let carried = self.support_delta(world, queries, initial.translation);
        let carry_length = checked_length(carried)?;
        let mut contact = MovementContact::default();

        // The poses already include this tick's platform displacement. Suppress Rapier's
        // kinematic friction so carry comes only from the change in the supporting pose.
        let no_moving_bodies = RigidBodySet::new();
        let movement_queries = QueryPipeline {
            bodies: &no_moving_bodies,
            ..queries
        };
        let carry_delta = if carry_length > CONTACT_EPSILON {
            let axis = carried / carry_length;
            let repaired = (pose.translation - initial.translation)
                .dot(axis)
                .clamp(0.0, carry_length);
            let remaining = axis * (carry_length - repaired);
            let carry_origin = pose.translation;
            (pose, _) =
                self.move_hull(dt, movement_queries, pose, remaining, false, &mut contact)?;
            axis * repaired + (pose.translation - carry_origin)
        } else {
            Vector::ZERO
        };

        let previous_speed = self.vertical_speed + self.platform_momentum.pending_vertical;
        let start_ground = (previous_speed <= 0.0)
            .then(|| self.ground_below(queries, &pose, self.contact_probe()))
            .flatten();
        let started_grounded = start_ground.is_some();
        let jumping =
            started_grounded && jump && self.config.jump_enabled && self.config.jump_speed > 0.0;
        let mut vertical_speed = if jumping {
            self.config.jump_speed
        } else {
            previous_speed - self.config.gravity * dt
        };
        let drifting = if started_grounded {
            Vec2::ZERO
        } else {
            self.platform_momentum.planar
        };
        let mut pending_vertical = 0.0;
        contact.carried_velocity = drifting;
        if jumping
            && self
                .support
                .zip(start_ground)
                .is_some_and(|(support, ground)| support.handle == ground.handle)
        {
            // This tick already applied carry. Inherit the resolved motion starting next tick.
            contact.carried_velocity = Vec2::new(carry_delta.x, carry_delta.z) / dt;
            pending_vertical = carry_delta.y / dt;
        }
        let move_along_ground = started_grounded && !jumping;
        // A combined downward cast can repeatedly hit the floor and discard the planar stride.
        let translation = if move_along_ground {
            horizontal
        } else {
            horizontal + Vector::new(drifting.x, vertical_speed, drifting.y) * dt
        };
        let movement_origin = pose.translation;
        let (moved, step_approach) = self.move_hull(
            dt,
            movement_queries,
            pose,
            translation,
            move_along_ground,
            &mut contact,
        )?;
        let movement_delta = moved.translation - movement_origin;
        pose = self.recover(queries, moved)?;

        if contact.hit_ceiling {
            vertical_speed = vertical_speed.min(0.0);
            pending_vertical = pending_vertical.min(0.0);
        }
        let mut ground = None;
        if !jumping && vertical_speed <= 0.0 {
            let range = if started_grounded {
                self.config.ground_snap.max(self.contact_probe())
            } else {
                self.contact_probe()
            };
            ground = self.ground_below(queries, &pose, range);
            if move_along_ground && ground.is_none() {
                (pose, _) = self.move_hull(
                    dt,
                    movement_queries,
                    pose,
                    Vector::Y * (vertical_speed * dt),
                    false,
                    &mut contact,
                )?;
                pose = self.recover(queries, pose)?;
                ground = self.ground_below(queries, &pose, self.contact_probe());
            }
            if let Some(ground) = ground {
                pose.translation.y -= ground.distance;
                vertical_speed = 0.0;
            }
        }

        let (mut state, support) = self.resolve_state(world, queries, pose, ground);
        state.velocity = (state.feet - self.state.feet) / dt;
        let locomotion_delta = if state.grounded && drifting != Vec2::ZERO {
            // Landing ends the drift. Sample the new ground stride for locomotion transitions.
            self.move_hull(
                dt,
                movement_queries,
                pose,
                horizontal,
                false,
                &mut MovementContact::default(),
            )
            .map_or(Vector::ZERO, |(stride, _)| {
                stride.translation - pose.translation
            })
        } else {
            movement_delta
        };
        state.locomotion_delta = Vec2::new(locomotion_delta.x, locomotion_delta.z);
        state.hit_ceiling = contact.hit_ceiling;
        let step_approach = step_approach.or(self.step_approach).filter(|step| {
            !state.grounded
                && !jumping
                && horizontal.dot(step.axis) > CONTACT_EPSILON
                && (pose.translation - movement_origin).dot(step.axis) > CONTACT_EPSILON
                && self.step_landing_remains_valid(queries, pose, step)
        });
        state.auto_stepping = step_approach.is_some();
        let platform_momentum = if state.grounded {
            PlatformMomentum::default()
        } else {
            PlatformMomentum {
                planar: contact.carried_velocity,
                pending_vertical,
            }
        };
        if !state.feet.is_finite()
            || !state.velocity.is_finite()
            || !vertical_speed.is_finite()
            || !platform_momentum.planar.is_finite()
            || !platform_momentum.pending_vertical.is_finite()
        {
            return Err(PhysicsError::InvalidVelocity);
        }
        Ok(SolvedStep {
            state,
            support,
            vertical_speed,
            step_approach,
            platform_momentum,
        })
    }

    fn hull_pose(&self, feet: Vec3) -> Result<Pose, PhysicsError> {
        let center = feet + Vec3::Y * (self.config.height * 0.5);
        self.checked_pose(to_backend(center))
    }

    fn checked_pose(&self, center: Vector) -> Result<Pose, PhysicsError> {
        let largest_coordinate = center.abs().max_element() + self.config.query_reach();
        if !center.is_finite() || !(largest_coordinate * largest_coordinate).is_finite() {
            return Err(PhysicsError::InvalidPose);
        }
        Ok(Pose::from_translation(center))
    }

    fn contact_probe(&self) -> f32 {
        (self.config.skin * 0.25).max(CONTACT_EPSILON * 10.0)
    }

    fn cast_options(&self, distance: f32) -> ShapeCastOptions {
        ShapeCastOptions {
            max_time_of_impact: distance,
            target_distance: self.config.skin,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: true,
        }
    }

    fn ground_below(&self, queries: QueryPipeline<'_>, pose: &Pose, range: f32) -> Option<Ground> {
        let (handle, hit) = queries.cast_shape(
            pose,
            -Vector::Y,
            self.hull.as_shape(),
            self.cast_options(range),
        )?;
        let normal = from_backend(hit.normal1);
        if !normal.is_finite() || !(0.0..=range).contains(&hit.time_of_impact) {
            return None;
        }
        let min_up = self.config.max_slope_angle.cos() - CONTACT_EPSILON;
        if normal.y < min_up {
            return self.ground_near_contact(queries, pose, range, hit.time_of_impact, min_up);
        }
        Some(Ground {
            handle,
            normal,
            distance: hit.time_of_impact,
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

    fn resolve_state(
        &self,
        world: &PhysicsWorld3d,
        queries: QueryPipeline<'_>,
        pose: Pose,
        ground: Option<Ground>,
    ) -> (MotorState3d, Option<Support>) {
        let mut state = MotorState3d {
            feet: from_backend(pose.translation) - Vec3::Y * (self.config.height * 0.5),
            ..MotorState3d::default()
        };
        let support = ground.and_then(|ground| {
            let (_, body) = world.query_participant(ground.handle)?;
            state.grounded = true;
            state.ground = Some(body);
            state.ground_normal = ground.normal;
            let parent = queries.colliders.get(ground.handle)?.parent()?;
            let rigid_body = queries
                .bodies
                .get(parent)
                .filter(|body| body.is_kinematic())?;
            Some(Support {
                handle: ground.handle,
                body,
                pose: *rigid_body.position(),
            })
        });
        (state, support)
    }

    fn support_delta(
        &self,
        world: &PhysicsWorld3d,
        queries: QueryPipeline<'_>,
        center: Vector,
    ) -> Vector {
        let pose_delta = || {
            let support = self.support?;
            let (_, body) = world.query_participant(support.handle)?;
            let collider = queries.colliders.get(support.handle)?;
            if support.body != body
                || !queries
                    .filter
                    .test(queries.bodies, support.handle, collider)
            {
                return None;
            }
            let new_pose = queries.bodies.get(collider.parent()?)?.position();
            if *new_pose == support.pose {
                return None;
            }
            let feet = center - Vector::Y * (self.config.height * 0.5);
            Some(*new_pose * (support.pose.inverse() * feet) - feet)
        };
        pose_delta().unwrap_or(Vector::ZERO)
    }

    fn move_hull(
        &self,
        dt: f32,
        queries: QueryPipeline<'_>,
        pose: Pose,
        translation: Vector,
        allow_step: bool,
        contact: &mut MovementContact,
    ) -> Result<(Pose, Option<StepApproach>), PhysicsError> {
        let length = checked_length(translation)?;
        if length <= CONTACT_EPSILON {
            return Ok((pose, None));
        }
        self.checked_pose(pose.translation + translation)?;
        let config = self.config;
        let controller = KinematicCharacterController {
            offset: CharacterLength::Absolute(config.skin),
            max_slope_climb_angle: config.max_slope_angle,
            min_slope_slide_angle: config.max_slope_angle,
            snap_to_ground: None,
            normal_nudge_factor: (config.skin * 0.1).min(1.0e-4),
            ..KinematicCharacterController::default()
        };
        let horizontal = Vector::new(translation.x, 0.0, translation.z);
        let step_direction = if allow_step && config.step_height > 0.0 {
            horizontal.try_normalize()
        } else {
            None
        };
        let mut riser = None;
        let mut collision_contact = MovementContact {
            hit_ceiling: false,
            carried_velocity: contact.carried_velocity,
        };
        let movement = controller.move_shape(
            dt,
            &queries,
            self.hull.as_shape(),
            &pose,
            translation,
            |collision| {
                let normal = collision.hit.normal1;
                collision_contact.hit_ceiling |= normal.y < -0.1
                    && collision.translation_remaining.y > 0.0
                    && collision.translation_remaining.dot(normal) < 0.0;
                if collision_contact.carried_velocity != Vec2::ZERO
                    && normal.y.abs() < config.max_slope_angle.cos()
                    && collision.translation_remaining.dot(normal) < -CONTACT_EPSILON
                    && let Some(axis) = Vec2::new(normal.x, normal.z).try_normalize()
                {
                    let into_surface = collision_contact.carried_velocity.dot(axis).min(0.0);
                    collision_contact.carried_velocity -= axis * into_surface;
                }
                if riser.is_none()
                    && normal.y >= -CONTACT_EPSILON
                    && normal.y < config.max_slope_angle.cos()
                    && step_direction.is_some_and(|axis| axis.dot(normal) < -CONTACT_EPSILON)
                {
                    riser = Some(collision.character_pos);
                }
            },
        );
        if let (Some(riser), Some(axis)) = (riser, step_direction) {
            let traveled = (riser.translation - pose.translation).dot(axis);
            let distance = horizontal.length() - traveled;
            if let Some((stepped, approach)) = self.try_step(queries, riser, axis, distance) {
                return Ok((self.checked_pose(stepped.translation)?, Some(approach)));
            }
        }
        contact.hit_ceiling |= collision_contact.hit_ceiling;
        contact.carried_velocity = collision_contact.carried_velocity;
        Ok((
            self.checked_pose(pose.translation + movement.translation)?,
            None,
        ))
    }

    fn try_step(
        &self,
        queries: QueryPipeline<'_>,
        riser: Pose,
        axis: Vector,
        distance: f32,
    ) -> Option<(Pose, StepApproach)> {
        if distance <= CONTACT_EPSILON {
            return None;
        }
        let shape = self.hull.as_shape();
        let sweep = |pose: &Pose, direction, length| {
            queries
                .cast_shape(pose, direction, shape, self.cast_options(length))
                .map(|(_, hit)| hit.time_of_impact)
        };
        let lift = self.config.step_height;
        let raise = sweep(&riser, Vector::Y, lift).unwrap_or(lift);
        let raised = Pose::from_translation(riser.translation + Vector::Y * raise);
        let reach = distance
            .max(self.config.planar_extent(axis) + self.config.step_min_width + self.config.skin);
        if raise <= CONTACT_EPSILON || sweep(&raised, axis, reach).is_some() {
            return None;
        }
        let ahead = Pose::from_translation(raised.translation + axis * reach);
        let landing = self.ground_below(queries, &ahead, raise)?;
        let rise = raise - landing.distance;
        if rise <= CONTACT_EPSILON {
            return None;
        }
        let rise = (rise + self.contact_probe()).min(raise);
        let raised = Pose::from_translation(riser.translation + Vector::Y * rise);
        if sweep(&raised, axis, distance).is_some() {
            return None;
        }
        Some((
            Pose::from_translation(raised.translation + axis * distance),
            StepApproach {
                riser: riser.translation,
                axis,
                landing_probe: ahead,
                max_drop: raise,
                landing: landing.handle,
            },
        ))
    }

    fn step_landing_remains_valid(
        &self,
        queries: QueryPipeline<'_>,
        pose: Pose,
        step: &StepApproach,
    ) -> bool {
        let offset = pose.translation - step.riser;
        let planar_offset = Vector::new(offset.x, 0.0, offset.z);
        let progress = planar_offset.dot(step.axis);
        let lateral = planar_offset - step.axis * progress;
        let reach = (step.landing_probe.translation - step.riser).dot(step.axis);
        if !(0.0..=reach + CONTACT_EPSILON).contains(&progress)
            || lateral.length_squared() > self.config.skin.powi(2)
            || pose.translation.y < step.riser.y - CONTACT_EPSILON
            || pose.translation.y > step.landing_probe.translation.y + CONTACT_EPSILON
        {
            return false;
        }
        let probe = Pose::from_translation(step.landing_probe.translation + lateral);
        self.ground_below(queries, &probe, step.max_drop)
            .is_some_and(|ground| {
                ground.handle == step.landing && step.max_drop - ground.distance > CONTACT_EPSILON
            })
    }

    fn recover(&self, queries: QueryPipeline<'_>, mut pose: Pose) -> Result<Pose, PhysicsError> {
        let mut budget = self.config.height * 0.25;
        for _ in 0..6 {
            let Some((normal, depth)) = self.deepest_overlap(queries, &pose) else {
                return Ok(pose);
            };
            let push = (depth + self.config.skin).min(budget);
            pose = self.checked_pose(pose.translation + normal * push)?;
            budget -= push;
            if budget <= 0.0 {
                break;
            }
        }
        if self.deepest_overlap(queries, &pose).is_some() {
            return Err(PhysicsError::CharacterOverlap);
        }
        Ok(pose)
    }

    fn deepest_overlap(&self, queries: QueryPipeline<'_>, pose: &Pose) -> Option<(Vector, f32)> {
        let aabb = self
            .hull
            .as_shape()
            .compute_aabb(pose)
            .loosened(self.config.skin);
        queries
            .intersect_aabb_conservative(aabb)
            .filter_map(|(_, collider)| {
                self.penetration(&queries, pose, collider)
                    .map(|hit| (collider.user_data, hit))
            })
            .min_by(|(a_id, a), (b_id, b)| a.dist.total_cmp(&b.dist).then_with(|| a_id.cmp(b_id)))
            .map(|(_, hit)| (-hit.normal1, -hit.dist))
    }

    fn penetration(
        &self,
        queries: &QueryPipeline<'_>,
        pose: &Pose,
        collider: &Collider,
    ) -> Option<Contact> {
        let relative = pose.inv_mul(collider.position());
        let contact = queries
            .dispatcher
            .contact(&relative, self.hull.as_shape(), collider.shape(), 0.0)
            .ok()??;
        (contact.dist < -CONTACT_EPSILON).then_some(contact)
    }
}

fn checked_length(value: Vector) -> Result<f32, PhysicsError> {
    let length = value.length();
    if length.is_finite() {
        Ok(length)
    } else {
        Err(PhysicsError::InvalidVelocity)
    }
}
