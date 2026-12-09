use std::collections::HashMap;

#[cfg(any(test, feature = "luau", feature = "wasm"))]
use anyhow::ensure;
use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec2, Vec3};
use serde::Serialize;
use zeph_input::PlayerActions;
use zeph_physics::{
    BodyDesc2d, BodyHandle, BodyKind, CollisionLayers, ContactKind, PhysicsWorld2d, ShapeHandle,
};
use zeph_scene::{EntityId, FIXED_HZ, Runtime, trigger_events::SceneTriggerEvent};

use crate::{
    CharacterTriggerPhase, Entity, EntityScene, behavior_machine_runtime::BehaviorMachines,
    character::TriggerConnections, entity_scene::world_matrix,
};

#[cfg(any(test, feature = "luau", feature = "wasm"))]
use super::validate_collider_placement;
use super::{ColliderPlacement, movement_speed};

#[cfg(test)]
mod spawn_tests;

#[derive(Debug, Serialize)]
pub struct PhysicsSnapshot2d<'a> {
    pub bodies: Vec<BodySnapshot2d<'a>>,
    pub sensor_events: &'a [SensorEvent2d],
}

#[derive(Debug, Serialize)]
pub struct BodySnapshot2d<'a> {
    pub entity: &'a str,
    pub position: [f32; 2],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SensorEvent2d {
    pub sensor: String,
    pub body: String,
    pub phase: SensorPhase2d,
}

impl SensorEvent2d {
    fn trigger_event(&self) -> (&str, CharacterTriggerPhase) {
        let phase = match self.phase {
            SensorPhase2d::Entered => CharacterTriggerPhase::Entered,
            SensorPhase2d::Exited => CharacterTriggerPhase::Exited,
        };
        (self.sensor.as_str(), phase)
    }

