use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
    MotorIntent3d, MotorState3d, PhysicsError, PhysicsWorld3d, Shape3d,
};
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

#[cfg(any(feature = "luau", feature = "wasm"))]
use crate::physics_3d::{SpawnBoneTrigger3d, SpawnRigidBody3d};
use crate::{
    CheckpointShotSettings, Entity, EntityScene, Project,
    animation_machine::AnimationMachinePose,
    behavior_machine_runtime::BehaviorMachines,
    camera::{ObstacleBox, ShotCamera},
    physics_3d::{
        BoneTriggers, GRAVITY_3D, RigidBodies3d, ScriptRayBindings, ScriptRaySource,
        bone_trigger_connections, has_entity_scripts,
    },
    skinned::SkinSample,
};

mod checkpoint_shot;
mod collision;
mod foot_placement;
mod foot_placement_binding;
mod locomotion;
mod root_motion;
#[cfg(feature = "luau")]
mod scripted_shot;
mod snapshot;
mod trial;
mod trigger_connections;
mod triggers;

use checkpoint_shot::CheckpointShot;
pub use collision::CharacterCollisionSettings;
pub(crate) use foot_placement::FootPlacementPose;
pub use foot_placement::{
    FootContactSnapshot, FootEdgeSnapshot, FootPlacementJoint, FootPlacementSettings,
    FootPlacementSnapshot,
};
use foot_placement::{FootPlacement, FootPlacementPlayback};
pub use foot_placement_binding::FootPlacementBinding;
use locomotion::Locomotion;
pub(crate) use locomotion::LocomotionPose;
pub use locomotion::{AirborneClipSnapshot, LocomotionSettings, LocomotionSnapshot};
use root_motion::RootMotion;
pub use root_motion::{RootMotionSettings, RootMotionSnapshot};
pub use snapshot::CharacterSnapshot;
use trial::Trial;
pub use trial::{
    ProjectileSnapshot, TrialContactSettings, TrialDelivery, TrialSettings, TrialSnapshot,
    TrialSummary, TrialTargetSettings, TrialTargetSnapshot,
};
pub(crate) use trigger_connections::Connections as TriggerConnections;
pub use trigger_connections::{
    MAX_TRIGGER_CONNECTIONS, TriggerConnection, validate_trigger_connections,
};
pub use triggers::{CharacterTriggerEvent, CharacterTriggerPhase};
pub(crate) use triggers::{TriggerAreas, Triggers};

