use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_gameplay::properties::EntityAnimationProperties;
use zeph_input::{ActionMap, InputFrame, PlayerActions};
use zeph_scene::{EntityId, LocalTransform, Runtime, Visual};

use crate::{
    AnimationEventSnapshot, AnimationMachineSnapshot, CameraMotion, EditorCamera,
    EntityAnimationEventSnapshot, Geometry, Project, Scene, SceneCamera,
    animation_machine_runtime::{AnimationMachines, AnimationTarget},
    behavior_machine_runtime::BehaviorMachines,
    camera::ObstacleBox,
    character::CharacterScene,
    components::{RuntimeComponentSnapshot, inspect_game_components},
    demo_pose::{HIERARCHY_CHILDREN, spin},
    entity_runtime,
    navigation::NavigationScene,
    physics_2d::PhysicsScene2d,
    physics_3d::{ScriptRaySource, StandalonePhysics3d},
    picking::AuthoredGeometry,
    spatial_motors::SpatialMotors,
};

use super::{EntitySkins, MeshSurfaces, SceneRenderer, duel, navigation, particles::ParticleScene};

#[cfg(test)]
mod camera_motion_tests;
#[cfg(test)]
mod camera_relative_tests;
mod camera_tracking;
#[cfg(test)]
mod placed_camera_tests;
#[cfg(all(test, feature = "luau"))]
mod ray_timing_tests;
#[cfg(test)]
mod rigid_body_2d_tests;
#[cfg(test)]
mod rigid_body_3d_tests;
#[cfg(test)]
mod spatial_motor_tests;
#[cfg(all(test, feature = "luau"))]
mod trigger_events_tests;
pub(super) use camera_tracking::{PlayCameraHeading, attach_camera_tracking};

fn scene_ray_source<'a>(
    character: Option<&'a CharacterScene>,
    physics: Option<&'a StandalonePhysics3d>,
) -> Option<ScriptRaySource<'a>> {
    character
        .and_then(CharacterScene::script_ray_source)
        .or_else(|| physics.and_then(StandalonePhysics3d::script_ray_source))
}

impl SceneRenderer {
    pub fn refresh_input_hints(&mut self, project: &Project, map: &ActionMap) -> Result<()> {
        let definition = &project.scenes[self.scene];
        if let Some(ui) = &mut self.runtime_ui
            && let Some(labels) = definition.effective_runtime_ui().and_then(|root| {
                definition
                    .entities()
                    .and_then(|entities| root.bound_hud(entities))
            })
            && definition.duel().is_none()
        {
            ui.bind_combat_actions(labels, map)?;
        }
        Ok(())
    }

    fn camera_sample_seconds(&self) -> f64 {
        self.runtime.as_ref().map_or_else(
            || self.elapsed.as_secs_f64(),
            |runtime| runtime.with_render_world(|world| world.sample_seconds()),
        )
    }

    pub(super) fn camera_motion_cut(&self, scene: &Scene) -> Option<(u64, usize)> {
        let view = scene.play_camera_view()?;
        match scene.cameras.motion(&view.id)? {
            CameraMotion::Path(path) => Some(path.cut_marker(self.camera_sample_seconds())),
            CameraMotion::Follow(_) => camera_tracking::cut(self.runtime.as_ref(), view),
        }
    }

    pub fn sampled_camera(&self, scene: &Scene, view: &SceneCamera) -> Result<EditorCamera> {
        match scene.cameras.motion(&view.id) {
            Some(CameraMotion::Path(path)) => {
                return path.sample_validated(self.camera_sample_seconds());
            }
            Some(CameraMotion::Follow(_)) => {
                return camera_tracking::sample(
                    self.runtime.as_ref(),
                    scene,
                    view,
                    &self.collision_layers,
                );
            }
            None => {}
        }
        let mount = view.attached_to.as_deref().and_then(|anchor| {
            let (entity, _) = self
                .authored_geometry
                .as_ref()?
                .entities()
                .find(|(_, id)| *id == anchor)?;
            self.runtime.as_ref()?.extracted_rigid_transform(entity)
        });
        if let Some((eye, rotation)) = mount {
            view.mounted_camera(eye, rotation)
        } else {
            view.authored_camera_with_layers(scene, &self.collision_layers)
        }
    }

    pub fn entity_script_faults(&self) -> impl Iterator<Item = (&str, &str)> {
        #[cfg(feature = "luau")]
        {
            self.runtime.iter().flat_map(move |runtime| {
                runtime.luau_faults().filter_map(move |(entity, fault)| {
                    let name = runtime
                        .spawned_script_name(entity)
                        .or_else(|| self.authored_geometry.as_ref()?.name(entity))?;
                    Some((name, fault))
                })
            })
        }
        #[cfg(not(feature = "luau"))]
        std::iter::empty()
    }

