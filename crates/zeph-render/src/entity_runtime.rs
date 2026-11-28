use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    sync::Arc,
};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_scene::{EntityId, Runtime, Visual};

use crate::{
    Project, ViewStyle,
    components::attach_game_component,
    entity_scene::{EntityScene, EntityVisual},
    material_library::SurfaceMaterial,
    presenter::{EntitySkins, MeshSurfaces},
};

#[cfg(feature = "luau")]
mod luau;
#[cfg(feature = "wasm")]
mod wasm;
#[cfg(feature = "wasm")]
mod wasm_schema;

#[cfg(feature = "wasm")]
pub use wasm_schema::{pack_rust_script_properties, rust_script_properties};

pub(super) fn attach_runtime_components(
    runtime: &mut Runtime,
    _project: &Project,
    scene: &EntityScene,
    ids: &HashMap<EntityId, String>,
) -> Result<()> {
    let mut installed = BTreeSet::new();
    let mut runtime_ids = None;
    #[cfg(feature = "luau")]
    let mut scripts = HashMap::new();
    #[cfg(feature = "wasm")]
    let mut plugins = HashMap::new();
    #[cfg(any(feature = "luau", feature = "wasm"))]
    let mut script_directory = None;
    for entity in &scene.entities {
        let mut game = entity.components.game_components().peekable();
        let script = entity.components.active_luau();
        let plugin = entity.components.active_wasm();
        let has_script = (cfg!(feature = "luau") && script.is_some())
            || (cfg!(feature = "wasm") && plugin.is_some());
        if game.peek().is_none() && !has_script {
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
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if has_script && script_directory.is_none() {
            let directory = _project
                .cooked_asset_root
                .as_deref()
                .context("attached scripts require a project asset directory")?;
            script_directory = Some(zeph_asset::RuntimeAssetDir::open(directory)?);
        }
        #[cfg(feature = "luau")]
        if let Some((source, speed)) = script {
            let script = match scripts.entry(source) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(
                    luau::Source::load(script_directory.as_ref().unwrap(), source)
                        .with_context(|| format!("Luau Script on {:?} ({source})", entity.id))?,
                ),
            };
            script
                .attach(runtime, id, entity, source, speed)
                .with_context(|| format!("Luau Script on {:?} ({source})", entity.id))?;
        }
        #[cfg(feature = "wasm")]
        if let Some(source) = plugin {
            let mut attach = || -> Result<()> {
                let module = match plugins.entry(source) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(wasm::Source::load(
                        script_directory.as_ref().unwrap(),
                        source,
                    )?),
                };
                module.attach(runtime, id, entity, source)
            };
            attach().with_context(|| format!("Rust Script on {:?} ({source})", entity.id))?;
        }
    }
    Ok(())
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
        let visible = visual_for(entity).filter(|_| !hidden.contains(entity.id.as_str()));
        let visual = match visible {
            Some(EntityVisual::Cube) => Some(Visual::Cube),
            Some(EntityVisual::Skinned {
                asset,
                playback,
                markers,
            }) => {
                let prepared = match skin_indices.entry(asset) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let asset = project
                            .shared_animation_asset(asset)
                            .with_context(|| format!("missing animation {asset}"))?;
                        *entry.insert(skins.prepare(Arc::clone(asset), style, surfaces))
                    }
                };
                Some(skins.bind(prepared, *playback, markers, &entity.id))
            }
            Some(EntityVisual::Mesh { asset, material }) => {
                let mesh = project
                    .mesh_ids
                    .get(asset)
                    .with_context(|| format!("missing asset {asset}"))?;
                Some(if let Some(id) = material {
                    let material = match material_indices.entry(id.as_str()) {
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
                        project.tangents(*mesh as usize);
                        if let Some(lods) = project.mesh_lods.get(*mesh as usize) {
                            for level in lods.meshes() {
                                project.tangents(level as usize);
                            }
                        }
                    }
                    Visual::MaterialMesh {
                        mesh: *mesh,
                        material,
                    }
                } else {
                    surfaces.register_imported(project, *mesh);
                    Visual::Mesh(*mesh)
                })
            }
            None if avatar == Some(entity.id.as_str()) && !hidden.contains(entity.id.as_str()) => {
                Some(Visual::Skinned)
            }
            None => None,
        };
        let id = runtime.spawn(parent, entity.transform.local(), None, visual)?;
        let offset = Vec3::from_array(entity.components.visual_offset());
        if visual.is_some() && offset != Vec3::ZERO {
            runtime.set_visual_offset(id, offset)?;
        }
        runtime_ids[index] = Some(id);
        authored_ids.insert(id, entity.id.clone());
    }
    Ok(authored_ids)
}

#[cfg(all(test, feature = "luau"))]
mod luau_tests;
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
