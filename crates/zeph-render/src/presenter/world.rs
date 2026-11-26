use std::{collections::HashSet, time::Duration};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_scene::{LocalTransform, Runtime, Visual};

use crate::{
    AnimationEventSnapshot, EntityAnimationEventSnapshot, Geometry, Project, Scene,
    character::CharacterScene,
    components::{RuntimeComponentSnapshot, inspect_game_components},
    demo_pose::{HIERARCHY_CHILDREN, spin},
    entity_runtime,
    navigation::NavigationScene,
    picking::AuthoredGeometry,
};

use super::{EntitySkins, MeshSurfaces, SceneRenderer, duel, navigation, particles::ParticleScene};

impl SceneRenderer {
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

    /// Advance the fixed scheduler to the requested scene time without building a render frame.
    pub fn advance_simulation(&mut self, elapsed: Duration) -> Result<()> {
        self.advance_time(elapsed, true).map(|_| ())
    }

    /// Process elapsed simulation before an external gameplay step changes actor poses.
    pub fn prepare_gameplay_time(&mut self, elapsed: Duration) -> Result<bool> {
        Ok(self.advance_time(self.elapsed.max(elapsed), true)? == 0)
    }

    pub(super) fn advance_time(&mut self, elapsed: Duration, current_pose: bool) -> Result<u128> {
        let delta = elapsed
            .checked_sub(self.elapsed)
            .context("scene frame time went backwards")?;
        let tick = if let Some(runtime) = &mut self.runtime {
            let timing = if current_pose {
                runtime.advance_current_pose(delta)?
            } else {
                runtime.advance(delta)?
            };
            Some((runtime, timing))
        } else {
            None
        };
        self.elapsed = elapsed;
        if let Some((runtime, timing)) = tick {
            let tick = timing.time.tick;
            if let Some(track) = &mut self.animation_events {
                let bursts = self.particles.as_mut().and_then(ParticleScene::bursts_mut);
                track.advance(tick, bursts)?;
            }
            let events = &mut self.entity_skins.events;
            if !events.is_empty() {
                runtime.with_render_world(|world| events.advance(tick, world.instances()))?;
            }
            return Ok(timing.pending_ticks);
        }
        Ok(0)
    }
}

#[derive(Default)]
pub(super) struct WorldParts<'a> {
    pub(super) runtime: Option<Runtime>,
    pub(super) authored: Option<AuthoredGeometry>,
    pub(super) hidden: HashSet<&'a str>,
    pub(super) character: Option<Box<CharacterScene>>,
    pub(super) navigation: Option<Box<NavigationScene>>,
    pub(super) board_view: Option<Box<navigation::BoardView>>,
    pub(super) duel: Option<Box<duel::DuelScene>>,
    pub(super) surfaces: MeshSurfaces,
    pub(super) entity_skins: EntitySkins,
    pub(super) particles: Option<ParticleScene>,
}

pub(super) fn build<'a>(
    definition: &'a Scene,
    project: &Project,
    entities: Option<&'a crate::EntityScene>,
    play: bool,
) -> Result<WorldParts<'a>> {
    let mut runtime = Runtime::default();
    let mut authored_geometry = None;
    let mut hidden = HashSet::new();
    let mut surfaces = MeshSurfaces::default();
    let mut entity_skins = EntitySkins::new(!play);
    let mut character = None;
    let mut navigation = None;
    let mut board_view = None;
    let mut duel = None;
    let mut particles = None;
    match &definition.geometry {
        Geometry::Clear { .. }
        | Geometry::SpriteTiles(_)
        | Geometry::SpatialAudio(_)
        | Geometry::HdrLighting(_)
        | Geometry::InputWorkshop {}
        | Geometry::VisibilityGrid {}
        | Geometry::MeshVisibility(_) => {}
        Geometry::Physics2d(scene) => scene.spawn(&mut runtime)?,
        Geometry::Physics3d(scene) => scene.spawn(&mut runtime)?,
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
                entity_runtime::attach_game_components(&mut runtime, scene, &ids)?;
            }
            particles =
                ParticleScene::new(scene, &ids, &hidden, entity_skins.events.burst_capacity())?;
            if play && let Some(config) = &scene.character {
                character = Some(Box::new(CharacterScene::new(
                    project,
                    config,
                    scene,
                    &ids,
                    &mut runtime,
                )?));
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
        navigation,
        board_view,
        duel,
        surfaces,
        entity_skins,
        particles,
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
