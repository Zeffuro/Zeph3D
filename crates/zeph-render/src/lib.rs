pub mod ascii;
mod colliders;
pub mod editing;
mod entity_runtime;
mod entity_scene;
mod geometry;
mod hybrid;
mod materials;
mod presenter;
mod project_meshes;
mod scene_2d;
mod scene_audio;
mod scene_gameplay;
mod scene_lighting;
mod scene_physics;
mod scene_plugin;
mod scene_scripted;
mod scene_visibility;
mod skinned;

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, Mesh, SkinAsset, Texture, load_audio_path, load_skin, load_texture};

pub use entity_scene::{Entity, EntityScene, EntityTransform, EntityVisual};
pub use hybrid::PickTarget;
use materials::MaterialSphere;
pub use presenter::{SceneFrame, SceneRenderer};
use scene_2d::Scene2d;
pub use scene_audio::SceneAudio;
pub use scene_lighting::{LightingEnvironment, LightingOverrides, LightingView};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    version: u32,
    pub title: String,
    default_scene: String,
    pub scenes: Vec<Scene>,
    #[serde(skip)]
    meshes: Vec<Mesh>,
    #[serde(skip)]
    mesh_ids: HashMap<AssetId, u32>,
    #[serde(skip)]
    manifest_mesh_ids: HashSet<AssetId>,
    #[serde(skip)]
    textures: HashMap<AssetId, Texture>,
    #[serde(skip)]
    skins: HashMap<AssetId, SkinAsset>,
    #[serde(skip)]
    audio_paths: HashMap<AssetId, PathBuf>,
    #[cfg(feature = "luau")]
    #[serde(skip)]
    scripts: HashMap<AssetId, String>,
    #[cfg(feature = "wasm")]
    #[serde(skip)]
    plugins: HashMap<AssetId, Vec<u8>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub id: String,
    pub title: String,
    background: [f32; 3],
    #[serde(default)]
    style: ViewStyle,
    #[serde(default)]
    projection: Projection,
    geometry: Geometry,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ViewStyle {
    #[default]
    Standard,
    WorldNormals,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Projection {
    #[default]
    Perspective,
    Isometric,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Geometry {
    Clear {
        alternate: [f32; 3],
    },
    Triangle {},
    Cube {
        spin_radians_per_second: f32,
    },
    Hierarchy {
        spin_radians_per_second: f32,
    },
    MaterialSpheres {
        spheres: Vec<MaterialSphere>,
    },
    Mesh {
        asset: AssetId,
        spin_radians_per_second: f32,
    },
    Entities(EntityScene),
    TexturedQuad {
        asset: AssetId,
    },
    SpriteTiles(Scene2d),
    Hybrid(hybrid::Hybrid),
    #[serde(rename = "physics_2d")]
    Physics2d(scene_physics::Physics2d),
    #[serde(rename = "physics_3d")]
    Physics3d(scene_physics::Physics3d),
    Skinned(skinned::SkinnedScene),
    SpatialAudio(SceneAudio),
    GameplayReload {},
    HdrLighting(scene_lighting::LightingScene),
    ScriptedMotion {
        script: AssetId,
    },
    PluginMotion {
        plugin: AssetId,
    },
    VisibilityGrid {},
}

impl Project {
    pub fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("project.json");
        let file = File::open(&path).with_context(|| format!("open {}", path.display()))?;
        let mut project = Self::read_manifest(BufReader::new(file))
            .with_context(|| format!("load {}", path.display()))?;
        let mut opaque_textures = HashSet::new();
        for scene in &project.scenes {
            #[cfg(feature = "luau")]
            if let Some(script) = scene.script_id()
                && let Entry::Vacant(slot) = project.scripts.entry(script.clone())
            {
                slot.insert(
                    zeph_asset::load_script(directory, script)
                        .with_context(|| format!("scene {}", scene.id))?,
                );
            }
            #[cfg(feature = "wasm")]
            if let Some(plugin) = scene.plugin_id()
                && let Entry::Vacant(slot) = project.plugins.entry(plugin.clone())
            {
                slot.insert(
                    zeph_asset::load_wasm_plugin(directory, plugin)
                        .with_context(|| format!("scene {}", scene.id))?,
                );
            }
            if let Some(audio) = scene.audio()
                && let Entry::Vacant(slot) = project.audio_paths.entry(audio.asset().clone())
            {
                slot.insert(
                    load_audio_path(directory, audio.asset())
                        .with_context(|| format!("scene {}", scene.id))?,
                );
            }
            if let Geometry::Skinned(skin) = &scene.geometry {
                let asset = match project.skins.entry(skin.asset.clone()) {
                    Entry::Occupied(slot) => slot.into_mut(),
                    Entry::Vacant(slot) => slot.insert(
                        load_skin(&directory.join("assets"), &skin.asset)
                            .with_context(|| format!("scene {}", scene.id))?,
                    ),
                };
                skin.validate_asset(asset)
                    .with_context(|| format!("scene {}", scene.id))?;
            }
            if let Some(asset) = scene.texture_id() {
                let texture = match project.textures.entry(asset.clone()) {
                    Entry::Occupied(slot) => slot.into_mut(),
                    Entry::Vacant(slot) => slot.insert(
                        load_texture(&directory.join("assets"), asset)
                            .with_context(|| format!("scene {}", scene.id))?,
                    ),
                };
                if let Geometry::SpriteTiles(definition) = &scene.geometry {
                    definition
                        .validate_texture(texture.dimensions())
                        .with_context(|| format!("scene {}", scene.id))?;
                }
                if matches!(scene.geometry, Geometry::Hybrid(_)) && opaque_textures.insert(asset) {
                    hybrid::validate_texture(texture)
                        .with_context(|| format!("scene {}", scene.id))?;
                }
            }
        }
        project.load_scene_meshes(&directory.join("assets"))?;
        Ok(project)
    }

    pub fn read_manifest(reader: impl std::io::Read) -> Result<Self> {
        let mut project: Self = serde_json::from_reader(reader)?;
        ensure!(
            project.version == 1,
            "unsupported project version {}",
            project.version
        );
        ensure!(!project.title.trim().is_empty(), "project title is empty");
        let mut scene_ids = HashSet::new();
        for scene in &project.scenes {
            ensure!(
                !scene.id.is_empty()
                    && scene
                        .id
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
                "invalid scene ID {:?}",
                scene.id
            );
            ensure!(
                scene_ids.insert(scene.id.as_str()),
                "duplicate scene ID {:?}",
                scene.id
            );
            scene
                .validate()
                .with_context(|| format!("scene {:?}", scene.id))?;
        }
        project.scene_index(Some(&project.default_scene))?;
        project.manifest_mesh_ids = project
            .scenes
            .iter()
            .flat_map(Scene::mesh_ids)
            .cloned()
            .collect();
        project.validate_entity_scene_assets()?;
        Ok(project)
    }

    pub fn scene_index(&self, id: Option<&str>) -> Result<usize> {
        let id = id.unwrap_or(&self.default_scene);
        self.scenes
            .iter()
            .position(|scene| scene.id == id)
            .with_context(|| format!("unknown scene {id:?}"))
    }

    pub fn asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.cooked_asset_ids()
            .chain(self.audio_asset_ids())
            .chain(self.script_asset_ids())
            .chain(self.plugin_asset_ids())
    }

    pub fn cooked_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes.iter().flat_map(|scene| {
            scene
                .mesh_ids()
                .chain(scene.texture_id())
                .chain(scene.skin_id())
        })
    }

    pub fn audio_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.scenes
            .iter()
            .filter_map(|scene| scene.audio().map(SceneAudio::asset))
            .filter(move |id| seen.insert(*id))
    }

    pub fn audio_path(&self, id: &AssetId) -> Option<&Path> {
        self.audio_paths.get(id).map(PathBuf::as_path)
    }

    pub fn script_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.scenes
            .iter()
            .filter_map(Scene::script_id)
            .filter(move |id| seen.insert(*id))
    }

    pub fn plugin_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        let mut seen = HashSet::new();
        self.scenes
            .iter()
            .filter_map(Scene::plugin_id)
            .filter(move |id| seen.insert(*id))
    }

    pub fn texture_assets(&self) -> impl Iterator<Item = (&AssetId, &Texture)> {
        self.textures.iter()
    }
}

