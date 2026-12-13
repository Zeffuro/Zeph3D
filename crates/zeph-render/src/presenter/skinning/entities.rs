use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result};
use glam::Mat4;
use zeph_asset::{AssetId, SkinAsset, SkinPose};
use zeph_scene::{DrawInstance, EntityId, FIXED_HZ, Visual};

use crate::{
    AnimationMarker, AnimationPlayback, ViewStyle,
    animation_machine::{AnimationMachinePose, AnimationStateMachine},
    animation_machine_runtime::{self, AnimationMachines, AnimationTarget},
    character::CharacterScene,
    skinned::{SkinClipSample, SkinSample},
};

use super::{EntityEventTracks, MeshSurfaces, SkinDrawInput, SkinnedDraw};

#[derive(Default)]
pub(crate) struct EntitySkins {
    assets: Vec<PreparedSkin>,
    asset_slots: HashMap<usize, usize>,
    bindings: Vec<SkinBinding>,
    spawned: HashMap<EntityId, SpawnedSkin>,
    authored: bool,
    machines: AnimationMachines,
    pub(crate) events: EntityEventTracks,
}

struct PreparedSkin {
    asset: Arc<SkinAsset>,
    draw: SkinnedDraw,
    spawnable: bool,
}

struct SkinBinding {
    asset: usize,
    playback: AnimationPlayback,
    placed: Option<PlacedSkin>,
}

struct PlacedSkin {
    entity: String,
    machine: Option<AnimationMachinePose>,
}

struct SpawnedSkin {
    slot: u32,
    tick: u64,
    machine: Option<AnimationMachinePose>,
}

impl SpawnedSkin {
    fn seconds(&self, sampled_seconds: f64) -> f64 {
        let birth = self.tick as f64 / f64::from(FIXED_HZ);
        (sampled_seconds - birth).max(0.0)
    }
}

impl EntitySkins {
    pub(crate) fn indexed_vertex_count(asset: &SkinAsset) -> usize {
        super::indexed::vertex_count(asset)
    }

    pub(crate) fn new(authored: bool) -> Self {
        Self {
            authored,
            ..Self::default()
        }
    }

    pub(crate) fn is_authored(&self) -> bool {
        self.authored
    }

    pub(crate) fn prepare(
        &mut self,
        asset: Arc<SkinAsset>,
        (style, hdr): (ViewStyle, bool),
        surfaces: &mut MeshSurfaces,
    ) -> usize {
        // The prepared rig retains the Arc for as long as its address is used here.
        *self
            .asset_slots
            .entry(Arc::as_ptr(&asset).addr())
            .or_insert_with(|| {
                let index = self.assets.len();
                let draw = SkinnedDraw::new(Some(&asset), style, hdr, surfaces);
                self.assets.push(PreparedSkin {
                    asset,
                    draw,
                    spawnable: false,
                });
                index
            })
    }

