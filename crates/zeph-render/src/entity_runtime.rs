use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    sync::Arc,
};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_scene::{EntityId, Runtime, Visual, VisualTransform};

use crate::{
    Project, ViewStyle,
    components::attach_game_component,
    entity_scene::{EntityScene, EntityVisual},
    material_library::SurfaceMaterial,
    presenter::{EntitySkins, MeshSurfaces},
    sprite_facing::SpritePlacement,
};

#[cfg(feature = "luau")]
mod luau;
mod prefab_instances;
mod prefab_physics;
#[cfg(any(feature = "luau", feature = "wasm"))]
mod spawn_prefabs;
#[cfg(feature = "wasm")]
mod wasm;
mod wasm_schema;

pub(super) use prefab_instances::PrefabInstances;
pub use wasm_schema::{pack_rust_script_properties, rust_script_properties};

#[derive(Default)]
pub(crate) struct ScriptSources {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    directory: Option<zeph_asset::RuntimeAssetDir>,
    #[cfg(feature = "luau")]
    spawned_luau: HashMap<zeph_asset::AssetId, luau::Source>,
    #[cfg(feature = "wasm")]
    wasm: HashMap<zeph_asset::AssetId, wasm::Source>,
    #[cfg(feature = "wasm")]
    candidate: Option<(zeph_asset::AssetId, wasm::Source)>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
fn script_directory<'a>(
    project: &Project,
    directory: &'a mut Option<zeph_asset::RuntimeAssetDir>,
) -> Result<&'a zeph_asset::RuntimeAssetDir> {
    if directory.is_none() {
        let root = project
            .cooked_asset_root
            .as_deref()
            .context("attached scripts require a project asset directory")?;
        *directory = Some(zeph_asset::RuntimeAssetDir::open(root)?);
    }
    Ok(directory.as_ref().expect("opened script directory"))
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) fn configure_runtime_transform_writes<'a>(
    runtime: &mut Runtime,
    scene: &EntityScene,
    entities: impl Iterator<Item = (EntityId, &'a str)>,
) -> Result<()> {
    if !crate::physics_3d::has_entity_scripts(scene) {
        return Ok(());
    }
    let locked = scene.locked_reference_transforms()?;
    for (entity, name) in entities {
        if !locked.contains(name) {
            runtime.allow_runtime_transform_writes(entity)?;
        }
    }
    Ok(())
}

pub(super) fn attach_runtime_components(
    runtime: &mut Runtime,
    _project: &Project,
    scene: &EntityScene,
    ids: &HashMap<EntityId, String>,
    _definition: &crate::Scene,
    _visuals: (&mut MeshSurfaces, &mut EntitySkins),
    _sources: &mut ScriptSources,
) -> Result<PrefabInstances> {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    let mut spawn_grants = spawn_prefabs::Grants::default();
    let mut installed = BTreeSet::new();
    let mut runtime_ids = None;
    #[cfg(any(feature = "luau", feature = "wasm"))]
    let targets = scene.script_reference_targets();
    #[cfg(any(feature = "luau", feature = "wasm"))]
    if scene.entities.iter().any(|entity| {
        (cfg!(feature = "luau") && entity.components.active_luau().is_some())
            || (cfg!(feature = "wasm") && entity.components.active_wasm().is_some())
    }) {
        crate::components::bind_game_script_fields(runtime)?;
        runtime.register_native_script_fields::<crate::components::MovementTrailScriptFields>()?;
    }
    #[cfg(feature = "luau")]
    let mut scripts = HashMap::new();
    for entity in &scene.entities {
        let mut game = entity.components.game_components().peekable();
        let script = entity.components.active_luau();
        let plugin = entity.components.active_wasm();
        let trail = entity.components.movement_trail();
        let has_script = (cfg!(feature = "luau") && script.is_some())
            || (cfg!(feature = "wasm") && plugin.is_some());
        if game.peek().is_none() && !has_script && trail.is_none() {
            continue;
        }
        let id = runtime_ids.get_or_insert_with(|| {
            ids.iter()
                .map(|(id, name)| (name.as_str(), *id))
                .collect::<HashMap<_, _>>()
        })[entity.id.as_str()];
        for record in game {
            attach_game_component(runtime, id, record, &mut installed)
                .with_context(|| format!("attach {:?} to {:?}", record.id(), entity.id))?;
        }
        if let Some(trail) = trail {
            runtime.insert_component(id, trail)?;
        }
        #[cfg(feature = "luau")]
        if let Some((source, speed)) = script {
            let script = match scripts.entry(source) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(
                    luau::Source::load(
                        script_directory(_project, &mut _sources.directory)?,
                        source,
                    )
                    .with_context(|| format!("Luau Script on {:?} ({source})", entity.id))?,
                ),
            };
            script
                .attach(runtime, id, entity, source, speed, &mut spawn_grants)
                .with_context(|| format!("Luau Script on {:?} ({source})", entity.id))?;
        }
        #[cfg(feature = "wasm")]
        if let Some(source) = plugin {
            _sources
                .wasm(_project, source)
                .and_then(|module| module.attach(runtime, id, entity, source, &mut spawn_grants))
                .with_context(|| format!("Rust Script on {:?} ({source})", entity.id))?;
        }
    }
    #[cfg(any(feature = "luau", feature = "wasm"))]
    if let Some(ids) = runtime_ids
        && !targets.is_empty()
    {
        let locked = scene.locked_reference_transforms()?;
        runtime.bind_script_entity_references(|name| {
            Some((*ids.get(name)?, !locked.contains(name)))
        })?;
    }
    #[cfg(any(feature = "luau", feature = "wasm"))]
    let instances = spawn_grants.enroll(
        runtime,
        _project,
        (_definition, scene),
        _visuals,
        &mut installed,
        _sources,
    )?;
    #[cfg(not(any(feature = "luau", feature = "wasm")))]
    let instances = PrefabInstances::default();
    Ok(instances)
}

