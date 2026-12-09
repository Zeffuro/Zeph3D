use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
#[cfg(feature = "wasm")]
use zeph_asset::AssetId;
use zeph_gameplay::script_properties::Instance;
use zeph_scene::{
    EntityId, PointerArea, Runtime, Visual, WorldSelectable,
    prefab_spawn::{PrefabSpawnNode, ScriptRecipes, SpawnedAttachments, SpawnedComponent},
};

use super::prefab_instances::{AnimatedMember, PackedMember};
use super::prefab_physics::{PhysicsRecipe, allowed_component};
use super::{PrefabInstances, local_visual_transform};

mod scripts;
#[cfg(all(test, feature = "luau"))]
mod tests;

use crate::{Entity, EntityScene, EntityVisual, MAX_SCENE_ENTITIES, Project, Scene};
use crate::{
    animation_machine_runtime::{self, PrefabAnimator},
    components::{
        ANIMATION_STATE_MACHINE_ID, LUAU_SCRIPT_ID, MAX_SCENE_SEGMENTS, MOVEMENT_TRAIL_ID,
        MovementTrail, OUTLINE_ID, Outline, POINTER_AREA_ID, SPRITE_ANIMATION_ID, WASM_SCRIPT_ID,
        WORLD_SELECTABLE_ID,
    },
    entity_scene::bone_trigger::bone_trigger_asset,
    prefab::ResolvedPrefabLibrary,
    presenter::{EntitySkins, MeshSurfaces, SpawnedBoneTrigger, SpawnedBoneTriggerWindow},
    sprite_facing::SpritePlacement,
};

#[derive(Default)]
pub(super) struct Grants(Vec<(EntityId, Vec<String>)>);

impl Grants {
    pub(super) fn record(&mut self, owner: EntityId, fields: Option<&Instance>) {
        let keys = scripts::granted_prefabs(fields);
        if !keys.is_empty() {
            self.0.push((owner, keys));
        }
    }

    pub(super) fn enroll(
        self,
        runtime: &mut Runtime,
        project: &Project,
        (definition, scene): (&Scene, &EntityScene),
        (surfaces, skins): (&mut MeshSurfaces, &mut EntitySkins),
        installed: &mut BTreeSet<&'static str>,
        #[cfg(feature = "wasm")] placed_wasm: HashMap<&AssetId, super::wasm::Source>,
    ) -> Result<PrefabInstances> {
        let mut instances = PrefabInstances::default();
        if self.0.is_empty() {
            return Ok(instances);
        }
        let index = project.scene_index(Some(&definition.id))?;
        let indexed = project.uses_authored_indexed(index, scene)?;
        let mut capacity = if indexed {
            project.indexed_spawn_capacity(scene, definition.hdr())?
        } else {
            project.remaining_spawn_vertices(scene)?.into()
        };
        capacity.movement_trail_segments = MAX_SCENE_SEGMENTS - scene.movement_trail_segments();
        runtime.set_prefab_spawn_capacity(MAX_SCENE_ENTITIES - scene.entities.len(), capacity);
        let library = ResolvedPrefabLibrary::new(project.prefabs())?;
        let values = project.gameplay_variables_for(Some(scene));
        let mut pending: BTreeSet<_> = self
            .0
            .iter()
            .flat_map(|(_, keys)| keys.iter().cloned())
            .collect();
        let mut seen = BTreeSet::new();
        let mut scripts = scripts::Sources::new(
            #[cfg(feature = "wasm")]
            placed_wasm,
        );
        while let Some(key) = pending.pop_first() {
            if !seen.insert(key.clone()) {
                continue;
            }
            let branch = library.instantiate(
                &key,
                Entity {
                    id: "spawn-root".to_owned(),
                    name: key.clone(),
                    parent: None,
                    transform: Default::default(),
                    visual: None,
                    components: Default::default(),
                },
            )?;
            let mut cost = if indexed {
                project.indexed_spawn_cost(&branch, definition.hdr())
            } else {
                project.entity_vertex_count(&branch).map(Into::into)
            }
            .with_context(|| format!("spawn prefab {key:?}"))?;
            cost.movement_trail_segments = branch.movement_trail_segments();
            let prepared = prepare_nodes(
                project,
                definition,
                &branch,
                &values,
                (surfaces, skins),
                &mut scripts,
            )
            .with_context(|| format!("spawn prefab {key:?}"))?;
            let recipe =
                PhysicsRecipe::prepare(&branch, definition, project.collision_layers(), &values)
                    .with_context(|| format!("spawn prefab {key:?}"))?;
            let indexed_members = if indexed {
                indexed_members(&prepared.nodes).with_context(|| format!("spawn prefab {key:?}"))?
            } else {
                Vec::new()
            };
            instances.uses_animation_input |= prepared.uses_action_input;
            instances.uses_movement_trails |= !prepared.movement_trails.is_empty();
            pending.extend(
                prepared
                    .scripts
                    .members
                    .iter()
                    .flat_map(|member| member.prefabs.iter().cloned()),
            );
            let external = instances.register(
                recipe,
                prepared.visuals,
                prepared.animators,
                prepared.bone_triggers,
                prepared.outlines.clone(),
                indexed_members,
            );
            let mut components = prepared
                .game_components
                .into_iter()
                .map(|(node, record)| {
                    crate::components::prepare_spawn_game_component(
                        runtime,
                        installed,
                        node,
                        record,
                        prepared.nodes[node].local.translation.to_array(),
                    )
                })
                .collect::<Result<Vec<SpawnedComponent>>>()?;
            components.extend(
                prepared
                    .pointer_areas
                    .into_iter()
                    .map(|(node, area)| SpawnedComponent::new(node, move |_| Ok(area))),
            );
            components.extend(prepared.world_selectables.into_iter().map(|(node, order)| {
                SpawnedComponent::new(node, move |_| Ok(WorldSelectable(order)))
            }));
            components.extend(
                prepared
                    .movement_trails
                    .into_iter()
                    .map(|(node, settings)| SpawnedComponent::new(node, move |_| Ok(settings))),
            );
            runtime.register_spawn_prefab_with_attachments(
                &key,
                prepared.nodes,
                cost,
                external,
                prepared.scripts,
                SpawnedAttachments {
                    components,
                    outlines: prepared.outlines,
                },
            )?;
            runtime.set_spawn_prefab_member_names(&key, prepared.member_names)?;
        }
        for (owner, keys) in self.0 {
            runtime.enable_prefab_spawn_for(owner, keys.iter().map(String::as_str))?;
        }
        Ok(instances)
    }
}

