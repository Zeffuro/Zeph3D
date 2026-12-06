use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::Serialize;
use zeph_gameplay::runtime_entities::RayQuery3d;
use zeph_physics::{
    BodyDesc3d, BodyHandle, BodyKind, CollisionLayers, ContactKind, PhysicsError, PhysicsWorld3d,
    RayFilter, Shape3d,
};
use zeph_scene::{
    EntityId, FIXED_HZ, Runtime,
    raycasts::{RaycastSource3d, SceneRayHit3d},
};

use crate::{
    CharacterTriggerEvent, CharacterTriggerPhase, CollisionLayer, Entity, EntityScene,
    character::{TriggerAreas, TriggerConnections},
    components::rigid_body_parent_basis,
    spatial_motors::insert_hierarchy_fixed_boxes,
};

mod bone_triggers;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use bone_triggers::SpawnBoneTrigger3d;
pub(crate) use bone_triggers::{BoneTriggers, bone_trigger_connections};

#[cfg(any(feature = "luau", feature = "wasm"))]
mod spawn;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use spawn::SpawnRigidBody3d;

pub(crate) const GRAVITY_3D: Vec3 = Vec3::new(0.0, -9.81, 0.0);

#[derive(Debug, Serialize)]
pub struct RigidBodySnapshot3d<'a> {
    pub entity: &'a str,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
}

pub(crate) fn has_dynamic_body(entity: &Entity) -> bool {
    entity.components.rigid_body_3d().is_some() && entity.components.has_box_collider_3d()
}

pub(crate) fn has_entity_scripts(scene: &EntityScene) -> bool {
    (cfg!(feature = "luau") && scene.has_luau_scripts())
        || (cfg!(feature = "wasm") && scene.has_wasm_scripts())
}

#[derive(Default)]
pub(crate) struct ScriptRayBindings {
    pub(crate) enabled: bool,
    by_body: HashMap<BodyHandle, EntityId>,
    by_entity: HashMap<EntityId, BodyHandle>,
}

impl ScriptRayBindings {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    pub(crate) fn insert(&mut self, body: BodyHandle, entity: EntityId) {
        self.by_body.insert(body, entity);
        self.by_entity.insert(entity, body);
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    fn remove(&mut self, body: BodyHandle, entity: EntityId) {
        self.by_body.remove(&body);
        self.by_entity.remove(&entity);
    }

    pub(crate) fn bind_rigid_bodies(&mut self, bodies: Option<&RigidBodies3d>) {
        if let Some(bodies) = bodies {
            for body in &bodies.bodies {
                self.insert(body.handle, body.id);
            }
        }
    }

    pub(crate) fn source<'a>(&'a self, world: &'a PhysicsWorld3d) -> Option<ScriptRaySource<'a>> {
        self.enabled.then_some(ScriptRaySource {
            world,
            bindings: self,
        })
    }
}

pub(crate) struct ScriptRaySource<'a> {
    world: &'a PhysicsWorld3d,
    bindings: &'a ScriptRayBindings,
}

impl RaycastSource3d for ScriptRaySource<'_> {
    fn cast(
        &self,
        ray: RayQuery3d,
        owner: EntityId,
    ) -> Result<Option<SceneRayHit3d>, PhysicsError> {
        let exclude_body = if ray.exclude_self {
            self.bindings.by_entity.get(&owner).copied()
        } else {
            None
        };
        let hit = self.world.raycast_filtered(
            Vec3::from_array(ray.origin),
            Vec3::from_array(ray.direction),
            ray.distance,
            RayFilter {
                mask: ray.mask,
                include_sensors: ray.include_sensors,
                exclude_body,
            },
        )?;
        Ok(hit.map(|hit| SceneRayHit3d {
            entity: self.bindings.by_body.get(&hit.body).copied(),
            position: hit.position.to_array(),
            normal: hit.normal.to_array(),
            distance: hit.distance,
        }))
    }
}

pub(crate) struct StandalonePhysics3d {
    pub(crate) world: PhysicsWorld3d,
    pub(crate) rigid_bodies: Option<RigidBodies3d>,
    pub(crate) trigger_areas: TriggerAreas,
    pub(crate) connections: TriggerConnections,
    rigid_triggers: RigidTriggerEvents,
    bone_triggers: BoneTriggers,
    simulate: bool,
    script_ray_bindings: ScriptRayBindings,
}