impl Scene {
    fn validate(&self) -> Result<()> {
        ensure!(!self.title.trim().is_empty(), "scene title is empty");
        validate_color(self.background)?;
        if self.style == ViewStyle::WorldNormals {
            ensure!(
                matches!(
                    self.geometry,
                    Geometry::Mesh { .. }
                        | Geometry::MaterialSpheres { .. }
                        | Geometry::Skinned(_)
                        | Geometry::HdrLighting(_)
                ),
                "the world normal view requires geometry with normals"
            );
        }
        match &self.geometry {
            Geometry::Clear { alternate } => validate_color(*alternate)?,
            Geometry::Cube {
                spin_radians_per_second,
            }
            | Geometry::Hierarchy {
                spin_radians_per_second,
            }
            | Geometry::Mesh {
                spin_radians_per_second,
                ..
            } => ensure!(
                spin_radians_per_second.is_finite(),
                "scene rotation must be finite"
            ),
            Geometry::MaterialSpheres { spheres } => materials::validate_spheres(spheres)?,
            Geometry::Entities(definition) => definition.validate()?,
            Geometry::Triangle {}
            | Geometry::TexturedQuad { .. }
            | Geometry::GameplayReload {}
            | Geometry::VisibilityGrid {} => {}
            Geometry::SpriteTiles(definition) => definition.validate()?,
            Geometry::Hybrid(definition) => definition.validate()?,
            Geometry::Physics2d(definition) => scene_physics::validate_2d(definition)?,
            Geometry::Physics3d(definition) => scene_physics::validate_3d(definition)?,
            Geometry::Skinned(definition) => definition.validate()?,
            Geometry::SpatialAudio(definition) => definition.validate()?,
            Geometry::HdrLighting(definition) => definition.validate()?,
            Geometry::ScriptedMotion { script } => {
                script.script_relative_path()?;
            }
            Geometry::PluginMotion { plugin } => {
                plugin.plugin_relative_path()?;
            }
        }
        Ok(())
    }