fn indexed_members(nodes: &[PrefabSpawnNode]) -> Result<Vec<PackedMember>> {
    let rest = PrefabSpawnNode::rest_world_transforms(nodes)?;
    let mut members = Vec::new();
    for (member, (node, world)) in nodes.iter().zip(rest).enumerate() {
        let Some(visual) = node.visual else { continue };
        match visual {
            Visual::Cube
            | Visual::Mesh(_)
            | Visual::MaterialMesh { .. }
            | Visual::SkinnedEntity(_) => {}
            Visual::Sprite(_) => continue,
            _ => anyhow::bail!("unsupported indexed prefab visual"),
        }
        let model = node.visual_transform.apply(world);
        ensure!(
            zeph_gameplay::properties::valid_world_transform(model),
            "invalid indexed prefab rest visual transform"
        );
        members.push((member, visual, model));
    }
    Ok(members)
}

#[derive(Default)]
struct PreparedNodes<'scene> {
    nodes: Vec<PrefabSpawnNode>,
    member_names: Vec<String>,
    visuals: Vec<AnimatedMember>,
    animators: Vec<PrefabAnimator>,
    bone_triggers: Vec<SpawnedBoneTrigger>,
    outlines: Vec<(usize, Outline)>,
    uses_action_input: bool,
    scripts: ScriptRecipes,
    game_components: Vec<(usize, &'scene crate::components::ComponentRecord)>,
    pointer_areas: Vec<(usize, PointerArea)>,
    world_selectables: Vec<(usize, i32)>,
    movement_trails: Vec<(usize, MovementTrail)>,
}

