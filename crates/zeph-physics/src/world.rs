use std::collections::BTreeMap;
use std::sync::Mutex;

use super::rapier::dynamics::{SoftBodySet, SoftBodyTearEvent};
use super::rapier::geometry::BroadPhaseBvh;
use super::rapier::math::Pose;
use super::rapier::parry::query::RayIntersection;
use super::rapier::pipeline::{PhysicsWorld as Backend, QueryPipeline};
use super::rapier::prelude::{
    ActiveEvents, Collider, ColliderBuilder, ColliderHandle, ColliderSet, CollisionEvent,
    ContactPair, EventHandler, GenericJoint, GenericJointBuilder, Group, ImpulseJointHandle,
    InteractionGroups, InteractionTestMode, JointAxesMask, JointAxis, QueryFilter, Ray,
    RigidBodyBuilder, RigidBodyHandle, RigidBodySet,
};
use super::{BodyDesc, BodyState, Hinge, RayHit, Rotation, Shape, VecN};
use crate::constraints::{FixedDesc, JointFrame, SliderDesc};
use crate::{
    BodyHandle, BodyKind, CollisionLayers, ContactEvent, ContactKind, Identity, JointHandle,
    PhysicsError, RayFilter, ShapeHandle, next_world,
};

/// A fixed-step rigid body simulation. Handles and contact events are local to the world.
pub struct PhysicsWorld {
    id: u64,
    next_serial: u64,
    pub(super) backend: Backend,
    query_dirty: bool,
    collector: EventCollector,
    contacts: BTreeMap<[ShapeHandle; 2], [BodyHandle; 2]>,
    events: Vec<ContactEvent>,
}

impl PhysicsWorld {
    pub fn new(gravity: VecN, fixed_dt: f32) -> Result<Self, PhysicsError> {
        if !fixed_dt.is_finite() || fixed_dt <= 0.0 || !fixed_dt.recip().is_finite() {
            return Err(PhysicsError::InvalidStep);
        }
        if !gravity.is_finite() {
            return Err(PhysicsError::InvalidGravity);
        }
        let mut backend = Backend {
            gravity: super::to_backend(gravity),
            ..Backend::default()
        };
        backend.integration_parameters.dt = fixed_dt;
        Ok(Self {
            id: next_world(),
            next_serial: 1,
            backend,
            query_dirty: false,
            collector: EventCollector::default(),
            contacts: BTreeMap::new(),
            events: Vec::new(),
        })
    }

    pub fn fixed_dt(&self) -> f32 {
        self.backend.integration_parameters.dt
    }

    pub fn insert_body(&mut self, desc: BodyDesc) -> Result<BodyHandle, PhysicsError> {
        let pose = super::pose(desc.position, desc.rotation)?;
        if !desc.linear_velocity.is_finite() {
            return Err(PhysicsError::InvalidVelocity);
        }
        let builder = match desc.kind {
            BodyKind::Static => RigidBodyBuilder::fixed(),
            BodyKind::Dynamic => RigidBodyBuilder::dynamic(),
            BodyKind::Kinematic => RigidBodyBuilder::kinematic_velocity_based(),
        };
        let serial = self.next_serial();
        let mut builder = builder.pose(pose).user_data(serial.into());
        if desc.kind != BodyKind::Static {
            builder = builder.linvel(super::to_backend(desc.linear_velocity));
        }
        let backend = self.backend.insert_body(builder).into_raw_parts();
        Ok(BodyHandle(Identity {
            world: self.id,
            serial,
            backend,
        }))
    }

    /// Attach a shape centered at its body's origin and aligned with its local axes.
    pub fn insert_shape(
        &mut self,
        body: BodyHandle,
        shape: Shape,
        layers: CollisionLayers,
    ) -> Result<ShapeHandle, PhysicsError> {
        self.insert_shape_with_sensor(body, shape, layers, false)
    }

