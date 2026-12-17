use std::{collections::HashSet, ops::Range, sync::OnceLock, time::Duration};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{Draw, Extent, Vertex};
use zeph_scene::{Runtime, Visual};

use crate::{
    AuthoredBatching, EditorCamera, Geometry, PickTarget, Project, Projection, SceneEffects,
    colliders, geometry, hybrid, materials, scene_gameplay, scene_plugin, scene_scripted,
    scene_visibility,
};
use crate::{
    camera::Camera,
    character::CharacterScene,
    entity_runtime::ScriptSources,
    navigation::NavigationScene,
    physics_2d::PhysicsScene2d,
    physics_3d::{RigidBodies3d, StandalonePhysics3d},
    picking::{AuthoredGeometry, AuthoredPickFrame, ViewportProjection},
    runtime_ui::RuntimeUi,
    scene_lighting::{LightingOverrides, PreparedLighting},
    terrain::TerrainMesh,
};

pub(crate) mod authored_indexed;
mod bone_triggers;
mod camera_body;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use bone_triggers::{
    BoneTriggerPoses, SpawnedBoneTrigger, Window as SpawnedBoneTriggerWindow,
};
mod decals;
mod duel;
mod entity_hdr;
mod gameplay_draw;
mod hybrid_hdr;
mod mesh;
mod mesh_lod;
mod motion;
mod navigation;
mod particles;
mod project_shader;
mod skin_pose_readout;
mod skinning;
mod spawned_hierarchy;
pub use spawned_hierarchy::SpawnedClipSnapshot;
mod submit;
mod trails;
mod visual_pointer;
pub(crate) use submit::{SurfaceKind, SurfaceRange};
#[cfg(all(test, feature = "luau"))]
mod scripted_shot_tests;

#[cfg(test)]
mod character_fit_tests;
mod world;
mod world_selection;
pub use decals::DecalReport;
use decals::DecalScene;
pub(crate) use decals::{DECAL_VERTEX_RESERVE, MAX_PROJECTORS};
pub use duel::DuelReport;
pub(crate) use duel::{BOX_VERTICES as DUEL_BOX_VERTICES, DuelReadout};
use mesh::HdrMeshes;
pub(crate) use mesh::MeshSurfaces;
pub use mesh_lod::MeshLodReport;
pub(crate) use mesh_lod::MeshLods;
pub use motion::{MotionFrame, MotionHistory};
use motion::{MotionSource, source_id};
pub(crate) use navigation::BLOCKER_GUIDE_BUDGET as NAVIGATION_BLOCKER_GUIDE_BUDGET;
pub use navigation::NavigationPointer;
pub(crate) use navigation::guide_budget as navigation_guide_budget;
use particles::ParticleScene;
pub use skin_pose_readout::{DirectClipSnapshot, SkinPoseSnapshot};
pub(crate) use skinning::EntitySkins;
use skinning::{Avatar, SkinnedDraw};
pub use submit::{IndexedTextureDemand, SceneFrame};
use world::WorldParts;

struct HybridPickFrame {
    extent: Extent,
    mesh_vertices: usize,
    blended: u64,
    hdr_clip: Option<glam::Mat4>,
}

#[derive(Default)]
struct ProjectionCapture {
    view: Option<ViewportProjection>,
}

#[derive(Clone, Copy)]
enum FramePose {
    Interpolated,
    Current,
    Sampled,
}

pub struct SceneRenderer {
    scene: usize,
    collision_layers: Vec<crate::CollisionLayer>,
    motion_source: OnceLock<u64>,
    runtime: Option<Runtime>,
    script_action_input: bool,
    world_selection: Option<Box<world_selection::WorldSelection>>,
    vertices: Vec<Vertex>,
    surfaces: MeshSurfaces,
    mesh_lod_samples: Vec<mesh_lod::Sample>,
    draws: Vec<Draw>,
    indexed_stream_draws: Vec<Draw>,
    camera_occlusion: Vec<bool>,
    radiance_2d_blocks: Vec<zeph_rhi::radiance_2d::Block>,
    elapsed: Duration,
    pending_simulation_ticks: u128,
    sampled_current_pose: bool,
    frame_update_time: Option<Duration>,
    camera: Camera,
    first_person_body: Option<HashSet<zeph_scene::EntityId>>,
    play_camera_heading: Option<world::PlayCameraHeading>,
    projection_capture: Option<ProjectionCapture>,
    pick_geometry: Option<HybridPickFrame>,
    pick_sprite_texture: Option<std::sync::Arc<hybrid::SpriteTexture>>,
    authored_geometry: Option<AuthoredGeometry>,
    selected: Option<PickTarget>,
    collider_debug: bool,
    skinning: Option<SkinnedDraw>,
    entity_skins: EntitySkins,
    bone_trigger_poses: Option<Box<bone_triggers::BoneTriggerPoses>>,
    animation_machines: bool,
    behavior_machines: bool,
    behavior_visual_pointer: bool,
    script_visual_pointer: bool,
    script_pointer_target: Option<zeph_scene::EntityId>,
    script_pointer_spawned_address: Option<(u64, u32)>,
    avatar: Option<Avatar>,
    animation_events: Option<Box<crate::skinned::EventTrack>>,
    lighting: Option<PreparedLighting>,
    hdr_meshes: Option<HdrMeshes>,
    authored_batching: Option<AuthoredBatching>,
    authored_indexed: Option<authored_indexed::AuthoredIndexed>,
    allows_indexed_translation: bool,
    indexed_deformation_scene: Option<String>,
    indexed_deformation: Option<authored_indexed::Deformation>,
    mesh_visibility: Option<scene_visibility::MeshBatch>,
    visibility_view: Option<(materials::View, Extent)>,
    input_workshop: Option<crate::input_workshop::Workshop>,
    character: Option<Box<CharacterScene>>,
    physics_2d: Option<Box<PhysicsScene2d>>,
    standalone_physics_3d: Option<Box<StandalonePhysics3d>>,
    prefab_instances: crate::entity_runtime::PrefabInstances,
    spatial_motors: Option<Box<crate::spatial_motors::SpatialMotors>>,
    navigation: Option<Box<NavigationScene>>,
    board_view: Option<Box<navigation::BoardView>>,
    board_projection: Option<ViewportProjection>,
    duel: Option<Box<duel::DuelScene>>,
    runtime_ui: Option<RuntimeUi>,
    authored_ui_hidden: Option<bool>,
    particles: Option<ParticleScene>,
    movement_trails: bool,
    decals: Option<Box<DecalScene>>,
    material_decals: Option<Box<decals::MaterialDecalScene>>,
    terrain: Option<TerrainMesh>,
    terrain_pick: Option<(ViewportProjection, Range<usize>)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RigidBatching {
    #[default]
    Disabled,
    Adjacent,
    /// Regroup opaque and masked draws even when coplanar depth ties may change.
    Reorder,
}

impl SceneRenderer {
    pub fn new(project: &Project, scene: usize) -> Result<Self> {
        Self::with_rigid_batching(project, scene, RigidBatching::Disabled)
    }

    pub fn with_rigid_batching(
        project: &Project,
        scene: usize,
        batching: RigidBatching,
    ) -> Result<Self> {
        Self::build(
            project,
            scene,
            None,
            Some(&mut ScriptSources::default()),
            None,
            batching,
        )
    }

