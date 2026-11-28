use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_gameplay::ability::Targeting;
use zeph_gameplay::character::{
    CameraCast, CameraRig, CameraRigConfig, Interaction, InteractionCandidate, InteractionConfig,
    Respawn, RespawnConfig,
};
use zeph_input::{Action, PlayerActions};
use zeph_physics::{
    BodyDesc3d, BodyHandle, BodyKind, CharacterMotor3d, CollisionLayers, MotorConfig3d,
    MotorIntent3d, PhysicsError, PhysicsWorld3d, Shape3d,
};
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

use crate::{EditorCamera, Entity, EntityScene, Project};

mod checkpoint_shot;
mod collision;
mod root_motion;
mod trial;
mod trigger_connections;
mod triggers;

use checkpoint_shot::CheckpointShot;
pub use collision::CharacterCollisionSettings;
use root_motion::RootMotion;
pub use root_motion::{RootMotionSettings, RootMotionSnapshot};
use trial::Trial;
pub use trial::{
    ProjectileSnapshot, TrialContactSettings, TrialDelivery, TrialSettings, TrialSnapshot,
    TrialSummary, TrialTargetSettings, TrialTargetSnapshot,
};
pub use trigger_connections::{
    MAX_TRIGGER_CONNECTIONS, TriggerConnection, validate_trigger_connections,
};
pub use triggers::{CharacterTriggerEvent, CharacterTriggerPhase};

const ALL_COLLIDERS: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MovementBasis {
    World,
    ActorHeading,
    CameraYaw,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterSettings {
    pub actor: String,
    #[serde(default)]
    pub motor: MotorConfig3d,
    #[serde(
        default,
        skip_serializing_if = "CharacterCollisionSettings::is_default"
    )]
    pub collision: CharacterCollisionSettings,
    #[serde(default)]
    pub camera: CameraRigConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub movement_basis: Option<MovementBasis>,
    #[serde(default)]
    pub interaction: InteractionConfig,
    #[serde(default)]
    pub respawn: RespawnConfig,
    pub colliders: Vec<CharacterCollider>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoints: Vec<CheckpointTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<Box<TrialSettings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<Box<RootMotionSettings>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterCollider {
    pub entity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub membership: Option<Vec<AssetId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<PlatformMotion>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trigger: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<TriggerConnection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformMotion {
    pub axis: [f32; 3],
    pub amplitude: f32,
    pub period_seconds: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointTarget {
    pub entity: String,
    pub spawn: String,
}

impl CharacterSettings {
    pub fn resolved_movement_basis(&self) -> MovementBasis {
        self.movement_basis.unwrap_or_else(|| {
            if self.extracts_root_yaw() {
                MovementBasis::ActorHeading
            } else {
                MovementBasis::World
            }
        })
    }

    fn extracts_root_yaw(&self) -> bool {
        self.root_motion
            .as_ref()
            .is_some_and(|root| root.extract_yaw)
    }

    pub(crate) fn validate(&self, scene: &EntityScene) -> Result<()> {
        self.motor.validate()?;
        self.camera.validate()?;
        self.interaction.validate()?;
        if let Some(settings) = &self.root_motion {
            settings.validate()?;
            if let Some(avatar) = &settings.avatar {
                ensure!(
                    scene
                        .root_motion_avatar_candidates(&self.actor)
                        .any(|entity| &entity.id == avatar),
                    "root motion avatar {avatar:?} must be a child of the character actor without an assigned visual"
                );
            }
        }
        let actor = root(scene, &self.actor)?;
        if self.extracts_root_yaw() || self.resolved_movement_basis() == MovementBasis::ActorHeading
        {
            ensure!(
                (actor.transform.local().rotation * Vec3::NEG_Z)
                    .with_y(0.0)
                    .length_squared()
                    > 1e-8,
                "root yaw and actor-relative movement require a horizontal actor heading"
            );
        }
        Respawn::new(self.respawn, feet(actor))?;
        ensure!(
            actor.transform.scale == [1.0; 3],
            "character actor root must have unit scale"
        );
        ensure!(
            self.colliders.len() <= scene.entities.len(),
            "too many character colliders"
        );
        ensure!(
            self.checkpoints.len() <= scene.entities.len(),
            "too many checkpoint targets"
        );
        let mut occupied = HashSet::from([self.actor.as_str()]);
        for collider in &self.colliders {
            root(scene, &collider.entity)?;
            ensure!(
                occupied.insert(&collider.entity),
                "character motion or collider has conflicting ownership at {:?}",
                collider.entity
            );
            if let Some(motion) = collider.motion {
                motion.validate()?;
            }
            if !collider.connections.is_empty() {
                ensure!(
                    collider.trigger,
                    "collider {:?} needs to be a trigger before connecting events",
                    collider.entity
                );
            }
        }
        for target in &self.checkpoints {
            root(scene, &target.entity)?;
            let spawn = root(scene, &target.spawn)?;
            ensure!(
                occupied.insert(&target.entity),
                "checkpoint target {:?} must be a separate entity",
                target.entity
            );
            ensure!(
                !self
                    .colliders
                    .iter()
                    .any(|collider| collider.entity == target.spawn),
                "checkpoint spawn {:?} cannot be a collider",
                target.spawn
            );
            Respawn::new(self.respawn, feet(spawn))?;
        }
        if let Some(trial) = &self.trial {
            occupied.extend(self.checkpoints.iter().map(|target| target.spawn.as_str()));
            trial.validate(scene, occupied)?;
        }
        Ok(())
    }
}

impl PlatformMotion {
    fn validate(self) -> Result<()> {
        ensure!(
            Vec3::from_array(self.axis).try_normalize().is_some()
                && (0.0..=500.0).contains(&self.amplitude)
                && (0.5..=600.0).contains(&self.period_seconds),
            "platform motion needs a finite nonzero axis, amplitude from 0 to 500, and period from 0.5 to 600 seconds"
        );
        Ok(())
    }

    fn offset(self, time: f64) -> Vec3 {
        let phase = time / f64::from(self.period_seconds) * std::f64::consts::TAU;
        Vec3::from_array(self.axis).normalize() * (self.amplitude * phase.sin() as f32)
    }
}

fn root<'a>(scene: &'a EntityScene, id: &str) -> Result<&'a Entity> {
    let node = scene
        .entities
        .iter()
        .find(|entity| entity.id == id)
        .with_context(|| format!("unknown character entity {id:?}"))?;
    ensure!(
        node.parent.is_none(),
        "character entity {id:?} must be a root (no parent transforms)"
    );
    Ok(node)
}