    pub fn insert_shape_with_sensor(
        &mut self,
        body: BodyHandle,
        shape: Shape,
        layers: CollisionLayers,
        sensor: bool,
    ) -> Result<ShapeHandle, PhysicsError> {
        let parent = self.resolve_body(body)?;
        let builder = super::collider(shape)?.sensor(sensor);
        Ok(self.attach_shape(parent, builder, layers))
    }

    pub(super) fn attach_shape(
        &mut self,
        parent: RigidBodyHandle,
        builder: ColliderBuilder,
        layers: CollisionLayers,
    ) -> ShapeHandle {
        let serial = self.next_serial();
        let shape = builder
            .user_data(serial.into())
            .collision_groups(backend_layers(layers))
            .active_events(ActiveEvents::COLLISION_EVENTS);
        let backend = self
            .backend
            .insert_collider(shape, Some(parent))
            .into_raw_parts();
        self.query_dirty = true;
        ShapeHandle(Identity {
            world: self.id,
            serial,
            backend,
        })
    }

    /// Remove the body, its shapes and its joints. Active contacts end immediately.
    pub fn remove_body(&mut self, body: BodyHandle) -> Result<(), PhysicsError> {
        let handle = self.resolve_body(body)?;
        self.backend.remove_body(handle);
        self.end_contacts(|_, bodies| bodies.contains(&body));
        self.query_dirty = true;
        Ok(())
    }

    /// Remove the shape and end its active contacts immediately.
    pub fn remove_shape(&mut self, shape: ShapeHandle) -> Result<(), PhysicsError> {
        let handle = self.resolve_shape(shape)?;
        self.backend.remove_collider(handle);
        self.end_contacts(|shapes, _| shapes.contains(&shape));
        self.query_dirty = true;
        Ok(())
    }

    /// Constrain two local anchors while preserving rotation about the hinge axis.
    pub fn insert_hinge(
        &mut self,
        bodies: [BodyHandle; 2],
        desc: Hinge,
    ) -> Result<JointHandle, PhysicsError> {
        self.insert_joint(bodies, || super::hinge(desc))
    }

    /// Lock all relative motion between the two supplied frames.
    pub fn insert_fixed(
        &mut self,
        bodies: [BodyHandle; 2],
        desc: FixedDesc<VecN, Rotation>,
    ) -> Result<JointHandle, PhysicsError> {
        self.insert_joint(bodies, || {
            Ok(
                joint_frames(JointAxesMask::LOCKED_FIXED_AXES, desc.local_frames)?
                    .contacts_enabled(desc.contacts_enabled)
                    .build(),
            )
        })
    }

    /// Allow movement along the joint frame's local X axis and lock the other axes.
    pub fn insert_slider(
        &mut self,
        bodies: [BodyHandle; 2],
        desc: SliderDesc<VecN, Rotation>,
    ) -> Result<JointHandle, PhysicsError> {
        self.insert_joint(bodies, || {
            let mut builder =
                joint_frames(JointAxesMask::LOCKED_PRISMATIC_AXES, desc.local_frames)?
                    .contacts_enabled(desc.contacts_enabled);
            if let Some([min, max]) = desc.limits {
                if !min.is_finite() || !max.is_finite() || min > max {
                    return Err(PhysicsError::InvalidJoint);
                }
                builder = builder.limits(JointAxis::LinX, [min, max]);
            }
            Ok(builder.build())
        })
    }

    fn insert_joint(
        &mut self,
        bodies: [BodyHandle; 2],
        build: impl FnOnce() -> Result<GenericJoint, PhysicsError>,
    ) -> Result<JointHandle, PhysicsError> {
        let first = self.resolve_body(bodies[0])?;
        let second = self.resolve_body(bodies[1])?;
        if first == second {
            return Err(PhysicsError::InvalidJoint);
        }
        let mut joint = build()?;
        let serial = self.next_serial();
        joint.user_data = serial.into();
        let backend = self
            .backend
            .insert_impulse_joint(first, second, joint)
            .into_raw_parts();
        Ok(JointHandle(Identity {
            world: self.id,
            serial,
            backend,
        }))
    }