    #[cfg(feature = "wasm")]
    pub fn with_wasm_candidate(
        project: &Project,
        scene: usize,
        asset: &zeph_asset::AssetId,
        bytes: &[u8],
    ) -> Result<Self> {
        let mut sources = ScriptSources::with_wasm_candidate(project, asset, bytes)?;
        let renderer = Self::build(
            project,
            scene,
            None,
            Some(&mut sources),
            None,
            RigidBatching::Disabled,
        )?;
        sources.check_wasm_candidate()?;
        Ok(renderer)
    }

    pub fn authored(project: &Project, scene: usize) -> Result<Self> {
        Self::build(project, scene, None, None, None, RigidBatching::Disabled)
    }

    pub fn rebuild_authored(&self, project: &Project, scene: usize) -> Result<Self> {
        let previous = self
            .authored_indexed
            .as_ref()
            .filter(|_| self.scene == scene && self.allows_indexed_translation);
        Self::build(
            project,
            scene,
            None,
            None,
            previous,
            RigidBatching::Disabled,
        )
    }

    pub fn preview_entities(
        project: &Project,
        scene: usize,
        entities: &crate::EntityScene,
    ) -> Result<Self> {
        Self::build(
            project,
            scene,
            Some(entities),
            None,
            None,
            RigidBatching::Disabled,
        )
    }