    pub fn audio(&self) -> Option<&SceneAudio> {
        match &self.geometry {
            Geometry::SpatialAudio(audio) => Some(audio),
            _ => None,
        }
    }

    pub fn is_lighting(&self) -> bool {
        matches!(self.geometry, Geometry::HdrLighting(_))
    }

    pub fn is_visibility(&self) -> bool {
        matches!(self.geometry, Geometry::VisibilityGrid {})
    }

    pub fn texture_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::TexturedQuad { asset } => Some(asset),
            Geometry::SpriteTiles(definition) => Some(&definition.atlas.asset),
            Geometry::Hybrid(definition) => Some(&definition.texture),
            _ => None,
        }
    }

    pub fn entities(&self) -> Option<&EntityScene> {
        match &self.geometry {
            Geometry::Entities(definition) => Some(definition),
            _ => None,
        }
    }

    pub fn mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.mesh_id()
            .into_iter()
            .chain(self.entities().into_iter().flat_map(EntityScene::mesh_ids))
    }

    fn mesh_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::Mesh { asset, .. } => Some(asset),
            Geometry::Hybrid(definition) => Some(&definition.mesh),
            Geometry::HdrLighting(definition) => Some(&definition.asset),
            _ => None,
        }
    }

    fn skin_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::Skinned(definition) => Some(&definition.asset),
            _ => None,
        }
    }

    fn script_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::ScriptedMotion { script } => Some(script),
            _ => None,
        }
    }

    fn plugin_id(&self) -> Option<&AssetId> {
        match &self.geometry {
            Geometry::PluginMotion { plugin } => Some(plugin),
            _ => None,
        }
    }

    fn clear(&self, seconds: f32) -> [f32; 4] {
        let mut color = self.background;
        if let Geometry::Clear { alternate } = self.geometry {
            let blend = (1.0 - seconds.cos()) * 0.5;
            for (value, target) in color.iter_mut().zip(alternate) {
                *value += (target - *value) * blend;
            }
        }
        [color[0], color[1], color[2], 1.0]
    }
}