    pub fn remove_joint(&mut self, joint: JointHandle) -> Result<(), PhysicsError> {
        let JointHandle(Identity {
            world,
            serial,
            backend,
        }) = joint;
        if world != self.id {
            return Err(PhysicsError::ForeignJoint(joint));
        }
        let handle = ImpulseJointHandle::from_raw_parts(backend.0, backend.1);
        if !self
            .backend
            .impulse_joints
            .get(handle)
            .is_some_and(|value| value.data.user_data == u128::from(serial))
        {
            return Err(PhysicsError::StaleJoint(joint));
        }
        self.backend.remove_impulse_joint(handle);
        Ok(())
    }

    pub fn body_state(&self, body: BodyHandle) -> Option<BodyState> {
        let handle = self.resolve_body(body).ok()?;
        Some(super::state(&self.backend.bodies[handle]))
    }

    pub fn shape_body(&self, shape: ShapeHandle) -> Option<BodyHandle> {
        let shape = self.resolve_shape(shape).ok()?;
        self.query_participant(shape).map(|(_, body)| body)
    }

    /// Teleport a body and its shapes. Contact changes are reported on the next step.
    pub fn set_body_pose(
        &mut self,
        body: BodyHandle,
        position: VecN,
        rotation: Rotation,
    ) -> Result<(), PhysicsError> {
        let handle = self.resolve_body(body)?;
        let pose = super::pose(position, rotation)?;
        self.set_resolved_body_pose(handle, pose);
        Ok(())
    }

    pub(super) fn set_resolved_body_pose(&mut self, handle: RigidBodyHandle, pose: Pose) {
        self.backend.bodies[handle].set_position(pose, true);
        self.backend
            .bodies
            .propagate_modified_body_positions_to_colliders(&mut self.backend.colliders);
        self.query_dirty = true;
    }

    /// Set velocity for a dynamic or kinematic body. Static bodies remain stationary.
    pub fn set_body_linear_velocity(
        &mut self,
        body: BodyHandle,
        velocity: VecN,
    ) -> Result<(), PhysicsError> {
        let handle = self.resolve_body(body)?;
        if !velocity.is_finite() {
            return Err(PhysicsError::InvalidVelocity);
        }
        self.backend.bodies[handle].set_linvel(super::to_backend(velocity), true);
        Ok(())
    }

    pub fn set_shape_layers(
        &mut self,
        shape: ShapeHandle,
        layers: CollisionLayers,
    ) -> Result<(), PhysicsError> {
        let handle = self.resolve_shape(shape)?;
        self.backend.colliders[handle].set_collision_groups(backend_layers(layers));
        Ok(())
    }

    pub fn set_shape_enabled(
        &mut self,
        shape: ShapeHandle,
        enabled: bool,
    ) -> Result<(), PhysicsError> {
        let handle = self.resolve_shape(shape)?;
        self.backend.colliders[handle].set_enabled(enabled);
        self.query_dirty = true;
        if !enabled {
            self.end_contacts(|shapes, _| shapes.contains(&shape));
        }
        Ok(())
    }

    pub fn set_shape_geometry(
        &mut self,
        shape: ShapeHandle,
        geometry: Shape,
    ) -> Result<(), PhysicsError> {
        let handle = self.resolve_shape(shape)?;
        self.backend.colliders[handle].set_shape(super::collider(geometry)?.shape);
        self.query_dirty = true;
        Ok(())
    }

    pub fn step(&mut self) {
        self.backend.step_with_events(&(), &self.collector);
        self.query_dirty = false;
        let first = self.events.len();
        for event in self.collector.0.get_mut().unwrap().drain(..) {
            let Some(first) = participant(self.id, &self.backend, event.collider1()) else {
                continue;
            };
            let Some(second) = participant(self.id, &self.backend, event.collider2()) else {
                continue;
            };
            let [(a_shape, a_body), (b_shape, b_body)] = if first.0 <= second.0 {
                [first, second]
            } else {
                [second, first]
            };
            let shapes = [a_shape, b_shape];
            let bodies = [a_body, b_body];
            let kind = if event.started() {
                self.contacts.insert(shapes, bodies);
                ContactKind::Started
            } else if self.contacts.remove(&shapes).is_some() {
                ContactKind::Stopped
            } else {
                continue;
            };
            self.events.push(ContactEvent {
                kind,
                shapes,
                bodies,
            });
        }
        self.events[first..].sort_by_key(|event| event.shapes);
    }