fn feet(node: &Entity) -> Vec3 {
    Vec3::from_array(node.transform.translation)
}

struct Terrain {
    name: String,
    body: BodyHandle,
    entity: EntityId,
    origin: Vec3,
    motion: Option<PlatformMotion>,
}

struct Checkpoint {
    id: String,
    position: Vec3,
    spawn: Vec3,
}

pub(super) struct CharacterScene {
    world: PhysicsWorld3d,
    terrain: Vec<Terrain>,
    heightfield: Option<BodyHandle>,
    targets: Vec<Checkpoint>,
    actor: EntityId,
    motor: CharacterMotor3d,
    motor_config: MotorConfig3d,
    camera: CameraRig,
    camera_mask: u32,
    movement_basis: MovementBasis,
    interaction: Interaction,
    respawn: Respawn,
    original_spawn: Vec3,
    authored_rotation: Quat,
    facing: Vec3,
    orbit: Vec2,
    zoom: f32,
    tick: u64,
    last_interaction: Option<usize>,
    checkpoint_shot: Option<CheckpointShot>,
    respawns: u64,
    trial: Option<Trial>,
    root_motion: Option<RootMotion>,
    triggers: triggers::Triggers,
    connections: trigger_connections::Connections,
}

#[derive(Debug, Serialize)]
pub struct CharacterSnapshot<'a> {
    pub tick: u64,
    pub feet: [f32; 3],
    pub velocity: [f32; 3],
    pub grounded: bool,
    pub ground: Option<&'a str>,
    pub ground_normal: [f32; 3],
    pub hit_ceiling: bool,
    pub camera_eye: [f32; 3],
    pub camera_target: [f32; 3],
    pub camera_distance: f32,
    pub camera_obstructed: bool,
    pub checkpoint: [f32; 3],
    pub last_interaction: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_shot: Option<bool>,
    pub respawns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial: Option<TrialSnapshot<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<RootMotionSnapshot>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub trigger_events: &'a [CharacterTriggerEvent],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlapping_triggers: Vec<&'a str>,
}