    fn build(
        project: &Project,
        scene: usize,
        entities: Option<&crate::EntityScene>,
        scripts: Option<&mut ScriptSources>,
        previous: Option<&authored_indexed::AuthoredIndexed>,
        rigid_batching: RigidBatching,
    ) -> Result<Self> {
        zeph_profile::scope!("Prepare scene renderer");
        let play = scripts.is_some();
        let definition = project
            .scenes
            .get(scene)
            .context("scene index outside project")?;
        let geometry = &definition.geometry;
        ensure!(
            entities.is_none() || definition.entities().is_some(),
            "entity previews require an authored scene"
        );
        let WorldParts {
            mut runtime,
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
            mut surfaces,
            mut entity_skins,
            animation_machines,
            behavior_machines,
            behavior_visual_pointer,
            script_visual_pointer,
            particles,
            movement_trails,
        } = if matches!(
            geometry,
            Geometry::SpriteTiles(_)
                | Geometry::SpatialAudio(_)
                | Geometry::HdrLighting(_)
                | Geometry::VisibilityGrid {}
                | Geometry::MeshVisibility(_)
                | Geometry::InputWorkshop {}
        ) {
            WorldParts::default()
        } else {
            world::build(definition, project, entities, scripts)?
        };
        let world_selection = if play {
            definition
                .entities()
                .and_then(|scene| scene.world_selection)
                .map(world_selection::WorldSelection::new)
                .map(Box::new)
        } else {
            None
        };
        if let Some((runtime, geometry)) = runtime.as_mut().zip(authored_geometry.as_ref()) {
            world::attach_camera_tracking(
                definition,
                runtime,
                geometry,
                entities,
                project.collision_layers(),
            )?;
        }
        let play_camera_heading = match &authored_geometry {
            Some(geometry)
                if character
                    .as_ref()
                    .is_some_and(|actor| actor.uses_camera_yaw()) =>
            {
                world::PlayCameraHeading::new(definition, geometry)?
            }
            _ => None,
        };
        if play && runtime.is_none() && !project.game_variables().is_empty() {
            let mut state = zeph_scene::Runtime::default();
            state.set_scoped_gameplay_values(Default::default(), project.game_variables())?;
            runtime = Some(state);
        }
        let camera = Camera::for_scene(definition);
        let decal_scene = entities
            .or_else(|| definition.entities())
            .zip(authored_geometry.as_ref());
        let hdr_material_decals = definition.hdr().is_some();
        let decals = decal_scene
            .and_then(|(scene, geometry)| {
                DecalScene::new(scene, geometry, &hidden, hdr_material_decals)
            })
            .map(Box::new);
        let material_decals =
            if let Some((scene, geometry)) = decal_scene.filter(|_| hdr_material_decals) {
                decals::MaterialDecalScene::new(project, scene, geometry, &hidden)?.map(Box::new)
            } else {
                None
            };
        let terrain = entities
            .or_else(|| definition.entities())
            .and_then(|scene| scene.terrain.as_ref())
            .map(TerrainMesh::new)
            .transpose()?;
        let runtime_ui = definition
            .effective_runtime_ui()
            .map(|root| -> Result<_> {
                let id = root.document();
                let mut document = project
                    .runtime_ui(id)
                    .with_context(|| format!("missing runtime UI document {id}"))?
                    .clone();
                if let Some(page) = root.startup_page {
                    document.startup_layer = page;
                }
                let mut ui = RuntimeUi::with_typefaces(
                    document,
                    &project.textures,
                    &project.ui_typefaces,
                    root.shaped_font(),
                )?;
                ui.bind_item_icon_textures(project);
                if play {
                    if !root.script_widgets.is_empty()
                        && let Some(runtime) = &mut runtime
                    {
                        ui.bind_script_widgets(&root.script_widgets, runtime)?;
                    }
                    ui.bind_gameplay_actions(&root.gameplay_actions)?;
                    if ui.bind_ui_button_actions()? {
                        runtime
                            .as_mut()
                            .context("UI signals require a scene runtime")?
                            .enable_ui_activations()?;
                    }
                    ui.bind_gameplay_visibility(&root.gameplay_visibility, runtime.as_ref());
                } else if crate::runtime_ui::item_lists::bindings(ui.menu.ui().document())
                    .next()
                    .is_some()
                {
                    ui.preview_item_lists(
                        &project.gameplay_variables_for(entities.or_else(|| definition.entities())),
                    );
                }
                if let Some((labels, kind)) = root.combat_hud() {
                    if entities
                        .or_else(|| definition.entities())
                        .and_then(|entities| root.bound_hud(entities))
                        .is_none()
                    {
                        ui.hide_combat_labels(labels)?;
                    } else if play && kind != "duel" {
                        ui.bind_combat_actions(labels, project.input_map())?;
                    }
                }
                Ok(ui)
            })
            .transpose()?;
        let avatar = entities
            .or_else(|| definition.entities())
            .map(|entities| Avatar::new(project, entities))
            .transpose()?
            .flatten();
        let skinning = SkinnedDraw::for_scene(definition, avatar.as_ref(), &mut surfaces);
        let animation_events = match geometry {
            Geometry::Skinned(skin) if play => crate::skinned::EventTrack::new(skin).map(Box::new),
            _ => None,
        };
        let particles = match geometry {
            Geometry::Skinned(skin) if play => ParticleScene::for_animation(skin),
            _ => particles,
        };
        let mesh_visibility = if let Geometry::MeshVisibility(grid) = geometry {
            Some(scene_visibility::MeshBatch::new(project, grid)?)
        } else {
            None
        };
        let allows_indexed_translation = !play
            && entities.is_none()
            && !definition.cameras.views.iter().any(|camera| {
                matches!(
                    definition.cameras.motion(&camera.id),
                    Some(crate::CameraMotion::Follow(follow)) if follow.collision.is_some()
                )
            });
        let authored_entities = entities.or_else(|| definition.entities());
        let (mut authored_batching, rotating) = match authored_entities {
            Some(entities) => {
                let script_owners = if play {
                    runtime
                        .as_ref()
                        .map(Runtime::script_basis_owners)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let names = script_owners
                    .into_iter()
                    .filter_map(|entity| authored_geometry.as_ref()?.name(entity));
                let (batching, rotating) =
                    project.authored_batching_with_bases(scene, entities, names)?;
                (Some(batching), rotating)
            }
            None => (None, Default::default()),
        };
        let authored_indexed = if authored_batching == Some(AuthoredBatching::Indexed)
            && let Some(entities) = authored_entities
            && let Some(runtime) = &mut runtime
        {
            let foliage = authored_indexed::scene_foliage(entities);
            {
                zeph_profile::scope!("Extract initial indexed pose");
                runtime.advance_current_pose(Duration::ZERO)?;
            }
            runtime.with_render_world(|world| {
                let static_world;
                let instances = if avatar.is_some() || !surfaces.sprites.is_empty() {
                    static_world = world
                        .instances()
                        .iter()
                        .copied()
                        .filter(|instance| {
                            !matches!(instance.visual, Visual::Skinned | Visual::Sprite(_))
                        })
                        .collect::<Vec<_>>();
                    static_world.as_slice()
                } else {
                    world.instances()
                };
                (!instances.is_empty() || prefab_instances.indexed_visuals().next().is_some())
                    .then(|| {
                        let skin_input = authored_indexed::SkinInput {
                            sampler: &mut entity_skins,
                            sampled_seconds: world.sample_seconds(),
                            cursor_seconds: 0.0,
                            character: character.as_deref(),
                        };
                        let mut batch = authored_indexed::AuthoredIndexed::with_skins(
                            project,
                            &surfaces.materials,
                            (instances, Some(skin_input), Some(&prefab_instances)),
                            definition.source_mesh_coordinates,
                            if allows_indexed_translation {
                                authored_indexed::GeometryReuse::Retain(previous)
                            } else if play
                                && rigid_batching != RigidBatching::Disabled
                                && !crate::physics_3d::has_entity_scripts(entities)
                            {
                                authored_indexed::GeometryReuse::BatchRigid(rigid_batching)
                            } else {
                                authored_indexed::GeometryReuse::Discard
                            },
                            |entity| {
                                authored_geometry
                                    .as_ref()
                                    .and_then(|geometry| geometry.name(entity))
                                    .and_then(|id| foliage.get(id))
                                    .copied()
                                    .unwrap_or_default()
                            },
                            |entity| {
                                play && !rotating.is_empty()
                                    && authored_geometry
                                        .as_ref()
                                        .and_then(|geometry| geometry.name(entity))
                                        .is_some_and(|id| rotating.contains(id))
                            },
                        )?;
                        if play || batch.has_skins() {
                            batch.prepare_runtime_motion(
                                entities,
                                authored_geometry.as_ref().expect("authored entities"),
                                instances,
                                play && crate::physics_3d::has_entity_scripts(entities),
                            )?;
                        }
                        Ok::<_, anyhow::Error>(batch)
                    })
                    .transpose()
            })?
        } else {
            None
        };
        if let Some((batch, runtime)) = authored_indexed.as_ref().zip(runtime.as_mut()) {
            batch.track_indexed_visual_changes(runtime)?;
            #[cfg(any(feature = "luau", feature = "wasm"))]
            batch.configure_prefab_packed_capacity(runtime);
        }
        if authored_batching == Some(AuthoredBatching::Indexed) && authored_indexed.is_none() {
            authored_batching = Some(AuthoredBatching::NoVisibleCompatibleGeometry);
        }
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if play
            && let Some(runtime) = &mut runtime
            && let Some(entities) = authored_entities
            && let Some(geometry) = &authored_geometry
        {
            crate::entity_runtime::configure_runtime_transform_writes(
                runtime,
                entities,
                geometry.entities(),
            )?;
        }
        let settings = crate::settings::SettingsLayers {
            project: Some(project.default_settings()),
            ..Default::default()
        }
        .effective();
        let mut authored_indexed = authored_indexed;
        if let Some(batch) = &mut authored_indexed {
            batch.set_camera_distance_filter(settings.foliage_density.value.uses_distance_filter());
        }
        let allows_indexed_translation = allows_indexed_translation
            && authored_indexed
                .as_ref()
                .is_none_or(|batch| !batch.has_skins());
        let mut lighting = if let Geometry::HdrLighting(scene) = geometry {
            Some(PreparedLighting::new(project, scene, definition.style)?)
        } else {
            definition.hdr().map(|settings| {
                let entity_id = |id: &str| {
                    let authored = authored_geometry
                        .as_ref()
                        .filter(|_| !hidden.contains(id))?;
                    authored
                        .entities()
                        .find_map(|(entity, name)| (name == id).then_some(entity))
                };
                let bounds = mesh_visibility
                    .as_ref()
                    .map(scene_visibility::MeshBatch::caster_bounds)
                    .or_else(|| {
                        authored_indexed
                            .as_ref()
                            .map(authored_indexed::AuthoredIndexed::caster_bounds)
                    });
                if let Some(bounds) = bounds {
                    let mut flat = Vec::new();
                    if let Some(terrain) = &terrain {
                        terrain.append_lighting(&mut flat);
                    }
                    PreparedLighting::for_indexed(
                        settings,
                        definition.style,
                        bounds,
                        flat,
                        entity_id,
                    )
                } else {
                    PreparedLighting::for_geometry(
                        settings,
                        definition.style,
                        std::mem::take(&mut surfaces.materials),
                        entity_id,
                    )
                }
            })
        };
        if let Some(lighting) = &mut lighting {
            lighting.prepare_environment(project)?;
            lighting.apply_runtime_effects(settings);
        }
        let indexed_deformation_scene = (allows_indexed_translation && authored_indexed.is_some())
            .then(|| definition.id.clone());
        let script_action_input = play && project.scene_uses_named_input(scene);
        #[cfg(feature = "luau")]
        let script_action_input = script_action_input
            || runtime.as_ref().is_some_and(|runtime| {
                runtime.script_camera_enabled()
                    || (!project.input_map().named_actions.is_empty() && runtime.has_luau_scripts())
            });
        #[cfg(feature = "wasm")]
        let script_action_input = script_action_input
            || (play
                && runtime
                    .as_ref()
                    .is_some_and(zeph_scene::Runtime::has_wasm_action_input));
        if script_action_input && let Some(runtime) = &mut runtime {
            runtime.set_script_input(Some(zeph_input::InputFrame::default()));
        }
        let bone_trigger_poses =
            authored_entities
                .zip(authored_geometry.as_ref())
                .and_then(|(scene, geometry)| {
                    bone_triggers::BoneTriggerPoses::prepare(scene, geometry, &entity_skins)
                });
        let first_person_body = decal_scene
            .filter(|_| play)
            .map(|(scene, geometry)| camera_body::hidden_entities(scene, geometry))
            .transpose()?
            .flatten();
        let mut renderer = Self {
            scene,
            collision_layers: project.collision_layers().to_vec(),
            motion_source: OnceLock::new(),
            runtime,
            script_action_input,
            world_selection,
            vertices: Vec::new(),
            surfaces,
            mesh_lod_samples: Vec::new(),
            decals,
            material_decals,
            draws: Vec::new(),
            indexed_stream_draws: Vec::new(),
            camera_occlusion: Vec::new(),
            radiance_2d_blocks: Vec::new(),
            elapsed: Duration::ZERO,
            sampled_current_pose: false,
            pending_simulation_ticks: 0,
            frame_update_time: None,
            camera,
            first_person_body,
            play_camera_heading,
            projection_capture: None,
            pick_geometry: None,
            pick_sprite_texture: match geometry {
                Geometry::Hybrid(hybrid) => hybrid.pick_texture.clone(),
                _ => None,
            },
            authored_geometry,
            selected: None,
            collider_debug: false,
            skinning,
            entity_skins,
            bone_trigger_poses,
            animation_machines,
            behavior_machines,
            behavior_visual_pointer,
            script_visual_pointer,
            script_pointer_target: None,
            script_pointer_spawned_address: None,
            avatar,
            animation_events,
            lighting,
            hdr_meshes: (authored_indexed.is_none()
                && definition.hdr().is_some()
                && (definition.entities().is_some() || matches!(geometry, Geometry::Hybrid(_))))
            .then(HdrMeshes::default),
            authored_batching,
            authored_indexed,
            allows_indexed_translation,
            indexed_deformation_scene,
            indexed_deformation: None,
            mesh_visibility,
            visibility_view: None,
            input_workshop: matches!(geometry, Geometry::InputWorkshop {}).then(Default::default),
            character,
            physics_2d,
            standalone_physics_3d,
            prefab_instances,
            spatial_motors,
            navigation,
            board_view,
            board_projection: None,
            duel,
            runtime_ui,
            authored_ui_hidden: (!play).then_some(false),
            particles,
            movement_trails,
            terrain,
            terrain_pick: None,
        };
        if play && renderer.bone_trigger_poses.is_some() {
            renderer.advance_time(Duration::ZERO, true)?;
            renderer.update_bone_trigger_physics()?;
        }
        Ok(renderer)
    }

    pub fn scene_index(&self) -> usize {
        self.scene
    }

    pub fn menu(&self) -> Option<&zeph_ui::menu::Menu> {
        self.runtime_ui.as_ref().map(|ui| &ui.menu)
    }

    pub fn menu_mut(&mut self) -> Option<&mut zeph_ui::menu::Menu> {
        self.runtime_ui.as_mut().map(|ui| &mut ui.menu)
    }

    pub fn set_authored_ui_hidden(&mut self, hidden: bool) -> bool {
        self.authored_ui_hidden
            .as_mut()
            .is_some_and(|value| std::mem::replace(value, hidden) != hidden)
    }

    pub fn set_ui_preview_text(&mut self, text: Option<(zeph_ui::WidgetId, &str)>) {
        if let Some(ui) = &mut self.runtime_ui {
            ui.set_preview_text(text);
        }
    }

    pub fn set_ui_progress_preview(
        &mut self,
        draft: Option<(zeph_ui::WidgetId, &zeph_ui::ProgressBar)>,
    ) {
        if let Some(ui) = &mut self.runtime_ui {
            ui.set_progress_preview(draft);
        }
    }

    pub fn dispatch_gameplay_ui_actions(&mut self) -> Result<bool> {
        match self.runtime_ui.as_mut().zip(self.runtime.as_mut()) {
            Some((ui, runtime)) => {
                let changed = ui.dispatch_gameplay_actions(runtime)?
                    | ui.dispatch_item_selections(runtime)?;
                if changed {
                    ui.sync_gameplay_state(Some(runtime));
                }
                Ok(changed)
            }
            None => Ok(false),
        }
    }

    pub fn needs_immediate_ui_dispatch(&self) -> bool {
        self.runtime_ui
            .as_ref()
            .is_some_and(RuntimeUi::needs_immediate_ui_dispatch)
    }

    pub fn configure_lighting(&mut self, settings: LightingOverrides) -> Result<()> {
        if !settings.is_empty() {
            self.lighting
                .as_mut()
                .context("scene has no HDR lighting")?
                .configure(settings)?;
        }
        Ok(())
    }

    pub fn apply_runtime_effects(&mut self, settings: crate::settings::ResolvedSettings) -> bool {
        let lighting = self
            .lighting
            .as_mut()
            .is_some_and(|lighting| lighting.apply_runtime_effects(settings));
        let density = self.authored_indexed.as_mut().is_some_and(|batch| {
            batch.set_camera_distance_filter(settings.foliage_density.value.uses_distance_filter())
        });
        if density {
            self.invalidate_pick_frame();
        }
        lighting || density
    }

    pub fn set_sun_preview(&mut self, preview: crate::SunPreview) -> bool {
        self.lighting
            .as_mut()
            .is_some_and(|lighting| lighting.set_sun_preview(preview))
    }

    pub fn set_effect_preview(&mut self, authored: SceneEffects, draft: SceneEffects) -> bool {
        self.lighting
            .as_mut()
            .is_some_and(|lighting| lighting.set_effect_preview(authored, draft))
    }

    pub fn supports_foliage_density(&self) -> bool {
        self.authored_indexed
            .as_ref()
            .is_some_and(|batch| batch.instances.supports_camera_distance_filter())
    }

    pub fn uses_indexed_entities(&self) -> bool {
        self.authored_indexed.is_some()
    }

    pub fn authored_batching(&self) -> Option<AuthoredBatching> {
        self.authored_batching
    }

    pub fn cycle_lighting_view(&mut self) {
        if let Some(lighting) = &mut self.lighting {
            lighting.cycle_view();
        }
    }

    pub fn cycle_environment(&mut self) {
        if let Some(lighting) = &mut self.lighting {
            lighting.cycle_environment();
        }
    }

    pub fn adjust_exposure(&mut self, delta: f32) {
        if let Some(lighting) = &mut self.lighting {
            lighting.adjust_exposure(delta);
        }
    }

    /// # Safety
    /// The library must be trusted code that obeys the gameplay ABI.
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    pub unsafe fn reload_gameplay(&mut self, path: &std::path::Path) -> Result<u64> {
        let runtime = self
            .runtime
            .as_mut()
            .context("scene has no gameplay actor")?;
        unsafe { runtime.reload_gameplay(path) }
    }

    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        if let Some(character) = &mut self.character {
            if !character.locks_camera_input() {
                character.orbit(yaw, pitch);
            }
            return;
        }
        self.camera.yaw = (self.camera.yaw + yaw).rem_euclid(std::f32::consts::TAU);
        self.camera.pitch = (self.camera.pitch + pitch).clamp(-1.4, 1.4);
    }