impl StandalonePhysics3d {
    pub(crate) fn new(
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
        layers: &[CollisionLayer],
        script_rays: bool,
        spawn_spatial: bool,
    ) -> Result<Option<Self>> {
        let simulation = scene.entities.iter().any(|entity| {
            has_dynamic_body(entity) || entity.components.character_motor_3d().is_some()
        });
        let query_colliders = script_rays
            && (scene.terrain.is_some()
                || scene.entities.iter().any(|entity| {
                    entity.components.has_box_collider_3d()
                        || entity.components.box_trigger_3d().is_some()
                }));
        let follows_bones = BoneTriggers::has_in(scene);
        if !simulation && !query_colliders && !spawn_spatial && !follows_bones {
            return Ok(None);
        }
        let mut world = PhysicsWorld3d::new(GRAVITY_3D, 1.0 / FIXED_HZ as f32)?;
        let mut trigger_areas = TriggerAreas::default();
        let mut script_ray_bindings = ScriptRayBindings::new(script_rays);
        let fixed_boxes = insert_hierarchy_fixed_boxes(&mut world, scene, layers)?;
        if script_rays
            || fixed_boxes
                .iter()
                .any(|(entity, _)| entity.components.box_trigger_3d().is_some())
        {
            let by_name: HashMap<_, _> =
                ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
            for (entity, body) in fixed_boxes {
                let id = *by_name
                    .get(entity.id.as_str())
                    .with_context(|| format!("missing runtime entity {:?}", entity.id))?;
                if let Some(trigger) = entity.components.box_trigger_3d() {
                    trigger_areas.insert(body, &entity.id, id, trigger.scene_character_only);
                }
                if script_rays {
                    script_ray_bindings.insert(body, id);
                }
            }
        }
        if let Some(terrain) = &scene.terrain {
            terrain.insert_collider(&mut world, u32::MAX)?;
        }
        let bone_triggers = BoneTriggers::insert(
            &mut world,
            scene,
            ids,
            layers,
            &mut trigger_areas,
            &mut script_ray_bindings,
        )?;
        world.step();
        let rigid_bodies = RigidBodies3d::insert(&mut world, scene, ids)?;
        if script_rays {
            script_ray_bindings.bind_rigid_bodies(rigid_bodies.as_ref());
        }
        Ok(Some(Self {
            world,
            rigid_bodies,
            trigger_areas,
            connections: TriggerConnections::new(
                scene
                    .box_triggers_3d()
                    .map(|(id, trigger)| (id, trigger.connections.as_slice()))
                    .chain(bone_trigger_connections(scene)),
            ),
            simulate: simulation || follows_bones,
            rigid_triggers: RigidTriggerEvents::default(),
            bone_triggers,
            script_ray_bindings,
        }))
    }

    pub(crate) fn script_ray_source(&self) -> Option<ScriptRaySource<'_>> {
        self.script_ray_bindings.source(&self.world)
    }

    pub(crate) fn has_bone_triggers(&self) -> bool {
        !self.bone_triggers.is_empty()
    }

    pub(crate) fn sync_bone_triggers(
        &mut self,
        poses: &[(EntityId, crate::camera::ObstacleBox)],
    ) -> Result<()> {
        self.bone_triggers.sync(&mut self.world, poses)
    }

    pub(crate) fn rigid_bone_trigger_events(
        &self,
    ) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.rigid_triggers.bone_events()
    }

    pub(crate) fn step(&mut self, runtime: &mut Runtime) -> Result<()> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.connections.begin_step();
        if self.simulate
            || self.rigid_bodies.is_some()
            || self.has_bone_triggers()
            || self.rigid_triggers.has_retirements()
        {
            self.world.step();
            self.rigid_triggers.capture(
                &mut self.world,
                &self.trigger_areas,
                self.rigid_bodies.as_ref(),
                runtime,
            );
        } else {
            self.rigid_triggers.bone_events.clear();
        }
        if let Some(bodies) = &self.rigid_bodies {
            bodies.publish(&self.world, runtime)?;
        }
        self.connections
            .dispatch(self.rigid_triggers.bone_events(), runtime)?;
        self.rigid_triggers.publish(runtime);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct RigidTriggerEvents {
    events: Vec<(CharacterTriggerEvent, EntityId, EntityId)>,
    bone_events: Vec<CharacterTriggerEvent>,
    retired: HashMap<BodyHandle, EntityId>,
    retired_bones: HashMap<BodyHandle, (CharacterTriggerEvent, EntityId)>,
}