    pub fn entity_script_fault(&self, _authored_id: &str) -> Option<&str> {
        #[cfg(feature = "luau")]
        {
            let runtime = self.runtime.as_ref()?;
            let (entity, _) = self
                .authored_geometry
                .as_ref()?
                .entities()
                .find(|(_, id)| *id == _authored_id)?;
            runtime.luau_fault(entity)
        }
        #[cfg(not(feature = "luau"))]
        None
    }

    pub fn entity_wasm_faults(&self) -> impl Iterator<Item = (&str, &str)> {
        #[cfg(feature = "wasm")]
        {
            self.runtime.iter().flat_map(move |runtime| {
                runtime.wasm_faults().filter_map(move |(entity, fault)| {
                    let name = runtime
                        .spawned_script_name(entity)
                        .or_else(|| self.authored_geometry.as_ref()?.name(entity))?;
                    Some((name, fault))
                })
            })
        }
        #[cfg(not(feature = "wasm"))]
        std::iter::empty()
    }

    pub fn entity_wasm_fault(&self, authored_id: &str) -> Option<&str> {
        self.entity_wasm_faults()
            .find_map(|(id, fault)| (id == authored_id).then_some(fault))
    }

    pub fn runtime_components(&self, authored_id: &str) -> Option<Vec<RuntimeComponentSnapshot>> {
        let runtime = self.runtime.as_ref()?;
        let (entity, _) = self
            .authored_geometry
            .as_ref()?
            .entities()
            .find(|(_, id)| *id == authored_id)?;
        Some(inspect_game_components(runtime, entity))
    }