impl CharacterScene {
    pub(crate) fn avatar_sample(&self) -> Option<(f32, f32)> {
        let root = self.root_motion.as_ref()?;
        let phase = root.snapshot().phase_seconds as f32;
        let yaw = if root.extract_yaw {
            0.0
        } else {
            self.heading_angle()
        };
        Some((phase, yaw))
    }

    pub fn new(
        project: &Project,
        settings: &CharacterSettings,
        scene: &EntityScene,
        entities: &HashMap<EntityId, String>,
        runtime: &mut Runtime,
        checkpoint_camera: Option<(EditorCamera, u16)>,
    ) -> Result<Self> {
        let root_motion = settings
            .root_motion
            .as_ref()
            .map(|settings| RootMotion::load(project, settings))
            .transpose()?;
        let handle_for = |name: &str| {
            entities
                .iter()
                .find_map(|(&id, entity)| (entity == name).then_some(id))
                .with_context(|| format!("missing runtime entity {name:?}"))
        };
        let dt = 1.0 / FIXED_HZ as f32;
        let collision = settings.resolve_collision_layers(project.collision_layers())?;
        let mut world = PhysicsWorld3d::new(Vec3::ZERO, dt)?;
        let mut triggers = triggers::Triggers::new(collision.triggers);
        let mut terrain = Vec::with_capacity(settings.colliders.len());
        for (spec, membership) in settings.colliders.iter().zip(collision.boxes) {
            let entity = root(scene, &spec.entity)?;
            let transform = entity.transform.local();
            let body = world.insert_body(BodyDesc3d {
                kind: if spec.motion.is_some() {
                    BodyKind::Kinematic
                } else {
                    BodyKind::Static
                },
                position: transform.translation,
                rotation: transform.rotation,
                ..Default::default()
            })?;
            world.insert_shape_with_sensor(
                body,
                Shape3d::Box {
                    half_extents: transform.scale.abs(),
                },
                CollisionLayers::new(membership, ALL_COLLIDERS),
                spec.trigger,
            )?;
            if spec.trigger {
                triggers.insert(body, &spec.entity);
            }
            terrain.push(Terrain {
                name: spec.entity.clone(),
                body,
                entity: handle_for(&spec.entity)?,
                origin: transform.translation,
                motion: spec.motion,
            });
        }
        let heightfield = scene
            .terrain
            .as_ref()
            .map(|terrain| terrain.insert_collider(&mut world, collision.terrain))
            .transpose()?;
        world.step();
        let source = root(scene, &settings.actor)?;
        let authored_rotation = source.transform.local().rotation;
        let original_spawn = feet(source);
        let motor_config = MotorConfig3d {
            collision_mask: collision.motor,
            ..settings.motor
        };
        let motor = spawn_motor(&world, motor_config, settings.respawn, original_spawn)
            .context("resolve character spawn")?;
        let state = motor.state();
        let actor = handle_for(&settings.actor)?;
        runtime.publish_translation(actor, state.feet)?;
        let mut camera = CameraRig::new(settings.camera, state.feet)?;
        camera.snap(state.feet, |cast| {
            camera_cast(&world, cast, collision.camera)
        })?;
        let targets = settings
            .checkpoints
            .iter()
            .map(|target| {
                Ok(Checkpoint {
                    id: target.entity.clone(),
                    position: feet(root(scene, &target.entity)?),
                    spawn: feet(root(scene, &target.spawn)?),
                })
            })
            .collect::<Result<_>>()?;
        let trial = settings
            .trial
            .as_ref()
            .map(|config| Trial::new(config, scene, handle_for))
            .transpose()?;
        Ok(Self {
            world,
            terrain,
            heightfield,
            targets,
            actor,
            motor,
            motor_config,
            camera,
            camera_mask: collision.camera,
            movement_basis: settings.resolved_movement_basis(),
            interaction: Interaction::new(settings.interaction)?,
            respawn: Respawn::new(settings.respawn, state.feet)?,
            original_spawn: state.feet,
            authored_rotation,
            facing: if root_motion.as_ref().is_some_and(|root| root.extract_yaw) {
                heading_direction(authored_rotation)
            } else {
                Vec3::NEG_Z
            },
            orbit: Vec2::ZERO,
            zoom: 0.0,
            tick: 0,
            last_interaction: None,
            checkpoint_shot: checkpoint_camera.map(CheckpointShot::new),
            respawns: 0,
            trial,
            root_motion,
            triggers,
            connections: trigger_connections::Connections::new(&settings.colliders),
        })
    }