    /// Consume contact transitions from completed steps and explicit removals.
    pub fn drain_contact_events(&mut self) -> impl Iterator<Item = ContactEvent> + '_ {
        self.events.drain(..)
    }

    /// Find the closest shape whose membership intersects `mask`.
    /// Distance uses world units regardless of direction length. Starting inside a shape hits at zero.
    pub fn raycast(
        &self,
        origin: VecN,
        direction: VecN,
        max_distance: f32,
        mask: u32,
    ) -> Result<Option<RayHit>, PhysicsError> {
        self.raycast_filtered(
            origin,
            direction,
            max_distance,
            RayFilter {
                mask,
                ..RayFilter::default()
            },
        )
    }

    /// Find a blocking shape, ignoring sensors.
    pub fn raycast_solids(
        &self,
        origin: VecN,
        direction: VecN,
        max_distance: f32,
        mask: u32,
    ) -> Result<Option<RayHit>, PhysicsError> {
        self.raycast_filtered(
            origin,
            direction,
            max_distance,
            RayFilter {
                mask,
                include_sensors: false,
                exclude_body: None,
            },
        )
    }

    pub fn raycast_filtered(
        &self,
        origin: VecN,
        direction: VecN,
        max_distance: f32,
        filter: RayFilter,
    ) -> Result<Option<RayHit>, PhysicsError> {
        let direction =
            query_direction(origin, direction, max_distance).ok_or(PhysicsError::InvalidRay)?;
        let exclude = filter
            .exclude_body
            .map(|body| self.resolve_body(body))
            .transpose()?;
        let ray = Ray::new(super::to_backend(origin), super::to_backend(direction));
        let included = |_: ColliderHandle, shape: &Collider| {
            (filter.include_sensors || !shape.is_sensor())
                && exclude.is_none_or(|body| shape.parent() != Some(body))
                && in_query_mask(shape, filter.mask)
        };
        let hit = if self.query_dirty {
            // Rapier refreshes its broad phase during the fixed step.
            self.backend
                .colliders
                .iter_enabled()
                .filter(|(handle, shape)| included(*handle, shape))
                .filter_map(|(handle, shape)| {
                    shape
                        .shape()
                        .cast_ray_and_get_normal(shape.position(), &ray, max_distance, true)
                        .map(|hit| (handle, hit))
                })
                .min_by(|(_, a), (_, b)| a.time_of_impact.total_cmp(&b.time_of_impact))
        } else {
            self.backend.cast_ray_and_get_normal(
                &ray,
                max_distance,
                true,
                QueryFilter::default().predicate(&included),
            )
        };
        Ok(hit.and_then(|(handle, hit): (_, RayIntersection)| {
            let (shape, body) = self.query_participant(handle)?;
            let distance = hit.time_of_impact;
            Some(RayHit {
                shape,
                body,
                distance,
                position: origin + direction * distance,
                normal: super::from_backend(hit.normal),
            })
        }))
    }

    pub(super) fn query_participant(
        &self,
        shape: ColliderHandle,
    ) -> Option<(ShapeHandle, BodyHandle)> {
        participant(self.id, &self.backend, shape)
    }

    pub(super) fn with_query_filter<T>(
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

    pub(super) fn resolve_body(&self, body: BodyHandle) -> Result<RigidBodyHandle, PhysicsError> {
        let BodyHandle(Identity {
            world,
            serial,
            backend,
        }) = body;
        if world != self.id {
            return Err(PhysicsError::ForeignBody(body));
        }
        let handle = RigidBodyHandle::from_raw_parts(backend.0, backend.1);
        self.backend
            .bodies
            .get(handle)
            .filter(|value| value.user_data == u128::from(serial))
            .map(|_| handle)
            .ok_or(PhysicsError::StaleBody(body))
    }

    pub(super) fn resolve_shape(&self, shape: ShapeHandle) -> Result<ColliderHandle, PhysicsError> {
        let ShapeHandle(Identity {
            world,
            serial,
            backend,
        }) = shape;
        if world != self.id {
            return Err(PhysicsError::ForeignShape(shape));
        }
        let handle = ColliderHandle::from_raw_parts(backend.0, backend.1);
        self.backend
            .colliders
            .get(handle)
            .filter(|value| value.user_data == u128::from(serial))
            .map(|_| handle)
            .ok_or(PhysicsError::StaleShape(shape))
    }

    fn next_serial(&mut self) -> u64 {
        let serial = self.next_serial;
        self.next_serial = serial
            .checked_add(1)
            .expect("physics handle space exhausted");
        serial
    }

    fn end_contacts(&mut self, matches: impl Fn(&[ShapeHandle; 2], &[BodyHandle; 2]) -> bool) {
        self.contacts.retain(|shapes, bodies| {
            if matches(shapes, bodies) {
                self.events.push(ContactEvent {
                    kind: ContactKind::Stopped,
                    shapes: *shapes,
                    bodies: *bodies,
                });
                false
            } else {
                true
            }
        });
    }
}