    pub fn entity_animation_events(&self) -> Option<EntityAnimationEventSnapshot<'_>> {
        self.entity_skins.events.snapshot()
    }

    pub fn has_entity_animation_bursts(&self) -> bool {
        self.entity_skins.events.has_bursts()
    }

    pub fn uses_action_input(&self, project: &Project) -> bool {
        self.script_action_input
            || self.has_bone_trigger_physics()
            || self.prefab_instances.uses_animation_input
            || project.scene_uses_action_input(self.scene_index())
    }

    pub fn supports_action_replay(&self, project: &Project) -> bool {
        self.script_action_input
            || self.has_bone_trigger_physics()
            || self.script_visual_pointer
            || self.script_ray_source().is_some()
            || self
                .runtime
                .as_ref()
                .is_some_and(Runtime::has_prefab_spawning)
            || project.scene_supports_replay(self.scene_index())
    }

    pub fn uses_wasm_action_input(&self) -> bool {
        #[cfg(feature = "wasm")]
        {
            self.runtime
                .as_ref()
                .is_some_and(Runtime::has_wasm_action_input)
        }
        #[cfg(not(feature = "wasm"))]
        false
    }

    pub(crate) fn uses_wasm_catalog(&self) -> bool {
        #[cfg(feature = "wasm")]
        {
            self.runtime
                .as_ref()
                .is_some_and(Runtime::has_wasm_catalog_reader)
        }
        #[cfg(not(feature = "wasm"))]
        false
    }

    pub fn requires_input_tick_simulation(&self) -> bool {
        if self.script_action_input
            || self.movement_trails
            || self.has_bone_trigger_physics()
            || self.world_selection.is_some()
            || self.script_ray_source().is_some()
            || self
                .runtime
                .as_ref()
                .is_some_and(Runtime::has_prefab_spawning)
            || self.has_fixed_state_machines()
            || self.play_camera_heading.is_some()
        {
            return true;
        }
        if self.has_movement_2d() || self.has_rigid_bodies_3d() || self.spatial_motors.is_some() {
            return true;
        }
        if !self.has_fixed_actor_input() {
            return false;
        }
        #[cfg(feature = "luau")]
        if self.has_character()
            && self
                .runtime
                .as_ref()
                .is_some_and(Runtime::has_luau_gameplay)
        {
            return true;
        }
        self.has_entity_animation_bursts()
    }

    pub fn gameplay_integer(&self, name: &str) -> Option<i32> {
        self.runtime.as_ref()?.gameplay_integer(name)
    }

    pub fn gameplay_integer_snapshot(&self) -> Option<BTreeMap<String, i32>> {
        self.runtime.as_ref()?.gameplay_integer_snapshot()
    }

    pub fn gameplay_values(
        &self,
    ) -> Option<impl std::ops::Deref<Target = BTreeMap<String, crate::GameplayValue>> + '_> {
        self.runtime.as_ref()?.gameplay_values()
    }

    pub fn continue_gameplay_from(&mut self, previous: &Self) {
        if let Some((current, previous)) = self.runtime.as_mut().zip(previous.runtime.as_ref()) {
            if let Some(outputs) = current
                .read_fixed_gameplay::<BehaviorMachines, _>(BehaviorMachines::entry_game_outputs)
            {
                current.continue_gameplay_from_where(previous, |name| !outputs.contains(name));
            } else {
                current.continue_gameplay_from(previous);
            }
            if let Some(ui) = &mut self.runtime_ui {
                ui.sync_gameplay_state(Some(current));
            }
        }
    }

    pub fn apply_save_slot(
        &mut self,
        project: &Project,
        root: &std::path::Path,
        action: crate::SaveSlotAction<'_>,
    ) -> Result<()> {
        let runtime = self
            .runtime
            .as_mut()
            .context("scene has no gameplay runtime")?;
        crate::gameplay_saves::apply(runtime, project, root, action)?;
        if matches!(action, crate::SaveSlotAction::Load(_))
            && let Some(ui) = &mut self.runtime_ui
        {
            ui.sync_gameplay_state(Some(runtime));
        }
        Ok(())
    }

    pub fn simulation_elapsed(&self) -> Duration {
        self.elapsed
    }

    pub fn animation_events(&self) -> Option<AnimationEventSnapshot<'_>> {
        let track = self.animation_events.as_ref()?;
        let mut report = track.snapshot();
        report.bursts = self
            .particles
            .as_ref()
            .and_then(ParticleScene::bursts)
            .map(|bursts| bursts.snapshot(track.tick()));
        Some(report)
    }

    pub fn animation_machine_state(&self, entity: &str) -> Option<(String, f32)> {
        self.runtime
            .as_ref()?
            .read_fixed_gameplay::<crate::animation_machine_runtime::AnimationMachines, _>(
                |machines| machines.state(entity),
            )?
    }

    pub fn inspect_animation_machine<R>(
        &self,
        entity: &str,
        inspect: impl FnOnce(AnimationMachineSnapshot<'_>) -> R,
    ) -> Option<R> {
        self.runtime
            .as_ref()?
            .read_fixed_gameplay::<AnimationMachines, _>(|machines| {
                machines.snapshot(entity).map(inspect)
            })?
    }

    /// The snapshot holds the active state. The second argument supplies transition input values.
    pub fn inspect_animation_machine_with_inputs<R>(
        &self,
        entity: &str,
        inspect: impl FnOnce(AnimationMachineSnapshot<'_>, Option<&EntityAnimationProperties>) -> R,
    ) -> Option<R> {
        self.runtime
            .as_ref()?
            .read_fixed_animation::<AnimationMachines, _>(|machines, properties| {
                machines.inspect_with_inputs(entity, properties, inspect)
            })?
    }

    pub fn behavior_machine_status(&self, entity: &str) -> Option<(String, u32)> {
        self.runtime
            .as_ref()?
            .read_fixed_gameplay::<BehaviorMachines, _>(|machines| machines.status(entity))?
    }

    pub(crate) fn has_animation_machines(&self) -> bool {
        self.animation_machines
    }

    pub(crate) fn has_fixed_state_machines(&self) -> bool {
        self.animation_machines || self.behavior_machines
    }

    pub fn has_behavior_machines(&self) -> bool {
        self.behavior_machines
    }

    pub fn has_character_animation(&self) -> bool {
        self.has_animation_machines()
            && (self.has_character() || self.has_movement_2d() || self.spatial_motors.is_some())
    }

    pub fn requires_synchronized_actor_ticks(&self) -> bool {
        self.has_character_animation()
            || (self.movement_trails && (self.has_character() || self.has_movement_2d()))
            || self.has_bone_trigger_physics()
            || self.world_selection.is_some()
            || self.prefab_instances.physics.has_planar
            || self.prefab_instances.physics.has_spatial
            || self
                .character
                .as_deref()
                .is_some_and(|character| character.script_ray_source().is_some())
            || self.physics_2d.as_deref().is_some_and(|scene| {
                scene.has_dynamic_bodies
                    || (scene.has_triggers()
                        && self
                            .runtime
                            .as_ref()
                            .is_some_and(Runtime::script_trigger_events_enabled))
            })
            || self.has_rigid_bodies_3d()
            || self.spatial_motors.is_some()
            || self.behavior_machines
            || self.play_camera_heading.is_some()
    }

    fn script_ray_source(&self) -> Option<ScriptRaySource<'_>> {
        scene_ray_source(
            self.character.as_deref(),
            self.standalone_physics_3d.as_deref(),
        )
    }

    pub fn animation_machine_report(&self) -> Result<Option<serde_json::Value>> {
        self.runtime
            .as_ref()
            .and_then(|runtime| {
                runtime
                    .read_fixed_gameplay::<crate::animation_machine_runtime::AnimationMachines, _>(
                        |machines| machines.report(),
                    )
            })
            .transpose()
    }

    /// Advance the fixed scheduler to the requested scene time without building a render frame.
    pub fn advance_simulation(&mut self, elapsed: Duration) -> Result<()> {
        self.advance_time(elapsed, true).map(|_| ())
    }

    /// Sample once before drawing multiple views of the same scene time.
    pub fn sample_current_pose(&mut self, elapsed: Duration) -> Result<()> {
        self.advance_frame_pose(elapsed, true)?;
        self.sampled_current_pose = true;
        Ok(())
    }

    pub(super) fn advance_frame_pose(
        &mut self,
        elapsed: Duration,
        current_pose: bool,
    ) -> Result<()> {
        let update_start = self.frame_update_time.map(|_| std::time::Instant::now());
        self.advance_time(elapsed, current_pose)?;
        self.frame_update_time = update_start.map(|start| start.elapsed());
        Ok(())
    }

    /// Process elapsed simulation before an external gameplay step changes actor poses.
    pub fn prepare_gameplay_time(&mut self, elapsed: Duration) -> Result<bool> {
        Ok(self.advance_time(self.elapsed.max(elapsed), true)? == 0)
    }

    pub(super) fn advance_time(&mut self, elapsed: Duration, current_pose: bool) -> Result<u128> {
        self.sampled_current_pose = false;
        let delta = elapsed
            .checked_sub(self.elapsed)
            .context("scene frame time went backwards")?;
        if delta.is_zero()
            && self.pending_simulation_ticks != 0
            && self.has_fixed_state_machines()
            && self.menu().is_some_and(zeph_ui::menu::Menu::is_paused)
        {
            return Ok(self.pending_simulation_ticks);
        }
        let tick = if let Some(runtime) = &mut self.runtime {
            if self.animation_machines {
                let controller = self
                    .character
                    .as_deref()
                    .map(CharacterScene::animation_controller_sample);
                runtime.update_fixed_gameplay::<AnimationMachines>(|machines| {
                    machines.sample_controllers(
                        controller,
                        |name| self.spatial_motors.as_deref()?.sample(name),
                        |name| self.physics_2d.as_deref()?.movement_speed(name),
                    );
                });
            }
            let advance = |runtime: &mut Runtime| {
                if current_pose {
                    runtime.advance_current_pose(delta)
                } else {
                    runtime.advance(delta)
                }
            };
            let timing = match scene_ray_source(
                self.character.as_deref(),
                self.standalone_physics_3d.as_deref(),
            ) {
                Some(source) => zeph_scene::raycasts::with_ray_source(&source, || advance(runtime)),
                None => advance(runtime),
            }?;
            Some((runtime, timing))
        } else {
            None
        };
        self.elapsed = elapsed;
        if let Some((runtime, timing)) = tick {
            #[cfg(any(feature = "luau", feature = "wasm"))]
            self.prefab_instances.sync(
                runtime,
                self.physics_2d.as_deref_mut(),
                self.character.as_deref_mut(),
                self.standalone_physics_3d.as_deref_mut(),
                (
                    &mut self.surfaces,
                    &mut self.entity_skins,
                    &mut self.bone_trigger_poses,
                ),
            )?;
            self.pending_simulation_ticks = timing.pending_ticks;
            if let Some(ui) = &mut self.runtime_ui {
                ui.sync_gameplay_state(Some(runtime));
            }
            let tick = timing.time.tick;
            if let Some(track) = &mut self.animation_events {
                let bursts = self.particles.as_mut().and_then(ParticleScene::bursts_mut);
                track.advance(tick, bursts)?;
            }
            let events = &mut self.entity_skins.events;
            if !events.is_empty() {
                runtime.with_render_world(|world| events.advance(tick, world.instances()))?;
            }
            if self.animation_machines {
                runtime
                    .read_fixed_gameplay::<AnimationMachines, _>(|machines| -> Result<()> {
                        for (target, pose) in machines.poses() {
                            match target {
                                AnimationTarget::Skin(slot) => {
                                    self.entity_skins.set_machine_pose(slot, pose)
                                }
                                AnimationTarget::Sprite(slot) => {
                                    self.surfaces.set_sprite_pose(slot, pose.current)
                                }
                                #[cfg(any(feature = "luau", feature = "wasm"))]
                                AnimationTarget::SpawnedSkin(entity) => {
                                    self.entity_skins.set_spawned_skin_pose(entity, pose)?
                                }
                                #[cfg(any(feature = "luau", feature = "wasm"))]
                                AnimationTarget::SpawnedSprite(entity) => {
                                    self.surfaces.set_spawned_sprite_pose(entity, pose.current)
                                }
                            }
                        }
                        Ok(())
                    })
                    .transpose()?;
                if timing.fixed_steps != 0
                    && let Some(character) = &mut self.character
                {
                    character.solve_machine_foot_placement(runtime, |visual| {
                        self.entity_skins.machine_pose(visual)
                    })?;
                }
            }
            return Ok(timing.pending_ticks);
        }
        Ok(0)
    }
}