pub(super) fn spawn(
    runtime: &mut Runtime,
    project: &Project,
    scene: &EntityScene,
    hidden: &HashSet<&str>,
    surfaces: &mut MeshSurfaces,
    style: (ViewStyle, bool),
    skins: &mut EntitySkins,
) -> Result<HashMap<EntityId, String>> {
    let (ordered, parents) = scene.layout()?;
    let mut runtime_ids = vec![None; scene.entities.len()];
    let mut authored_ids = HashMap::with_capacity(scene.entities.len());
    let mut material_indices = HashMap::new();
    let mut skin_indices = HashMap::new();
    let mut visual_for = scene.visual_resolver();
    let playing = !skins.is_authored();
    let script_pointer = playing
        && scene.script_visual_pointer_events
        && cfg!(any(feature = "luau", feature = "wasm"));
    let referenced = if playing {
        scene.script_reference_targets()
    } else {
        HashSet::new()
    };
    let scripted_outline = |entity: &crate::Entity| {
        playing
            && (referenced.contains(entity.id.as_str())
                || (cfg!(feature = "luau") && entity.components.active_luau().is_some())
                || (cfg!(feature = "wasm") && entity.components.active_wasm().is_some()))
    };
    let ray_queries = playing && crate::physics_3d::has_entity_scripts(scene);
    let legacy_ray_targets: HashSet<_> = scene
        .character
        .iter()
        .filter(|_| ray_queries)
        .flat_map(|character| character.colliders.iter())
        .map(|collider| collider.entity.as_str())
        .collect();
    let has_spatial_triggers = ray_queries
        && (scene.box_triggers_3d().next().is_some()
            || scene.character.as_ref().is_some_and(|character| {
                character.colliders.iter().any(|collider| collider.trigger)
            }));
    let has_planar_triggers = ray_queries
        && scene.entities.iter().any(|entity| {
            entity
                .components
                .collider_2d()
                .is_some_and(|shape| shape.sensor)
        });
    let event_target = |entity: &crate::Entity| {
        (has_spatial_triggers
            && (entity.components.character_motor_3d().is_some()
                || scene
                    .character
                    .as_ref()
                    .is_some_and(|character| character.actor == entity.id)))
            || (has_planar_triggers
                && entity.components.collider_2d().is_some_and(|shape| {
                    shape.sensor
                        || entity.components.rigid_body_2d().is_some()
                        || crate::physics_2d::movement_speed(entity).is_some()
                }))
    };
    let runtime_target_outline = |entity: &crate::Entity| {
        script_pointer
            || playing
                && cfg!(any(feature = "luau", feature = "wasm"))
                && scene.world_selection.is_some()
                && entity.components.world_selection_order().is_some()
            || ray_queries
                && (entity.components.has_box_collider_3d()
                    || entity.components.box_trigger_3d().is_some()
                    || legacy_ray_targets.contains(entity.id.as_str()))
            || event_target(entity)
    };
    let hover = (playing && scene.behavior_uses_visual_pointer())
        || scene.entities.iter().any(|e| {
            !hidden.contains(e.id.as_str())
                && e.components.outline().is_some_and(|o| {
                    (o.on_hover && (o.enabled || runtime_target_outline(e))) || scripted_outline(e)
                })
        });
    let avatar = scene
        .character
        .as_ref()
        .and_then(|character| character.root_motion.as_ref())
        .and_then(|settings| settings.avatar.as_deref());
    for index in ordered {
        let entity = &scene.entities[index];
        let parent = parents[index]
            .map(|parent| runtime_ids[parent].context("missing runtime parent"))
            .transpose()?;
        let shown = !hidden.contains(entity.id.as_str());
        let visible = visual_for(entity).filter(|_| shown);
        let visual = match visible {
            Some(EntityVisual::Cube) => Some(Visual::Cube),
            Some(EntityVisual::Sprite {
                texture,
                size,
                facing,
            }) => {
                let placement = SpritePlacement::new(*size, *facing, scene, index, &parents);
                if let Some(animation) = entity.components.shared_sprite_animation() {
                    let machine = project.animation_machine(entity)?;
                    let dimensions = project
                        .texture_dimensions(texture)
                        .with_context(|| format!("missing sprite animation texture {texture}"))?;
                    Some(surfaces.register_animated_sprite(
                        texture.clone(),
                        placement,
                        animation,
                        machine.as_deref(),
                        dimensions,
                        (!skins.is_authored()).then_some(entity.id.as_str()),
                    )?)
                } else {
                    Some(surfaces.register_sprite(texture.clone(), placement))
                }
            }
            Some(EntityVisual::Skinned {
                asset,
                playback,
                markers,
            }) => {
                let machine = project.animation_machine(entity)?;
                let prepared = match skin_indices.entry(asset) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let asset = project
                            .shared_animation_asset(asset)
                            .with_context(|| format!("missing animation {asset}"))?;
                        *entry.insert(skins.prepare(Arc::clone(asset), style, surfaces))
                    }
                };
                Some(skins.bind(prepared, *playback, markers, &entity.id, machine.as_deref())?)
            }
            Some(EntityVisual::Mesh { asset, material }) => Some(prepare_mesh(
                project,
                surfaces,
                &mut material_indices,
                asset,
                material.as_deref(),
            )?),
            None if avatar == Some(entity.id.as_str()) && shown => Some(Visual::Skinned),
            None => None,
        };
        let id = runtime.spawn(parent, entity.transform.local(), None, visual)?;
        if shown && let Some(area) = entity.components.pointer_area() {
            runtime.insert_component(id, area)?;
        }
        if shown
            && playing
            && scene.world_selection.is_some()
            && let Some(order) = entity.components.world_selection_order()
        {
            runtime.insert_component(id, zeph_scene::WorldSelectable(order))?;
        }
        if hover && let Some(Visual::Sprite(slot)) = visual {
            surfaces.register_hover_sprite(project, slot)?;
        }
        if visual.is_some()
            && let Some(binding) = entity.components.project_shader()
        {
            surfaces.project_shaders.register(id, binding);
        }
        let scripted = runtime_target_outline(entity) || scripted_outline(entity);
        if let Some(visual) = visual
            && let Some(outline) = entity.components.outline()
            && (outline.enabled || scripted)
            && entity.components.foliage_wind().is_none()
            && entity.components.foliage_density().is_none()
            && match visual {
                Visual::SkinnedEntity(slot) => skins.prepare_outline(slot),
                _ => true,
            }
            && surfaces.prepare_outline(project, visual)
        {
            surfaces.bind_outline(id, outline, scripted);
            if scripted {
                runtime.bind_script_outline(id, outline)?;
            }
        }
        if visual.is_some() {
            let local_visual = local_visual_transform(entity, visible)?;
            if !local_visual.is_identity() {
                runtime.set_visual_transform(id, local_visual)?;
            }
        }
        runtime_ids[index] = Some(id);
        authored_ids.insert(id, entity.id.clone());
    }
    Ok(authored_ids)
}