pub(super) fn query_direction(origin: VecN, direction: VecN, distance: f32) -> Option<VecN> {
    let scale = direction.abs().max_element();
    (origin.is_finite()
        && direction.is_finite()
        && scale > 0.0
        && distance.is_finite()
        && distance >= 0.0)
        .then(|| (direction / scale).normalize())
}

pub(super) fn in_query_mask(shape: &Collider, mask: u32) -> bool {
    shape.is_enabled() && shape.collision_groups().memberships.bits() & mask != 0
}

fn joint_frames(
    locks: JointAxesMask,
    [a, b]: [JointFrame<VecN, Rotation>; 2],
) -> Result<GenericJointBuilder, PhysicsError> {
    let frame = |value: JointFrame<VecN, Rotation>| {
        super::pose(value.anchor, value.orientation).map_err(|_| PhysicsError::InvalidJoint)
    };
    Ok(GenericJointBuilder::new(locks)
        .local_frame1(frame(a)?)
        .local_frame2(frame(b)?))
}

fn participant(
    world: u64,
    backend: &Backend,
    shape: ColliderHandle,
) -> Option<(ShapeHandle, BodyHandle)> {
    let collider = backend.colliders.get(shape)?;
    let body_handle = collider.parent()?;
    let body = backend.bodies.get(body_handle)?;
    Some((
        ShapeHandle(Identity {
            world,
            serial: collider.user_data as u64,
            backend: shape.into_raw_parts(),
        }),
        BodyHandle(Identity {
            world,
            serial: body.user_data as u64,
            backend: body_handle.into_raw_parts(),
        }),
    ))
}

fn backend_layers(layers: CollisionLayers) -> InteractionGroups {
    InteractionGroups::new(
        Group::from_bits_retain(layers.membership),
        Group::from_bits_retain(layers.mask),
        InteractionTestMode::And,
    )
}

#[derive(Default)]
struct EventCollector(Mutex<Vec<CollisionEvent>>);

impl EventHandler for EventCollector {
    fn handle_collision_event(
        &self,
        _: &RigidBodySet,
        _: &ColliderSet,
        event: CollisionEvent,
        _: Option<&ContactPair>,
    ) {
        self.0.lock().unwrap().push(event);
    }

    fn handle_contact_force_event(
        &self,
        _: f32,
        _: &RigidBodySet,
        _: &ColliderSet,
        _: &ContactPair,
        _: f32,
    ) {
    }

    fn handle_soft_body_tear_event(&self, _: &SoftBodySet, _: &SoftBodyTearEvent) {}
}
