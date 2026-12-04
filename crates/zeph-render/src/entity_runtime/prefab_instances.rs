use std::collections::BTreeMap;

use glam::Mat4;
use zeph_scene::{EntityId, Visual};

use super::prefab_physics::PrefabPhysics;

#[cfg(all(test, feature = "luau"))]
mod tests;

#[derive(Default)]
pub(crate) struct PrefabInstances {
    pub(crate) physics: PrefabPhysics,
    pub(crate) uses_animation_input: bool,
    pub(crate) uses_outline_pointer: bool,
    pub(crate) uses_movement_trails: bool,
    indexed: Option<Box<IndexedMembers>>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    recipes: Vec<Recipe>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    animations: BTreeMap<usize, Vec<PrefabAnimator>>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    next_physics_instance: u64,
}

#[derive(Default)]
struct IndexedMembers {
    visuals: Vec<(Visual, Mat4)>,
    live: BTreeMap<EntityId, (Visual, Mat4)>,
}

impl PrefabInstances {
    pub(crate) fn indexed_visuals(&self) -> impl Iterator<Item = (Visual, Mat4)> + '_ {
        self.indexed
            .iter()
            .flat_map(|indexed| indexed.visuals.iter().copied())
    }

    pub(crate) fn indexed_members(&self) -> impl Iterator<Item = (EntityId, Visual, Mat4)> + '_ {
        self.indexed.iter().flat_map(|indexed| {
            indexed
                .live
                .iter()
                .map(|(&entity, &(visual, rest))| (entity, visual, rest))
        })
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
use {
    super::prefab_physics::PhysicsRecipe,
    crate::{
        animation_machine_runtime::{AnimationMachines, PrefabAnimator},
        character::CharacterScene,
        components::Outline,
        physics_2d::PhysicsScene2d,
        physics_3d::StandalonePhysics3d,
        presenter::{BoneTriggerPoses, EntitySkins, MeshSurfaces, SpawnedBoneTrigger},
    },
    anyhow::{Error, Result},
    zeph_scene::{Runtime, prefab_spawn::PrefabSpawnEvent},
};

