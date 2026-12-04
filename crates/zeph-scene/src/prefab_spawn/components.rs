use anyhow::{Result, ensure};
use zeph_ecs::{Component, World};

use crate::{EntityId, Pose};

type Install = dyn Fn(&mut World, EntityId, [f32; 3]) -> Result<()> + Send + Sync;

pub struct SpawnedComponent {
    node: usize,
    install: Box<Install>,
}

impl SpawnedComponent {
    pub fn new<T: Component>(
        node: usize,
        create: impl Fn([f32; 3]) -> Result<T> + Send + Sync + 'static,
    ) -> Self {
        Self {
            node,
            install: Box::new(move |world, entity, translation| {
                ensure!(
                    world.get::<T>(entity).is_err(),
                    "prefab node already has this component type"
                );
                world.insert(entity, create(translation)?)?;
                Ok(())
            }),
        }
    }

    pub(super) fn validate(&self, nodes: usize) -> Result<()> {
        ensure!(self.node < nodes, "invalid prefab component member");
        Ok(())
    }

    pub(super) fn attach(
        &self,
        world: &mut World,
        entity: impl FnOnce(usize) -> EntityId,
    ) -> Result<()> {
        let entity = entity(self.node);
        let translation = world.get::<Pose>(entity)?.current.translation.to_array();
        (self.install)(world, entity, translation)
    }
}