    pub fn camera(&self) -> &CameraRig {
        &self.camera
    }

    pub fn shot_camera(&self) -> Option<&EditorCamera> {
        self.checkpoint_shot.as_ref()?.camera_at(self.tick)
    }

    pub fn position(&self) -> Vec3 {
        self.motor.state().feet
    }

    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        let delta = Vec2::new(-yaw, -pitch);
        if delta.is_finite() {
            self.orbit = (self.orbit + delta).clamp(Vec2::splat(-6.3), Vec2::splat(6.3));
        }
    }

    pub fn zoom(&mut self, distance: f32) {
        if distance.is_finite() {
            self.zoom = (self.zoom + distance).clamp(-100.0, 100.0);
        }
    }

    pub fn step(&mut self, actions: PlayerActions, runtime: &mut Runtime) -> Result<()> {
        let dt = self.world.fixed_dt();
        let tick = self
            .tick
            .checked_add(1)
            .context("character clock overflow")?;
        let seconds = tick as f64 / f64::from(FIXED_HZ);
        for item in &self.terrain {
            if let Some(motion) = item.motion {
                let current = self
                    .world
                    .body_state(item.body)
                    .context("missing moving platform")?;
                let next = item.origin + motion.offset(seconds);
                self.world
                    .set_body_linear_velocity(item.body, (next - current.position) / dt)?;
            }
        }
        self.world.step();
        self.world.drain_contact_events().for_each(drop);
        for item in self.terrain.iter().filter(|item| item.motion.is_some()) {
            let state = self
                .world
                .body_state(item.body)
                .context("missing moving platform")?;
            runtime.publish_translation(item.entity, state.position)?;
        }
        let reset = actions.pressed(Action::Reset);
        let restart = reset && self.trial.is_some();
        let shot_active = self
            .checkpoint_shot
            .as_ref()
            .is_some_and(|shot| shot.camera_at(tick).is_some());
        let active = !restart && !shot_active && self.trial.as_ref().is_none_or(Trial::active);
        let [x, z] = if active { actions.movement() } else { [0.0; 2] };
        let movement = Vec3::new(x, 0.0, z).clamp_length_max(1.0);
        let extract_yaw = self
            .root_motion
            .as_ref()
            .is_some_and(|root| root.extract_yaw);
        let heading = self.movement_heading(extract_yaw);
        let world_movement = heading.map_or(movement, |forward| {
            Vec3::new(-forward.z, 0.0, forward.x) * movement.x - forward * movement.z
        });
        if !extract_yaw && let Some(facing) = world_movement.try_normalize() {
            self.facing = facing;
        }
        let jump = active && actions.pressed(Action::Jump);
        let root_step = self.root_motion.as_ref().map(|root| {
            let input = if reset {
                Vec2::ZERO
            } else {
                Vec2::new(movement.x, movement.z)
            };
            let heading = heading.map(|forward| Vec2::new(forward.x, forward.z));
            root.request(input, heading)
        });
        let mut state = if let Some(step) = &root_step {
            self.motor
                .step_root_motion(&self.world, step.displacement(), jump)?
        } else {
            self.motor.step(
                &self.world,
                MotorIntent3d {
                    movement: world_movement,
                    jump,
                },
            )?
        };
        let mut rotation = if extract_yaw {
            let yaw = root_step
                .expect("yaw extraction needs root motion")
                .total_yaw();
            let rotation = Quat::from_rotation_y(yaw) * self.authored_rotation;
            self.facing = heading_direction(rotation);
            Some(rotation)
        } else {
            None
        };
        self.interact(
            active && actions.pressed(Action::Interact),
            state.feet,
            tick,
        )?;
        let respawn = self.respawn.destination(state.feet, reset);
        if let Some(destination) = respawn {
            if let Some(shot) = &mut self.checkpoint_shot {
                shot.clear();
            }
            let destination = if restart {
                self.original_spawn
            } else {
                destination
            };
            let spawn =
                |feet| spawn_motor(&self.world, self.motor_config, self.respawn.config(), feet);
            self.motor = spawn(destination).or_else(|_| spawn(self.original_spawn))?;
            state = self.motor.state();
            self.camera.snap(state.feet, |cast| {
                camera_cast(&self.world, cast, self.camera_mask)
            })?;
            self.respawns = self.respawns.saturating_add(1);
            if extract_yaw {
                self.facing = heading_direction(self.authored_rotation);
                rotation = Some(self.authored_rotation);
            }
        }
        let [yaw, pitch, zoom] = if shot_active {
            [0.0; 3]
        } else {
            actions.camera()
        };
        if yaw != 0.0 || pitch != 0.0 {
            self.orbit(
                yaw * 120.0_f32.to_radians() * dt,
                pitch * 90.0_f32.to_radians() * dt,
            );
        }
        if zoom != 0.0 {
            self.zoom(zoom * 4.0 * dt);
        }
        if self.zoom != 0.0 {
            let distance = (self.camera.config().distance + self.zoom).clamp(0.5, 32.0);
            self.camera.set_distance(distance, state.feet, |cast| {
                camera_cast(&self.world, cast, self.camera_mask)
            })?;
            self.zoom = 0.0;
        }
        self.camera
            .step(state.feet, std::mem::take(&mut self.orbit), dt, |cast| {
                camera_cast(&self.world, cast, self.camera_mask)
            })?;
        if let Some(rotation) = rotation {
            runtime.publish_rigid_pose(self.actor, state.feet, rotation)?;
        } else {
            runtime.publish_translation(self.actor, state.feet)?;
        }
        if restart {
            if !extract_yaw {
                self.facing = Vec3::NEG_Z;
            }
            self.respawn.set_checkpoint(self.original_spawn)?;
            self.last_interaction = None;
        }
        let aim = self.aim();
        if let Some(trial) = &mut self.trial {
            if restart {
                trial.restart(runtime)?;
            } else if active {
                trial.step(
                    tick,
                    actions.pressed(Action::Ability),
                    aim,
                    self.motor_config,
                    &self.world,
                    runtime,
                )?;
            }
        }
        if let Some((root, step)) = self.root_motion.as_mut().zip(root_step) {
            if respawn.is_some() {
                root.reset();
            } else {
                root.commit(step);
            }
        }
        self.triggers.update(
            &self.world,
            &self.motor,
            active && respawn.is_none() && actions.pressed(Action::Interact),
        )?;
        self.connections.dispatch(self.triggers.events(), runtime)?;
        #[cfg(feature = "luau")]
        if !self.triggers.events().is_empty() {
            runtime.publish_script_trigger_events(
                self.triggers
                    .events()
                    .iter()
                    .map(|event| (event.trigger.as_ref(), event.phase.as_str())),
            );
        }
        self.tick = tick;
        Ok(())
    }

    fn movement_heading(&self, extract_yaw: bool) -> Option<Vec3> {
        match self.movement_basis {
            MovementBasis::World => None,
            MovementBasis::ActorHeading if extract_yaw => Some(self.facing),
            MovementBasis::ActorHeading => Some(heading_direction(self.authored_rotation)),
            // Use the accepted camera orientation at the start of the fixed tick.
            MovementBasis::CameraYaw => Some(self.camera.facing()),
        }
    }

    fn interact(&mut self, pressed: bool, feet: Vec3, tick: u64) -> Result<()> {
        let origin = feet + Vec3::Y * self.motor_config.height * 0.5;
        let candidates = self
            .targets
            .iter()
            .enumerate()
            .map(|(id, target)| InteractionCandidate {
                id,
                position: target.position,
            });
        if let Some(id) =
            self.interaction
                .request(pressed, origin, self.facing, candidates, |from, target| {
                    let delta = target.position - from;
                    let distance = delta.length();
                    if distance <= 1e-4 {
                        return Ok::<_, PhysicsError>(true);
                    }
                    Ok(self
                        .world
                        .raycast_solids(from, delta, distance - 1e-4, ALL_COLLIDERS)?
                        .is_none())
                })?
        {
            let spawn = self.targets[id].spawn;
            if let Ok(probe) =
                spawn_motor(&self.world, self.motor_config, self.respawn.config(), spawn)
            {
                self.respawn.set_checkpoint(probe.state().feet)?;
                self.last_interaction = Some(id);
                if let Some(shot) = &mut self.checkpoint_shot {
                    shot.start(tick);
                }
            }
        }
        Ok(())
    }

    fn aim(&self) -> trial::Aim {
        trial::Aim {
            origin: self.position() + Vec3::Y * self.motor_config.height * 0.5,
            direction: self.facing,
        }
    }

    fn heading_angle(&self) -> f32 {
        (-self.facing.x).atan2(-self.facing.z)
    }

    pub fn trial_summary(&self) -> Option<TrialSummary> {
        self.trial.as_ref().map(|trial| trial.summary(self.tick))
    }

    pub fn trial_aim(&self) -> Option<(Vec3, Vec3, Targeting, bool)> {
        let trial = self.trial.as_ref()?;
        let pulse = trial.recent_pulse(self.tick);
        let aim = if trial.traveling() {
            self.aim()
        } else {
            pulse.map_or_else(|| self.aim(), |pulse| pulse.aim)
        };
        Some((
            aim.origin,
            aim.direction,
            trial.targeting(),
            pulse.is_some(),
        ))
    }

    pub fn trial_pulse_endpoint(&self) -> Option<Vec3> {
        self.trial.as_ref()?.recent_pulse(self.tick)?.endpoint
    }

    pub(crate) fn traveling_trial(&self) -> bool {
        self.trial.as_ref().is_some_and(Trial::traveling)
    }

    pub(crate) fn trial_flight_markers(&self) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        self.trial.iter().flat_map(Trial::flight_markers)
    }

    pub(crate) fn respawns(&self) -> u64 {
        self.respawns
    }

    pub fn snapshot(&self) -> CharacterSnapshot<'_> {
        let state = self.motor.state();
        let shot = self.shot_camera().copied();
        CharacterSnapshot {
            tick: self.tick,
            feet: state.feet.to_array(),
            velocity: state.velocity.to_array(),
            grounded: state.grounded,
            ground: state.ground.and_then(|body| {
                self.terrain
                    .iter()
                    .find(|item| item.body == body)
                    .map(|item| item.name.as_str())
                    .or_else(|| (self.heightfield == Some(body)).then_some("terrain"))
            }),
            ground_normal: state.ground_normal.to_array(),
            hit_ceiling: state.hit_ceiling,
            camera_eye: shot.map_or_else(|| self.camera.eye().to_array(), EditorCamera::eye),
            camera_target: shot
                .map_or_else(|| self.camera.target().to_array(), EditorCamera::target),
            camera_distance: shot.map_or_else(|| self.camera.distance(), EditorCamera::distance),
            camera_obstructed: shot.is_none() && self.camera.obstructed(),
            checkpoint: self.respawn.checkpoint().to_array(),
            last_interaction: self.last_interaction.map(|id| self.targets[id].id.as_str()),
            checkpoint_shot: self.checkpoint_shot.as_ref().map(|_| shot.is_some()),
            respawns: self.respawns,
            trigger_events: self.triggers.events(),
            overlapping_triggers: self.triggers.overlapping(),
            trial: self
                .trial
                .as_ref()
                .map(|trial| trial.snapshot(self.tick, self.aim())),
            root_motion: self.root_motion.as_ref().map(|root| {
                let mut snapshot = root.snapshot();
                snapshot.heading_degrees =
                    root.extract_yaw.then(|| self.heading_angle().to_degrees());
                snapshot
            }),
        }
    }
}