fn prepare_nodes<'scene>(
    project: &Project,
    definition: &Scene,
    scene: &'scene EntityScene,
    values: &BTreeMap<String, zeph_gameplay::GameplayValue>,
    (surfaces, skins): (&mut MeshSurfaces, &mut EntitySkins),
    script_sources: &mut scripts::Sources,
) -> Result<PreparedNodes<'scene>> {
    let (ordered, parents) = scene.layout()?;
    let mut resolved_indices = vec![0; ordered.len()];
    let mut materials = HashMap::new();
    let mut targets = BTreeSet::new();
    let mut resolve_visual = scene.visual_resolver();
    let transform_locks = scene.locked_reference_transforms()?;
    let mut prepared = PreparedNodes {
        nodes: Vec::with_capacity(ordered.len()),
        ..Default::default()
    };
    for index in ordered {
        let entity = &scene.entities[index];
        let member = prepared.nodes.len();
        if !transform_locks.contains(entity.id.as_str()) {
            prepared.scripts.transform_writable.push(member);
        }
        for component in entity.components.iter() {
            if component.is_game_component() {
                prepared.game_components.push((member, component));
                continue;
            }
            ensure!(
                matches!(
                    component.id(),
                    ANIMATION_STATE_MACHINE_ID
                        | SPRITE_ANIMATION_ID
                        | POINTER_AREA_ID
                        | WORLD_SELECTABLE_ID
                        | LUAU_SCRIPT_ID
                        | WASM_SCRIPT_ID
                        | OUTLINE_ID
                        | MOVEMENT_TRAIL_ID
                ) || allowed_component(entity, component.id()),
                "{} on {} is not supported on a scripted prefab",
                component.id(),
                entity.name
            );
        }
        if let Some(area) = entity.components.pointer_area() {
            prepared.pointer_areas.push((member, area));
        }
        if let Some(settings) = entity.components.movement_trail() {
            prepared.movement_trails.push((member, settings));
        }
        if definition
            .entities()
            .is_some_and(|world| world.world_selection.is_some())
            && let Some(order) = entity.components.world_selection_order()
        {
            prepared.world_selectables.push((member, order));
        }
        let resolved = resolve_visual(entity);
        let machine = project.animation_machine(entity)?;
        if let Some(machine) = &machine {
            ensure!(
                matches!(resolved, Some(EntityVisual::Skinned { .. }))
                    || entity.components.shared_sprite_animation().is_some(),
                "spawned animation state machine on {:?} needs a skinned model or Sprite Animation",
                entity.name
            );
            machine.validate_spawned()?;
            machine.validate_actions(project.input_map())?;
            machine.validate_values(values)?;
            entity.validate_sprite_machine(machine)?;
            prepared.uses_action_input |= machine.uses_spawned_action_input();
        }
        if let Some(script) = script_sources
            .prepare(project, entity, member, &mut targets)
            .with_context(|| format!("prepare script on {:?}", entity.name))?
        {
            prepared.scripts.members.push(script);
        }
        let visual = match resolved {
            Some(EntityVisual::Cube) => Some(Visual::Cube),
            Some(EntityVisual::Sprite {
                texture,
                size,
                facing,
            }) => {
                let placement = SpritePlacement::new(*size, *facing, scene, index, &parents);
                if let Some(animation) = entity.components.shared_sprite_animation() {
                    let dimensions = project
                        .texture_dimensions(texture)
                        .with_context(|| format!("missing sprite animation texture {texture}"))?;
                    let (visual, animator) = surfaces.register_spawnable_animated_sprite(
                        texture.clone(),
                        placement,
                        animation,
                        machine.as_deref(),
                        dimensions,
                    )?;
                    let Visual::Sprite(slot) = visual else {
                        unreachable!("prepared Sprite visual")
                    };
                    prepared
                        .visuals
                        .push(AnimatedMember::Sprite { member, slot });
                    prepared.animators.push(PrefabAnimator {
                        member,
                        sprite: true,
                        property_target: false,
                        animator,
                    });
                    Some(visual)
                } else {
                    Some(surfaces.register_sprite(texture.clone(), placement))
                }
            }
            Some(EntityVisual::Mesh { asset, material }) => Some(super::prepare_mesh(
                project,
                surfaces,
                &mut materials,
                asset,
                material.as_deref(),
            )?),
            Some(EntityVisual::Skinned {
                asset,
                playback,
                markers,
            }) => {
                ensure!(
                    markers.is_empty(),
                    "animation markers on {:?} require a placed entity",
                    entity.name
                );
                let asset = project
                    .shared_animation_asset(asset)
                    .with_context(|| format!("missing animation {asset}"))?;
                if let Some(machine) = &machine {
                    let animator = animation_machine_runtime::resolve(asset, machine)?;
                    prepared.animators.push(PrefabAnimator {
                        member,
                        sprite: false,
                        property_target: false,
                        animator,
                    });
                }
                let visual = skins.prepare_spawned(
                    Arc::clone(asset),
                    (definition.style, definition.hdr().is_some()),
                    surfaces,
                    *playback,
                );
                let Visual::SkinnedEntity(slot) = visual else {
                    unreachable!("prepared skinned visual")
                };
                prepared.visuals.push(AnimatedMember::Skin { member, slot });
                Some(visual)
            }
            None => None,
        };
        if let Some(visual) = visual
            && let Some(outline) = entity.components.outline()
            && match visual {
                Visual::SkinnedEntity(slot) => skins.prepare_outline(slot),
                _ => true,
            }
            && surfaces.prepare_outline(project, visual)
        {
            prepared.outlines.push((member, outline));
        }
        let parent = parents[index].map(|index| (resolved_indices[index], &scene.entities[index]));
        if let Some(trigger) = prepare_bone_trigger(project, entity, parent, &prepared.nodes)? {
            prepared.bone_triggers.push(trigger);
        }
        resolved_indices[index] = member;
        prepared.nodes.push(PrefabSpawnNode {
            parent: parent.map(|(member, _)| member),
            local: entity.transform.local(),
            visual,
            visual_transform: local_visual_transform(entity, resolved)?,
            visible: true,
        });
        prepared.member_names.push(entity.name.clone());
    }
    prepared
        .bone_triggers
        .sort_unstable_by_key(|trigger| (trigger.rig_member, trigger.entity_member));
    if !targets.is_empty() {
        for (index, entity) in scene.entities.iter().enumerate() {
            if targets.remove(&entity.id) {
                prepared.scripts.references.insert(
                    entity.id.clone(),
                    (
                        resolved_indices[index],
                        !transform_locks.contains(entity.id.as_str()),
                    ),
                );
            }
        }
        ensure!(
            targets.is_empty(),
            "script references missing prefab members {targets:?}"
        );
        for animator in &mut prepared.animators {
            animator.property_target = prepared
                .scripts
                .references
                .values()
                .any(|&(member, _)| animator.member == member);
        }
    }
    if !prepared.scripts.members.is_empty() {
        let locked = scene.physics_owned_transforms()?;
        for (index, entity) in scene.entities.iter().enumerate() {
            if locked.contains(entity.id.as_str())
                && prepared
                    .scripts
                    .members
                    .iter()
                    .any(|member| member.node == resolved_indices[index])
            {
                anyhow::bail!(
                    "script on {:?} shares a physics-owned transform, attach it to a separate child",
                    entity.name
                );
            }
        }
    }
    Ok(prepared)
}