    pub(crate) fn bind(
        &mut self,
        asset: usize,
        playback: AnimationPlayback,
        markers: &[AnimationMarker],
        entity: &str,
        machine: Option<&AnimationStateMachine>,
    ) -> Result<Visual> {
        let slot = self.bindings.len() as u32;
        let animator = machine
            .map(|machine| animation_machine_runtime::resolve(&self.assets[asset].asset, machine))
            .transpose()?;
        self.bindings.push(SkinBinding {
            asset,
            playback,
            placed: Some(PlacedSkin {
                entity: entity.to_owned(),
                machine: animator.as_ref().map(|animator| animator.pose()),
            }),
        });
        if !self.authored
            && let Some(animator) = animator
        {
            self.machines
                .add(AnimationTarget::Skin(slot), entity, animator);
        }
        if !self.authored && !markers.is_empty() {
            self.events
                .add(slot, entity, &self.assets[asset].asset, playback, markers);
        }
        Ok(Visual::SkinnedEntity(slot))
    }

    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    pub(crate) fn prepare_spawned(
        &mut self,
        asset: Arc<SkinAsset>,
        style: (ViewStyle, bool),
        surfaces: &mut MeshSurfaces,
        playback: AnimationPlayback,
    ) -> Visual {
        let asset = self.prepare(asset, style, surfaces);
        self.assets[asset].spawnable = true;
        let slot = self.bindings.len() as u32;
        self.bindings.push(SkinBinding {
            asset,
            playback,
            placed: None,
        });
        Visual::SkinnedEntity(slot)
    }

    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    pub(crate) fn start_spawned(
        &mut self,
        entity: EntityId,
        slot: u32,
        tick: u64,
        machine: Option<AnimationMachinePose>,
    ) -> Result<()> {
        anyhow::ensure!(
            self.bindings
                .get(slot as usize)
                .is_some_and(|binding| binding.placed.is_none()),
            "missing spawn prefab animation binding"
        );
        let std::collections::hash_map::Entry::Vacant(entry) = self.spawned.entry(entity) else {
            anyhow::bail!("spawned entity animation already started");
        };
        entry.insert(SpawnedSkin {
            slot,
            tick,
            machine,
        });
        Ok(())
    }

    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    pub(crate) fn set_spawned_skin_pose(
        &mut self,
        entity: EntityId,
        pose: AnimationMachinePose,
    ) -> Result<()> {
        let spawned = self
            .spawned
            .get_mut(&entity)
            .context("missing spawned entity animation clock")?;
        spawned.machine = Some(pose);
        Ok(())
    }

