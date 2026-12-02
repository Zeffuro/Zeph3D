use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec2, Vec3};
use serde::Serialize;
use zeph_input::PlayerActions;
use zeph_physics::{
    BodyDesc2d, BodyHandle, BodyKind, CollisionLayers, ContactKind, PhysicsWorld2d, ShapeHandle,
};
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

use crate::{
    CharacterTriggerPhase, EntityScene, behavior_machine_runtime::BehaviorMachines,
    character::TriggerConnections, entity_scene::world_matrix,
};

use super::{ColliderPlacement, movement_speed};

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

pub(crate) struct PhysicsScene2d {
    world: PhysicsWorld2d,
    actors: Vec<Actor>,
    actor_by_body: HashMap<BodyHandle, usize>,
    actor_by_name: HashMap<String, usize>,
    sensor_by_body: HashMap<BodyHandle, String>,
    sensor_events: Vec<SensorEvent2d>,
    connections: TriggerConnections,
    pub(crate) has_dynamic_bodies: bool,
}

impl PhysicsScene2d {
    pub(crate) fn new(scene: &EntityScene, ids: &HashMap<EntityId, String>) -> Result<Self> {
        let mut world = PhysicsWorld2d::new(Vec2::new(0.0, -9.81), 1.0 / FIXED_HZ as f32)?;
        let mut actors = Vec::new();
        let mut actor_by_body = HashMap::new();
        let mut actor_by_name = HashMap::new();
        let mut sensor_by_body = HashMap::new();
        let mut has_dynamic_bodies = false;
        let by_name: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        let (order, parents) = scene.layout()?;
        let mut worlds = vec![Mat4::IDENTITY; scene.entities.len()];
        for index in order {
            let entity = &scene.entities[index];
            let parent = parents[index].map(|p| worlds[p]);
            worlds[index] = world_matrix(entity, parent)?;
            let Some(collider) = entity.components.collider_2d() else {
                continue;
            };
            let placement = ColliderPlacement::from_world(worlds[index], collider)?;
            let mover = movement_speed(entity);
            let rigid = entity.components.rigid_body_2d();
            let body = world.insert_body(BodyDesc2d {
                kind: if rigid.is_some() {
                    BodyKind::Dynamic
                } else if mover.is_some() {
                    BodyKind::Kinematic
                } else {
                    BodyKind::Static
                },
                position: placement.position,
                rotation: placement.rotation,
                ..Default::default()
            })?;
            let shape = world.insert_shape_at(
                body,
                placement.shape,
                CollisionLayers::ALL,
                placement.offset,
                collider.sensor,
            )?;
            if collider.sensor {
                sensor_by_body.insert(body, entity.id.clone());
            } else {
                let local = entity.transform.local();
                let motion = if let Some(rigid) = rigid {
                    world.set_gravity_scale(body, rigid.gravity_scale)?;
                    has_dynamic_bodies = true;
                    let basis = worlds[index];
                    let handedness = basis.x_axis.truncate().cross(basis.y_axis.truncate()).z;
                    Motion::Dynamic {
                        initial_angle: placement.rotation,
                        local_rotation: local.rotation,
                        turn_sign: handedness.signum()
                            * local.scale.x.signum()
                            * local.scale.y.signum(),
                    }
                } else if let Some(speed) = mover {
                    Motion::Character { shape, speed }
                } else {
                    continue;
                };
                actor_by_body.insert(body, actors.len());
                actor_by_name.insert(entity.id.clone(), actors.len());
                actors.push(Actor {
                    name: entity.id.clone(),
                    entity: *by_name
                        .get(entity.id.as_str())
                        .context("missing 2D runtime entity")?,
                    body,
                    motion,
                    resolved_speed: 0.0,
                    origin: placement.position,
                    local_origin: local.translation,
                    parent_inverse: parent.unwrap_or(Mat4::IDENTITY).inverse(),
                });
            }
        }
        for actor in &actors {
            if let Motion::Character { shape, .. } = actor.motion {
                world
                    .move_character(actor.body, shape, Vec2::ZERO)
                    .with_context(|| format!("2D character {:?} spawn", actor.name))?;
            }
        }
        Ok(Self {
            world,
            actors,
            actor_by_body,
            actor_by_name,
            sensor_by_body,
            sensor_events: Vec::new(),
            has_dynamic_bodies,
            connections: TriggerConnections::new(
                scene
                    .sensor_connections
                    .iter()
                    .map(|(sensor, connections)| (sensor.as_str(), connections.as_slice())),
            ),
        })
    }

    pub(crate) fn has_movement(&self) -> bool {
        !self.actors.is_empty()
    }

    pub(crate) fn movement_speed(&self, name: &str) -> Option<f32> {
        self.actor_by_name
            .get(name)
            .map(|&index| self.actors[index].resolved_speed)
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
        self.sensor_events.clear();
        for event in self.world.drain_contact_events() {
            let [first, second] = event.bodies;
            if let Some((sensor, &actor)) = self
                .sensor_by_body
                .get(&first)
                .zip(self.actor_by_body.get(&second))
                .or_else(|| {
                    self.sensor_by_body
                        .get(&second)
                        .zip(self.actor_by_body.get(&first))
                })
            {
                self.sensor_events.push(SensorEvent2d {
                    sensor: sensor.clone(),
                    body: self.actors[actor].name.clone(),
                    phase: match event.kind {
                        ContactKind::Started => SensorPhase2d::Entered,
                        ContactKind::Stopped => SensorPhase2d::Exited,
                    },
                });
            }
        }
        self.connections.dispatch(
            self.sensor_events.iter().map(SensorEvent2d::trigger_event),
            runtime,
        )?;
        #[cfg(feature = "luau")]
        if !self.sensor_events.is_empty() {
            runtime.publish_script_trigger_events(self.sensor_events.iter().map(|event| {
                (
                    event.sensor.as_str(),
                    match event.phase {
                        SensorPhase2d::Entered => "entered",
                        SensorPhase2d::Exited => "exited",
                    },
                )
            }));
        }
        Ok(())
    }

    pub(crate) fn trigger_events(&self) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.sensor_events.iter().map(SensorEvent2d::trigger_event)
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
            sensor_events: &self.sensor_events,
        }
    }
}