fn heading_direction(rotation: Quat) -> Vec3 {
    (rotation * Vec3::NEG_Z).with_y(0.0).normalize()
}

fn spawn_motor(
    world: &PhysicsWorld3d,
    config: MotorConfig3d,
    respawn: RespawnConfig,
    feet: Vec3,
) -> Result<CharacterMotor3d> {
    let mut motor = CharacterMotor3d::new(config, feet)?;
    let state = motor.respawn(world, feet)?;
    Respawn::new(respawn, state.feet)?;
    Ok(motor)
}

fn camera_cast(
    world: &PhysicsWorld3d,
    cast: CameraCast,
    mask: u32,
) -> Result<Option<f32>, PhysicsError> {
    Ok(world
        .sphere_cast(
            cast.origin,
            cast.direction,
            cast.distance,
            cast.radius,
            mask,
        )?
        .map(|hit| (hit.distance - 0.02).max(0.0)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{Project, SceneRenderer};

    #[test]
    fn authored_spawn_remains_editable_when_play_rejects_penetration() -> Result<()> {
        let project = Project::read_manifest(
            br#"{
            "version":1,"title":"Overlap","default_scene":"course","scenes":[{
                "id":"course","title":"Course","background":[0,0,0],"geometry":{
                    "type":"entities",
                    "entities":[{"id":"actor","name":"Character","visual":{"type":"cube"}},
                    {"id":"solid","name":"Solid","transform":{"scale":[20,20,20]}}],
                    "character":{"actor":"actor","colliders":[{"entity":"solid"}]}
                }}]
        }"#
            .as_slice(),
        )?;
        let extent = zeph_rhi::Extent {
            width: 960,
            height: 600,
        };
        let mut authored = SceneRenderer::authored(&project, 0)?;
        assert!(!authored.has_character());
        assert_eq!(
            authored
                .frame(&project, extent, Duration::ZERO)?
                .vertex_count(),
            36
        );
        assert!(authored.authored_pick_frame(extent).is_some());
        let error = SceneRenderer::new(&project, 0)
            .err()
            .context("embedded spawn should fail")?;
        assert!(format!("{error:#}").contains("resolve character spawn"));
        Ok(())
    }

    #[test]
    fn spawn_recovery_cannot_install_a_checkpoint_below_the_kill_plane() -> Result<()> {
        let config = MotorConfig3d::default();
        let respawn = RespawnConfig { kill_plane: -0.02 };
        let mut world = PhysicsWorld3d::new(Vec3::ZERO, 1.0 / 60.0)?;
        let roof = world.insert_body(BodyDesc3d {
            kind: BodyKind::Static,
            position: Vec3::new(0.0, 1.72, 0.0),
            ..Default::default()
        })?;
        world.insert_shape(
            roof,
            Shape3d::Box {
                half_extents: Vec3::new(2.0, 0.10, 2.0),
            },
            CollisionLayers::ALL,
        )?;
        let mut probe = CharacterMotor3d::new(config, Vec3::ZERO)?;
        assert!(probe.respawn(&world, Vec3::ZERO)?.feet.y < respawn.kill_plane);
        assert!(spawn_motor(&world, config, respawn, Vec3::ZERO).is_err());
        Ok(())
    }
}