    #[cfg(any(test, feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned(&mut self, entities: &[EntityId]) {
        for entity in entities {
            self.spawned.remove(entity);
        }
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(in crate::presenter) fn spawned_direct_clip(
        &self,
        entity: EntityId,
        sampled_seconds: f64,
    ) -> Option<crate::SpawnedClipSnapshot<'_>> {
        let spawned = self.spawned.get(&entity)?;
        if spawned.machine.is_some() {
            return None;
        }
        let binding = self.bindings.get(spawned.slot as usize)?;
        crate::DirectClipSnapshot::from_playback(
            &self.assets[binding.asset].asset,
            binding.playback,
            binding.playback.clip,
            spawned.seconds(sampled_seconds),
        )
    }

    pub(crate) fn take_machines(&mut self) -> AnimationMachines {
        std::mem::take(&mut self.machines)
    }

    pub(crate) fn prepare_outline(&mut self, slot: u32) -> bool {
        let binding = &self.bindings[slot as usize];
        let prepared = &mut self.assets[binding.asset];
        prepared.draw.prepare_outline(&prepared.asset)
    }

    pub(in crate::presenter) fn set_machine_pose(&mut self, slot: u32, pose: AnimationMachinePose) {
        self.bindings[slot as usize]
            .placed
            .as_mut()
            .expect("placed entity animation binding")
            .machine = Some(pose);
    }

    pub(in crate::presenter) fn machine_pose(&self, entity: &str) -> Option<AnimationMachinePose> {
        self.bindings
            .iter()
            .filter_map(|binding| binding.placed.as_ref())
            .find(|placed| placed.entity == entity)?
            .machine
    }

    pub(in crate::presenter) fn placed_skin(&self, entity: &str) -> Option<(u32, &SkinAsset)> {
        let (slot, binding) = self.bindings.iter().enumerate().find(|(_, binding)| {
            binding
                .placed
                .as_ref()
                .is_some_and(|placed| placed.entity == entity)
        })?;
        Some((slot as u32, &self.assets[binding.asset].asset))
    }

    pub(in crate::presenter) fn placed_direct_playback(
        &self,
        entity: &str,
        sampled_seconds: f64,
        character: Option<&CharacterScene>,
    ) -> Option<(&SkinAsset, AnimationPlayback, f64)> {
        if self.authored {
            return None;
        }
        let (slot, asset) = self.placed_skin(entity)?;
        let sample = self
            .select_sample(
                slot,
                &self.bindings[slot as usize],
                None,
                (sampled_seconds, sampled_seconds),
                character,
            )
            .ok()?;
        match sample {
            SkinSample::Playback(playback, seconds) => Some((asset, playback, seconds)),
            _ => None,
        }
    }

    pub(in crate::presenter) fn sample_joints(
        &self,
        slot: u32,
        spawned: Option<EntityId>,
        seconds: (f64, f64),
        character: Option<&CharacterScene>,
        pose: &mut SkinPose,
        sample_clip: bool,
    ) -> Result<Option<SkinClipSample>> {
        let binding = &self.bindings[slot as usize];
        let asset = &self.assets[binding.asset].asset;
        let sample = self.select_sample(slot, binding, spawned, seconds, character)?;
        sample.sample_pose(asset, pose)?;
        Ok(sample_clip.then(|| sample.dominant_clip(asset)))
    }

    pub(in crate::presenter) fn sample(
        &mut self,
        slot: u32,
        instance: &DrawInstance,
        sampled_seconds: f64,
        cursor_seconds: f64,
        character: Option<&CharacterScene>,
    ) -> Result<SkinDrawInput<'_>> {
        self.sample_pose(
            slot,
            Some(instance.entity),
            instance.transform,
            sampled_seconds,
            cursor_seconds,
            character,
        )
    }

    pub(in crate::presenter) fn prefab_texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.assets
            .iter()
            .filter(|skin| skin.spawnable)
            .filter_map(|skin| skin.asset.surfaces()?.materials.as_ref())
            .flat_map(|data| &data.materials)
            .flat_map(|material| material.texture_roles())
            .filter_map(|(_, id, _)| id)
    }

    pub(in crate::presenter) fn sample_pose(
        &mut self,
        slot: u32,
        entity: Option<EntityId>,
        model: Mat4,
        sampled_seconds: f64,
        cursor_seconds: f64,
        character: Option<&CharacterScene>,
    ) -> Result<SkinDrawInput<'_>> {
        let binding = self
            .bindings
            .get(slot as usize)
            .context("missing entity animation binding")?;
        let sample = self.select_sample(
            slot,
            binding,
            entity,
            (sampled_seconds, cursor_seconds),
            character,
        )?;
        let PreparedSkin { asset, draw, .. } = &mut self.assets[binding.asset];
        Ok(SkinDrawInput {
            asset,
            draw,
            sample,
            model,
        })
    }

    fn select_sample(
        &self,
        slot: u32,
        binding: &SkinBinding,
        entity: Option<EntityId>,
        (sampled_seconds, cursor_seconds): (f64, f64),
        character: Option<&CharacterScene>,
    ) -> Result<SkinSample> {
        Ok(match &binding.placed {
            Some(PlacedSkin { entity, machine }) => {
                // The authoring cursor can seek directly when its renderer is rebuilt.
                let seconds = if self.authored {
                    cursor_seconds
                } else {
                    sampled_seconds
                };
                let correction = character.and_then(|character| character.foot_correction(entity));
                match character.and_then(CharacterScene::locomotion_pose) {
                    Some((owner, pose)) if owner == entity.as_str() => {
                        SkinSample::Locomotion(pose, correction)
                    }
                    _ => machine.map_or(SkinSample::Playback(binding.playback, seconds), |pose| {
                        SkinSample::Machine(pose, correction)
                    }),
                }
            }
            None => {
                let spawned = entity
                    .and_then(|entity| self.spawned.get(&entity))
                    .filter(|spawned| spawned.slot == slot)
                    .context("missing spawned entity animation clock")?;
                if let Some(pose) = spawned.machine {
                    SkinSample::Machine(pose, None)
                } else {
                    SkinSample::Playback(binding.playback, spawned.seconds(sampled_seconds))
                }
            }
        })
    }

    pub(in crate::presenter) fn motion_asset(&self, visual: Visual) -> Option<&Arc<SkinAsset>> {
        let Visual::SkinnedEntity(slot) = visual else {
            return None;
        };
        let binding = self.bindings.get(slot as usize)?;
        Some(&self.assets[binding.asset].asset)
    }
}

