use glam::{Vec2, Vec3};
use rapier::control::{CharacterLength, KinematicCharacterController};
use rapier::math::{Pose, Vector};
use rapier::parry::bounding_volume::BoundingVolume;
use rapier::parry::query::ShapeCastOptions;
use rapier::parry::shape::{Capsule, Shape};
use rapier::pipeline::QueryPipeline;
use rapier::prelude::{ColliderHandle, RigidBodySet};
use serde::{Deserialize, Serialize};

use super::{PhysicsWorld3d, from_backend, rapier, to_backend};
use crate::{BodyHandle, PhysicsError};

const CONTACT_EPSILON: f32 = 1.0e-5;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MotorConfig3d {
    pub radius: f32,
    /// Full height of the upright capsule, including its rounded ends.
    pub height: f32,
    pub speed: f32,
    pub jump_speed: f32,
    /// Downward acceleration in world units per second squared.
    pub gravity: f32,
    /// Maximum walkable incline in radians.
    pub max_slope_angle: f32,
    /// Maximum automatic rise. Zero disables stair stepping.
    pub step_height: f32,
    /// Additional horizontal room to check past the front of a step.
    pub step_min_width: f32,
    pub ground_snap: f32,
    pub skin: f32,
    #[serde(skip_serializing_if = "is_full_collision_mask")]
    pub collision_mask: u32,
}

fn is_full_collision_mask(mask: &u32) -> bool {
    *mask == u32::MAX
}

impl Default for MotorConfig3d {
    fn default() -> Self {
        Self {
            radius: 0.35,
            height: 1.7,
            speed: 5.0,
            jump_speed: 6.0,
            gravity: 19.62,
            max_slope_angle: std::f32::consts::FRAC_PI_4,
            step_height: 0.32,
            step_min_width: 0.2,
            ground_snap: 0.18,
            skin: 0.02,
            collision_mask: u32::MAX,
        }
    }
}

impl MotorConfig3d {
    pub fn validate(self) -> Result<(), PhysicsError> {
        let distances = [
            self.radius,
            self.height,
            self.speed,
            self.jump_speed,
            self.gravity,
            self.step_height,
            self.step_min_width,
            self.ground_snap,
            self.skin,
        ];
        if distances
            .into_iter()
            .any(|value| value < 0.0 || !(value * value).is_finite())
            || !self.query_reach().powi(2).is_finite()
            || self.radius <= self.skin
            || self.height * 0.5 < self.radius
            || self.skin < CONTACT_EPSILON
            || !(0.0..std::f32::consts::FRAC_PI_2).contains(&self.max_slope_angle)
        {
            return Err(PhysicsError::InvalidMotorConfig);
        }
        Ok(())
    }

    fn query_reach(self) -> f32 {
        self.height + self.ground_snap + self.step_height + self.step_min_width
    }
}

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
    pub grounded: bool,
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
enum HorizontalMovement {
    Intent(Vec3),
    RootMotion(Vec2),
}

/// A Y-up capsule driven by intent and physics queries at the world's fixed rate.
pub struct CharacterMotor3d {
    config: MotorConfig3d,
    capsule: Capsule,
    state: MotorState3d,
    vertical_speed: f32,
    support: Option<Support>,
}

impl CharacterMotor3d {
    pub fn new(config: MotorConfig3d, feet: Vec3) -> Result<Self, PhysicsError> {
        config.validate()?;
        let motor = Self {
            config,
            capsule: Capsule::new_y(config.height * 0.5 - config.radius, config.radius),
            state: MotorState3d {
                feet,
                ..MotorState3d::default()
            },
            vertical_speed: 0.0,
            support: None,
        };
        motor.capsule_pose(feet)?;
        Ok(motor)
    }

    pub fn state(&self) -> MotorState3d {
        self.state
    }