impl RigidTriggerEvents {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    fn record_retired_bone(&mut self, body: BodyHandle, exit: CharacterTriggerEvent, id: EntityId) {
        self.retired_bones.insert(body, (exit, id));
    }

    fn has_retirements(&self) -> bool {
        !self.retired.is_empty() || !self.retired_bones.is_empty()
    }

    pub(crate) fn capture(
        &mut self,
        world: &mut PhysicsWorld3d,
        areas: &TriggerAreas,
        bodies: Option<&RigidBodies3d>,
        runtime: &Runtime,
    ) {
        self.capture_contacts(
            world,
            areas,
            bodies,
            runtime.script_trigger_events_enabled(),
        );
    }

    fn capture_contacts(
        &mut self,
        world: &mut PhysicsWorld3d,
        areas: &TriggerAreas,
        bodies: Option<&RigidBodies3d>,
        scripts_enabled: bool,
    ) {
        self.events.clear();
        self.bone_events.clear();
        let live_areas = areas.has_triggers() && (scripts_enabled || areas.has_bone_triggers());
        if (!live_areas && self.retired_bones.is_empty())
            || (bodies.is_none() && self.retired.is_empty())
        {
            world.drain_contact_events().for_each(drop);
            self.retired.clear();
            self.retired_bones.clear();
            return;
        }
        for contact in world.drain_contact_events() {
            let phase = match contact.kind {
                ContactKind::Started => CharacterTriggerPhase::Entered,
                ContactKind::Stopped => CharacterTriggerPhase::Exited,
            };
            let [first, second] = contact.bodies;
            let pair = |sensor, actor| {
                let actor = bodies
                    .and_then(|bodies| Some(bodies.bodies[*bodies.by_handle.get(&actor)?].id))
                    .or_else(|| self.retired.get(&actor).copied())?;
                let (event, entity, bone_trigger) = areas
                    .event_for_body(sensor, phase, scripts_enabled)
                    .or_else(|| {
                        let (exit, entity) = self.retired_bones.get(&sensor)?;
                        (phase == CharacterTriggerPhase::Exited)
                            .then(|| (exit.clone(), *entity, true))
                    })?;
                Some((event, entity, actor, bone_trigger))
            };
            if let Some((event, entity, actor, bone_trigger)) =
                pair(first, second).or_else(|| pair(second, first))
            {
                if scripts_enabled {
                    if bone_trigger {
                        self.bone_events.push(event.clone());
                    }
                    self.events.push((event, entity, actor));
                } else {
                    self.bone_events.push(event);
                }
            }
        }
        self.retired.clear();
        self.retired_bones.clear();
    }

    pub(crate) fn bone_events(&self) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.bone_events
            .iter()
            .map(|event| (event.trigger.as_ref(), event.phase))
    }

    pub(crate) fn publish(&mut self, runtime: &mut Runtime) {
        if !self.events.is_empty() {
            runtime.publish_runtime_trigger_events(
                self.events
                    .iter()
                    .map(|(event, entity, actor)| event.script_event(*entity, *actor)),
            );
            self.events.clear();
        }
    }
}

#[derive(Default)]
pub(crate) struct RigidBodies3d {
    bodies: Vec<Body>,
    by_handle: HashMap<BodyHandle, usize>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    spawned: HashMap<EntityId, BodyHandle>,
}

struct Body {
    id: EntityId,
    name: String,
    handle: BodyHandle,
    local_from_world: Mat4,
    inverse_parent_basis: Mat3,
    reflection: Mat3,
}