impl SceneRenderer {
    pub fn apply_action_input(&mut self, frame: &InputFrame) -> Result<()> {
        if frame.context == zeph_input::Context::Gameplay {
            let [first, second, ..] = &frame.players;
            let menu_captures = self
                .menu()
                .is_some_and(zeph_ui::menu::Menu::captures_gameplay);
            #[cfg(feature = "luau")]
            if !self.script_action_input
                && self.runtime.as_ref().is_some_and(Runtime::has_luau_scripts)
                && frame.has_named_actions()
            {
                self.script_action_input = true;
            }
            if self.script_action_input
                && let Some(runtime) = &mut self.runtime
            {
                runtime.set_script_input(Some(frame.clone()));
            }
            if self.has_duel() {
                self.apply_player_inputs([first, second])?;
            } else {
                self.apply_input(first)?;
            }
            self.sample_world_selection((!menu_captures).then_some(first));
        } else {
            self.clear_script_action_input();
            if self.requires_synchronized_actor_ticks()
                && !self.menu().is_some_and(zeph_ui::menu::Menu::is_paused)
            {
                self.step_actor_motion(&PlayerActions::default())?;
            }
        }
        Ok(())
    }

    pub fn has_bone_trigger_physics(&self) -> bool {
        self.character
            .as_deref()
            .is_some_and(CharacterScene::has_bone_triggers)
            || self
                .standalone_physics_3d
                .as_deref()
                .is_some_and(StandalonePhysics3d::has_bone_triggers)
    }

