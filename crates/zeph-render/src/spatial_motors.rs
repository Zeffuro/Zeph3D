use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::Serialize;
use zeph_input::{Action, PlayerActions};
use zeph_physics::{
    BodyDesc3d, BodyHandle, BodyKind, CharacterMotor3d, CollisionLayers, MotorIntent3d,
    PhysicsWorld3d, Shape3d,
};
use zeph_scene::{EntityId, Runtime, trigger_events::SceneTriggerEvent};

use crate::{
    CharacterTriggerPhase, CollisionLayer, Entity, EntityScene,
    animation_machine::AnimationControllerSample,
    behavior_machine::BehaviorMotion,
    behavior_machine_runtime::BehaviorMachines,
    camera::{ObstacleBox, ObstacleShape},
    character::{TriggerAreas, Triggers, facing_yaw, heading_direction},
    entity_scene::world_matrix,
};

#[derive(Debug, Serialize)]
pub struct SpatialMotorSnapshot<'a> {
    pub entity: &'a str,
    pub feet: [f32; 3],
    pub grounded: bool,
    pub horizontal_speed: f32,
    pub vertical_speed: f32,
}

pub(crate) struct SpatialMotors {
    fixed_dt: f32,
    actors: Vec<Actor>,
    triggered: Vec<usize>,
}

struct Actor {
    name: String,
    entity: EntityId,
    motor: CharacterMotor3d,
    triggers: Triggers,
    feet_offset: f32,
    local_from_world: Mat4,
    facing: Option<Facing>,
    heading: Vec3,
}

struct Facing {
    authored_world: Quat,
    local_from_world: Quat,
}

impl SpatialMotors {
    pub(crate) fn new(
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
        runtime: &mut Runtime,
        collisions: Option<(&PhysicsWorld3d, &TriggerAreas)>,
    ) -> Result<Option<Self>> {
        if !scene
            .entities
            .iter()
            .any(|entity| entity.components.character_motor_3d().is_some())
        {
            return Ok(None);
        }
        let (collision_world, trigger_areas) = collisions.context("missing 3D collision world")?;
        let fixed_dt = collision_world.fixed_dt();
        let by_name: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        let (order, parents) = scene.layout()?;
        let mut worlds = vec![Mat4::IDENTITY; scene.entities.len()];
        let mut actors = Vec::new();
        for index in order {
            let entity = &scene.entities[index];
            let parent = parents[index].map(|index| worlds[index]);
            worlds[index] = world_matrix(entity, parent)?;
            let Some(settings) = entity.components.character_motor_3d() else {
                continue;
            };
            let parent = parent.unwrap_or(Mat4::IDENTITY);
            let facing = if settings.face_movement {
                let parent_rotation = facing_parent_rotation(parent)
                    .with_context(|| format!("3D character motor on {:?}", entity.id))?;
                Some(Facing {
                    authored_world: parent_rotation * entity.transform.local().rotation,
                    local_from_world: parent_rotation.conjugate(),
                })
            } else {
                None
            };
            let feet = worlds[index].w_axis.truncate() + Vec3::Y * settings.feet_offset;
            let mut motor = CharacterMotor3d::new(settings.motor, feet)
                .with_context(|| format!("create 3D character motor {:?}", entity.id))?;
            motor
                .respawn(collision_world, feet)
                .with_context(|| format!("resolve 3D character spawn {:?}", entity.id))?;
            let actor = Actor {
                name: entity.id.clone(),
                entity: *by_name
                    .get(entity.id.as_str())
                    .with_context(|| format!("missing runtime entity {:?}", entity.id))?,
                motor,
                triggers: trigger_areas.hierarchy_tracker(),
                feet_offset: settings.feet_offset,
                local_from_world: parent.inverse(),
                facing,
                heading: worlds[index].transform_vector3(Vec3::NEG_Z),
            };
            runtime.publish_translation(actor.entity, actor.local_translation())?;
            actors.push(actor);
        }
        actors.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(Some(Self {
            fixed_dt,
            actors,
            triggered: Vec::new(),
        }))
    }

    pub(crate) fn step(
        &mut self,
        actions: &PlayerActions,
        runtime: &mut Runtime,
        world: &PhysicsWorld3d,
        areas: &TriggerAreas,
    ) -> Result<()> {
        self.triggered.clear();
        for (index, actor) in self.actors.iter_mut().enumerate() {
            let motion = runtime
                .read_fixed_gameplay::<BehaviorMachines, _>(|machines| {
                    machines.motor_motion_3d(actor.entity)
                })
                .flatten();
            let [x, z] = match motion {
                Some(BehaviorMotion::PlayerInput) => actions.movement(),
                Some(BehaviorMotion::Motor3d { direction }) => direction,
                _ => [0.0; 2],
            };
            let movement = Vec3::new(x, 0.0, z);
            let jump = BehaviorMachines::take_motor_jump(runtime, actor.entity)
                || (matches!(motion, Some(BehaviorMotion::PlayerInput))
                    && actions.pressed(Action::Jump));
            actor
                .motor
                .step(world, MotorIntent3d { movement, jump })
                .with_context(|| format!("move 3D character {:?}", actor.name))?;
            actor.triggers.update(world, &actor.motor, false, areas)?;
            if !actor.triggers.events().is_empty() {
                self.triggered.push(index);
            }
            let translation = actor.local_translation();
            if let Some(facing) = &actor.facing
                && let Some(direction) = movement.try_normalize()
            {
                let yaw =
                    facing_yaw(direction) - facing_yaw(heading_direction(facing.authored_world));
                let rotation =
                    facing.local_from_world * Quat::from_rotation_y(yaw) * facing.authored_world;
                runtime.publish_rigid_pose(actor.entity, translation, rotation.normalize())?;
                actor.heading = direction;
            } else {
                runtime.publish_translation(actor.entity, translation)?;
            }
        }
        Ok(())
    }