    pub fn apply_input(&mut self, actions: &zeph_input::PlayerActions) -> Result<()> {
        if self.has_duel() {
            return self.apply_player_inputs([actions, &zeph_input::PlayerActions::default()]);
        }
        if self.animation_machines
            && let Some(runtime) = &mut self.runtime
        {
            runtime
                .set_fixed_gameplay_input::<crate::animation_machine_runtime::AnimationMachines>(
                    actions,
                );
        }
        if self.behavior_machines
            && let Some(runtime) = &mut self.runtime
        {
            runtime.set_fixed_gameplay_input::<crate::behavior_machine_runtime::BehaviorMachines>(
                actions,
            );
        }
        if let Some(workshop) = &mut self.input_workshop {
            workshop.step(actions);
        }
        self.step_actor_motion(actions)?;
        self.step_navigation(actions)
    }

    pub fn input_position(&self) -> Option<[f32; 2]> {
        self.input_workshop
            .as_ref()
            .map(crate::input_workshop::Workshop::position)
            .or_else(|| {
                let position = self.character.as_ref()?.position();
                Some([position.x, position.z])
            })
    }

    pub fn character_snapshot(&self) -> Option<crate::CharacterSnapshot<'_>> {
        self.character.as_deref().map(CharacterScene::snapshot)
    }