#[cfg(test)]
mod facing_tests;
#[cfg(test)]
mod spawned_tests;

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use glam::{Vec3, Vec4};
    use zeph_asset::{AssetId, SkinPose};
    use zeph_input::PlayerActions;
    use zeph_rhi::{Extent, TextureSlots};

    use crate::{
        EditorCamera, EntityVisual, HdrSettings, MotionHistory, Project, SceneRenderer,
        SceneTextureCache, geometry::CUBE_VERTICES,
    };

    use super::*;

    const SIZE: Extent = Extent {
        width: 640,
        height: 400,
    };

    #[test]
    fn character_locomotion_submits_the_blended_skin_in_ldr_and_hdr() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut project = Project::read_with_assets(
            &path,
            br#"{"version":1,"title":"Locomotion","default_scene":"course","scenes":[
                {"id":"course","title":"Course","background":[0,0,0],
                 "geometry":{"type":"entities","entities":[
                    {"id":"actor","name":"Actor","transform":{"translation":[0,0.02,0],
                        "rotation_degrees":[0,90,0]}},
                    {"id":"floor","name":"Floor","visual":{"type":"cube"},
                     "transform":{"translation":[0,-0.25,0],"scale":[8,0.25,8]}},
                    {"id":"other","name":"Other","transform":{"translation":[2,0,0]},
                     "visual":{"type":"skinned","asset":"anim/gltf-signal-arm",
                               "playback":{"clip":1,"speed":0}}},
                    {"id":"body","name":"Body","parent":"actor",
                     "visual":{"type":"skinned","asset":"anim/gltf-signal-arm",
                               "playback":{"clip":1,"speed":0}}}],
                 "character":{"actor":"actor","colliders":[{"entity":"floor"}],
                  "locomotion":{"visual":"body","idle":"Wide Sweep","walk":"Counter Signal"}}}}
            ]}"#
            .as_slice(),
        )?;
        let asset_id = AssetId::parse("anim/gltf-signal-arm")?;
        let walking: PlayerActions = serde_json::from_str(
            r#"{"held":["move_forward"],"pressed":[],"released":[],
                "strengths":[{"action":"move_forward","magnitude":32768}]}"#,
        )?;
        let standing = PlayerActions::default();
        let time = |tick: u64| Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));
        let walk_tick = 19;

        for (hdr, masked) in [(false, false), (true, false), (false, true), (true, true)] {
            let scene = &mut project.scenes[0];
            scene.hdr = hdr.then(Box::<HdrSettings>::default);
            let crate::Geometry::Entities(entities) = &mut scene.geometry else {
                unreachable!();
            };
            let character = entities.character.as_mut().unwrap();
            if masked {
                character.camera.look.perspective = crate::CameraPerspective::FirstPerson;
                character.first_person_body = Some("body".into());
            }
            let mut renderer = SceneRenderer::new(&project, 0)?;
            let camera = EditorCamera::for_scene(&project.scenes[0]);
            let mut history = MotionHistory::default();
            let (frame, _) = renderer.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                time(0),
                Some(&camera),
                &mut history,
            )?;
            let start: Vec<_> = frame.projected_positions().collect();
            history.commit();

            for tick in 1..=walk_tick {
                renderer.apply_input(if tick <= 15 { &standing } else { &walking })?;
                renderer.advance_simulation(time(tick))?;
                if masked {
                    let frame = renderer.frame_at_current_pose(&project, SIZE, time(tick))?;
                    let asset = project.animation_asset(&asset_id).unwrap();
                    assert_eq!(frame.vertex_count(), CUBE_VERTICES + asset.indices().len());
                }
            }
            let (_, pose) = renderer
                .character
                .as_deref()
                .unwrap()
                .locomotion_pose()
                .unwrap();
            assert_eq!((pose.idle, pose.walk), (0, 1));
            assert!(pose.idle_seconds > pose.walk_seconds && pose.walk_seconds > 0.0);
            assert!(pose.walk_weight > 0.0 && pose.walk_weight < 1.0);

            let (frame, motion) = renderer.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                time(walk_tick),
                Some(&camera),
                &mut history,
            )?;
            let rendered: Vec<_> = frame.projected_positions().collect();
            let motion = motion.context("missing skin motion frame")?;
            assert!(motion.continuous);
            let vertices = motion.hdr.map_or(motion.vertices, |hdr| hdr.flat);

            let asset = project.animation_asset(&asset_id).unwrap();
            let body_start = CUBE_VERTICES + asset.indices().len();
            assert_eq!(rendered.len(), body_start + asset.indices().len());
            assert_eq!(rendered[..body_start], start[..body_start]);
            assert_ne!(rendered[body_start..], start[body_start..]);
            for (vertex, previous) in vertices[body_start..].iter().zip(&start[body_start..]) {
                assert_eq!(vertex.history_valid, 1);
                assert_eq!(vertex.previous_clip, *previous);
            }

            let authored = renderer.authored_geometry.as_ref().unwrap();
            let actor = authored
                .entities()
                .find_map(|(id, name)| (name == "actor").then_some(id))
                .unwrap();
            let runtime = renderer.runtime.as_ref().unwrap();
            let (_, rotation) = runtime.fixed_rigid_transform(actor).unwrap();
            assert!((rotation * Vec3::NEG_Z).abs_diff_eq(Vec3::NEG_Z, 1e-5));
            let model = renderer
                .runtime
                .as_ref()
                .unwrap()
                .with_render_world(|world| {
                    world
                        .instances()
                        .iter()
                        .find(|instance| authored.name(instance.entity) == Some("body"))
                        .unwrap()
                        .transform
                });
            let clip = camera.view(SIZE, project.scenes[0].style).clip;
            let mut expected = SkinPose::default();
            asset.sample_blended_pose(
                (pose.idle, pose.idle_seconds),
                (pose.walk, pose.walk_seconds),
                pose.walk_weight,
                true,
                &mut expected,
            )?;
            let mut deformed = Vec::new();
            asset.skin_vertices(&expected, &mut deformed)?;
            for (&index, &actual) in asset.indices().iter().zip(&rendered[body_start..]) {
                let world =
                    model.transform_point3(Vec3::from_array(deformed[index as usize].position));
                let expected = clip * world.extend(1.0);
                assert!(Vec4::from_array(actual).abs_diff_eq(expected, 2e-5));
            }
        }
        Ok(())
    }

    #[test]
    fn entity_skins_share_preparation_and_preserve_independent_motion_in_ldr_and_hdr()
    -> anyhow::Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut project = Project::load(&path)?;
        let index = project.scene_index(Some("skin-playback-workshop"))?;
        let crate::Geometry::Entities(entities) = &mut project.scenes[index].geometry else {
            unreachable!()
        };
        for entity in &mut entities.entities {
            if let Some(EntityVisual::Skinned { markers, .. }) = &mut entity.visual {
                markers.clear();
            }
        }
        let time = Duration::from_millis(650);
        let mut cache = SceneTextureCache::default();
        let mut textures = TextureSlots::default();
        for hdr in [true, false] {
            if !hdr {
                project.scenes[index].hdr = None;
            }
            let mut active = SceneRenderer::new(&project, index)?;
            assert_eq!(active.entity_skins.assets.len(), 2);
            assert_eq!(active.entity_skins.bindings.len(), 3);
            active.prepare_textures(&project, &mut cache, |_| Ok(textures.insert(())))?;
            let mut history = MotionHistory::default();
            let (_, previous) = active.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                Duration::ZERO,
                None,
                &mut history,
            )?;
            assert!(!previous.unwrap().continuous);
            history.commit();
            for tick in 1..=39 {
                active.advance_simulation(Duration::from_nanos(tick * 1_000_000_000 / 60))?;
            }
            let (frame, motion) = active.frame_at_current_pose_with_motion(
                &project,
                SIZE,
                time,
                None,
                &mut history,
            )?;
            let motion = motion.unwrap();
            assert!(motion.continuous);
            let vertices = if hdr {
                motion.hdr.unwrap().materials
            } else {
                motion.vertices
            };
            assert!(
                vertices.iter().any(|vertex| vertex.history_valid == 1
                    && vertex.previous_clip != vertex.current_clip)
            );
            let rendered: Vec<_> = frame.projected_positions().collect();
            frame.with_textures(&cache, None, |frame| frame.validate())?;
            let mut rebuilt = SceneRenderer::authored(&project, index)?;
            let frame = rebuilt.frame_at_current_pose(&project, SIZE, time)?;
            assert_eq!(frame.projected_positions().collect::<Vec<_>>(), rendered);

            for id in ["slow-arm", "blend-arm"] {
                let mut stopped = project.scenes[index].entities().unwrap().clone();
                let entity = stopped
                    .entities
                    .iter_mut()
                    .find(|entity| entity.id == id)
                    .unwrap();
                let Some(EntityVisual::Skinned { playback, .. }) = &mut entity.visual else {
                    unreachable!()
                };
                playback.speed = 0.0;
                let mut variant = SceneRenderer::preview_entities(&project, index, &stopped)?;
                let frame = variant.frame_at_current_pose(&project, SIZE, time)?;
                assert_ne!(
                    frame.projected_positions().collect::<Vec<_>>(),
                    rendered,
                    "{id}, HDR {hdr}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn authored_entity_markers_fire_at_independent_fixed_ticks_in_both_paths() -> anyhow::Result<()>
    {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut project = Project::load(&path)?;
        let index = project.scene_index(Some("skin-playback-workshop"))?;
        let time = |tick: u64| Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));
        for hdr in [true, false] {
            if !hdr {
                project.scenes[index].hdr = None;
            }
            let mut scene = SceneRenderer::new(&project, index)?;
            let zero = scene.entity_animation_events().unwrap();
            assert_eq!(zero.tick, 0);
            assert_eq!(
                zero.tracks
                    .iter()
                    .map(|track| track.entity)
                    .collect::<Vec<_>>(),
                ["blend-arm", "robot", "slow-arm"]
            );
            assert_eq!(
                zero.tracks
                    .iter()
                    .map(|track| track.events.emitted)
                    .sum::<u64>(),
                0
            );
            assert!(
                SceneRenderer::authored(&project, index)?
                    .entity_animation_events()
                    .is_none()
            );
            for tick in 1..=80 {
                scene.advance_simulation(time(tick))?;
                if matches!(tick, 17 | 18 | 24 | 80) {
                    let state = scene.entity_animation_events().unwrap();
                    assert_eq!(state.tick, tick);
                    assert_eq!(state.tracks[0].events.emitted, u64::from(tick >= 18));
                    assert_eq!(state.tracks[1].events.emitted, 0);
                    assert_eq!(state.tracks[2].events.emitted, u64::from(tick >= 24));
                    if tick >= 18 {
                        assert_eq!(state.tracks[0].events.recent[0].marker.name, "blend_signal");
                        assert_eq!(state.tracks[0].events.recent[0].tick, 18);
                    }
                    if tick >= 24 {
                        assert_eq!(state.tracks[2].events.recent[0].marker.name, "slow_signal");
                        assert_eq!(state.tracks[2].events.recent[0].tick, 24);
                    }
                    let active = state
                        .tracks
                        .iter()
                        .filter_map(|track| track.events.bursts)
                        .map(|burst| burst.active)
                        .sum::<usize>();
                    assert_eq!(
                        active,
                        match tick {
                            18 => 18,
                            24 => 42,
                            _ => 0,
                        }
                    );
                    let frame = scene.frame_at_current_pose(&project, SIZE, time(tick))?;
                    assert_eq!(frame.particle_count() > 0, active > 0);
                }
            }
        }
        Ok(())
    }
}
