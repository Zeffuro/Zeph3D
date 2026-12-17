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

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, time::Duration};

    use super::*;
    use crate::{LocalTransform, Spin, Visual};

    #[test]
    fn dense_pose_samples_follow_entities_across_archetypes_and_visibility() -> anyhow::Result<()> {
        let mut scene = Runtime::default();
        let root = scene.spawn(
            None,
            LocalTransform::default(),
            Some(Spin {
                yaw: 0.3,
                pitch: -0.5,
                yaw_rate: 2.0,
                pitch_rate: 0.6,
            }),
            None,
        )?;
        let mut children = Vec::new();
        for i in 1..=12 {
            let local = LocalTransform {
                translation: Vec3::X * i as f32,
                scale: Vec3::new(1.0, 0.6, 0.5),
                ..Default::default()
            };
            children.push(scene.spawn(Some(root), local, None, Some(Visual::Mesh(i)))?);
        }
        scene.advance(Duration::ZERO)?;
        scene.track_extracted_visual_changes([children[0]])?;
        for &id in children.iter().step_by(3) {
            scene.insert_component(id, 1_u32)?;
        }
        scene.world.get_mut::<Pose>(children[0])?.node_index = 2;
        scene.world.get_mut::<Pose>(children[1])?.node_index = usize::MAX;
        scene
            .world
            .get_mut::<Pose>(children[0])?
            .set_fixed_translation(Vec3::Y)?;
        let timing = scene.advance(Duration::from_millis(25))?;
        assert_eq!(timing.time.interpolation_alpha, 0.5);
        {
            let extraction = scene.resources.get::<Extraction>().unwrap();
            let samples = &extraction.local_samples;
            assert_eq!(samples.len(), 13);
            assert!(samples[0].is_some());
            assert!(samples[1..3].iter().all(Option::is_none));
            assert!(samples[3..].iter().all(Option::is_some));
        }
        let check_draws = |scene: &Runtime| {
            let parent = Mat4::IDENTITY * scene.extracted_local_transform(root).unwrap();
            scene.with_render_world(|world| {
                assert_eq!(world.instances().len(), children.len());
                for (draw, &id) in world.instances().iter().zip(&children) {
                    let expected = parent * scene.extracted_local_transform(id).unwrap();
                    assert_eq!(draw.entity, id);
                    assert_eq!(
                        draw.transform.to_cols_array().map(f32::to_bits),
                        expected.to_cols_array().map(f32::to_bits)
                    );
                }
            });
        };
        check_draws(&scene);
        let mut changes = HashSet::new();
        scene.take_extracted_visual_changes(&mut changes);
        assert_eq!(changes, HashSet::from([children[0]]));
        scene.set_subtree_visible(root, false)?;
        scene.advance(Duration::ZERO)?;
        scene.take_extracted_visual_changes(&mut changes);
        assert_eq!(changes, HashSet::from([children[0]]));
        scene.with_render_world(|world| assert!(world.instances().is_empty()));
        scene.publish_translation(root, Vec3::Z)?;
        scene.set_subtree_visible(root, true)?;
        scene.advance_current_pose(Duration::ZERO)?;
        check_draws(&scene);
        scene.take_extracted_visual_changes(&mut changes);
        assert_eq!(changes, HashSet::from([children[0]]));
        scene.advance_current_pose(Duration::ZERO)?;
        check_draws(&scene);
        scene.take_extracted_visual_changes(&mut changes);
        assert!(changes.is_empty());
        Ok(())
    }

    #[test]
    fn recycled_pose_cannot_supply_a_missing_generation() -> anyhow::Result<()> {
        let mut scene = Runtime::default();
        let stale = scene.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
        for _ in 0..7 {
            scene.spawn(None, LocalTransform::default(), None, None)?;
        }
        scene.advance(Duration::ZERO)?;
        let pose = scene.world.remove::<Pose>(stale)?;
        scene.world.despawn(stale)?;
        let replacement = scene.world.spawn((pose,));
        assert_ne!(replacement, stale);
        let error = scene.advance(Duration::ZERO).unwrap_err();
        assert_eq!(
            error.root_cause().downcast_ref::<zeph_ecs::EntityError>(),
            Some(&zeph_ecs::EntityError::NoSuchEntity(stale))
        );
        Ok(())
    }
}