    pub fn physics_2d_snapshot(&self) -> Option<crate::PhysicsSnapshot2d<'_>> {
        self.physics_2d.as_deref().map(PhysicsScene2d::snapshot)
    }

    pub fn rigid_bodies_3d_report(&self) -> Option<Vec<crate::RigidBodySnapshot3d<'_>>> {
        let (bodies, world) = self.rigid_bodies_3d()?;
        Some(bodies.snapshots(world))
    }

    pub fn rigid_body_3d_snapshot(&self, entity: &str) -> Option<crate::RigidBodySnapshot3d<'_>> {
        let (bodies, world) = self.rigid_bodies_3d()?;
        bodies.snapshot(world, entity)
    }

    fn rigid_bodies_3d(&self) -> Option<(&RigidBodies3d, &zeph_physics::PhysicsWorld3d)> {
        if let Some(character) = &self.character {
            return Some((
                character.rigid_bodies.as_ref()?,
                character.collision_world(),
            ));
        }
        let physics = self.standalone_physics_3d.as_ref()?;
        Some((physics.rigid_bodies.as_ref()?, &physics.world))
    }

    fn has_rigid_bodies_3d(&self) -> bool {
        self.rigid_bodies_3d().is_some()
    }

    pub fn spatial_motor_snapshots(&self) -> Option<Vec<crate::SpatialMotorSnapshot<'_>>> {
        self.spatial_motors
            .as_deref()
            .map(crate::spatial_motors::SpatialMotors::snapshots)
    }

    pub fn has_movement_2d(&self) -> bool {
        self.physics_2d
            .as_deref()
            .is_some_and(PhysicsScene2d::has_movement)
    }

    pub fn character_respawns(&self) -> Option<u64> {
        self.character.as_deref().map(CharacterScene::respawns)
    }

    pub fn has_character(&self) -> bool {
        self.character.is_some()
    }

    pub fn camera_captures_pointer(&self) -> bool {
        self.character
            .as_ref()
            .is_none_or(|character| character.camera().config().look.capture_on_drag)
    }

    pub fn zoom(&mut self, step: f32) {
        if let Some(character) = &mut self.character {
            if !character.locks_camera_input() {
                character.zoom(step);
            }
            return;
        }
        self.camera.distance = (self.camera.distance + step).clamp(3.0, 12.0);
    }

    pub fn toggle_projection(&mut self) {
        if self
            .character
            .as_ref()
            .is_some_and(|character| character.needs_perspective_follow())
        {
            return;
        }
        self.camera.projection = match self.camera.projection {
            Projection::Perspective => Projection::Isometric,
            Projection::Isometric | Projection::Orthographic => Projection::Perspective,
        };
    }

    pub fn toggle_collider_debug(&mut self) {
        self.collider_debug = !self.collider_debug;
    }

    pub fn set_collider_debug(&mut self, enabled: bool) {
        self.collider_debug = enabled;
    }

    pub fn capture_viewport_projection(&mut self, enabled: bool) {
        if enabled {
            self.projection_capture.get_or_insert_default();
        } else {
            self.projection_capture = None;
        }
    }

    pub fn captured_viewport_projection(&self) -> Option<ViewportProjection> {
        self.projection_capture.as_ref()?.view
    }

    pub fn indexed_lod_report(&self) -> Option<crate::IndexedLodReport> {
        let (camera, extent) = self.visibility_view?;
        let batch = self.mesh_visibility.as_ref()?;
        let frame =
            scene_visibility::frame(camera, extent, Some(batch), Default::default()).ok()?;
        batch.lod_report(frame)
    }

    pub fn pick(&mut self, extent: Extent, cursor: [f64; 2]) -> Option<PickTarget> {
        let Some(frame) = &self.pick_geometry else {
            return self.selected;
        };
        if extent != frame.extent {
            return self.selected;
        }
        if let Some(clip) = frame.hdr_clip {
            hybrid_hdr::project_pick_vertices(
                self.lighting.as_ref().expect("HDR pick frame has lighting"),
                clip,
                &mut self.vertices,
            );
        }
        self.selected = hybrid::pick(
            &self.vertices,
            frame.mesh_vertices,
            extent,
            cursor,
            frame.blended,
            self.pick_sprite_texture.as_deref(),
        );
        self.selected
    }

    pub fn invalidate_pick_frame(&mut self) {
        self.board_projection = None;
        self.pick_geometry = None;
        self.terrain_pick = None;
        if let Some(authored) = &mut self.authored_geometry {
            authored.reset();
        }
    }

    pub fn authored_translations(&self) -> impl Iterator<Item = (&str, [f32; 3])> {
        self.authored_geometry
            .as_ref()
            .zip(self.runtime.as_ref())
            .into_iter()
            .flat_map(|(authored, runtime)| {
                authored.entities().filter_map(move |(entity, id)| {
                    Some((id, runtime.local_translation(entity)?.to_array()))
                })
            })
    }

    /// Borrows authored triangles from the latest extraction at this extent.
    pub fn authored_pick_frame(&self, extent: Extent) -> Option<AuthoredPickFrame<'_>> {
        let authored = self.authored_geometry.as_ref()?;
        if let Some(batch) = &self.authored_indexed {
            let flat = self
                .lighting
                .as_ref()
                .map_or(&[][..], |lighting| lighting.vertices.as_slice());
            return authored.indexed_frame(extent, batch, flat, &self.vertices);
        }
        authored.frame(extent, &self.vertices, self.lighting.as_ref())
    }

    pub fn terrain_hit(&self, extent: Extent, cursor: [f64; 2]) -> Option<[f32; 3]> {
        let (projection, range) = self.terrain_pick.as_ref()?;
        if projection.extent() != extent {
            return None;
        }
        if let Some(lighting) = &self.lighting {
            projection.pick_lighting_surface(&lighting.vertices[range.clone()], cursor)
        } else {
            projection.pick_surface(&self.vertices[range.clone()], cursor)
        }
    }

    pub fn frame<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
    ) -> Result<SceneFrame<'a>> {
        self.frame_sampled::<false>(
            project,
            extent,
            elapsed,
            FramePose::Interpolated,
            None,
            None,
        )
    }

    pub fn measure_frame_updates(&mut self) {
        self.frame_update_time = Some(Duration::ZERO);
    }

    pub fn frame_update_time(&self) -> Option<Duration> {
        self.frame_update_time
    }

    pub fn frame_at_current_pose<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
    ) -> Result<SceneFrame<'a>> {
        self.frame_sampled::<false>(project, extent, elapsed, FramePose::Current, None, None)
    }

    pub fn frame_with_motion<'a, 'b>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        history: &'b mut MotionHistory,
    ) -> Result<(SceneFrame<'a>, Option<MotionFrame<'b>>)> {
        self.frame_motion(
            project,
            extent,
            elapsed,
            FramePose::Interpolated,
            None,
            history,
        )
    }

    pub fn frame_at_current_pose_with_camera<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        camera: &EditorCamera,
    ) -> Result<SceneFrame<'a>> {
        self.frame_sampled::<false>(
            project,
            extent,
            elapsed,
            FramePose::Current,
            Some(camera),
            None,
        )
    }

    pub fn frame_at_current_pose_with_motion<'a, 'b>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        camera: Option<&EditorCamera>,
        history: &'b mut MotionHistory,
    ) -> Result<(SceneFrame<'a>, Option<MotionFrame<'b>>)> {
        self.frame_motion(
            project,
            extent,
            elapsed,
            FramePose::Current,
            camera,
            history,
        )
    }

    pub fn frame_from_sampled_pose<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        camera: Option<&EditorCamera>,
    ) -> Result<SceneFrame<'a>> {
        self.frame_sampled::<false>(project, extent, elapsed, FramePose::Sampled, camera, None)
    }

    pub fn frame_from_sampled_pose_with_motion<'a, 'b>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        camera: Option<&EditorCamera>,
        history: &'b mut MotionHistory,
    ) -> Result<(SceneFrame<'a>, Option<MotionFrame<'b>>)> {
        self.frame_motion(
            project,
            extent,
            elapsed,
            FramePose::Sampled,
            camera,
            history,
        )
    }

    fn frame_motion<'a, 'b>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        pose: FramePose,
        camera: Option<&EditorCamera>,
        history: &'b mut MotionHistory,
    ) -> Result<(SceneFrame<'a>, Option<MotionFrame<'b>>)> {
        history.begin_attempt();
        let frame =
            self.frame_sampled::<true>(project, extent, elapsed, pose, camera, Some(history))?;
        let motion = history.finish(&frame);
        Ok((frame, motion))
    }

    /// Keep surviving authored identities when rebuilding the same view in the same project.
    pub fn remap_authored_motion_history(&self, replacement: &Self, history: &mut MotionHistory) {
        if self.scene == replacement.scene
            && self.authored_indexed.is_none()
            && replacement.authored_indexed.is_none()
            && let (Some(previous), Some(next)) =
                (&self.authored_geometry, &replacement.authored_geometry)
        {
            history.remap_authored(
                previous,
                next,
                source_id(&self.motion_source),
                source_id(&replacement.motion_source),
                self.hdr_meshes.is_some()
                    && self
                        .terrain
                        .as_ref()
                        .zip(replacement.terrain.as_ref())
                        .is_some_and(|(previous, next)| previous.same_lighting_geometry(next)),
            );
        } else {
            history.invalidate();
        }
    }

    fn frame_sampled<'a, const MOTION: bool>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        pose: FramePose,
        editor_camera: Option<&EditorCamera>,
        mut motion: Option<&mut MotionHistory>,
    ) -> Result<SceneFrame<'a>> {
        zeph_profile::scope!("Scene advance and extraction");
        if matches!(pose, FramePose::Sampled) {
            ensure!(
                self.sampled_current_pose && elapsed == self.elapsed,
                "sample the current scene pose at this elapsed time before drawing"
            );
        }
        if let Some(authored) = &mut self.authored_geometry {
            authored.reset();
        }
        match pose {
            FramePose::Interpolated => self.advance_frame_pose(elapsed, false)?,
            FramePose::Current => self.advance_frame_pose(elapsed, true)?,
            FramePose::Sampled => {}
        }
        self.sample_authored_bone_triggers(elapsed.as_secs_f64())?;
        self.vertices.clear();
        self.mesh_lod_samples.clear();
        self.surfaces.frame.clear();
        self.surfaces.sync_script_outlines(self.runtime.as_mut());
        self.pick_geometry = None;
        self.terrain_pick = None;
        self.board_projection = None;
        let scene = project
            .scenes
            .get(self.scene)
            .context("scene index outside project")?;
        if let Some(ui) = &mut self.runtime_ui {
            ui.sync_progress_bars(self.runtime.as_ref());
        }
        let play_camera = if editor_camera.is_none() {
            scene
                .play_camera_view()
                .map(|view| self.sampled_camera(scene, view))
                .transpose()?
        } else {
            None
        };
        let aspect = if extent.has_area() {
            extent.width as f32 / extent.height as f32
        } else {
            1.0
        };
        let shot_camera = self
            .character
            .as_deref()
            .and_then(|character| character.shot_camera(aspect));
        let using_shot_camera = editor_camera.is_none() && shot_camera.is_some();
        if let Some(history) = motion.as_deref_mut() {
            history.use_camera_shot(
                self.character
                    .as_ref()
                    .filter(|_| using_shot_camera)
                    .and_then(|character| character.shot_start_tick()),
            );
            if using_shot_camera {
                history.use_camera_motion_cut(
                    self.character
                        .as_ref()
                        .and_then(|character| character.shot_motion_cut()),
                );
            } else if play_camera.is_some() {
                history.use_camera_motion_cut(self.camera_motion_cut(scene));
            }
        }
        let editor_camera = editor_camera
            .or(shot_camera.as_ref())
            .or(play_camera.as_ref());
        let hide_first_person_body = editor_camera.is_none();
        let hidden = self
            .first_person_body
            .as_ref()
            .filter(|_| hide_first_person_body);
        let mut player_camera = self.camera;
        if let Geometry::MeshVisibility(grid) = &scene.geometry {
            player_camera.yaw += grid.orbit_at(elapsed);
        }
        let player_camera = &player_camera;
        let board_view = self.board_view.as_deref();
        let duel = self.duel.as_deref();
        let resolve_view = || {
            editor_camera.map_or_else(
                || {
                    if let Some(character) = &self.character {
                        player_camera.follow(extent, scene.style, &character.display_camera())
                    } else if let Some(board) = board_view.filter(|board| !board.baked_terrain) {
                        player_camera.board(extent, scene.style, board.bounds)
                    } else if let Some(duel) = duel {
                        duel.view(player_camera, extent, scene.style)
                    } else {
                        player_camera.projection(extent, scene.style)
                    }
                },
                |camera| camera.view(extent, scene.style),
            )
        };
        let captured = self.projection_capture.as_mut().and_then(|capture| {
            let view =
                (extent.has_area() && EditorCamera::supports_scene(scene)).then(resolve_view);
            capture.view = view.map(|view| ViewportProjection::new(extent, view.clip));
            view
        });
        let view = || captured.unwrap_or_else(resolve_view);
        let mut authored_view = None;
        let mut movement_trail_draws = false;
        if extent.has_area() {
            if self.authored_indexed.is_some() {
                return self.frame_authored_indexed(
                    project,
                    extent,
                    view(),
                    elapsed,
                    motion,
                    hide_first_person_body,
                );
            }
            if self.hdr_meshes.is_some() {
                let camera = view();
                let motion = if MOTION { motion } else { None };
                if let Geometry::Hybrid(hybrid) = &scene.geometry {
                    let rotation = editor_camera
                        .map_or_else(|| player_camera.orientation(), EditorCamera::orientation);
                    return self.frame_hybrid_hdr(
                        project,
                        hybrid,
                        extent,
                        (camera, rotation),
                        elapsed,
                        motion,
                    );
                }
                return self.frame_entity_hdr(
                    project,
                    extent,
                    camera,
                    elapsed,
                    motion,
                    hide_first_person_body,
                );
            }
            if scene.hdr().is_some() && self.skinning.is_some() {
                let camera = view();
                let motion = if MOTION { motion } else { None };
                return self.frame_skinned_hdr(project, extent, camera, elapsed, motion);
            }
            let mut motion = if MOTION
                && self.lighting.is_none()
                && self.runtime_ui.is_none()
                && !self.movement_trails
                && self
                    .particles
                    .as_ref()
                    .is_none_or(|particles| !particles.has_emitters())
                && scene.texture_id().is_none()
                && self.surfaces.sprites.is_empty()
                && matches!(
                    scene.geometry,
                    Geometry::Cube { .. }
                        | Geometry::Hierarchy { .. }
                        | Geometry::Mesh { .. }
                        | Geometry::MaterialSpheres { .. }
                        | Geometry::Skinned(_)
                        | Geometry::Entities(_)
                ) {
                motion.as_deref_mut()
            } else {
                None
            };
            if let Some(terrain) = &mut self.terrain {
                let view = view();
                terrain.append(view, &mut self.vertices);
                self.terrain_pick = Some((
                    ViewportProjection::new(extent, view.clip),
                    0..self.vertices.len(),
                ));
            }
            if let Geometry::SpriteTiles(definition) = &scene.geometry {
                definition.append_vertices(extent, &mut self.vertices);
            } else if let Some(workshop) = &self.input_workshop {
                workshop.append(view().clip, &mut self.vertices);
            } else if let Some(audio) = scene.audio() {
                audio.append_vertices(view(), elapsed.as_secs_f32(), &mut self.vertices);
            } else if let Some(runtime) = &mut self.runtime {
                let view = view();
                if MOTION && let Some(history) = &mut motion {
                    history.begin_view(
                        extent,
                        view,
                        source_id(&self.motion_source),
                        source_id(&project.motion_source),
                    );
                }
                if matches!(scene.geometry, Geometry::Entities(_))
                    && self.authored_geometry.is_some()
                {
                    authored_view = Some(ViewportProjection::new(extent, view.clip));
                }
                if matches!(scene.geometry, Geometry::GameplayReload {}) {
                    scene_gameplay::track(view, &mut self.vertices);
                }
                if matches!(scene.geometry, Geometry::ScriptedMotion { .. }) {
                    scene_scripted::deck(view, &mut self.vertices);
                }
                if matches!(scene.geometry, Geometry::PluginMotion { .. }) {
                    scene_plugin::tracks(view, &mut self.vertices);
                }
                if let Some(decals) = &mut self.decals {
                    decals.begin_skin_frame(runtime);
                }
                runtime.with_render_world(|world| -> Result<()> {
                    for instance in camera_body::visible(world.instances(), hidden) {
                        let start = self.vertices.len();
                        let mut motion_visual = instance.visual;
                        let corner_start = if MOTION {
                            motion.as_deref().map_or(0, MotionHistory::corner_count)
                        } else {
                            0
                        };
                        match instance.visual {
                            Visual::Triangle => geometry::triangle(extent, &mut self.vertices),
                            Visual::Quad => {
                                geometry::quad(view.clip * instance.transform, &mut self.vertices)
                            }
                            Visual::Cube => {
                                let clip = view.clip * instance.transform;
                                if let Some(colors) =
                                    gameplay_draw::cube_colors(board_view, duel, instance.entity)
                                {
                                    geometry::cube_with_colors(clip, colors, &mut self.vertices);
                                } else {
                                    geometry::cube(clip, &mut self.vertices);
                                }
                            }
                            Visual::GameplayActor => materials::ball(
                                view,
                                instance.transform,
                                [1.0, 0.48, 0.12, 1.0],
                                &mut self.vertices,
                            ),
                            Visual::ScriptedActor(index) => scene_scripted::actor(
                                index,
                                view,
                                instance.transform,
                                &mut self.vertices,
                            ),
                            Visual::PluginActor(index) => scene_plugin::shuttle(
                                index,
                                view,
                                instance.transform,
                                &mut self.vertices,
                            ),
                            Visual::Sphere(index) => {
                                let Geometry::MaterialSpheres { spheres } = &scene.geometry else {
                                    anyhow::bail!(
                                        "sphere instance outside a material sphere scene"
                                    );
                                };
                                let sphere = spheres
                                    .get(index as usize)
                                    .context("missing sphere material")?;
                                materials::sphere(
                                    view,
                                    instance.transform,
                                    sphere,
                                    &mut self.vertices,
                                );
                            }
                            Visual::Mesh(_) | Visual::MaterialMesh { .. } => {
                                let rendered = mesh_lod::select(
                                    project,
                                    *instance,
                                    view.clip,
                                    extent,
                                    &mut self.mesh_lod_samples,
                                );
                                motion_visual = rendered.visual;
                                self.surfaces.append::<MOTION>(
                                    project,
                                    view,
                                    &rendered,
                                    (
                                        &mut self.vertices,
                                        motion.as_deref_mut().map(MotionHistory::corners),
                                    ),
                                )?;
                            }
                            Visual::Skinned | Visual::SkinnedEntity(_) => {
                                let input = skinning::draw_input(
                                    scene,
                                    (
                                        &mut self.skinning,
                                        &mut self.entity_skins,
                                        self.avatar.as_ref(),
                                    ),
                                    self.character.as_deref(),
                                    instance,
                                    world.sample_seconds(),
                                    elapsed.as_secs_f64(),
                                )?;
                                input.draw.append::<MOTION>(
                                    input.asset,
                                    input.sample,
                                    (view, input.model),
                                    &mut self.surfaces,
                                    (
                                        &mut self.vertices,
                                        motion.as_deref_mut().map(MotionHistory::corners),
                                    ),
                                )?;
                                if let Some(decals) = &mut self.decals
                                    && view.style == crate::ViewStyle::Standard
                                {
                                    input.record_decals(
                                        &mut decals.streamed_skins,
                                        &self.surfaces.materials,
                                    );
                                }
                            }
                            Visual::Sprite(index)
                                if matches!(scene.geometry, Geometry::Entities(_)) =>
                            {
                                self.surfaces.append_sprite(
                                    index as usize,
                                    instance,
                                    view,
                                    runtime,
                                    &mut self.vertices,
                                )?;
                            }
                            Visual::Sprite(_) => {}
                            Visual::Collider(index) => match &scene.geometry {
                                Geometry::Physics2d(definition) => colliders::draw_2d(
                                    definition,
                                    index as usize,
                                    instance.transform,
                                    extent,
                                    self.collider_debug,
                                    &mut self.vertices,
                                ),
                                Geometry::Physics3d(definition) => colliders::draw_3d(
                                    definition,
                                    index as usize,
                                    instance.transform,
                                    view,
                                    extent,
                                    self.collider_debug,
                                    &mut self.vertices,
                                ),
                                _ => anyhow::bail!("collider instance outside a physics scene"),
                            },
                        }
                        if let Some(authored) = &mut self.authored_geometry
                            && start < self.vertices.len()
                        {
                            authored.append(instance, start..self.vertices.len());
                        }
                        if !self.surfaces.project_shaders.is_empty()
                            && view.style == crate::ViewStyle::Standard
                            && start < self.vertices.len()
                        {
                            self.surfaces.project_shaders.record(
                                project,
                                instance.entity,
                                start..self.vertices.len(),
                                &mut self.surfaces.frame.project_shaders,
                            );
                        }
                        if let Some(decals) = &mut self.decals {
                            decals.record(zeph_scene::DrawInstance {
                                visual: motion_visual,
                                ..*instance
                            });
                        }
                        if MOTION
                            && let Some(history) = &mut motion
                            && let Some(source) = MotionSource::from_visual(
                                motion_visual,
                                scene,
                                &self.surfaces.materials,
                                self.entity_skins
                                    .motion_asset(instance.visual)
                                    .or_else(|| self.avatar.as_ref().map(|avatar| &avatar.asset)),
                            )
                        {
                            history.record(
                                instance.entity,
                                source,
                                start,
                                corner_start,
                                &self.vertices[start..],
                            );
                        }
                    }
                    if let Some(decals) = &mut self.decals {
                        decals.update(project, self.terrain.as_ref(), &self.surfaces.materials);
                        decals.append(
                            view,
                            false,
                            (
                                &mut self.vertices,
                                &mut self.surfaces.frame.ranges,
                                &mut self.surfaces.frame.blend_order,
                            ),
                        );
                    }
                    if let Geometry::Hybrid(definition) = &scene.geometry {
                        let mesh_vertices = self.vertices.len();
                        self.pick_geometry = Some(HybridPickFrame {
                            extent,
                            mesh_vertices,
                            blended: definition.blended_sprites(),
                            hdr_clip: None,
                        });
                        if self.selected == Some(PickTarget::Mesh) {
                            for vertex in &mut self.vertices {
                                hybrid::highlight_mesh(&mut vertex.color);
                            }
                        }
                        hybrid::append_sprites(
                            definition,
                            world.instances(),
                            view,
                            editor_camera.map_or_else(
                                || player_camera.orientation(),
                                EditorCamera::orientation,
                            ),
                            self.selected,
                            &mut self.vertices,
                            |range, position| {
                                self.surfaces
                                    .frame
                                    .push(range, position.map(|pos| view.blend_depth(pos)));
                            },
                        );
                    }
                    if let Some(particles) = &mut self.particles {
                        particles.append(
                            (runtime, &self.entity_skins.events),
                            (world.tick(), world.sample_seconds()),
                            view,
                            &mut self.vertices,
                            &mut self.surfaces.frame.ranges,
                            &mut self.surfaces.frame.blend_order,
                        );
                    }
                    if self.movement_trails {
                        movement_trail_draws = trails::append(
                            runtime,
                            view,
                            false,
                            (
                                &mut self.vertices,
                                &mut self.surfaces.frame.ranges,
                                &mut self.surfaces.frame.blend_order,
                            ),
                        );
                    }
                    Ok(())
                })?;
            }
            let board_clip = self.navigation.is_some().then(|| view().clip);
            self.board_projection = board_clip.map(|clip| ViewportProjection::new(extent, clip));
            gameplay_draw::append_guides(
                self.character.as_deref(),
                self.navigation.as_deref(),
                duel,
                || board_clip.unwrap_or_else(|| view().clip),
                &mut self.vertices,
            );
        }
        let outline_start = self.vertices.len();
        if self.runtime_ui.is_some() && extent.has_area() {
            // Reserve the highest reverse-Z depths for UI painter order.
            let depth_scale = 0.98;
            for vertex in &mut self.vertices {
                vertex.clip_position[2] *= depth_scale;
            }
            authored_view = authored_view.map(|view| view.with_depth_scale(depth_scale));
            if let Some((projection, _)) = &mut self.terrain_pick {
                *projection = projection.with_depth_scale(depth_scale);
            }
        }
        if extent.has_area()
            && self.surfaces.has_outlines()
            && let Some(runtime) = &self.runtime
        {
            let mut ranges = Vec::new();
            let camera = (view(), extent);
            let added = runtime.with_render_world(|world| {
                self.surfaces.insert_outlines(
                    project,
                    (runtime, camera_body::visible(world.instances(), hidden)),
                    camera,
                    None,
                    (&mut self.vertices, &mut ranges, outline_start),
                    |instance, outline, vertices| {
                        skinning::outline::append(
                            &mut self.entity_skins,
                            instance,
                            (
                                world.sample_seconds(),
                                elapsed.as_secs_f64(),
                                self.character.as_deref(),
                            ),
                            camera,
                            outline,
                            vertices,
                        )
                    },
                )
            })?;
            self.surfaces.frame.ranges.extend(ranges);
            if MOTION && let Some(history) = &mut motion {
                history.record_unpaired(
                    outline_start,
                    &self.vertices[outline_start..outline_start + added],
                );
            }
        }
        ensure!(
            self.vertices.len() <= zeph_rhi::MAX_VERTICES,
            "scene exceeds the vertex submission limit"
        );
        let show_ui = self.authored_ui_hidden != Some(true);
        let overlay = self.runtime_ui.as_mut().filter(|_| show_ui);
        let screen_overlay_start = overlay.as_ref().map(|_| self.vertices.len() as u32);
        let textured_start = if let Some(ui) = overlay {
            if extent.has_area() {
                gameplay_draw::update_hud(
                    ui,
                    scene,
                    self.character.as_deref(),
                    self.navigation.as_deref(),
                    duel,
                    self.runtime.as_ref(),
                )?;
            }
            ui.append_overlay(extent, &mut self.vertices)?
        } else if self.runtime_ui.is_some()
            || self.pick_geometry.is_some()
            || scene.texture_id().is_none()
        {
            self.vertices.len()
        } else {
            0
        };
        self.surfaces
            .frame
            .finish(&mut self.vertices, textured_start);
        let visibility_camera = (extent.has_area() && scene.is_visibility()).then(view);
        self.visibility_view = visibility_camera.map(|camera| (camera, extent));
        if visibility_camera.is_some()
            && let Some(batch) = &mut self.mesh_visibility
        {
            batch.sample(elapsed)?;
        }
        let visibility = visibility_camera
            .map(|camera| {
                scene_visibility::frame(
                    camera,
                    extent,
                    self.mesh_visibility.as_ref(),
                    scene.visibility_transparency().unwrap_or_default(),
                )
            })
            .transpose()?;
        let surface_data = self
            .mesh_visibility
            .as_ref()
            .filter(|_| visibility.is_some())
            .and_then(|mesh| mesh.surface_data());
        let (lighting, environment_asset) = match (&mut self.lighting, visibility_camera) {
            (Some(lighting), Some(camera)) => {
                if let Some((mesh, instances, surfaces)) = visibility.and_then(|frame| {
                    Some((frame.mesh()?, frame.resident_instances()?, surface_data?))
                }) {
                    lighting.refresh_indexed_radiance(project, mesh, instances, surfaces)?;
                }
                (
                    Some(lighting.frame(camera, elapsed.as_secs_f32())),
                    lighting.environment_asset(),
                )
            }
            (Some(lighting), None) if extent.has_area() => {
                let camera = view();
                lighting.prepare_mesh(camera);
                return Ok(SceneFrame::from_lighting(
                    scene,
                    lighting,
                    camera,
                    elapsed,
                    &mut self.draws,
                ));
            }
            _ => (None, None),
        };
        let radiance_2d = match &scene.geometry {
            Geometry::SpriteTiles(definition) if extent.has_area() => {
                definition.radiance_2d(extent, elapsed, &mut self.radiance_2d_blocks)
            }
            _ => None,
        };
        let frame = SceneFrame {
            clear: scene.clear(elapsed.as_secs_f32()),
            alpha_to_coverage: scene.alpha_to_coverage(),
            material_anisotropy: scene.material_anisotropy(),
            vertices: &self.vertices,
            material_details: &self.surfaces.frame.details,
            material_uvs: &self.surfaces.frame.uvs,
            textured_start: textured_start as u32,
            screen_overlay_start,
            font_blend: show_ui && scene.uses_shaped_ui_font(),
            font_effects: show_ui
                && self
                    .runtime_ui
                    .as_ref()
                    .is_some_and(RuntimeUi::has_text_effects),
            screen_images: self
                .runtime_ui
                .as_ref()
                .filter(|_| show_ui && extent.has_area())
                .and_then(RuntimeUi::image_draws),
            guide_end: None,
            materials: surface_data.map_or(&self.surfaces.materials, |(materials, _)| materials),
            decal_textures: self.decals.as_deref().map_or(&[], DecalScene::textures),
            material_decals: None,
            entity_sprites: &self.surfaces.sprites,
            surface_ranges: surface_data.map_or(&self.surfaces.frame.ranges, |(_, ranges)| ranges),
            project_shaders: &self.surfaces.frame.project_shaders,
            blend_order: &self.surfaces.frame.blend_order,
            movement_trail_draws,
            draws: &mut self.draws,
            indexed_stream_draws: None,
            indexed_sprite_ranges: &[],
            lighting,
            terrain: self
                .terrain
                .as_ref()
                .filter(|_| extent.has_area())
                .and_then(TerrainMesh::surface),
            radiance_2d,
            environment_asset,
            visibility,
        };
        if let Some(authored) = &mut self.authored_geometry {
            authored.view = authored_view;
        }
        Ok(frame)
    }
}