    pub(super) fn sync_bone_triggers(&mut self, poses: &[(EntityId, ObstacleBox)]) -> Result<()> {
        if let Some(character) = &mut self.character {
            character.sync_bone_triggers(poses)?;
        } else if let Some(physics) = &mut self.standalone_physics_3d {
            physics.sync_bone_triggers(poses)?;
        }
        Ok(())
    }

    pub(super) fn step_actor_motion(&mut self, actions: &PlayerActions) -> Result<()> {
        self.update_bone_trigger_physics()?;
        if let Some(runtime) = &mut self.runtime {
            if let Some(character) = &mut self.character {
                let camera_heading = self
                    .play_camera_heading
                    .as_ref()
                    .map(|camera| camera.read(runtime))
                    .transpose()?;
                character.step(actions, runtime, camera_heading)?;
            }
            if let Some(scene) = &mut self.physics_2d {
                scene.step(actions, runtime)?;
            }
            if let Some(physics) = &mut self.standalone_physics_3d {
                physics.step(runtime)?;
            }
            if let Some(motors) = &mut self.spatial_motors {
                if let Some(character) = &mut self.character {
                    motors.step(
                        actions,
                        runtime,
                        character.collision_world(),
                        &character.trigger_areas,
                    )?;
                    character.dispatch_trigger_connections(motors.trigger_events(), runtime)?;
                } else {
                    let physics = self
                        .standalone_physics_3d
                        .as_mut()
                        .context("missing world for Character Motor 3D")?;
                    motors.step(actions, runtime, &physics.world, &physics.trigger_areas)?;
                    physics
                        .connections
                        .dispatch(motors.trigger_events(), runtime)?;
                }
                runtime.publish_runtime_trigger_events(motors.script_trigger_events());
            }
            if self.behavior_machines {
                let spatial = self
                    .character
                    .as_deref()
                    .into_iter()
                    .flat_map(CharacterScene::trigger_events)
                    .map(|event| (event.trigger.as_ref(), event.phase));
                let planar = self
                    .physics_2d
                    .as_deref()
                    .into_iter()
                    .flat_map(PhysicsScene2d::trigger_events);
                let motors = self
                    .spatial_motors
                    .as_deref()
                    .into_iter()
                    .flat_map(SpatialMotors::trigger_events);
                let rigid_bones = self
                    .character
                    .as_deref()
                    .into_iter()
                    .flat_map(CharacterScene::rigid_bone_trigger_events)
                    .chain(
                        self.standalone_physics_3d
                            .as_deref()
                            .into_iter()
                            .flat_map(StandalonePhysics3d::rigid_bone_trigger_events),
                    );
                runtime.update_fixed_gameplay::<BehaviorMachines>(|machines| {
                    machines.add_triggers(spatial.chain(planar).chain(motors).chain(rigid_bones));
                });
            }
        }
        Ok(())
    }

    pub fn clear_script_action_input(&mut self) {
        self.sample_world_selection(None);
        if self.animation_machines
            && let Some(runtime) = &mut self.runtime
        {
            runtime
                .set_fixed_gameplay_input::<crate::animation_machine_runtime::AnimationMachines>(
                    &Default::default(),
                );
        }
        if self.behavior_machines
            && let Some(runtime) = &mut self.runtime
        {
            runtime.set_fixed_gameplay_input::<BehaviorMachines>(&PlayerActions::default());
        }
        if self.script_action_input
            && let Some(runtime) = &mut self.runtime
        {
            runtime.set_script_input(Some(InputFrame::default()));
        }
    }
}