    fn script_event(&self, sensor: EntityId, actor: EntityId) -> SceneTriggerEvent<'_> {
        let (trigger, phase) = self.trigger_event();
        SceneTriggerEvent {
            trigger,
            phase,
            trigger_entity: Some(sensor),
            actor: Some(actor),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorPhase2d {
    Exited,
    Entered,
}

struct Actor {
    name: String,
    entity: EntityId,
    body: BodyHandle,
    motion: Motion,
    resolved_speed: f32,
    origin: Vec2,
    local_origin: Vec3,
    parent_inverse: Mat4,
}

enum Motion {
    Character {
        shape: ShapeHandle,
        speed: f32,
    },
    Dynamic {
        initial_angle: f32,
        local_rotation: Quat,
        turn_sign: f32,
    },
}

#[derive(Clone, Copy)]
#[cfg(any(test, feature = "luau", feature = "wasm"))]
pub(crate) struct SpawnBody2d(PreparedBody);

#[cfg(any(test, feature = "luau", feature = "wasm"))]
impl SpawnBody2d {
    pub(crate) fn new(
        entity: &Entity,
        world: Mat4,
        parent_world: Option<Mat4>,
    ) -> Result<Option<Self>> {
        let Some(collider) = entity.components.collider_2d() else {
            return Ok(None);
        };
        validate_collider_placement(entity, false, world, collider)?;
        ensure!(
            movement_speed(entity).is_none(),
            "spawned 2D character movement is unsupported"
        );
        Ok(PreparedBody::new(entity, world, parent_world)?.map(Self))
    }

    pub(crate) fn is_dynamic(&self) -> bool {
        matches!(self.0.role, BodyRole::Dynamic { .. })
    }

    pub(crate) fn is_sensor(&self) -> bool {
        matches!(self.0.role, BodyRole::Sensor)
    }
}

#[derive(Clone, Copy)]
struct PreparedBody {
    collider: ColliderPlacement,
    local_origin: Vec3,
    parent_inverse: Option<Mat4>,
    role: BodyRole,
}

#[derive(Clone, Copy)]
enum BodyRole {
    Static,
    Sensor,
    Character(f32),
    Dynamic {
        gravity_scale: f32,
        local_rotation: Quat,
        turn_sign: f32,
    },
}

impl PreparedBody {
    fn new(entity: &Entity, world: Mat4, parent: Option<Mat4>) -> Result<Option<Self>> {
        let Some(collider) = entity.components.collider_2d() else {
            return Ok(None);
        };
        let local = entity.transform.local();
        let role = if collider.sensor {
            BodyRole::Sensor
        } else if let Some(rigid) = entity.components.rigid_body_2d() {
            let handedness = world.x_axis.truncate().cross(world.y_axis.truncate()).z;
            BodyRole::Dynamic {
                gravity_scale: rigid.gravity_scale,
                local_rotation: local.rotation,
                turn_sign: handedness.signum() * local.scale.x.signum() * local.scale.y.signum(),
            }
        } else if let Some(speed) = movement_speed(entity) {
            BodyRole::Character(speed)
        } else {
            BodyRole::Static
        };
        Ok(Some(Self {
            collider: ColliderPlacement::from_world(world, collider)?,
            local_origin: local.translation,
            parent_inverse: parent.map(|transform| transform.inverse()),
            role,
        }))
    }
}

#[derive(Default)]
struct SensorEvents {
    rows: Vec<SensorEvent2d>,
    participants: Vec<(EntityId, EntityId)>,
}

pub(crate) struct PhysicsScene2d {
    world: PhysicsWorld2d,
    actors: Vec<Actor>,
    actor_by_body: HashMap<BodyHandle, usize>,
    actor_by_name: HashMap<String, usize>,
    sensor_by_body: HashMap<BodyHandle, (String, EntityId)>,
    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    spawned: HashMap<EntityId, BodyHandle>,
    sensor_events: SensorEvents,
    retirement_events: SensorEvents,
    connections: TriggerConnections,
    pub(crate) has_dynamic_bodies: bool,
}

impl PhysicsScene2d {
    pub(crate) fn new(scene: &EntityScene, ids: &HashMap<EntityId, String>) -> Result<Self> {
        let mut physics = Self {
            world: PhysicsWorld2d::new(Vec2::new(0.0, -9.81), 1.0 / FIXED_HZ as f32)?,
            actors: Vec::new(),
            actor_by_body: HashMap::new(),
            actor_by_name: HashMap::new(),
            sensor_by_body: HashMap::new(),
            #[cfg(any(test, feature = "luau", feature = "wasm"))]
            spawned: HashMap::new(),
            sensor_events: SensorEvents::default(),
            retirement_events: SensorEvents::default(),
            has_dynamic_bodies: false,
            connections: TriggerConnections::new(
                scene
                    .sensor_connections
                    .iter()
                    .map(|(sensor, connections)| (sensor.as_str(), connections.as_slice())),
            ),
        };
        let by_name: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        let (order, parents) = scene.layout()?;
        let mut worlds = vec![Mat4::IDENTITY; scene.entities.len()];
        for index in order {
            let entity = &scene.entities[index];
            let parent = parents[index].map(|p| worlds[p]);
            worlds[index] = world_matrix(entity, parent)?;
            let Some(prepared) = PreparedBody::new(entity, worlds[index], parent)? else {
                continue;
            };
            let id = *by_name
                .get(entity.id.as_str())
                .context("missing 2D collision entity")?;
            physics.add_body(id, entity.id.clone(), Vec3::ZERO, prepared)?;
        }
        for actor in &physics.actors {
            if let Motion::Character { shape, .. } = actor.motion {
                physics
                    .world
                    .move_character(actor.body, shape, Vec2::ZERO)
                    .with_context(|| format!("2D character {:?} spawn", actor.name))?;
            }
        }
        Ok(physics)
    }

    fn add_body(
        &mut self,
        entity: EntityId,
        name: String,
        translation: Vec3,
        prepared: PreparedBody,
    ) -> Result<BodyHandle> {
        let placement = prepared.collider;
        let position = placement.position + translation.truncate();
        let body = self.world.insert_body(BodyDesc2d {
            kind: match prepared.role {
                BodyRole::Dynamic { .. } => BodyKind::Dynamic,
                BodyRole::Character(_) => BodyKind::Kinematic,
                BodyRole::Static | BodyRole::Sensor => BodyKind::Static,
            },
            position,
            rotation: placement.rotation,
            ..Default::default()
        })?;
        let shape = self
            .world
            .insert_shape_at(
                body,
                placement.shape,
                CollisionLayers::ALL,
                placement.offset,
                matches!(prepared.role, BodyRole::Sensor),
            )
            .and_then(|shape| {
                if let BodyRole::Dynamic { gravity_scale, .. } = prepared.role {
                    self.world.set_gravity_scale(body, gravity_scale)?;
                }
                Ok(shape)
            });
        let shape = match shape {
            Ok(shape) => shape,
            Err(error) => {
                self.world.remove_body(body).expect("just inserted 2D body");
                return Err(error.into());
            }
        };
        let motion = match prepared.role {
            BodyRole::Static => return Ok(body),
            BodyRole::Sensor => {
                self.sensor_by_body.insert(body, (name, entity));
                return Ok(body);
            }
            BodyRole::Character(speed) => Motion::Character { shape, speed },
            BodyRole::Dynamic {
                local_rotation,
                turn_sign,
                ..
            } => {
                self.has_dynamic_bodies = true;
                Motion::Dynamic {
                    initial_angle: placement.rotation,
                    local_rotation,
                    turn_sign,
                }
            }
        };
        self.actor_by_body.insert(body, self.actors.len());
        self.actor_by_name.insert(name.clone(), self.actors.len());
        let local_origin = if prepared.parent_inverse.is_none() {
            prepared.local_origin + translation
        } else {
            prepared.local_origin
        };
        self.actors.push(Actor {
            name,
            entity,
            body,
            motion,
            resolved_speed: 0.0,
            origin: position,
            local_origin,
            parent_inverse: prepared.parent_inverse.unwrap_or(Mat4::IDENTITY),
        });
        Ok(body)
    }

    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    pub(crate) fn register_spawned(
        &mut self,
        bodies: impl IntoIterator<Item = (EntityId, String, Vec3, SpawnBody2d)>,
    ) -> Result<()> {
        let mut inserted = Vec::new();
        let result = bodies
            .into_iter()
            .try_for_each(|(entity, name, translation, prepared)| {
                ensure!(
                    !self.spawned.contains_key(&entity) && !self.actor_by_name.contains_key(&name),
                    "duplicate spawned 2D collision entity {name:?}"
                );
                let body = self.add_body(entity, name, translation, prepared.0)?;
                self.spawned.insert(entity, body);
                inserted.push(entity);
                Ok(())
            });
        if result.is_err() {
            self.retire_spawned(&inserted)
                .expect("just registered spawned 2D bodies");
        }
        result
    }

    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned(&mut self, entities: &[EntityId]) -> Result<()> {
        let mut removed_actor = false;
        let result = entities.iter().try_for_each(|entity| {
            let Some(&body) = self.spawned.get(entity) else {
                return Ok(());
            };
            self.world.remove_body(body)?;
            // Rapier's stopped edges still need both names before their entries are removed.
            self.drain_sensor_events(true);
            self.spawned.remove(entity);
            self.sensor_by_body.remove(&body);
            if let Some(index) = self.actor_by_body.remove(&body) {
                self.actor_by_name.remove(&self.actors[index].name);
                removed_actor = true;
            }
            Ok(())
        });
        if removed_actor {
            self.actors
                .retain(|actor| self.actor_by_body.contains_key(&actor.body));
            for (index, actor) in self.actors.iter().enumerate() {
                self.actor_by_body.insert(actor.body, index);
                *self
                    .actor_by_name
                    .get_mut(&actor.name)
                    .expect("live 2D actor") = index;
            }
            self.has_dynamic_bodies = self
                .actors
                .iter()
                .any(|actor| matches!(actor.motion, Motion::Dynamic { .. }));
        }
        result
    }

    pub(crate) fn has_movement(&self) -> bool {
        !self.actors.is_empty()
    }

    pub(crate) fn movement_speed(&self, name: &str) -> Option<f32> {
        self.actor_by_name
            .get(name)
            .map(|&index| self.actors[index].resolved_speed)
    }

    pub(crate) fn has_sensors(&self) -> bool {
        !self.sensor_by_body.is_empty()
    }

    pub(crate) fn has_triggers(&self) -> bool {
        self.has_sensors() && self.has_movement()
    }

    pub(crate) fn step(&mut self, actions: &PlayerActions, runtime: &mut Runtime) -> Result<()> {
        let [x, y] = actions.movement();
        let player_intent = Vec2::new(x, -y).clamp_length_max(1.0);
        let dt = self.world.fixed_dt();
        for actor in &mut self.actors {
            let Motion::Character { shape, speed } = actor.motion else {
                continue;
            };
            let intent = runtime
                .read_fixed_gameplay::<BehaviorMachines, _>(|machines| {
                    machines.motor_intent_2d(actor.entity)
                })
                .flatten()
                .unwrap_or(player_intent);
            let movement = intent * (speed * dt);
            if movement == Vec2::ZERO {
                actor.resolved_speed = 0.0;
                continue;
            }
            let displacement = self
                .world
                .move_character(actor.body, shape, movement)
                .with_context(|| format!("move 2D character {:?}", actor.name))?;
            actor.resolved_speed = displacement.length() / dt;
        }
        self.world.step();
        for actor in &self.actors {
            let state = self
                .world
                .body_state(actor.body)
                .context("missing 2D body")?;
            let offset = actor
                .parent_inverse
                .transform_vector3((state.position - actor.origin).extend(0.0));
            let position = actor.local_origin + offset;
            match actor.motion {
                Motion::Dynamic {
                    initial_angle,
                    local_rotation,
                    turn_sign,
                } => {
                    let turn = Quat::from_rotation_z(turn_sign * (state.rotation - initial_angle));
                    runtime.publish_rigid_pose(
                        actor.entity,
                        position,
                        (local_rotation * turn).normalize(),
                    )?;
                }
                Motion::Character { .. } if actor.resolved_speed > 0.0 => {
                    runtime.publish_translation(actor.entity, position)?;
                }
                _ => {}
            }
        }
        self.sensor_events.rows.clear();
        self.sensor_events.participants.clear();
        std::mem::swap(&mut self.sensor_events, &mut self.retirement_events);
        self.drain_sensor_events(false);
        self.connections.dispatch_with_2d_characters(
            self.sensor_events.rows.iter().map(|event| {
                let (trigger, phase) = event.trigger_event();
                let character = self.actor_by_name.get(&event.body).is_some_and(|&index| {
                    matches!(self.actors[index].motion, Motion::Character { .. })
                });
                (trigger, phase, character)
            }),
            runtime,
        )?;
        if !self.sensor_events.rows.is_empty() {
            runtime.publish_runtime_trigger_events(
                self.sensor_events
                    .rows
                    .iter()
                    .zip(&self.sensor_events.participants)
                    .map(|(event, &(sensor, actor))| event.script_event(sensor, actor)),
            );
        }
        Ok(())
    }

    fn drain_sensor_events(&mut self, retiring: bool) {
        let events = if retiring {
            &mut self.retirement_events
        } else {
            &mut self.sensor_events
        };
        for event in self.world.drain_contact_events() {
            let [first, second] = event.bodies;
            if let Some(((sensor, sensor_entity), &actor)) = self
                .sensor_by_body
                .get(&first)
                .zip(self.actor_by_body.get(&second))
                .or_else(|| {
                    self.sensor_by_body
                        .get(&second)
                        .zip(self.actor_by_body.get(&first))
                })
            {
                events.rows.push(SensorEvent2d {
                    sensor: sensor.clone(),
                    body: self.actors[actor].name.clone(),
                    phase: match event.kind {
                        ContactKind::Started => SensorPhase2d::Entered,
                        ContactKind::Stopped => SensorPhase2d::Exited,
                    },
                });
                events
                    .participants
                    .push((*sensor_entity, self.actors[actor].entity));
            }
        }
    }

    pub(crate) fn trigger_events(&self) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.sensor_events
            .rows
            .iter()
            .map(SensorEvent2d::trigger_event)
    }

    pub(crate) fn snapshot(&self) -> PhysicsSnapshot2d<'_> {
        PhysicsSnapshot2d {
            bodies: self
                .actors
                .iter()
                .filter_map(|actor| {
                    Some(BodySnapshot2d {
                        entity: &actor.name,
                        position: self.world.body_state(actor.body)?.position.to_array(),
                    })
                })
                .collect(),
            sensor_events: &self.sensor_events.rows,
        }
    }
}