const ALL_COLLIDERS: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MovementBasis {
    World,
    ActorHeading,
    CameraYaw,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterFacing {
    Fixed,
    Movement,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterJumpSource {
    #[default]
    Input,
    StateMachine,
}

impl CharacterJumpSource {
    fn is_input(&self) -> bool {
        *self == Self::Input
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterSettings {
    pub actor: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub feet_offset: f32,
    #[serde(default)]
    pub motor: MotorConfig3d,
    #[serde(default, skip_serializing_if = "CharacterJumpSource::is_input")]
    pub jump_source: CharacterJumpSource,
    #[serde(
        default,
        skip_serializing_if = "CharacterCollisionSettings::is_default"
    )]
    pub collision: CharacterCollisionSettings,
    #[serde(default)]
    pub camera: CameraRigConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_pivot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub movement_basis: Option<MovementBasis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facing: Option<CharacterFacing>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locomotion: Option<Box<LocomotionSettings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foot_placement: Option<Box<FootPlacementBinding>>,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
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
    pub fn authored_feet(&self, actor: &Entity) -> Vec3 {
        feet(actor) + Vec3::Y * self.feet_offset
    }

    pub fn resolved_movement_basis(&self) -> MovementBasis {
        self.movement_basis.unwrap_or_else(|| {
            if self.extracts_root_yaw() {
                MovementBasis::ActorHeading
            } else {
                MovementBasis::World
            }
        })
    }

    pub fn resolved_facing(&self) -> CharacterFacing {
        self.facing.unwrap_or(if self.locomotion.is_some() {
            CharacterFacing::Movement
        } else {
            CharacterFacing::Fixed
        })
    }

    pub(crate) fn camera_config(&self, scene: &EntityScene) -> Result<CameraRigConfig> {
        let mut config = self.camera;
        if let Some(pivot) = self.camera_pivot.as_deref() {
            let pivot = scene
                .entities
                .iter()
                .find(|entity| {
                    entity.id == pivot && entity.parent.as_deref() == Some(self.actor.as_str())
                })
                .context("Camera pivot must be a direct child of the character actor")?;
            let [right, height, back] = pivot.transform.translation;
            config.target_height += height;
            config.look.pivot_offset[0] += right;
            config.look.pivot_offset[1] -= back;
        }
        config.validate()?;
        Ok(config)
    }

    fn extracts_root_yaw(&self) -> bool {
        self.root_motion
            .as_ref()
            .is_some_and(|root| root.extract_yaw)
    }

    pub(crate) fn validate(&self, scene: &EntityScene) -> Result<()> {
        self.motor.validate()?;
        self.camera_config(scene)?;
        if let Some(body) = &self.first_person_body {
            ensure!(
                scene
                    .character_branch(&self.actor)?
                    .any(|entity| &entity.id == body),
                "First-person body must be the character actor or one of its descendants"
            );
        }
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
        if let Some(settings) = &self.locomotion {
            ensure!(
                self.root_motion.is_none(),
                "character locomotion and root motion cannot be enabled together"
            );
            settings.asset(scene, &self.actor)?;
        }
        self.foot_placement_asset(scene)?;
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
        ensure!(
            self.feet_offset.is_finite(),
            "character feet offset must be finite"
        );
        Respawn::new(self.respawn, self.authored_feet(actor))?;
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

impl EntityScene {
    pub fn has_character_collider(&self, entity: &str) -> bool {
        self.character.as_ref().is_some_and(|settings| {
            settings
                .colliders
                .iter()
                .any(|collider| collider.entity == entity)
        })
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
    pub(crate) rigid_bodies: Option<RigidBodies3d>,
    rigid_triggers: crate::physics_3d::RigidTriggerEvents,
    bone_triggers: BoneTriggers,
    script_ray_bindings: ScriptRayBindings,
    terrain: Vec<Terrain>,
    heightfield: Option<BodyHandle>,
    targets: Vec<Checkpoint>,
    actor: EntityId,
    feet_offset: f32,
    motor: CharacterMotor3d,
    motor_config: MotorConfig3d,
    jump_source: CharacterJumpSource,
    camera: CameraRig,
    camera_mask: u32,
    movement_basis: MovementBasis,
    movement_facing: bool,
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
    shot_yaw_offset: Option<f32>,
    #[cfg(feature = "luau")]
    scripted_shots: scripted_shot::ScriptedShots,
    respawns: u64,
    trial: Option<Trial>,
    root_motion: Option<RootMotion>,
    locomotion: Option<Locomotion>,
    foot_placement: Option<FootPlacement>,
    triggers: Triggers,
    pub(crate) trigger_areas: TriggerAreas,
    connections: trigger_connections::Connections,
}

impl CharacterScene {
    pub(crate) fn collision_world(&self) -> &PhysicsWorld3d {
        &self.world
    }

    pub(crate) fn script_ray_source(&self) -> Option<ScriptRaySource<'_>> {
        self.script_ray_bindings.source(&self.world)
    }

    pub(crate) fn has_bone_triggers(&self) -> bool {
        !self.bone_triggers.is_empty()
    }

    pub(crate) fn sync_bone_triggers(&mut self, poses: &[(EntityId, ObstacleBox)]) -> Result<()> {
        self.bone_triggers.sync(&mut self.world, poses)
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn register_spawned_bone_triggers<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = (EntityId, String, &'a SpawnBoneTrigger3d)>,
    ) -> Result<()> {
        self.bone_triggers.register_spawned(
            &mut self.world,
            &mut self.trigger_areas,
            &mut self.script_ray_bindings,
            &mut self.connections,
            nodes,
        )
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn register_spawned_bodies(
        &mut self,
        origin: Vec3,
        nodes: impl IntoIterator<Item = (EntityId, String, SpawnRigidBody3d)>,
    ) -> Result<()> {
        RigidBodies3d::register_spawned(
            &mut self.rigid_bodies,
            &mut self.world,
            &mut self.script_ray_bindings,
            origin,
            nodes,
        )
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned_bodies(&mut self, nodes: &[EntityId]) -> Result<()> {
        self.bone_triggers.retire_spawned(
            &mut self.world,
            &mut self.trigger_areas,
            &mut self.script_ray_bindings,
            &mut self.connections,
            &mut self.rigid_triggers,
            nodes,
        )?;
        RigidBodies3d::retire_spawned(
            &mut self.rigid_bodies,
            &mut self.world,
            &mut self.script_ray_bindings,
            &mut self.rigid_triggers,
            nodes,
        )
    }

    pub(crate) fn animation_controller_sample(
        &self,
    ) -> crate::animation_machine::AnimationControllerSample {
        let state = self.motor.state();
        crate::animation_machine::AnimationControllerSample::Spatial {
            grounded: state.grounded,
            auto_stepping: state.auto_stepping,
            horizontal_speed: state.locomotion_delta.length() / self.world.fixed_dt(),
            vertical_speed: self.motor.vertical_speed(),
        }
    }

    pub(crate) fn locomotion_pose(&self) -> Option<(&str, LocomotionPose)> {
        self.locomotion.as_ref().map(Locomotion::pose)
    }

    pub(crate) fn foot_correction(&self, visual: &str) -> Option<FootPlacementPose> {
        self.foot_placement
            .as_ref()
            .filter(|feet| feet.entity == visual)
            .and_then(|feet| feet.correction)
    }

    pub(super) fn solve_machine_foot_placement(
        &mut self,
        runtime: &Runtime,
        machine_pose: impl FnOnce(&str) -> Option<AnimationMachinePose>,
    ) -> Result<()> {
        let Some(feet) = &mut self.foot_placement else {
            return Ok(());
        };
        let FootPlacementPlayback::Machine { pending } = &mut feet.playback else {
            return Ok(());
        };
        if !std::mem::take(pending) {
            return Ok(());
        }
        let Some(pose) = machine_pose(&feet.entity) else {
            feet.reset();
            return Ok(());
        };
        feet.step(
            SkinSample::Machine(pose, None),
            runtime,
            &self.world,
            (self.motor.state(), self.motor_config, self.facing),
            (self.tick, self.world.fixed_dt()),
        )
    }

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
        checkpoint_camera: Option<(ShotCamera, &CheckpointShotSettings)>,
    ) -> Result<Self> {
        let root_motion = settings
            .root_motion
            .as_ref()
            .map(|settings| RootMotion::load(project, settings))
            .transpose()?;
        let by_name: HashMap<_, _> = entities
            .iter()
            .map(|(&id, name)| (name.as_str(), id))
            .collect();
        let handle_for = |name: &str| {
            by_name
                .get(name)
                .copied()
                .with_context(|| format!("missing runtime entity {name:?}"))
        };
        let dt = 1.0 / FIXED_HZ as f32;
        let collision = settings.resolve_collision_layers(project.collision_layers())?;
        let mut world = PhysicsWorld3d::new(GRAVITY_3D, dt)?;
        let mut trigger_areas = TriggerAreas::default();
        let mut terrain = Vec::with_capacity(settings.colliders.len());
        let script_rays = has_entity_scripts(scene);
        let mut script_ray_bindings = ScriptRayBindings::new(script_rays);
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
            let id = handle_for(&spec.entity)?;
            if spec.trigger {
                trigger_areas.insert(body, &spec.entity, id, false);
            }
            if script_rays {
                script_ray_bindings.insert(body, id);
            }
            terrain.push(Terrain {
                name: spec.entity.clone(),
                body,
                entity: id,
                origin: transform.translation,
                motion: spec.motion,
            });
        }
        let heightfield = scene
            .terrain
            .as_ref()
            .map(|terrain| terrain.insert_collider(&mut world, collision.terrain))
            .transpose()?;
        trigger_areas.finish_legacy_areas();
        for (entity, body) in crate::spatial_motors::insert_hierarchy_fixed_boxes(
            &mut world,
            scene,
            project.collision_layers(),
        )? {
            let id = handle_for(&entity.id)?;
            if script_rays {
                script_ray_bindings.insert(body, id);
            }
            if let Some(trigger) = entity.components.box_trigger_3d() {
                trigger_areas.insert(body, &entity.id, id, trigger.scene_character_only);
                continue;
            }
            terrain.push(Terrain {
                name: entity.id.clone(),
                body,
                entity: id,
                origin: entity.transform.local().translation,
                motion: None,
            });
        }
        let bone_triggers = BoneTriggers::insert(
            &mut world,
            scene,
            entities,
            project.collision_layers(),
            &mut trigger_areas,
            &mut script_ray_bindings,
        )?;
        world.step();
        let rigid_bodies = RigidBodies3d::insert(&mut world, scene, entities)?;
        if script_rays {
            script_ray_bindings.bind_rigid_bodies(rigid_bodies.as_ref());
        }
        let source = root(scene, &settings.actor)?;
        let authored_rotation = source.transform.local().rotation;
        let original_spawn = settings.authored_feet(source);
        let motor_config = MotorConfig3d {
            collision_mask: collision.motor,
            ..settings.motor
        };
        let motor = spawn_motor(&world, motor_config, settings.respawn, original_spawn)
            .context("resolve character spawn")?;
        let state = motor.state();
        let actor = handle_for(&settings.actor)?;
        runtime.publish_translation(actor, state.feet - Vec3::Y * settings.feet_offset)?;
        let mut camera = CameraRig::new(settings.camera_config(scene)?, state.feet)?;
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
        let locomotion = settings
            .locomotion
            .as_ref()
            .map(|config| Locomotion::load(project, scene, &settings.actor, config))
            .transpose()?;
        let foot_placement = settings
            .resolved_foot_placement()
            .map(|(visual, feet)| {
                let playback = if locomotion
                    .as_ref()
                    .is_some_and(|locomotion| locomotion.pose().0 == visual)
                {
                    FootPlacementPlayback::Locomotion
                } else if scene.entities.iter().any(|entity| {
                    entity.id == visual && entity.components.has_animation_state_machine()
                }) {
                    FootPlacementPlayback::Machine { pending: false }
                } else {
                    return Ok(None);
                };
                let visual_id = handle_for(visual)?;
                let asset = settings
                    .foot_placement_asset(scene)?
                    .context("missing foot placement visual")?;
                let skin = project
                    .shared_animation_asset(asset)
                    .context("missing foot placement skin")?;
                FootPlacement::new((visual, visual_id), playback, Arc::clone(skin), feet).map(Some)
            })
            .transpose()?
            .flatten();
        let movement_facing = settings.resolved_facing() == CharacterFacing::Movement;
        Ok(Self {
            world,
            rigid_bodies,
            rigid_triggers: Default::default(),
            bone_triggers,
            script_ray_bindings,
            terrain,
            heightfield,
            targets,
            actor,
            feet_offset: settings.feet_offset,
            motor,
            motor_config,
            jump_source: settings.jump_source,
            camera,
            camera_mask: collision.camera,
            movement_basis: settings.resolved_movement_basis(),
            movement_facing,
            interaction: Interaction::new(settings.interaction)?,
            respawn: Respawn::new(settings.respawn, state.feet)?,
            original_spawn: state.feet,
            authored_rotation,
            facing: if movement_facing || root_motion.as_ref().is_some_and(|root| root.extract_yaw)
            {
                heading_direction(authored_rotation)
            } else {
                Vec3::NEG_Z
            },
            orbit: Vec2::ZERO,
            zoom: 0.0,
            tick: 0,
            last_interaction: None,
            checkpoint_shot: checkpoint_camera.map(CheckpointShot::new),
            shot_yaw_offset: None,
            #[cfg(feature = "luau")]
            scripted_shots: scripted_shot::ScriptedShots::default(),
            respawns: 0,
            trial,
            root_motion,
            locomotion,
            foot_placement,
            triggers: Triggers::scene_character(collision.triggers),
            trigger_areas,
            connections: TriggerConnections::new(
                settings
                    .colliders
                    .iter()
                    .map(|collider| (collider.entity.as_str(), collider.connections.as_slice()))
                    .chain(
                        scene
                            .box_triggers_3d()
                            .map(|(id, trigger)| (id, trigger.connections.as_slice())),
                    )
                    .chain(bone_trigger_connections(scene)),
            ),
        })
    }

    pub fn camera(&self) -> &CameraRig {
        &self.camera
    }

    pub(super) fn uses_camera_yaw(&self) -> bool {
        self.movement_basis == MovementBasis::CameraYaw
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

    pub(crate) fn trigger_events(&self) -> &[CharacterTriggerEvent] {
        self.triggers.events()
    }

    pub(crate) fn rigid_bone_trigger_events(
        &self,
    ) -> impl Iterator<Item = (&str, CharacterTriggerPhase)> {
        self.rigid_triggers.bone_events()
    }

    pub(crate) fn dispatch_trigger_connections<'a>(
        &mut self,
        events: impl IntoIterator<Item = (&'a str, CharacterTriggerPhase)>,
        runtime: &mut Runtime,
    ) -> Result<()> {
        self.connections.dispatch(events, runtime)
    }

    pub fn step(
        &mut self,
        actions: &PlayerActions,
        runtime: &mut Runtime,
        camera_heading: Option<Vec3>,
    ) -> Result<()> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.connections.begin_step();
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
        self.rigid_triggers.capture(
            &mut self.world,
            &self.trigger_areas,
            self.rigid_bodies.as_ref(),
            runtime,
        );
        if let Some(bodies) = &self.rigid_bodies {
            bodies.publish(&self.world, runtime)?;
        }
        for item in self.terrain.iter().filter(|item| item.motion.is_some()) {
            let state = self
                .world
                .body_state(item.body)
                .context("missing moving platform")?;
            runtime.publish_translation(item.entity, state.position)?;
        }
        let reset = actions.pressed(Action::Reset);
        let motor_jump = BehaviorMachines::take_motor_jump(runtime, self.actor);
        let restart = reset && self.trial.is_some();
        #[cfg(feature = "luau")]
        let scripted_target = self.apply_script_camera_request(runtime, tick, reset);
        let checkpoint_active = self
            .checkpoint_shot
            .as_ref()
            .is_some_and(|shot| shot.active_at(tick));
        if checkpoint_active
            && actions.pressed(Action::Interact)
            && let Some(shot) = &mut self.checkpoint_shot
        {
            shot.skip_hold(tick);
        }
        let shot_active = self.shot_at(tick).is_some();
        let active = !restart && !shot_active && self.trial.as_ref().is_none_or(Trial::active);
        let extract_yaw = self
            .root_motion
            .as_ref()
            .is_some_and(|root| root.extract_yaw);
        let authored_movement = runtime
            .read_fixed_gameplay::<BehaviorMachines, _>(|machines| {
                machines.motor_intent_3d(self.actor)
            })
            .flatten();
        let (direction, heading) = authored_movement.map_or_else(
            || {
                (
                    actions.movement(),
                    self.movement_heading(extract_yaw, camera_heading),
                )
            },
            |direction| (direction.to_array(), None),
        );
        let [x, z] = if active { direction } else { [0.0; 2] };
        let movement = Vec3::new(x, 0.0, z).clamp_length_max(1.0);
        let world_movement = heading.map_or(movement, |forward| {
            Vec3::new(-forward.z, 0.0, forward.x) * movement.x - forward * movement.z
        });
        let steering = world_movement.try_normalize();
        if !extract_yaw && let Some(facing) = steering {
            self.facing = facing;
        }
        let jump = active
            && match self.jump_source {
                CharacterJumpSource::Input => actions.pressed(Action::Jump),
                CharacterJumpSource::StateMachine => !reset && motor_jump,
            };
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
            let offset = self.shot_yaw_offset.unwrap_or_default();
            let rotation = Quat::from_rotation_y(yaw + offset) * self.authored_rotation;
            self.facing = heading_direction(rotation);
            Some(rotation)
        } else {
            None
        };
        if !extract_yaw && self.movement_facing && steering.is_some() {
            let yaw = self.heading_angle() - facing_yaw(heading_direction(self.authored_rotation));
            rotation = Some(Quat::from_rotation_y(yaw) * self.authored_rotation);
        }
        let target = self.interact(
            active && actions.pressed(Action::Interact),
            state.feet,
            tick,
        )?;
        #[cfg(feature = "luau")]
        let target = scripted_target
            .and_then(|target| (target - state.feet).with_y(0.0).try_normalize())
            .or(target);
        let turned = self.apply_shot_facing(target, &mut rotation);
        let respawn = self.respawn.destination(state.feet, reset);
        if let Some(destination) = respawn {
            runtime.update_fixed_gameplay::<BehaviorMachines>(|machines| {
                machines.mark_respawn(self.actor);
            });
            if let Some(shot) = &mut self.checkpoint_shot {
                shot.clear();
            }
            #[cfg(feature = "luau")]
            self.scripted_shots.clear();
            self.shot_yaw_offset = None;
            let destination = if restart {
                self.original_spawn
            } else {
                destination
            };
            let spawn = |feet| {
                spawn_motor_with(self.motor_config, self.respawn.config(), feet, |motor| {
                    motor.respawn_during_simulation(&self.world, feet)
                })
            };
            self.motor = spawn(destination).or_else(|_| spawn(self.original_spawn))?;
            state = self.motor.state();
            self.camera.snap(state.feet, |cast| {
                camera_cast(&self.world, cast, self.camera_mask)
            })?;
            self.respawns = self.respawns.saturating_add(1);
            if extract_yaw || turned || self.movement_facing {
                self.facing = heading_direction(self.authored_rotation);
                rotation = Some(self.authored_rotation);
            }
        }
        let locks_camera = self.locks_camera_at(tick);
        if locks_camera {
            self.orbit = Vec2::ZERO;
            self.zoom = 0.0;
        }
        let [yaw, pitch, zoom] = if shot_active || locks_camera {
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
        let actor_position = state.feet - Vec3::Y * self.feet_offset;
        if let Some(rotation) = rotation {
            runtime.publish_rigid_pose(self.actor, actor_position, rotation)?;
        } else {
            runtime.publish_translation(self.actor, actor_position)?;
        }
        if restart {
            if !extract_yaw && !self.movement_facing {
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
        if let Some(locomotion) = &mut self.locomotion {
            if respawn.is_some() {
                locomotion.reset();
            } else {
                locomotion.step(state, world_movement, self.motor_config.speed, dt);
            }
        }
        if let Some(feet) = &mut self.foot_placement {
            if respawn.is_some() || !state.grounded {
                feet.reset();
            } else {
                match &mut feet.playback {
                    FootPlacementPlayback::Locomotion => {
                        if let Some(locomotion) = &self.locomotion {
                            feet.step(
                                SkinSample::Locomotion(locomotion.pose().1, None),
                                runtime,
                                &self.world,
                                (state, self.motor_config, self.facing),
                                (tick, dt),
                            )?;
                        }
                    }
                    FootPlacementPlayback::Machine { pending } => *pending = true,
                }
            }
        }
        self.triggers.update(
            &self.world,
            &self.motor,
            active && respawn.is_none() && actions.pressed(Action::Interact),
            &self.trigger_areas,
        )?;
        self.connections.dispatch(
            self.triggers
                .events()
                .iter()
                .map(|event| (event.trigger.as_ref(), event.phase))
                .chain(self.rigid_triggers.bone_events()),
            runtime,
        )?;
        if !self.triggers.events().is_empty() {
            runtime.publish_runtime_trigger_events(self.triggers.script_events(self.actor));
        }
        self.rigid_triggers.publish(runtime);
        self.tick = tick;
        #[cfg(feature = "luau")]
        if self.scripted_shots.enabled() {
            runtime.set_script_camera_status(
                self.shot_at(tick).is_some(),
                self.scripted_shots.active_at(tick).is_some(),
                respawn.is_none(),
            );
        }
        Ok(())
    }

    fn movement_heading(&self, extract_yaw: bool, camera_heading: Option<Vec3>) -> Option<Vec3> {
        match self.movement_basis {
            MovementBasis::World => None,
            MovementBasis::ActorHeading if extract_yaw => Some(self.facing),
            MovementBasis::ActorHeading => Some(heading_direction(self.authored_rotation)),
            // Use the accepted camera orientation at the start of the fixed tick.
            MovementBasis::CameraYaw => {
                Some(camera_heading.unwrap_or_else(|| self.camera.facing()))
            }
        }
    }

    fn interact(&mut self, pressed: bool, feet: Vec3, tick: u64) -> Result<Option<Vec3>> {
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
                if let Some(shot) = &mut self.checkpoint_shot
                    && shot.start(tick)
                {
                    return Ok((self.targets[id].position - feet)
                        .with_y(0.0)
                        .try_normalize());
                }
            }
        }
        Ok(None)
    }

    fn aim(&self) -> trial::Aim {
        trial::Aim {
            origin: self.position() + Vec3::Y * self.motor_config.height * 0.5,
            direction: self.facing,
        }
    }

    fn heading_angle(&self) -> f32 {
        facing_yaw(self.facing)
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
}

pub(crate) fn heading_direction(rotation: Quat) -> Vec3 {
    (rotation * Vec3::NEG_Z)
        .with_y(0.0)
        .normalize_or(Vec3::NEG_Z)
}

pub(crate) fn facing_yaw(facing: Vec3) -> f32 {
    (-facing.x).atan2(-facing.z)
}

fn spawn_motor(
    world: &PhysicsWorld3d,
    config: MotorConfig3d,
    respawn: RespawnConfig,
    feet: Vec3,
) -> Result<CharacterMotor3d> {
    spawn_motor_with(config, respawn, feet, |motor| motor.respawn(world, feet))
}

fn spawn_motor_with(
    config: MotorConfig3d,
    respawn: RespawnConfig,
    feet: Vec3,
    resolve: impl FnOnce(&mut CharacterMotor3d) -> Result<MotorState3d, PhysicsError>,
) -> Result<CharacterMotor3d> {
    let mut motor = CharacterMotor3d::new(config, feet)?;
    let state = resolve(&mut motor)?;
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