fn validate_color(color: [f32; 3]) -> Result<()> {
    ensure!(
        color.iter().all(|value| (0.0..=1.0).contains(value)),
        "background colors must be in 0..=1"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use zeph_rhi::Extent;

    const SHOWCASE: &str = include_str!("../../../projects/showcase/project.json");

    #[test]
    fn showcase_loads_cooked_assets_and_extracts_each_scene() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        assert_eq!(project.scenes[project.scene_index(None)?].id, "cube");
        for (id, count) in [
            ("clear", 0),
            ("triangle", 3),
            ("cube", 36),
            ("hierarchy", 72),
            ("beacon", 72),
            ("checker", 12),
            ("sprite-tiles", 390),
            ("materials", 3240),
            ("normals", 72),
            ("bitmap-text", 294),
            ("hybrid", 84),
            ("physics-2d", 228),
            ("physics-3d", 2340),
            ("signal-arm", 1152),
            ("spatial-audio", 2304),
            ("gameplay-reload", 1440),
            ("hdr-lighting", 2520),
            ("scripted-motion", 3708),
            ("plugin-motion", 1116),
            ("visibility-grid", 0),
        ] {
            let index = project.scene_index(Some(id))?;
            let mut scene = SceneRenderer::new(&project, index)?;
            let frame = scene.frame(
                &project,
                Extent {
                    width: 960,
                    height: 600,
                },
                Duration::from_millis(100),
            )?;
            assert_eq!(frame.vertex_count(), count);
            if project.scenes[index].is_lighting() || project.scenes[index].is_visibility() {
                frame.with_frame(None, |frame| frame.validate())?;
                continue;
            }
            assert!(
                frame.vertices.iter().all(|vertex| {
                    let [x, y, z, w] = vertex.clip_position;
                    x.abs() < w && y.abs() < w && (0.0..w).contains(&z)
                }),
                "{id} left its frame"
            );
        }
        Ok(())
    }

    #[test]
    fn invalid_project_data_returns_context() {
        let duplicate = SHOWCASE.replace("\"id\": \"triangle\"", "\"id\": \"clear\"");
        assert!(
            Project::read_manifest(duplicate.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("duplicate scene ID")
        );
        let unknown_default = SHOWCASE.replace(
            "\"default_scene\": \"cube\"",
            "\"default_scene\": \"unknown\"",
        );
        assert!(
            Project::read_manifest(unknown_default.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("unknown scene")
        );
    }

    #[test]
    fn plugin_references_are_validated_and_listed_without_loading_the_asset() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Shuttles","default_scene":"track-a","scenes":[
                {"id":"track-a","title":"A","background":[0,0,0],
                 "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}},
                {"id":"track-b","title":"B","background":[0,0,0],
                 "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}}
            ]
        }"#;
        let project = Project::read_manifest(manifest.as_slice())?;
        assert_eq!(
            project
                .plugin_asset_ids()
                .map(AssetId::as_str)
                .collect::<Vec<_>>(),
            ["plugin/shuttle"]
        );
        assert_eq!(project.asset_ids().count(), 1);
        assert!(project.cooked_asset_ids().next().is_none());
        #[cfg(not(feature = "wasm"))]
        SceneRenderer::new(&project, 0)?.frame_at_current_pose(
            &project,
            Extent {
                width: 960,
                height: 600,
            },
            Duration::from_millis(100),
        )?;
        let invalid = std::str::from_utf8(manifest)?.replace("plugin/shuttle", "script/shuttle");
        assert!(Project::read_manifest(invalid.as_bytes()).is_err());
        Ok(())
    }

    #[test]
    fn orbit_and_zoom_change_the_same_fixed_tick_view() -> Result<()> {
        let project = Project::read_manifest(SHOWCASE.as_bytes())?;
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("cube"))?)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let initial = scene.frame(&project, extent, Duration::ZERO)?.vertices[0].clip_position;
        scene.orbit(0.45, -0.3);
        let orbited = scene.frame(&project, extent, Duration::ZERO)?.vertices[0].clip_position;
        assert_ne!(orbited, initial);
        scene.zoom(-0.4);
        let zoomed = scene.frame(&project, extent, Duration::ZERO)?.vertices[0].clip_position;
        assert_ne!(zoomed[3], orbited[3]);
        Ok(())
    }

    #[test]
    fn material_comparison_and_normal_view_use_the_same_world_space_contract() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("materials"))?)?;
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        let mut samples = frame
            .vertices
            .as_chunks::<1080>()
            .0
            .iter()
            .map(|sphere| &sphere[0]);
        let dielectric = samples.next().unwrap();
        let polished = samples.next().unwrap();
        let rough = samples.next().unwrap();
        assert_eq!(dielectric.color, polished.color);
        assert_eq!(polished.color, rough.color);
        assert_eq!(
            [
                dielectric.view_metallic[3],
                polished.view_metallic[3],
                rough.view_metallic[3]
            ],
            [0.0, 1.0, 1.0]
        );
        assert_eq!(dielectric.normal_roughness[3], polished.normal_roughness[3]);
        assert!(rough.normal_roughness[3] > polished.normal_roughness[3]);

        let mut mesh = SceneRenderer::new(&project, project.scene_index(Some("beacon"))?)?;
        let mut normals = SceneRenderer::new(&project, project.scene_index(Some("normals"))?)?;
        let mesh = mesh.frame(&project, extent, Duration::ZERO)?;
        let frame = normals.frame(&project, extent, Duration::ZERO)?;
        for (lit, debug) in mesh.vertices.iter().zip(frame.vertices) {
            assert_eq!(lit.clip_position, debug.clip_position);
            assert_eq!(lit.normal_roughness[..3], debug.normal_roughness[..3]);
            assert_eq!(debug.normal_roughness[3], -1.0);
        }
        let world_normal = frame.vertices[0].normal_roughness;
        let clip = frame.vertices[0].clip_position;
        normals.orbit(0.5, 0.3);
        let frame = normals.frame(&project, extent, Duration::ZERO)?;
        assert_eq!(frame.vertices[0].normal_roughness, world_normal);
        assert_ne!(frame.vertices[0].clip_position, clip);
        Ok(())
    }

    #[test]
    fn hybrid_showcase_picks_the_visible_object_and_switches_projection() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("hybrid"))?)?;
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        let mut covered_back = None;
        let mut front_sprite = None;
        for y in (135..425).step_by(7) {
            for x in (275..735).step_by(7) {
                let cursor = [f64::from(x), f64::from(y)];
                let on_mesh = hybrid::pick(&frame.vertices[..72], 72, extent, cursor).is_some();
                if on_mesh
                    && hybrid::pick(&frame.vertices[72..78], 0, extent, cursor).is_some()
                    && hybrid::pick(frame.vertices, 72, extent, cursor) == Some(PickTarget::Mesh)
                {
                    covered_back = Some(cursor);
                }
                if on_mesh
                    && hybrid::pick(frame.vertices, 72, extent, cursor)
                        == Some(PickTarget::Sprite(1))
                {
                    front_sprite = Some(cursor);
                }
            }
        }
        let orthographic = frame.vertices[0].clip_position;
        assert_eq!(
            scene.pick(
                extent,
                covered_back.context("mesh never occluded the rear sprite")?
            ),
            Some(PickTarget::Mesh)
        );
        assert_eq!(
            scene.pick(
                extent,
                front_sprite.context("front sprite never occluded the mesh")?
            ),
            Some(PickTarget::Sprite(1))
        );
        assert_eq!(scene.pick(extent, [40.0, 40.0]), None);
        scene.toggle_projection();
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        assert_eq!(orthographic[3], 1.0);
        assert_ne!(frame.vertices[0].clip_position[3], orthographic[3]);
        Ok(())
    }
}