#[derive(Default)]
pub(super) struct WorldParts<'a> {
    pub(super) runtime: Option<Runtime>,
    pub(super) authored: Option<AuthoredGeometry>,
    pub(super) hidden: HashSet<&'a str>,
    pub(super) character: Option<Box<CharacterScene>>,
    pub(super) physics_2d: Option<Box<PhysicsScene2d>>,
    pub(super) standalone_physics_3d: Option<Box<StandalonePhysics3d>>,
    pub(super) prefab_instances: entity_runtime::PrefabInstances,
    pub(super) spatial_motors: Option<Box<SpatialMotors>>,
    pub(super) navigation: Option<Box<NavigationScene>>,
    pub(super) board_view: Option<Box<navigation::BoardView>>,
    pub(super) duel: Option<Box<duel::DuelScene>>,
    pub(super) surfaces: MeshSurfaces,
    pub(super) entity_skins: EntitySkins,
    pub(super) animation_machines: bool,
    pub(super) behavior_machines: bool,
    pub(super) behavior_visual_pointer: bool,
    pub(super) script_visual_pointer: bool,
    pub(super) particles: Option<ParticleScene>,
    pub(super) movement_trails: bool,
}

pub(super) fn build<'a>(
    definition: &'a Scene,
    project: &Project,
    entities: Option<&'a crate::EntityScene>,
    play: bool,
) -> Result<WorldParts<'a>> {
    zeph_profile::scope!("Build scene world");
    let mut runtime = Runtime::default();
    let scene = entities.or_else(|| definition.entities());
    let local_values = scene.map(|scene| &scene.gameplay_values);
    if local_values.is_some_and(|values| !values.is_empty()) || !project.game_variables().is_empty()
    {
        runtime.set_scoped_gameplay_values(
            local_values.cloned().unwrap_or_default(),
            project.game_variables(),
        )?;
    }
    #[cfg(any(feature = "luau", feature = "wasm"))]
    if play && !project.gameplay_catalog().is_empty() {
        runtime.set_script_catalog(project.gameplay_catalog().clone());
    }
    let mut authored_geometry = None;
    let mut hidden = HashSet::new();
    let mut surfaces = MeshSurfaces::default();
    let mut entity_skins = EntitySkins::new(!play);
    let mut animation_machines = false;
    let mut behavior_machines = false;
    let mut behavior_visual_pointer = false;
    let mut script_visual_pointer = false;
    let mut character = None;
    let mut physics_2d = None;
    let mut standalone_physics_3d = None;
    let mut prefab_instances = entity_runtime::PrefabInstances::default();
    let mut spatial_motors = None;
    let mut navigation = None;
    let mut board_view = None;
    let mut duel = None;
    let mut particles = None;
    let mut movement_trails = false;
    match &definition.geometry {
        Geometry::Clear { .. }
        | Geometry::SpriteTiles(_)
        | Geometry::SpatialAudio(_)
        | Geometry::HdrLighting(_)
        | Geometry::InputWorkshop {}
        | Geometry::VisibilityGrid {}
        | Geometry::MeshVisibility(_) => {}
        Geometry::Physics2d(scene) => scene.spawn(&mut runtime, project.collision_layers())?,
        Geometry::Physics3d(scene) => scene.spawn(&mut runtime, project.collision_layers())?,
        Geometry::Entities(scene) => {
            let scene = entities.unwrap_or(scene);
            if play {
                scene.validate_runtime_components()?;
            } else {
                hidden = scene.editor_hidden_ids()?;
            }
            let ids = entity_runtime::spawn(
                &mut runtime,
                project,
                scene,
                &hidden,
                &mut surfaces,
                (definition.style, definition.hdr().is_some()),
                &mut entity_skins,
            )?;
            if play {
                prefab_instances = entity_runtime::attach_runtime_components(
                    &mut runtime,
                    project,
                    scene,
                    &ids,
                    definition,
                    &mut surfaces,
                    &mut entity_skins,
                )?;
                if scene.world_selection.is_some() {
                    runtime.enable_world_selection();
                }
                behavior_machines = BehaviorMachines::install(&mut runtime, scene, &ids)?;
                behavior_visual_pointer = scene.behavior_uses_visual_pointer();
                script_visual_pointer =
                    scene.script_visual_pointer_events && runtime.enable_visual_pointer_events();
                if script_visual_pointer || prefab_instances.uses_outline_pointer {
                    surfaces.prepare_sprite_pointer_masks(project)?;
                }
                if prefab_instances.physics.has_planar {
                    scene.validate_2d_scene_features()?;
                }
                if scene.has_physics_2d() || prefab_instances.physics.has_planar {
                    physics_2d = Some(Box::new(PhysicsScene2d::new(scene, &ids)?));
                }
            }
            particles = ParticleScene::new(
                scene,
                &ids,
                &hidden,
                entity_skins.events.burst_capacity(),
                !play,
            )?;
            if play && let Some(config) = &scene.character {
                #[allow(unused_mut)]
                let mut controller = Box::new(CharacterScene::new(
                    project,
                    config,
                    scene,
                    &ids,
                    &mut runtime,
                    definition.checkpoint_camera(),
                )?);
                #[cfg(feature = "luau")]
                if definition.cameras.scripted_shots() && runtime.has_luau_scripts() {
                    controller.configure_script_cameras(&definition.cameras, &ids, &mut runtime);
                }
                character = Some(controller);
            }
            if play {
                if character.is_none() {
                    standalone_physics_3d = StandalonePhysics3d::new(
                        scene,
                        &ids,
                        project.collision_layers(),
                        crate::physics_3d::has_entity_scripts(scene),
                        prefab_instances.physics.has_spatial,
                    )?
                    .map(Box::new);
                }
                let world = character
                    .as_deref()
                    .map(|character| (character.collision_world(), &character.trigger_areas))
                    .or_else(|| {
                        standalone_physics_3d
                            .as_ref()
                            .map(|physics| (&physics.world, &physics.trigger_areas))
                    });
                spatial_motors =
                    SpatialMotors::new(scene, &ids, &mut runtime, world)?.map(Box::new);
                if prefab_instances.physics.has_bone_triggers
                    || physics_2d
                        .as_deref()
                        .is_some_and(|scene| prefab_instances.physics.has_planar_events(scene))
                    || character
                        .as_ref()
                        .is_some_and(|scene| scene.trigger_areas.has_triggers())
                    || standalone_physics_3d.as_ref().is_some_and(|scene| {
                        scene.trigger_areas.has_triggers()
                            && (spatial_motors.is_some()
                                || scene.rigid_bodies.is_some()
                                || prefab_instances.physics.has_spatial)
                    })
                {
                    runtime.enable_script_trigger_events();
                }
                let mut machines = entity_skins.take_machines();
                machines.append(surfaces.take_sprite_machines());
                #[cfg(any(feature = "luau", feature = "wasm"))]
                prefab_instances.configure_animations(&mut machines);
                let has_rays =
                    scene_ray_source(character.as_deref(), standalone_physics_3d.as_deref())
                        .is_some();
                animation_machines = machines.install(&mut runtime, scene, &ids, has_rays);
            }
            if let Some(config) = &scene.navigation {
                board_view = Some(Box::new(navigation::BoardView::new(config, &ids)));
                if play {
                    navigation = Some(Box::new(NavigationScene::new(
                        config,
                        scene,
                        &ids,
                        &mut runtime,
                    )?));
                }
            }
            if let Some(config) = &scene.duel {
                duel = Some(Box::new(duel::DuelScene::new(
                    config,
                    scene,
                    &ids,
                    &mut runtime,
                    play,
                )?));
            }
            movement_trails = play
                && (scene.movement_trails().next().is_some()
                    || prefab_instances.uses_movement_trails);
            if movement_trails {
                super::trails::install(&mut runtime);
            }
            authored_geometry = Some(AuthoredGeometry::new(ids));
        }
        Geometry::GameplayReload {} => {
            runtime.spawn_gameplay_actor(Vec3::splat(0.34))?;
        }
        Geometry::ScriptedMotion { script: _script } => {
            runtime.spawn_scripted_motion(
                #[cfg(feature = "luau")]
                _script.as_str(),
                #[cfg(feature = "luau")]
                project
                    .scripts
                    .get(_script)
                    .with_context(|| format!("missing script {_script}"))?,
            )?;
        }
        Geometry::PluginMotion { plugin } => {
            runtime
                .spawn_plugin_motion(
                    #[cfg(feature = "wasm")]
                    project
                        .plugins
                        .get(plugin)
                        .with_context(|| format!("missing plugin {plugin}"))?,
                )
                .with_context(|| format!("initialize plugin {plugin}"))?;
        }
        Geometry::Skinned(_) => {
            runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Skinned))?;
        }
        Geometry::Triangle {} => {
            runtime.spawn(
                None,
                LocalTransform::default(),
                None,
                Some(Visual::Triangle),
            )?;
        }
        Geometry::TexturedQuad { .. } => {
            for (x, scale) in [(-0.55, 1.0), (1.25, 0.14)] {
                runtime.spawn(
                    None,
                    LocalTransform {
                        translation: Vec3::new(x, 0.0, 0.0),
                        scale: Vec3::splat(scale),
                        ..Default::default()
                    },
                    None,
                    Some(Visual::Quad),
                )?;
            }
        }
        Geometry::Cube {
            spin_radians_per_second,
        } => {
            runtime.spawn(
                None,
                LocalTransform::default(),
                Some(spin(*spin_radians_per_second)),
                Some(Visual::Cube),
            )?;
        }
        Geometry::Hierarchy {
            spin_radians_per_second,
        } => {
            let root = runtime.spawn(
                None,
                LocalTransform::default(),
                Some(spin(*spin_radians_per_second)),
                None,
            )?;
            for child in HIERARCHY_CHILDREN {
                runtime.spawn(Some(root), child.local(), None, Some(Visual::Cube))?;
            }
        }
        Geometry::MaterialSpheres { spheres } => {
            for (index, sphere) in spheres.iter().enumerate() {
                runtime.spawn(
                    None,
                    LocalTransform {
                        translation: Vec3::from_array(sphere.position),
                        scale: Vec3::splat(sphere.radius),
                        ..Default::default()
                    },
                    None,
                    Some(Visual::Sphere(index as u32)),
                )?;
            }
        }
        Geometry::Mesh {
            asset,
            spin_radians_per_second,
        } => {
            spawn_mesh(
                &mut runtime,
                project,
                &mut surfaces,
                asset,
                *spin_radians_per_second,
            )?;
        }
        Geometry::Hybrid(scene) => {
            spawn_mesh(
                &mut runtime,
                project,
                &mut surfaces,
                &scene.mesh,
                scene.spin_radians_per_second,
            )?;
            for index in 0..scene.sprites.len() {
                runtime.spawn(
                    None,
                    LocalTransform::default(),
                    None,
                    Some(Visual::Sprite(index as u32)),
                )?;
            }
        }
    }
    Ok(WorldParts {
        runtime: Some(runtime),
        authored: authored_geometry,
        hidden,
        character,
        physics_2d,
        standalone_physics_3d,
        prefab_instances,
        spatial_motors,
        navigation,
        board_view,
        duel,
        surfaces,
        entity_skins,
        animation_machines,
        behavior_machines,
        behavior_visual_pointer,
        script_visual_pointer,
        particles,
        movement_trails,
    })
}