    /// Visit sensor shapes that overlap the current capsule within the supplied layer mask.
    pub fn visit_sensor_overlaps(
        &self,
        world: &PhysicsWorld3d,
        mask: u32,
        mut visit: impl FnMut(BodyHandle),
    ) -> Result<(), PhysicsError> {
        let pose = self.capsule_pose(self.state.feet)?;
        world.with_sensor_queries(mask, |queries| {
            for (handle, _) in queries.intersect_shape(pose, &self.capsule) {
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
        let pose = self.capsule_pose(feet)?;
        let (state, support) = world.with_queries(self.config.collision_mask, |queries| {
            let pose = self.recover(queries, pose)?;
            let ground = self.ground_below(queries, &pose, self.contact_probe());
            Ok(self.resolve_state(world, queries, pose, ground))
        })?;
        self.state = state;
        self.support = support;
        self.vertical_speed = 0.0;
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
        self.step_displacement(world, HorizontalMovement::Intent(displacement), intent.jump)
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
        self.step_displacement(world, HorizontalMovement::RootMotion(displacement), jump)
    }

    fn step_displacement(
        &mut self,
        world: &PhysicsWorld3d,
        horizontal: HorizontalMovement,
        jump: bool,
    ) -> Result<MotorState3d, PhysicsError> {
        let (state, support, vertical_speed) = world
            .with_queries(self.config.collision_mask, |q| {
                self.solve(world, q, horizontal, jump)
            })?;
        self.state = state;
        self.support = support;
        self.vertical_speed = vertical_speed;
        Ok(state)
    }

    fn solve(
        &self,
        world: &PhysicsWorld3d,
        queries: QueryPipeline<'_>,
        horizontal: HorizontalMovement,
        jump: bool,
    ) -> Result<(MotorState3d, Option<Support>, f32), PhysicsError> {
        let dt = world.fixed_dt();
        let initial = self.capsule_pose(self.state.feet)?;
        let mut pose = self.recover(queries, initial)?;
        let carried = self.support_delta(world, queries, initial.translation);
        let carry_length = checked_length(carried)?;
        let mut hit_ceiling = false;

        // The poses already include this tick's platform displacement. Suppress Rapier's
        // kinematic friction so carry comes only from the change in the supporting pose.
        let no_moving_bodies = RigidBodySet::new();
        let movement_queries = QueryPipeline {
            bodies: &no_moving_bodies,
            ..queries
        };
        if carry_length > CONTACT_EPSILON {
            let axis = carried / carry_length;
            let repaired = (pose.translation - initial.translation).dot(axis).max(0.0);
            let remaining = axis * (carry_length - repaired).max(0.0);
            pose = self.move_capsule(
                dt,
                movement_queries,
                pose,
                remaining,
                false,
                &mut hit_ceiling,
            )?;
        }

        let started_grounded = self.vertical_speed <= 0.0
            && self
                .ground_below(queries, &pose, self.contact_probe())
                .is_some();
        let jumping = started_grounded && jump && self.config.jump_speed > 0.0;
        let mut vertical_speed = if jumping {
            self.config.jump_speed
        } else {
            self.vertical_speed - self.config.gravity * dt
        };
        let snap_after_root_motion =
            matches!(horizontal, HorizontalMovement::RootMotion(_)) && started_grounded && !jumping;
        let horizontal = match horizontal {
            HorizontalMovement::Intent(displacement) => displacement,
            HorizontalMovement::RootMotion(displacement) => {
                Vec3::new(displacement.x, 0.0, displacement.y)
            }
        };
        // A combined downward cast can repeatedly hit the floor and discard the planar stride.
        let translation = if snap_after_root_motion {
            horizontal
        } else {
            horizontal + Vec3::Y * (vertical_speed * dt)
        };
        pose = self.move_capsule(
            dt,
            movement_queries,
            pose,
            to_backend(translation),
            started_grounded && !jumping,
            &mut hit_ceiling,
        )?;
        pose = self.recover(queries, pose)?;

        if hit_ceiling && vertical_speed > 0.0 {
            vertical_speed = 0.0;
        }
        let mut ground = None;
        if !jumping && vertical_speed <= 0.0 {
            let range = if started_grounded {
                self.config.ground_snap.max(self.contact_probe())
            } else {
                self.contact_probe()
            };
            ground = self.ground_below(queries, &pose, range);
            if snap_after_root_motion && ground.is_none() {
                pose = self.move_capsule(
                    dt,
                    movement_queries,
                    pose,
                    Vector::Y * (vertical_speed * dt),
                    false,
                    &mut hit_ceiling,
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
        state.hit_ceiling = hit_ceiling;
        if !state.feet.is_finite() || !state.velocity.is_finite() || !vertical_speed.is_finite() {
            return Err(PhysicsError::InvalidVelocity);
        }
        Ok((state, support, vertical_speed))
    }

    fn capsule_pose(&self, feet: Vec3) -> Result<Pose, PhysicsError> {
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
        let (handle, hit) =
            queries.cast_shape(pose, -Vector::Y, &self.capsule, self.cast_options(range))?;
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
        let mut aabb = self.capsule.compute_aabb(pose).loosened(self.config.skin);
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
                        &self.capsule,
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

    fn move_capsule(
        &self,
        dt: f32,
        queries: QueryPipeline<'_>,
        pose: Pose,
        translation: Vector,
        allow_step: bool,
        hit_ceiling: &mut bool,
    ) -> Result<Pose, PhysicsError> {
        let length = checked_length(translation)?;
        if length <= CONTACT_EPSILON {
            return Ok(pose);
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
        let mut ceiling = false;
        let movement = controller.move_shape(
            dt,
            &queries,
            &self.capsule,
            &pose,
            translation,
            |collision| {
                let normal = collision.hit.normal1;
                ceiling |= normal.y < -0.1
                    && collision.translation_remaining.y > 0.0
                    && collision.translation_remaining.dot(normal) < 0.0;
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
            if let Some(stepped) = self.try_step(queries, riser, axis, distance) {
                return self.checked_pose(stepped.translation);
            }
        }
        *hit_ceiling |= ceiling;
        self.checked_pose(pose.translation + movement.translation)
    }

    fn try_step(
        &self,
        queries: QueryPipeline<'_>,
        riser: Pose,
        axis: Vector,
        distance: f32,
    ) -> Option<Pose> {
        if distance <= CONTACT_EPSILON {
            return None;
        }
        let sweep = |pose: &Pose, direction, length| {
            queries
                .cast_shape(pose, direction, &self.capsule, self.cast_options(length))
                .map(|(_, hit)| hit.time_of_impact)
        };
        let lift = self.config.step_height;
        let raise = sweep(&riser, Vector::Y, lift).unwrap_or(lift);
        let raised = Pose::from_translation(riser.translation + Vector::Y * raise);
        let reach =
            distance.max(self.config.radius + self.config.step_min_width + self.config.skin);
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
        Some(Pose::from_translation(raised.translation + axis * distance))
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
        let aabb = self.capsule.compute_aabb(pose).loosened(self.config.skin);
        queries
            .intersect_aabb_conservative(aabb)
            .filter_map(|(_, collider)| {
                let relative = pose.inv_mul(collider.position());
                let contact = queries
                    .dispatcher
                    .contact(&relative, &self.capsule, collider.shape(), 0.0)
                    .ok()??;
                (contact.dist < -CONTACT_EPSILON).then_some((collider.user_data, contact))
            })
            .min_by(|(a_id, a), (b_id, b)| a.dist.total_cmp(&b.dist).then_with(|| a_id.cmp(b_id)))
            .map(|(_, hit)| (-hit.normal1, -hit.dist))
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