fn local_visual_transform(
    entity: &crate::Entity,
    visual: Option<&EntityVisual>,
) -> Result<VisualTransform> {
    let offset = Vec3::from_array(entity.components.visual_offset());
    let yaw = visual.map_or(0.0, |visual| visual.yaw_degrees(entity));
    VisualTransform::new(offset, yaw)
}

fn prepare_mesh<'a>(
    project: &Project,
    surfaces: &mut MeshSurfaces,
    material_indices: &mut HashMap<&'a str, u32>,
    asset: &zeph_asset::AssetId,
    material: Option<&'a str>,
) -> Result<Visual> {
    let mesh = *project
        .mesh_ids
        .get(asset)
        .with_context(|| format!("missing asset {asset}"))?;
    let Some(id) = material else {
        surfaces.register_imported(project, mesh);
        return Ok(Visual::Mesh(mesh));
    };
    let material = match material_indices.entry(id) {
        Entry::Occupied(entry) => *entry.get(),
        Entry::Vacant(entry) => {
            let definition = project
                .materials()
                .get(id)
                .with_context(|| format!("unknown authored material {id:?}"))?;
            let material = surfaces.materials.len() as u32;
            surfaces
                .materials
                .push(SurfaceMaterial::authored(definition.clone(), Some(id)));
            *entry.insert(material)
        }
    };
    if surfaces.materials[material as usize]
        .definition
        .uses_normal_map()
    {
        project.tangents(mesh as usize);
        if let Some(lods) = project.mesh_lods.get(mesh as usize) {
            for level in lods.meshes() {
                project.tangents(level as usize);
            }
        }
    }
    Ok(Visual::MaterialMesh { mesh, material })
}