fn spawn_mesh(
    runtime: &mut Runtime,
    project: &Project,
    surfaces: &mut MeshSurfaces,
    asset: &zeph_asset::AssetId,
    rate: f32,
) -> Result<()> {
    let mesh = *project
        .mesh_ids
        .get(asset)
        .with_context(|| format!("missing asset {asset}"))?;
    surfaces.register_imported(project, mesh);
    runtime.spawn(
        None,
        LocalTransform::default(),
        Some(spin(rate)),
        Some(Visual::Mesh(mesh)),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;

    use crate::{
        EntityEditorState, HdrSettings, SceneRenderer,
        editing::{EditCommand, EditSession},
    };

    use super::*;

    #[test]
    fn authored_frames_hide_subtree_meshes_and_particles_but_runtime_keeps_them() -> Result<()> {
        const SCENE: &str = "particle-foundry";
        const SIZE: Extent = Extent {
            width: 960,
            height: 600,
        };
        let state = |entity: &str, hidden, locked| EditCommand::SetEntityEditorState {
            scene: SCENE.into(),
            entity: entity.into(),
            state: EntityEditorState { hidden, locked },
        };
        for hdr in [false, true] {
            let mut session = EditSession::load(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"),
            )?;
            if hdr {
                session.execute(EditCommand::SetEntityHdr {
                    scene: SCENE.into(),
                    hdr: Some(Box::new(HdrSettings::default())),
                })?;
            }
            let index = session.project().scene_index(Some(SCENE))?;
            let summarize = |mut renderer: SceneRenderer, project: &Project| -> Result<_> {
                let frame =
                    renderer.frame_at_current_pose(project, SIZE, Duration::from_millis(100))?;
                assert_eq!(frame.lighting.is_some(), hdr);
                let particles = frame.particle_count();
                let mesh_vertices =
                    frame.vertex_count() - particles * crate::geometry::QUAD_VERTICES;
                Ok((mesh_vertices, particles))
            };
            let authored =
                |project: &Project| summarize(SceneRenderer::authored(project, index)?, project);
            let baseline = authored(session.project())?;
            assert!(baseline.1 > 0);

            session.execute(state("platform", false, true))?;
            assert_eq!(authored(session.project())?, baseline);

            let project = session.project();
            let mut draft = project.scenes[index]
                .entities()
                .context("missing Foundry entities")?
                .clone();
            draft.set_editor_state(
                "hot-nozzle".into(),
                EntityEditorState {
                    hidden: true,
                    locked: false,
                },
            );
            let preview = summarize(
                SceneRenderer::preview_entities(project, index, &draft)?,
                project,
            )?;
            assert!(preview.0 < baseline.0);
            assert!(0 < preview.1 && preview.1 < baseline.1);

            session.execute(state("hot-nozzle", true, false))?;
            let project = session.project();
            assert_eq!(authored(project)?, preview);
            assert_eq!(
                summarize(SceneRenderer::new(project, index)?, project)?,
                baseline
            );
        }
        Ok(())
    }
}
