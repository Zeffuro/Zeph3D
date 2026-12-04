use crate::physics_2d::PhysicsScene2d;

#[derive(Default)]
pub(crate) struct PrefabPhysics {
    pub(crate) has_planar: bool,
    pub(crate) has_spatial: bool,
    pub(crate) has_bone_triggers: bool,
    planar_sensors: bool,
    planar_dynamics: bool,
}

impl PrefabPhysics {
    pub(crate) fn has_planar_events(&self, scene: &PhysicsScene2d) -> bool {
        (self.planar_sensors || scene.has_sensors())
            && (self.planar_dynamics || scene.has_movement())
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
use {
    crate::{
        CollisionLayer, Entity, EntityScene, Scene,
        character::CharacterScene,
        components::{
            BONE_TRIGGER_3D_ID, BOX_COLLIDER_2D_ID, BOX_COLLIDER_3D_ID, CIRCLE_COLLIDER_2D_ID,
            RIGID_BODY_2D_ID, RIGID_BODY_3D_ID, SHARED_VISUAL_ID, VISUAL_OFFSET_ID, VISUAL_YAW_ID,
        },
        entity_scene::world_matrix,
        physics_2d::SpawnBody2d,
        physics_3d::{SpawnBoneTrigger3d, SpawnRigidBody3d, StandalonePhysics3d, has_dynamic_body},
    },
    anyhow::{Context, Result},
    glam::{Mat4, Vec3},
    std::collections::BTreeMap,
    zeph_gameplay::GameplayValue,
    zeph_scene::EntityId,
};

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) fn allowed_component(entity: &Entity, id: &str) -> bool {
    match id {
        SHARED_VISUAL_ID
        | VISUAL_OFFSET_ID
        | VISUAL_YAW_ID
        | BOX_COLLIDER_2D_ID
        | CIRCLE_COLLIDER_2D_ID => true,
        RIGID_BODY_2D_ID => entity.components.collider_2d().is_some(),
        RIGID_BODY_3D_ID | BOX_COLLIDER_3D_ID => has_dynamic_body(entity),
        BONE_TRIGGER_3D_ID => entity.components.bone_trigger_3d().is_some(),
        _ => false,
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
struct Member<Body> {
    index: usize,
    body: Body,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl<Body> Member<Body> {
    fn bind(&self, instance: u64, entities: &[EntityId]) -> (EntityId, String, &Body) {
        (
            entities[self.index],
            format!("runtime/{instance}/{}", self.index),
            &self.body,
        )
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
#[derive(Default)]
pub(super) struct PhysicsRecipe {
    planar: Vec<Member<SpawnBody2d>>,
    spatial: Vec<Member<SpawnRigidBody3d>>,
    bones: Vec<Member<SpawnBoneTrigger3d>>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl PhysicsRecipe {
    pub(super) fn prepare(
        scene: &EntityScene,
        definition: &Scene,
        layers: &[CollisionLayer],
        values: &BTreeMap<String, GameplayValue>,
    ) -> Result<Option<Self>> {
        if !scene.has_physics_2d()
            && !scene.entities.iter().any(has_dynamic_body)
            && scene.bone_triggers_3d().next().is_none()
        {
            return Ok(None);
        }
        definition.validate_physics_2d(scene)?;
        let (ordered, parents) = scene.layout()?;
        let mut world = vec![Mat4::IDENTITY; ordered.len()];
        let mut recipe = Self::default();
        for (index, entity_index) in ordered.into_iter().enumerate() {
            let entity = &scene.entities[entity_index];
            let parent = parents[entity_index].map(|index| world[index]);
            world[entity_index] = world_matrix(entity, parent)?;
            if let Some(body) = SpawnBody2d::new(entity, world[entity_index], parent)? {
                recipe.planar.push(Member { index, body });
            }
            if let Some(rigid) = entity.components.rigid_body_3d() {
                recipe.spatial.push(Member {
                    index,
                    body: SpawnRigidBody3d::new(
                        entity.transform.local(),
                        parent,
                        rigid.gravity_scale,
                    )?,
                });
            }
            if let Some(trigger) = entity.components.bone_trigger_3d() {
                let membership = trigger
                    .resolve_membership(layers)
                    .with_context(|| format!("membership for Bone Trigger 3D {:?}", entity.name))?;
                crate::character::validate_trigger_connections(&trigger.connections, values)
                    .with_context(|| {
                        format!("connections for Bone Trigger 3D {:?}", entity.name)
                    })?;
                if trigger.joint.is_some() {
                    recipe.bones.push(Member {
                        index,
                        body: SpawnBoneTrigger3d {
                            membership,
                            connections: trigger.connections.clone(),
                        },
                    });
                }
            }
        }
        Ok(
            (!recipe.planar.is_empty() || !recipe.spatial.is_empty() || !recipe.bones.is_empty())
                .then_some(recipe),
        )
    }

    pub(super) fn enroll(
        &self,
        instance: u64,
        position: Vec3,
        entities: &[EntityId],
        planar: Option<&mut PhysicsScene2d>,
        character: Option<&mut CharacterScene>,
        spatial: Option<&mut StandalonePhysics3d>,
    ) -> Result<()> {
        if !self.planar.is_empty() {
            let nodes = self.planar.iter().map(|member| {
                let (entity, name, body) = member.bind(instance, entities);
                (entity, name, position, *body)
            });
            planar
                .context("missing spawned XY physics world")?
                .register_spawned(nodes)?;
        }
        if self.spatial.is_empty() && self.bones.is_empty() {
            return Ok(());
        }
        let bodies = self.spatial.iter().map(|member| {
            let (entity, name, body) = member.bind(instance, entities);
            (entity, name, *body)
        });
        let bones = self
            .bones
            .iter()
            .map(|member| member.bind(instance, entities));
        if let Some(character) = character {
            character.register_spawned_bodies(position, bodies)?;
            character.register_spawned_bone_triggers(bones)?;
        } else {
            let spatial = spatial.context("missing spawned 3D physics world")?;
            spatial.register_spawned_bodies(position, bodies)?;
            spatial.register_spawned_bone_triggers(bones)?;
        }
        Ok(())
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl PrefabPhysics {
    pub(super) fn register(&mut self, recipe: &PhysicsRecipe) {
        self.has_planar |= !recipe.planar.is_empty();
        self.has_spatial |= !recipe.spatial.is_empty() || !recipe.bones.is_empty();
        self.has_bone_triggers |= !recipe.bones.is_empty();
        self.planar_sensors |= recipe.planar.iter().any(|entry| entry.body.is_sensor());
        self.planar_dynamics |= recipe.planar.iter().any(|entry| entry.body.is_dynamic());
    }
}
