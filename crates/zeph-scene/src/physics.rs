use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec3};
use zeph_physics::ContactEvent;
use zeph_schedule::{Access, FIXED_HZ, Phase, SystemContext, SystemError};

use crate::{EntityId, Extraction, Pose, Runtime, Spin};

#[cfg(test)]
mod tests;

pub use zeph_physics::{
    BodyDesc2d, BodyDesc3d, BodyHandle, BodyKind, CollisionLayers, ContactKind, PhysicsWorld2d,
    PhysicsWorld3d, Shape2d, Shape3d,
};

pub const STEP_SECONDS: f32 = 1.0 / FIXED_HZ as f32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SceneContact {
    pub tick: u64,
    pub kind: ContactKind,
    pub entities: [EntityId; 2],
}

enum Simulation {
    TwoD(Box<PhysicsWorld2d>),
    ThreeD(Box<PhysicsWorld3d>),
}

impl Simulation {
    fn pose(&self, body: BodyHandle) -> Option<(Vec3, Quat)> {
        match self {
            Self::TwoD(world) => world.body_state(body).map(|state| {
                (
                    state.position.extend(0.0),
                    Quat::from_rotation_z(state.rotation),
                )
            }),
            Self::ThreeD(world) => world
                .body_state(body)
                .map(|state| (state.position, state.rotation)),
        }
    }
}

struct PhysicsDrive {
    world: Simulation,
    bindings: Vec<(EntityId, BodyHandle)>,
    entity_by_body: HashMap<BodyHandle, EntityId>,
    contacts: Vec<SceneContact>,
}

impl Runtime {
    pub fn bind_physics_2d(
        &mut self,
        world: PhysicsWorld2d,
        bindings: Vec<(EntityId, BodyHandle)>,
    ) -> Result<()> {
        ensure!(
            world.fixed_dt() == STEP_SECONDS,
            "physics world must use the scene fixed step"
        );
        self.bind_physics(Simulation::TwoD(Box::new(world)), bindings)
    }

    pub fn bind_physics_3d(
        &mut self,
        world: PhysicsWorld3d,
        bindings: Vec<(EntityId, BodyHandle)>,
    ) -> Result<()> {
        ensure!(
            world.fixed_dt() == STEP_SECONDS,
            "physics world must use the scene fixed step"
        );
        self.bind_physics(Simulation::ThreeD(Box::new(world)), bindings)
    }

    pub fn with_physics_contacts<T>(&self, read: impl FnOnce(&[SceneContact]) -> T) -> T {
        match self.resources.get::<PhysicsDrive>() {
            Some(drive) => read(&drive.contacts),
            None => read(&[]),
        }
    }

    pub(super) fn clear_frame_contacts(&mut self) {
        if let Some(mut drive) = self.resources.get_mut::<PhysicsDrive>() {
            drive.contacts.clear();
        }
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) fn is_physics_actor(&self, entity: EntityId) -> bool {
        self.resources
            .get::<PhysicsDrive>()
            .is_some_and(|drive| drive.bindings.iter().any(|&(bound, _)| bound == entity))
    }

    fn bind_physics(
        &mut self,
        mut world: Simulation,
        bindings: Vec<(EntityId, BodyHandle)>,
    ) -> Result<()> {
        ensure!(
            self.resources.get::<PhysicsDrive>().is_none(),
            "scene already has a physics world"
        );
        let mut entity_by_body = HashMap::with_capacity(bindings.len());
        let mut seen_entities = HashSet::with_capacity(bindings.len());
        {
            let tree = self
                .resources
                .get::<Extraction>()
                .context("missing scene tree")?;
            for &(entity, body) in &bindings {
                let node = tree
                    .nodes
                    .iter()
                    .find(|node| node.entity == entity)
                    .context("physics entity is outside this scene")?;
                ensure!(
                    node.parent.is_none(),
                    "world-space physics requires a root entity"
                );
                ensure!(
                    self.world.get::<Spin>(entity).is_err(),
                    "physics cannot drive a spinning entity"
                );
                ensure!(
                    !self.is_gameplay_actor(entity),
                    "physics cannot drive the gameplay actor"
                );
                ensure!(
                    !self.is_scripted_actor(entity),
                    "physics cannot drive a scripted actor"
                );
                ensure!(
                    !self.is_plugin_actor(entity),
                    "physics cannot drive a plugin actor"
                );
                #[cfg(feature = "luau")]
                ensure!(
                    !self.has_attached_luau(entity),
                    "physics cannot drive an entity with a Luau attachment"
                );
                #[cfg(feature = "wasm")]
                ensure!(
                    !self.has_attached_wasm(entity),
                    "physics cannot drive an entity with a Rust Script attachment"
                );
                ensure!(
                    seen_entities.insert(entity),
                    "entity has multiple physics bodies"
                );
                ensure!(
                    entity_by_body.insert(body, entity).is_none(),
                    "body drives multiple entities"
                );
                ensure!(
                    world.pose(body).is_some(),
                    "physics body is stale or outside this world"
                );
            }
        }
        self.invalidate_poses();
        for &(entity, body) in &bindings {
            let (position, rotation) = world.pose(body).expect("binding was validated");
            let mut pose = self.world.get_mut::<Pose>(entity)?;
            pose.current.translation = position;
            pose.current.rotation = rotation;
            pose.previous = pose.current;
        }
        match &mut world {
            Simulation::TwoD(world) => drop(world.drain_contact_events()),
            Simulation::ThreeD(world) => drop(world.drain_contact_events()),
        }
        self.resources.insert(PhysicsDrive {
            world,
            bindings,
            entity_by_body,
            contacts: Vec::new(),
        });
        self.schedule.add_system(
            Phase::FixedUpdate,
            "physics",
            Access::new()
                .write::<Pose>()
                .write_resource::<PhysicsDrive>(),
            step,
        );
        Ok(())
    }
}

fn step(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let tick = context.time().tick;
    let mut drive = context.resources.get_mut::<PhysicsDrive>()?;
    let PhysicsDrive {
        world,
        bindings,
        entity_by_body,
        contacts,
    } = &mut *drive;
    let contact = |event: ContactEvent| {
        let entities = [
            *entity_by_body.get(&event.bodies[0])?,
            *entity_by_body.get(&event.bodies[1])?,
        ];
        Some(SceneContact {
            tick,
            kind: event.kind,
            entities,
        })
    };
    match world {
        Simulation::TwoD(world) => {
            world.step();
            contacts.extend(world.drain_contact_events().filter_map(contact));
        }
        Simulation::ThreeD(world) => {
            world.step();
            contacts.extend(world.drain_contact_events().filter_map(contact));
        }
    }
    for &(entity, body) in bindings.iter() {
        let (position, rotation) = world.pose(body).expect("bound body remains in owned world");
        let mut pose = context.components.get_mut::<Pose>(entity)?;
        pose.previous = pose.current;
        pose.current.translation = position;
        pose.current.rotation = rotation;
    }
    Ok(())
}