#[cfg(all(test, feature = "luau"))]
mod luau_tests;
#[cfg(all(test, feature = "luau"))]
mod ray_tests;
#[cfg(test)]
mod wasm_tests;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use glam::Vec3;

    use super::*;

    #[test]
    fn visual_offset_shifts_draws_without_moving_the_entity_or_children() -> Result<()> {
        let project = Project::read_manifest(
            br#"{
          "version":1,"title":"Offsets","default_scene":"workshop",
          "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
              {"id":"parent","name":"Parent","visual":{"type":"cube"},
               "transform":{"translation":[1,2,3],"scale":[2,1,1]},
               "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":0.5}}]},
              {"id":"child","name":"Child","parent":"parent","visual":{"type":"cube"},
               "transform":{"translation":[0,2,0]}}
            ]}}]
        }"#
            .as_slice(),
        )?;
        let scene = project.scenes[0]
            .entities()
            .context("missing entity scene")?;
        let mut runtime = Runtime::default();
        let ids = spawn(
            &mut runtime,
            &project,
            scene,
            &HashSet::new(),
            &mut MeshSurfaces::default(),
            (ViewStyle::Standard, false),
            &mut EntitySkins::default(),
        )?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.with_render_world(|world| {
            assert_eq!(world.instances().len(), 2);
            for instance in world.instances() {
                let origin = instance.transform.transform_point3(Vec3::ZERO);
                let authored = runtime.extracted_transform(instance.entity).unwrap();
                if ids[&instance.entity] == "parent" {
                    assert_eq!(
                        authored.transform_point3(Vec3::ZERO),
                        Vec3::new(1.0, 2.0, 3.0)
                    );
                    assert_eq!(origin, Vec3::new(2.0, 2.0, 3.0));
                } else {
                    assert_eq!(origin, Vec3::new(1.0, 4.0, 3.0));
                }
            }
        });
        Ok(())
    }

    #[test]
    fn authored_parent_transform_reaches_the_child_draw_instance() -> Result<()> {
        let project = Project::read_manifest(br#"{
            "version":1,"title":"Hierarchy","default_scene":"assembly",
            "scenes":[{"id":"assembly","title":"Assembly","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"child","name":"Child","parent":"root",
                     "transform":{"translation":[1,0,0]},"visual":{"type":"cube"}},
                    {"id":"root","name":"Root",
                     "transform":{"translation":[1,2,0],"rotation_degrees":[0,0,90],"scale":[2,3,1]}}
                ]}
            }]
        }"#.as_slice())?;
        let scene = project.scenes[0]
            .entities()
            .context("missing entity scene")?;
        let mut runtime = Runtime::default();
        let ids = spawn(
            &mut runtime,
            &project,
            scene,
            &HashSet::new(),
            &mut MeshSurfaces::default(),
            (ViewStyle::Standard, false),
            &mut EntitySkins::default(),
        )?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.with_render_world(|world| {
            assert_eq!(world.instances().len(), 1);
            let instance = &world.instances()[0];
            assert_eq!(instance.visual, Visual::Cube);
            assert_eq!(ids[&instance.entity], "child");
            let origin = instance.transform.transform_point3(Vec3::ZERO);
            assert!(
                (origin - Vec3::new(1.0, 4.0, 0.0)).length() < 1e-5,
                "{origin}"
            );
        });
        let parent = scene.world_transforms("root")?.context("missing root")?;
        let child = scene.world_transforms("child")?.context("missing child")?;
        assert_eq!(parent.world, child.parent);
        assert_eq!(parent.parent, glam::Mat4::IDENTITY);
        assert!((child.world.w_axis.truncate() - Vec3::new(1.0, 4.0, 0.0)).length() < 1e-5);
        assert!(scene.world_transforms("stale")?.is_none());

        let mut hidden_runtime = Runtime::default();
        let ids = spawn(
            &mut hidden_runtime,
            &project,
            scene,
            &HashSet::from(["root", "child"]),
            &mut MeshSurfaces::default(),
            (ViewStyle::Standard, false),
            &mut EntitySkins::default(),
        )?;
        hidden_runtime.advance_current_pose(Duration::ZERO)?;
        assert_eq!(ids.len(), 2);
        assert!(hidden_runtime.with_render_world(|world| world.instances().is_empty()));
        for (id, name) in ids {
            let authored = scene
                .world_transforms(&name)?
                .context("missing authored transform")?;
            assert_eq!(hidden_runtime.extracted_transform(id), Some(authored.world));
        }
        Ok(())
    }
}