#[cfg(any(feature = "luau", feature = "wasm"))]
struct Recipe {
    physics: Option<PhysicsRecipe>,
    visuals: Vec<AnimatedMember>,
    bone_triggers: Vec<SpawnedBoneTrigger>,
    outlines: Vec<(usize, Outline)>,
    indexed: Vec<PackedMember>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) type PackedMember = (usize, Visual, Mat4);

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) enum AnimatedMember {
    Sprite { member: usize, slot: u32 },
    Skin { member: usize, slot: u32 },
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl PrefabInstances {
    pub(super) fn register(
        &mut self,
        physics: Option<PhysicsRecipe>,
        visuals: Vec<AnimatedMember>,
        animators: Vec<PrefabAnimator>,
        bone_triggers: Vec<SpawnedBoneTrigger>,
        outlines: Vec<(usize, Outline)>,
        indexed: Vec<PackedMember>,
    ) -> Option<usize> {
        if physics.is_none()
            && visuals.is_empty()
            && bone_triggers.is_empty()
            && outlines.is_empty()
            && indexed.is_empty()
        {
            return None;
        }
        if !indexed.is_empty() {
            self.indexed
                .get_or_insert_with(Default::default)
                .visuals
                .extend(indexed.iter().map(|&(_, visual, rest)| (visual, rest)));
        }
        if let Some(physics) = &physics {
            self.physics.register(physics);
        }
        let index = self.recipes.len();
        if !animators.is_empty() {
            self.animations.insert(index, animators);
        }
        self.uses_outline_pointer |= !outlines.is_empty();
        self.recipes.push(Recipe {
            physics,
            visuals,
            bone_triggers,
            outlines,
            indexed,
        });
        Some(index)
    }

    pub(crate) fn configure_animations(&mut self, machines: &mut AnimationMachines) {
        machines.set_spawn_recipes(std::mem::take(&mut self.animations));
    }

    pub(crate) fn sync(
        &mut self,
        runtime: &mut Runtime,
        mut planar: Option<&mut PhysicsScene2d>,
        mut character: Option<&mut CharacterScene>,
        mut spatial: Option<&mut StandalonePhysics3d>,
        (surfaces, skins, bone_trigger_poses): (
            &mut MeshSurfaces,
            &mut EntitySkins,
            &mut Option<Box<BoneTriggerPoses>>,
        ),
    ) -> Result<()> {
        if self.recipes.is_empty() {
            return Ok(());
        }
        let mut failure = None;
        let mut events = runtime.take_prefab_spawn_events();
        while !events.is_empty() {
            for event in events {
                match event {
                    PrefabSpawnEvent::Spawned {
                        recipe,
                        tick,
                        position,
                        entities,
                    } => {
                        let recipe = &self.recipes[recipe];
                        let enrolled = (|| -> Result<()> {
                            if let Some(physics) = &recipe.physics {
                                let instance = self.next_physics_instance;
                                self.next_physics_instance += 1;
                                physics.enroll(
                                    instance,
                                    position,
                                    &entities,
                                    planar.as_deref_mut(),
                                    character.as_deref_mut(),
                                    spatial.as_deref_mut(),
                                )?;
                            }
                            for visual in &recipe.visuals {
                                match *visual {
                                    AnimatedMember::Sprite { member, slot } => {
                                        surfaces.bind_spawned_sprite(slot, entities[member])
                                    }
                                    AnimatedMember::Skin { member, slot } => {
                                        skins.start_spawned(entities[member], slot, tick, None)?
                                    }
                                }
                            }
                            if !recipe.bone_triggers.is_empty() {
                                bone_trigger_poses
                                    .get_or_insert_with(Default::default)
                                    .register_spawned(&entities, &recipe.bone_triggers);
                            }
                            for &(member, outline) in &recipe.outlines {
                                surfaces.bind_outline(entities[member], outline, true);
                            }
                            Ok(())
                        })();
                        if let Err(error) = enrolled {
                            record_failure(&mut failure, Err(error));
                            record_failure(
                                &mut failure,
                                retire(
                                    &entities,
                                    planar.as_deref_mut(),
                                    character.as_deref_mut(),
                                    spatial.as_deref_mut(),
                                    surfaces,
                                    skins,
                                    bone_trigger_poses,
                                ),
                            );
                            runtime.update_fixed_gameplay::<AnimationMachines>(|m| {
                                m.retire_spawned(&entities)
                            });
                            runtime.discard_fixed_animation_properties(&entities);
                            record_failure(
                                &mut failure,
                                runtime.reject_observed_prefab(entities[0]),
                            );
                        } else if let Some(indexed) = &mut self.indexed {
                            indexed.live.extend(
                                recipe.indexed.iter().map(|&(member, visual, rest)| {
                                    (entities[member], (visual, rest))
                                }),
                            );
                        }
                    }
                    PrefabSpawnEvent::Retired { entities } => {
                        if let Some(indexed) = &mut self.indexed {
                            for entity in &entities {
                                indexed.live.remove(entity);
                            }
                        }
                        record_failure(
                            &mut failure,
                            retire(
                                &entities,
                                planar.as_deref_mut(),
                                character.as_deref_mut(),
                                spatial.as_deref_mut(),
                                surfaces,
                                skins,
                                bone_trigger_poses,
                            ),
                        );
                    }
                }
            }
            events = runtime.take_prefab_spawn_events();
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
fn record_failure(failure: &mut Option<Error>, result: Result<()>) {
    if let Err(error) = result {
        *failure = Some(match failure.take() {
            Some(first) => first.context(format!("additional prefab lifecycle error: {error:#}")),
            None => error,
        });
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
fn retire(
    entities: &[EntityId],
    planar: Option<&mut PhysicsScene2d>,
    character: Option<&mut CharacterScene>,
    spatial: Option<&mut StandalonePhysics3d>,
    surfaces: &mut MeshSurfaces,
    skins: &mut EntitySkins,
    bone_trigger_poses: &mut Option<Box<BoneTriggerPoses>>,
) -> Result<()> {
    for &entity in entities {
        surfaces.retire_spawned_sprite(entity);
        surfaces.retire_spawned_outline(entity);
    }
    skins.retire_spawned(entities);
    if let Some(poses) = bone_trigger_poses {
        poses.retire_spawned(entities);
    }
    let planar = planar.map_or(Ok(()), |planar| planar.retire_spawned(entities));
    let spatial = if let Some(character) = character {
        character.retire_spawned_bodies(entities)
    } else if let Some(spatial) = spatial {
        spatial.retire_spawned_bodies(entities)
    } else {
        Ok(())
    };
    let mut failure = None;
    record_failure(&mut failure, planar);
    record_failure(&mut failure, spatial);
    failure.map_or(Ok(()), Err)
}