    pub(crate) fn trigger_events(&self) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.triggered
            .iter()
            .flat_map(|&index| self.actors[index].triggers.events())
            .map(|event| (event.trigger.as_ref(), event.phase))
    }

    pub(crate) fn script_trigger_events(&self) -> impl Iterator<Item = SceneTriggerEvent<'_>> {
        self.triggered.iter().flat_map(|&index| {
            let actor = &self.actors[index];
            actor.triggers.script_events(actor.entity)
        })
    }

    pub(crate) fn sample(&self, name: &str) -> Option<AnimationControllerSample> {
        let index = self
            .actors
            .binary_search_by(|actor| actor.name.as_str().cmp(name))
            .ok()?;
        let actor = &self.actors[index];
        let snapshot = actor.snapshot(self.fixed_dt);
        Some(AnimationControllerSample::Spatial {
            grounded: snapshot.grounded,
            auto_stepping: actor.motor.state().auto_stepping,
            direction: crate::AnimationDirection::from_motion(
                actor.motor.state().locomotion_delta,
                actor.heading,
            ),
            horizontal_speed: snapshot.horizontal_speed,
            vertical_speed: snapshot.vertical_speed,
        })
    }

    pub(crate) fn snapshots(&self) -> Vec<SpatialMotorSnapshot<'_>> {
        self.actors
            .iter()
            .map(|actor| actor.snapshot(self.fixed_dt))
            .collect()
    }
}

impl Actor {
    fn local_translation(&self) -> Vec3 {
        self.local_from_world
            .transform_point3(self.motor.state().feet - Vec3::Y * self.feet_offset)
    }

    fn snapshot(&self, dt: f32) -> SpatialMotorSnapshot<'_> {
        let state = self.motor.state();
        SpatialMotorSnapshot {
            entity: &self.name,
            feet: state.feet.to_array(),
            grounded: state.grounded,
            horizontal_speed: state.locomotion_delta.length() / dt,
            vertical_speed: self.motor.vertical_speed(),
        }
    }
}

pub(crate) fn facing_parent_rotation(parent: Mat4) -> Result<Quat> {
    const TOLERANCE: f32 = 2e-5;
    let basis = Mat3::from_mat4(parent);
    let scale = basis.x_axis.length();
    let basis = basis * scale.recip();
    ensure!(
        (basis.transpose() * basis).abs_diff_eq(Mat3::IDENTITY, TOLERANCE)
            && basis.determinant() > 0.0,
        "face movement requires an unreflected parent with uniform world scale and no shear"
    );
    Ok(Quat::from_mat3(&basis).normalize())
}

pub(crate) fn insert_hierarchy_fixed_boxes<'a>(
    world: &mut PhysicsWorld3d,
    scene: &'a EntityScene,
    layers: &[CollisionLayer],
) -> Result<Vec<(&'a Entity, BodyHandle)>> {
    let colliders = scene.entities.iter().enumerate().filter(|(_, entity)| {
        entity.components.box_trigger_3d().is_some()
            || (entity.components.has_box_collider_3d()
                && entity.components.rigid_body_3d().is_none())
    });
    let world_poses = if colliders.clone().any(|(_, entity)| entity.parent.is_some()) {
        let (order, parents) = scene.layout()?;
        scene.authored_world_poses(&order, &parents)
    } else {
        Vec::new()
    };
    let mut boxes = Vec::new();
    for (index, entity) in colliders {
        let ObstacleBox {
            center,
            rotation,
            half_extents,
        } = if entity.parent.is_some() {
            ObstacleShape::HierarchyBox.at(world_poses[index])
        } else {
            let transform = entity.transform.local();
            ObstacleBox {
                center: transform.translation,
                rotation: transform.rotation,
                half_extents: transform.scale.abs(),
            }
        };
        let body = world
            .insert_body(BodyDesc3d {
                kind: BodyKind::Static,
                position: center,
                rotation,
                ..Default::default()
            })
            .with_context(|| format!("insert 3D box collider body {:?}", entity.id))?;
        let trigger = entity.components.box_trigger_3d();
        let membership =
            trigger.map_or(Ok(u32::MAX), |trigger| trigger.resolve_membership(layers))?;
        world
            .insert_shape_with_sensor(
                body,
                Shape3d::Box { half_extents },
                CollisionLayers::new(membership, u32::MAX),
                trigger.is_some(),
            )
            .with_context(|| format!("insert 3D box collider {:?}", entity.id))?;
        boxes.push((entity, body));
    }
    Ok(boxes)
}
