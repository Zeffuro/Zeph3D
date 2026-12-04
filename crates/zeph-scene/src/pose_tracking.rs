use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use zeph_ecs::{Component, EntityId, World};
use zeph_schedule::{Access, Resources};

use super::{Extraction, LocalTransform, Pose, Runtime};

type RigidPose = (Vec3, Quat);
type WorldPose = (Mat4, Quat);
pub(super) type FixedPositionObserver = Box<dyn Fn(&World, &mut Resources, u64) + Send + Sync>;
type PositionSample<'a, T> = (EntityId, &'a T, Option<Vec3>);

impl Runtime {
    pub fn fixed_rigid_transform(&self, id: EntityId) -> Option<RigidPose> {
        self.fixed_world_transform(id).map(rigid_pose)
    }

    pub fn fixed_world_transform(&self, id: EntityId) -> Option<WorldPose> {
        let extraction = self.resources.get::<Extraction>()?;
        compose_transform(ancestors(&extraction, id)?, |id| {
            Some(self.world.get::<Pose>(id).ok()?.current)
        })
    }

    pub fn fixed_visual_transform(&self, id: EntityId) -> Option<Mat4> {
        let (transform, _) = self.fixed_world_transform(id)?;
        let extraction = self.resources.get::<Extraction>()?;
        let node = &extraction.nodes[*extraction.indices.get(&id)?];
        node.visual.map(|_| node.visual_transform(transform))
    }

    pub fn track_fixed_poses<T: Component>(
        &mut self,
        name: &'static str,
        state: T,
        entities: impl IntoIterator<Item = EntityId>,
        sample: impl Fn(&mut T, &mut dyn FnMut(EntityId) -> Option<RigidPose>) + Send + Sync + 'static,
    ) {
        self.track_fixed_world_poses(name, state, entities, move |state, read| {
            sample(state, &mut |id| read(id).map(rigid_pose));
        });
    }

    pub fn track_fixed_world_poses<T: Component>(
        &mut self,
        name: &'static str,
        state: T,
        entities: impl IntoIterator<Item = EntityId>,
        sample: impl Fn(&mut T, &mut dyn FnMut(EntityId) -> Option<WorldPose>) + Send + Sync + 'static,
    ) {
        let paths: HashMap<_, Vec<_>> = {
            let extraction = self
                .resources
                .get::<Extraction>()
                .expect("extraction resource");
            entities
                .into_iter()
                .filter_map(|entity| Some((entity, ancestors(&extraction, entity)?.collect())))
                .collect()
        };
        self.resources.insert(state);
        self.add_fixed_system(
            name,
            Access::new().read::<Pose>().write_resource::<T>(),
            move |context| {
                let mut state = context.resources.get_mut::<T>()?;
                sample(&mut state, &mut |id| {
                    compose_transform(paths.get(&id)?.iter().copied(), |id| {
                        Some(context.components.get::<Pose>(id).ok()?.current)
                    })
                });
                Ok(())
            },
        );
    }

    pub fn fixed_pose_state<T: Component>(&self) -> Option<impl std::ops::Deref<Target = T> + '_> {
        self.resources.get::<T>()
    }

    /// Sample visible component positions at startup and after each fixed structural commit.
    pub fn track_fixed_component_positions<T: Component, State: Component>(
        &mut self,
        state: State,
        sample: fn(&mut State, u64, &mut dyn Iterator<Item = PositionSample<'_, T>>),
    ) {
        self.resources.insert(state);
        let observe = move |world: &World, resources: &mut Resources, tick| {
            resources
                .with_pair_mut(|extraction: &mut Extraction, state: &mut State| {
                    let mut components = world.query::<T>();
                    let mut positions = components.iter().map(|(id, component)| {
                        (id, component, visible_position(world, extraction, id))
                    });
                    sample(state, tick, &mut positions);
                })
                .expect("installed position observer state");
        };
        observe(&self.world, &mut self.resources, 0);
        self.fixed_position_observers.push(Box::new(observe));
    }
}

fn visible_position(world: &World, extraction: &Extraction, id: EntityId) -> Option<Vec3> {
    let mut node = *extraction.indices.get(&id)?;
    let mut position = Vec3::ZERO;
    loop {
        let ancestor = &extraction.nodes[node];
        if !ancestor.visible {
            return None;
        }
        let pose = world.get::<Pose>(ancestor.entity).ok()?.current;
        position = pose.rotation * (pose.scale * position) + pose.translation;
        match ancestor.parent {
            Some(parent) => node = parent,
            None => return Some(position),
        }
    }
}

fn rigid_pose((transform, rotation): WorldPose) -> RigidPose {
    (transform.w_axis.truncate(), rotation)
}

fn compose_transform(
    ancestors: impl Iterator<Item = EntityId>,
    mut pose: impl FnMut(EntityId) -> Option<LocalTransform>,
) -> Option<WorldPose> {
    let mut transform = Mat4::IDENTITY;
    let mut rotation = Quat::IDENTITY;
    for ancestor in ancestors {
        let pose = pose(ancestor)?;
        transform =
            Mat4::from_scale_rotation_translation(pose.scale, pose.rotation, pose.translation)
                * transform;
        rotation = pose.rotation * rotation;
    }
    Some((transform, rotation.normalize()))
}
fn ancestors(
    extraction: &Extraction,
    entity: EntityId,
) -> Option<impl Iterator<Item = EntityId> + '_> {
    let first = *extraction.indices.get(&entity)?;
    Some(
        std::iter::successors(Some(first), |&index| extraction.nodes[index].parent)
            .map(|index| extraction.nodes[index].entity),
    )
}