fn prepare_bone_trigger(
    project: &Project,
    entity: &Entity,
    parent: Option<(usize, &Entity)>,
    nodes: &[PrefabSpawnNode],
) -> Result<Option<SpawnedBoneTrigger>> {
    let Some(trigger) = entity.components.bone_trigger_3d() else {
        return Ok(None);
    };
    let Some(name) = trigger.joint.as_deref() else {
        return Ok(None);
    };
    let asset = bone_trigger_asset(entity, parent.map(|(_, parent)| parent))?;
    let (rig_member, _) = parent.context("missing Bone Trigger 3D parent")?;
    let Some(Visual::SkinnedEntity(slot)) = nodes[rig_member].visual else {
        anyhow::bail!(
            "missing prepared skinned parent for Bone Trigger 3D on {:?}",
            entity.name
        );
    };
    let skin = project
        .shared_animation_asset(asset)
        .with_context(|| format!("missing animation {asset}"))?;
    let joint = trigger.resolve_joint(skin).with_context(|| {
        format!(
            "Bone Trigger 3D on {:?} needs a unique joint {name:?} in {asset}",
            entity.name
        )
    })?;
    let window = if let Some(window) = &trigger.window {
        let clip = window.resolve_clip(skin).with_context(|| {
            format!(
                "Bone Trigger 3D on {:?} needs a unique clip {:?} in {asset} and a window within its duration",
                entity.name, window.clip
            )
        })?;
        Some(SpawnedBoneTriggerWindow {
            clip,
            start_seconds: window.start_seconds,
            end_seconds: window.end_seconds,
        })
    } else {
        None
    };
    Ok(Some(SpawnedBoneTrigger {
        rig_member,
        entity_member: nodes.len(),
        slot,
        joint_count: skin.joints().len(),
        joint,
        window,
    }))
}