impl RigidBodies3d {
    pub(crate) fn insert(
        world: &mut PhysicsWorld3d,
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
    ) -> Result<Option<Self>> {
        if !scene.entities.iter().any(has_dynamic_body) {
            return Ok(None);
        }
        let by_name: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        let (order, parents) = scene.layout()?;
        let poses = scene.authored_world_poses(&order, &parents);
        let mut bodies = Vec::new();
        for (index, entity) in scene.entities.iter().enumerate() {
            let Some(settings) = entity
                .components
                .rigid_body_3d()
                .filter(|_| entity.components.has_box_collider_3d())
            else {
                continue;
            };
            let name = &entity.id;
            let id = *by_name
                .get(name.as_str())
                .with_context(|| format!("missing runtime entity {name:?}"))?;
            let parent = parents[index].map_or(Mat4::IDENTITY, |parent| poses[parent].0);
            let parent_basis = rigid_body_parent_basis(parent)
                .with_context(|| format!("Rigid Body 3D on {name:?}"))?;
            let parent_scale = parent.x_axis.truncate().length();
            let local = entity.transform.local();
            // A centered box is invariant under reflection in one of its local axes.
            let reflection =
                Mat3::from_diagonal(Vec3::new(parent_basis.determinant().signum(), 1.0, 1.0));
            let rotation = parent_basis * Mat3::from_quat(local.rotation) * reflection;
            let handle = insert_dynamic_box(
                world,
                name,
                poses[index].0.w_axis.truncate(),
                Quat::from_mat3(&rotation).normalize(),
                local.scale.abs() * parent_scale,
                settings.gravity_scale,
            )?;
            bodies.push(Body {
                id,
                name: name.clone(),
                handle,
                local_from_world: parent.inverse(),
                inverse_parent_basis: parent_basis.transpose(),
                reflection,
            });
        }
        bodies.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let mut bodies = Self {
            bodies,
            ..Self::default()
        };
        bodies.refresh_handles();
        Ok(Some(bodies))
    }

    fn refresh_handles(&mut self) {
        self.by_handle.clear();
        self.by_handle.extend(
            self.bodies
                .iter()
                .enumerate()
                .map(|(index, body)| (body.handle, index)),
        );
    }

    pub(crate) fn entity_for_handle(&self, handle: BodyHandle) -> Option<&str> {
        self.by_handle
            .get(&handle)
            .map(|&i| self.bodies[i].name.as_str())
    }

    pub(crate) fn publish(&self, world: &PhysicsWorld3d, runtime: &mut Runtime) -> Result<()> {
        for body in &self.bodies {
            let state = world
                .body_state(body.handle)
                .context("missing Rigid Body 3D")?;
            let translation = body.local_from_world.transform_point3(state.position);
            let rotation =
                body.inverse_parent_basis * Mat3::from_quat(state.rotation) * body.reflection;
            runtime.publish_rigid_pose(
                body.id,
                translation,
                Quat::from_mat3(&rotation).normalize(),
            )?;
        }
        Ok(())
    }

    pub(crate) fn snapshots(&self, world: &PhysicsWorld3d) -> Vec<RigidBodySnapshot3d<'_>> {
        self.bodies
            .iter()
            .map(|body| body.snapshot(world))
            .collect()
    }

    pub(crate) fn snapshot(
        &self,
        world: &PhysicsWorld3d,
        name: &str,
    ) -> Option<RigidBodySnapshot3d<'_>> {
        let index = self
            .bodies
            .binary_search_by(|body| body.name.as_str().cmp(name))
            .ok()?;
        Some(self.bodies[index].snapshot(world))
    }
}

fn insert_dynamic_box(
    world: &mut PhysicsWorld3d,
    name: &str,
    position: Vec3,
    rotation: Quat,
    half_extents: Vec3,
    gravity_scale: f32,
) -> Result<BodyHandle> {
    let handle = world
        .insert_body(BodyDesc3d {
            kind: BodyKind::Dynamic,
            position,
            rotation,
            ..Default::default()
        })
        .with_context(|| format!("insert Rigid Body 3D on {name:?}"))?;
    let result = (|| {
        world.set_gravity_scale(handle, gravity_scale)?;
        world.enable_ccd(handle)?;
        world
            .insert_shape(handle, Shape3d::Box { half_extents }, CollisionLayers::ALL)
            .with_context(|| format!("insert dynamic Box Collider 3D on {name:?}"))?;
        Ok(handle)
    })();
    if result.is_err() {
        world.remove_body(handle).expect("new Rigid Body 3D");
    }
    result
}

impl Body {
    fn snapshot(&self, world: &PhysicsWorld3d) -> RigidBodySnapshot3d<'_> {
        let state = world
            .body_state(self.handle)
            .expect("retained Rigid Body 3D");
        RigidBodySnapshot3d {
            entity: &self.name,
            position: state.position.to_array(),
            rotation: state.rotation.to_array(),
            velocity: state.linear_velocity.to_array(),
        }
    }
}
