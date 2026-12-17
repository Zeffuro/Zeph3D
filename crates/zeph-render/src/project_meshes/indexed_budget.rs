use std::collections::{HashMap, HashSet};

use glam::Mat3;
use zeph_asset::{Mesh, MeshMaterials, SkinAsset};
use zeph_rhi::{
    MAX_AUTHORED_DRAW_COUNT, MAX_AUTHORED_GROUPS, MAX_AUTHORED_VERTEX_BYTES,
    MAX_INDEXED_BLEND_INSTANCES, VisibilityMaterialVertex,
};

use super::{
    CUBE_VERTICES, EntityScene, EntityVisual, MAX_AUTHORED_INDEX_COUNT, MAX_VERTICES,
    PendingEntityAssets, Project, Result, check_entity_vertex_count, ensure, expanded_vertices,
    has_foliage_density, has_foliage_wind,
};
use crate::{
    AuthoredMaterial,
    material_detail::{MeshGeometryCache, build_tangents},
    presenter::EntitySkins,
};

// Every placement contributes raster work even when its mesh indices are shared.
const MAX_INDEXED_DRAW_INDICES: usize = 2 * MAX_AUTHORED_INDEX_COUNT;
const MAX_INDEXED_VERTICES: usize =
    MAX_AUTHORED_VERTEX_BYTES / size_of::<VisibilityMaterialVertex>();

#[derive(Clone, Copy)]
pub(super) struct EntityVertexBudget {
    pub indexed: usize,
    pub blend_pairs: usize,
    pub streamed: usize,
    pub sprites: usize,
    pub decals: usize,
    pub trails: usize,
}

impl EntityVertexBudget {
    pub(super) fn total(self) -> usize {
        self.indexed + self.streamed + self.sprites + self.decals + self.trails
    }

    fn indexed_stream(self, hdr: Option<&crate::HdrSettings>) -> usize {
        self.sprites + self.decals + self.trails + if hdr.is_some() { 0 } else { self.streamed }
    }
}

pub(super) fn indexed_submission_needed(
    definition: &crate::Scene,
    scene: &EntityScene,
    vertices: usize,
) -> bool {
    definition.source_mesh_coordinates
        || definition.occlusion_culling
        || vertices > MAX_VERTICES
        || has_foliage_wind(scene)
        || has_foliage_density(scene)
}

impl Project {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn indexed_spawn_capacity(
        &self,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
    ) -> Result<zeph_scene::prefab_spawn::PrefabDrawBudget> {
        let authored =
            self.entity_vertex_count_with_pending(scene, &PendingEntityAssets::default(), None)?;
        let streamed = authored
            .indexed_stream(hdr)
            .saturating_add(self.outline_vertex_reserve(scene));
        Ok(zeph_scene::prefab_spawn::PrefabDrawBudget {
            streamed_vertices: MAX_VERTICES.saturating_sub(streamed),
            expanded_indices: MAX_INDEXED_DRAW_INDICES.saturating_sub(authored.indexed),
            blend_pairs: MAX_INDEXED_BLEND_INSTANCES.saturating_sub(authored.blend_pairs),
            ..Default::default()
        })
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn indexed_spawn_cost(
        &self,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
    ) -> Result<zeph_scene::prefab_spawn::PrefabDrawBudget> {
        let branch =
            self.entity_vertex_count_with_pending(scene, &PendingEntityAssets::default(), None)?;
        let mut packed = zeph_scene::prefab_spawn::PrefabPackedBudget::default();
        let mut visual_for = scene.visual_resolver();
        let mut geometry = HashMap::new();
        for entity in &scene.entities {
            let Some(EntityVisual::Skinned { asset, .. }) = visual_for(entity) else {
                continue;
            };
            let counts = if let Some(counts) = geometry.get(asset) {
                *counts
            } else {
                let skin = self
                    .shared_animation_asset(asset)
                    .ok_or_else(|| anyhow::anyhow!("unknown animation asset {asset}"))?;
                let counts = (
                    EntitySkins::indexed_vertex_count(skin),
                    skin.indices().len(),
                    skin.surfaces()
                        .map_or(1, |surfaces| surfaces.primitives.len()),
                );
                geometry.insert(asset, counts);
                counts
            };
            packed.vertices += counts.0;
            packed.indices += counts.1;
            packed.draws += counts.2;
            packed.groups += 1;
        }
        Ok(zeph_scene::prefab_spawn::PrefabDrawBudget {
            streamed_vertices: branch.indexed_stream(hdr) + self.outline_vertex_reserve(scene),
            expanded_indices: branch.indexed,
            blend_pairs: branch.blend_pairs,
            packed,
            ..Default::default()
        })
    }

    pub(super) fn check_entity_submission(
        &self,
        definition: &crate::Scene,
        scene: &EntityScene,
        (hdr, cameras): (Option<&crate::HdrSettings>, &crate::SceneCameras),
        budget: EntityVertexBudget,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> Result<usize> {
        let blocker = self.authored_indexed_blocker(
            scene,
            hdr,
            cameras,
            pending,
            avatar,
            definition.source_mesh_coordinates,
        );
        let indexed = blocker.is_none();
        ensure!(
            !definition.source_mesh_coordinates || indexed,
            "source mesh coordinates require an indexed entity scene"
        );
        ensure!(
            !definition.occlusion_culling || indexed,
            "occlusion culling requires an indexed entity scene"
        );
        ensure!(
            (hdr.is_some() && indexed) || !has_foliage_wind(scene),
            "foliage wind requires an indexed HDR entity scene"
        );
        ensure!(
            (hdr.is_some() && indexed) || !has_foliage_density(scene),
            "foliage density requires an indexed HDR entity scene"
        );
        match blocker {
            None if indexed_submission_needed(definition, scene, budget.total()) => {
                let changing = scene.changing_mesh_bases(std::iter::empty())?;
                self.check_indexed_submission(scene, hdr, budget, pending, &changing)
            }
            _ => {
                check_entity_vertex_count(budget.total(), blocker)?;
                Ok(budget.total())
            }
        }
    }

    pub(super) fn check_indexed_submission(
        &self,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
        budget: EntityVertexBudget,
        pending: &PendingEntityAssets,
        rotating: &HashSet<&str>,
    ) -> Result<usize> {
        let streamed = budget.indexed_stream(hdr);
        check_entity_vertex_count(streamed, None)?;
        ensure!(
            budget.blend_pairs <= MAX_INDEXED_BLEND_INSTANCES,
            "indexed blend batch exceeds the {MAX_INDEXED_BLEND_INSTANCES} instance-range limit"
        );
        self.check_indexed_budget(scene, pending, budget.indexed, rotating)?;
        Ok(streamed)
    }

    fn check_indexed_budget(
        &self,
        scene: &EntityScene,
        pending: &PendingEntityAssets,
        expanded_indices: usize,
        rotating: &HashSet<&str>,
    ) -> Result<()> {
        ensure!(
            expanded_indices <= MAX_INDEXED_DRAW_INDICES,
            "authored indexed scene exceeds the expanded draw limit of {MAX_INDEXED_DRAW_INDICES} indices"
        );
        let count_vertices = expanded_indices > MAX_INDEXED_VERTICES;
        if !count_vertices
            && expanded_indices <= MAX_AUTHORED_INDEX_COUNT
            && expanded_indices <= MAX_AUTHORED_DRAW_COUNT * 3
            && (rotating.is_empty() || expanded_indices <= MAX_AUTHORED_GROUPS * 3)
        {
            return Ok(());
        }
        let mut packed = PackedGeometry::default();
        let mut group_count = 0;
        let mut groups = HashSet::new();
        let mut skins = HashMap::new();
        let mut meshes = HashMap::new();
        scene.visit_visual_transforms(
            |_| true,
            |entity, visual, world| {
                let asset_material = match visual {
                    EntityVisual::Cube => None,
                    EntityVisual::Mesh { asset, material } => Some((asset, material.as_deref())),
                    EntityVisual::Skinned { asset, .. } => {
                        let geometry = skins.entry(asset).or_insert_with(|| {
                            self.pending_skin(asset, pending).map_or(
                                PackedGeometry::TRIANGLE,
                                |skin| PackedGeometry {
                                    indices: skin.indices().len(),
                                    vertices: if count_vertices {
                                        EntitySkins::indexed_vertex_count(skin)
                                    } else {
                                        0
                                    },
                                    draws: skin
                                        .surfaces()
                                        .map_or(1, |surfaces| surfaces.primitives.len()),
                                },
                            )
                        });
                        group_count += 1;
                        return packed.add(*geometry);
                    }
                    EntityVisual::Sprite { .. } => return Ok(()),
                };
                let basis = crate::presenter::authored_indexed::basis_key(Mat3::from_mat4(world));
                let rotates = rotating.contains(entity.id.as_str());
                if rotates || groups.insert((asset_material, basis)) {
                    group_count += 1;
                    let geometry = meshes.entry(asset_material).or_insert_with(|| {
                        let Some((asset, material)) = asset_material else {
                            return PackedGeometry {
                                indices: CUBE_VERTICES,
                                vertices: 24,
                                draws: 1,
                            };
                        };
                        let Some(mesh) = pending.mesh(self, asset) else {
                            return PackedGeometry::TRIANGLE;
                        };
                        PackedGeometry {
                            indices: expanded_vertices(mesh),
                            vertices: if count_vertices {
                                rigid_vertex_count(
                                    mesh,
                                    material.and_then(|id| self.materials.get(id)),
                                    self.mesh_ids
                                        .get(asset)
                                        .map(|&index| &self.mesh_geometry[index as usize]),
                                )
                            } else {
                                0
                            },
                            draws: mesh.primitives().len(),
                        }
                    });
                    packed.add(*geometry)?;
                }
                Ok(())
            },
        )?;
        ensure!(
            rotating.is_empty() || group_count <= MAX_AUTHORED_GROUPS,
            "authored indexed scene exceeds the limit of {MAX_AUTHORED_GROUPS} groups"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct PackedGeometry {
    indices: usize,
    vertices: usize,
    draws: usize,
}

impl PackedGeometry {
    const TRIANGLE: Self = Self {
        indices: 3,
        vertices: 3,
        draws: 1,
    };

    fn add(&mut self, geometry: Self) -> Result<()> {
        self.indices += geometry.indices;
        self.vertices += geometry.vertices;
        self.draws += geometry.draws;
        ensure!(
            self.indices <= MAX_AUTHORED_INDEX_COUNT,
            "authored indexed scene exceeds the packed geometry limit of {MAX_AUTHORED_INDEX_COUNT} indices"
        );
        ensure!(
            self.vertices <= MAX_INDEXED_VERTICES,
            "authored indexed vertices exceed the {MAX_AUTHORED_VERTEX_BYTES}-byte limit"
        );
        ensure!(
            self.draws <= MAX_AUTHORED_DRAW_COUNT,
            "authored indexed scene exceeds the limit of {MAX_AUTHORED_DRAW_COUNT} draws"
        );
        Ok(())
    }
}

fn rigid_vertex_count(
    mesh: &Mesh,
    material: Option<&AuthoredMaterial>,
    cache: Option<&MeshGeometryCache>,
) -> usize {
    let imported = mesh.imported_materials().filter(|_| material.is_none());
    let primary_normal_map = material.is_some_and(AuthoredMaterial::uses_normal_map);
    let count = || count_rigid_vertices(mesh, primary_normal_map, imported);
    let Some(cache) = cache else {
        return count();
    };
    let slot = if primary_normal_map {
        &cache.vertices_with_primary_normal_map
    } else if imported.is_some() {
        &cache.vertices_with_imported_normal_maps
    } else {
        &cache.vertices_without_normal_maps
    };
    *slot.get_or_init(count)
}

fn count_rigid_vertices(
    mesh: &Mesh,
    primary_normal_map: bool,
    imported: Option<&MeshMaterials>,
) -> usize {
    let mut tangents = None;
    let mut keys = HashSet::new();
    let mut vertices = 0;
    let mut corner_base = 0;
    for (primitive_index, primitive) in mesh.primitives().iter().enumerate() {
        let mapped = primary_normal_map
            || imported.is_some_and(|materials| {
                materials.primitive_materials[primitive_index].is_some_and(|slot| {
                    let material = &materials.materials[usize::from(slot)];
                    material.normal_texture.is_some() && material.normal_scale != 0.0
                })
            });
        let frames = if mapped {
            let all = tangents.get_or_insert_with(|| build_tangents(mesh, imported.is_some()));
            Some(&all[corner_base..corner_base + primitive.indices.len()])
        } else {
            None
        };
        keys.clear();
        keys.extend(
            primitive
                .indices
                .iter()
                .enumerate()
                .map(|(corner, &source)| {
                    let frame = frames.map_or([0.0; 4], |frames| frames[corner]);
                    (
                        source,
                        frame.map(crate::presenter::authored_indexed::float_key),
                    )
                }),
        );
        vertices += keys.len();
        corner_base += primitive.indices.len();
    }
    vertices
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;
    use zeph_asset::{
        AnimationClip, AssetId, AssetKind, ImportedAlphaMode, ImportedMaterial, Mesh, MeshMaterial,
        MeshPrimitive, MeshSidedness, MeshUvSets, MeshVertex, SkeletonJoint, SkinPrimitive,
        SkinSurfaces, SkinVertex, Texture, embedded_texture_id, encode,
    };

    use super::*;
    use crate::{
        AnimationPlayback, AssetPlacementShape, AuthoredBatching, HdrSettings, TerrainSettings,
        editing::{EditCommand, EditSession, EntityPropertyEdit},
        skinned::SkinnedScene,
    };

    fn test_skin(vertices: usize, indices: usize) -> Result<SkinAsset> {
        let triangle = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        SkinAsset::new_imported(
            vec![SkeletonJoint {
                parent: None,
                rest: Default::default(),
            }],
            vec![AnimationClip {
                duration: 1.0,
                tracks: vec![Vec::new()],
            }],
            (0..vertices)
                .map(|index| SkinVertex {
                    vertex: MeshVertex {
                        position: triangle[index % 3],
                        normal: [0.0, 0.0, 1.0],
                        uv: [0.0; 2],
                        color: [1.0; 4],
                    },
                    joints: [0; 4],
                    weights: [1.0, 0.0, 0.0, 0.0],
                })
                .collect(),
            (0..indices)
                .map(|index| (index % vertices) as u32)
                .collect(),
            MeshMaterial {
                metallic: 0.0,
                roughness: 1.0,
            },
            vec![glam::Mat4::IDENTITY.to_cols_array_2d()],
            vec!["Idle".to_owned()],
        )
    }

    fn skin_actor(index: usize) -> serde_json::Value {
        json!({
            "id": format!("actor-{index}"),
            "name": "Actor",
            "visual": {"type": "skinned", "asset": "anim/test"}
        })
    }

    fn skin_budget_project() -> Result<Project> {
        Project::read_manifest(
            br#"{
            "version":1,"title":"Skin budgets","default_scene":"world","scenes":[
                {"id":"world","title":"World","background":[0,0,0],
                 "geometry":{"type":"entities","entities":[]}}
            ]
        }"#
            .as_slice(),
        )
    }

    #[test]
    fn dense_skin_placement_uses_indexed_in_standard_and_hdr() -> Result<()> {
        let root = tempfile::tempdir()?;
        let manifest = root.path().join(crate::PROJECT_MANIFEST);
        let terrain = TerrainSettings::default();
        fs::write(
            &manifest,
            serde_json::to_vec(&json!({
                "version":1,"title":"Large skin placement","default_scene":"world",
                "scenes":[{"id":"world","title":"World","background":[0,0,0],
                    "geometry":{"type":"entities","terrain":terrain,"entities":[
                        {"id":"actor","name":"Actor"},
                        {"id":"cube","name":"Cube","visual":{"type":"cube"}}
                    ]}
                }]
            }))?,
        )?;
        let id = AssetId::parse("anim/test")?;
        let output = root.path().join("assets").join(id.relative_path());
        fs::create_dir_all(output.parent().unwrap())?;
        let skin = test_skin(3, 4_500)?;
        fs::write(
            output,
            encode(
                &id,
                AssetKind::Animation,
                skin.schema_version(),
                &[],
                &skin.encode_payload(),
            )?,
        )?;
        let mut session = EditSession::load_manifest(&manifest)?;
        let initial = session.manifest_json()?;
        assert!(session.project().animation_asset(&id).is_none());
        let visual = |clip| EntityVisual::Skinned {
            asset: id.clone(),
            playback: AnimationPlayback {
                clip,
                ..Default::default()
            },
            markers: Vec::new(),
        };
        assert!(matches!(
            session.project().asset_placement("world", &visual(0))?.load()?,
            AssetPlacementShape::Bounds(bounds) if bounds.min == [0.0; 3] && bounds.max == [1.0, 1.0, 0.0]
        ));
        let assign = |clip| EditCommand::SetEntityProperty {
            scene: "world".into(),
            entities: vec!["actor".into()],
            property: EntityPropertyEdit::Visual {
                value: Some(visual(clip)),
            },
        };
        let invalid = session.execute(assign(1)).unwrap_err();
        assert!(format!("{invalid:#}").contains("missing clip"));
        assert_eq!(session.manifest_json()?, initial);
        session.execute(assign(0))?;
        for hdr in [None, Some(Box::<HdrSettings>::default())] {
            let streamed = if hdr.is_some() {
                0
            } else {
                terrain.vertex_budget()
            };
            session.execute(EditCommand::SetEntityHdr {
                scene: "world".into(),
                hdr,
            })?;
            let project =
                Project::read_with_assets(root.path(), session.manifest_json()?.as_slice())?;
            let scene = &project.scenes[0];
            let entities = scene.entities().unwrap();
            assert_eq!(
                project.authored_batching(0, entities)?,
                AuthoredBatching::Indexed
            );
            assert_eq!(
                project.checked_streamed_vertices(scene, entities)?,
                streamed
            );
        }
        let legacy = SkinnedScene::new(id, AnimationPlayback::default());
        assert!(
            legacy
                .validate_asset(&skin)
                .unwrap_err()
                .to_string()
                .contains("vertex submission limit")
        );
        Ok(())
    }

    #[test]
    fn aggregate_skin_budget_keeps_small_burst_scenes_streamed() -> Result<()> {
        let mut project = skin_budget_project()?;
        project.register_entity_skin(AssetId::parse("anim/test")?, test_skin(3, 2_100)?.into());
        let mut marked = skin_actor(0);
        marked["visual"]["markers"] = json!([{"clip":0,"time_ms":100,"name":"beat"}]);
        let entities = |actors| -> Result<EntityScene> {
            Ok(serde_json::from_value(json!({"entities": actors}))?)
        };
        let small = entities(vec![marked.clone()])?;
        assert_eq!(
            project.authored_batching(0, &small)?,
            AuthoredBatching::BelowThreshold
        );
        let large = entities(vec![marked.clone(), skin_actor(1)])?;
        project.validate_entity_assets(0, &large)?;
        assert_eq!(
            project.authored_batching(0, &large)?,
            AuthoredBatching::Indexed
        );

        marked["visual"]["markers"][0]["burst"] = json!({"count":12});
        let small = entities(vec![marked.clone()])?;
        project.validate_entity_assets(0, &small)?;
        assert_eq!(
            project.authored_batching(0, &small)?,
            AuthoredBatching::AnimationBursts
        );
        assert_eq!(
            project.checked_streamed_vertices(&project.scenes[0], &small)?,
            2_100 + 24 * crate::geometry::QUAD_VERTICES
        );
        let large = entities(vec![marked, skin_actor(1)])?;
        let error = project.validate_entity_assets(0, &large).unwrap_err();
        assert!(error.to_string().contains("Animation particle bursts"));
        Ok(())
    }

    #[test]
    fn indexed_skin_budget_charges_each_pose_group() -> Result<()> {
        let mut project = skin_budget_project()?;
        let id = AssetId::parse("anim/test")?;
        let indices = 60_000;
        let scene = |count| -> Result<EntityScene> {
            Ok(serde_json::from_value(
                json!({"entities": (0..count).map(skin_actor).collect::<Vec<_>>() }),
            )?)
        };
        project.register_entity_skin(id.clone(), test_skin(3, indices)?.into());
        let max_instances = MAX_AUTHORED_INDEX_COUNT / indices;
        project.validate_entity_assets(0, &scene(max_instances)?)?;
        let error = project
            .validate_entity_assets(0, &scene(max_instances + 1)?)
            .unwrap_err();
        assert!(error.to_string().contains("packed geometry limit"));

        let vertices = 12_000;
        project.register_entity_skin(id.clone(), test_skin(vertices, vertices)?.into());
        let max_instances = MAX_INDEXED_VERTICES / vertices;
        project.validate_entity_assets(0, &scene(max_instances)?)?;
        let error = project
            .validate_entity_assets(0, &scene(max_instances + 1)?)
            .unwrap_err();
        assert!(error.to_string().contains("byte limit"));

        let draws = 256;
        let skin = test_skin(draws * 3, draws * 3)?.with_surfaces(SkinSurfaces {
            primitives: (0..draws)
                .map(|_| SkinPrimitive {
                    vertex_count: 3,
                    index_count: 3,
                    material: MeshMaterial {
                        metallic: 0.0,
                        roughness: 1.0,
                    },
                    sidedness: MeshSidedness::Front,
                    uv_sets: None,
                })
                .collect(),
            materials: None,
        })?;
        project.register_entity_skin(id, skin.into());
        let max_instances = MAX_AUTHORED_DRAW_COUNT / draws;
        project.validate_entity_assets(0, &scene(max_instances)?)?;
        let error = project
            .validate_entity_assets(0, &scene(max_instances + 1)?)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("{MAX_AUTHORED_DRAW_COUNT} draws"))
        );
        Ok(())
    }

    #[test]
    fn rigid_vertex_budget_caches_each_normal_map_mode() -> Result<()> {
        let quad = |uv_sets| MeshPrimitive {
            vertices: [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]]
                .into_iter()
                .zip([[0., 0.], [1., 0.], [1., 1.], [2., 0.]])
                .map(|(position, uv)| MeshVertex {
                    position,
                    uv,
                    normal: [0., 0., 1.],
                    color: [1.; 4],
                })
                .collect(),
            indices: vec![0, 1, 2, 0, 2, 3],
            material: Default::default(),
            sidedness: Default::default(),
            uv_sets,
        };
        let normal = Texture::from_ktx2(
            include_bytes!("../../../zeph-asset/tests/fixtures/odd-rgba.ktx2").to_vec(),
        )?;
        let normal_id = embedded_texture_id(normal.ktx2());
        let mesh = Mesh::new(vec![
            quad(Some(MeshUvSets {
                bindings: [0, 0, 1, 0, 0],
                additional: vec![vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]]],
            })),
            quad(None),
        ])?
        .with_materials(MeshMaterials {
            primitive_materials: vec![Some(0), Some(0)],
            materials: vec![ImportedMaterial {
                name: None,
                base_color: [1.; 4],
                metallic: 0.,
                roughness: 1.,
                base_color_texture: None,
                metallic_roughness_texture: None,
                normal_texture: Some(normal_id.clone()),
                normal_scale: 1.,
                occlusion_texture: None,
                occlusion_strength: 1.,
                emissive: [0.; 3],
                emissive_texture: None,
                alpha_mode: ImportedAlphaMode::Opaque,
                alpha_cutoff: 0.5,
                samplers: [None; 5],
            }],
            textures: [(normal_id.clone(), normal)].into(),
        })?;
        let material: AuthoredMaterial =
            serde_json::from_value(json!({"version":1,"normal_texture":normal_id}))?;
        let disabled = AuthoredMaterial {
            normal_scale: 0.,
            ..material.clone()
        };
        let cache = MeshGeometryCache::default();
        for (material, expected) in [(None, 10), (Some(&material), 12), (Some(&disabled), 8)] {
            assert_eq!(rigid_vertex_count(&mesh, material, None), expected);
            assert_eq!(rigid_vertex_count(&mesh, material, Some(&cache)), expected);
        }
        assert_eq!(cache.vertices_with_imported_normal_maps.get(), Some(&10));
        assert_eq!(cache.vertices_with_primary_normal_map.get(), Some(&12));
        assert_eq!(cache.vertices_without_normal_maps.get(), Some(&8));
        Ok(())
    }

    #[test]
    fn indexed_budget_separates_shared_geometry_from_expanded_draws() -> Result<()> {
        let indices = 60_000;
        let mut project = Project::read_manifest(
            br#"{
            "version":1,"title":"Indexed budgets","default_scene":"world","scenes":[
                {"id":"world","title":"World","background":[0,0,0],"hdr":{},
                 "geometry":{"type":"entities","entities":[]}}
            ]
        }"#
            .as_slice(),
        )?;
        let mesh = AssetId::parse("mesh/test")?;
        let geometry = Mesh::new(vec![MeshPrimitive {
            vertices: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
                .map(|position| MeshVertex {
                    position,
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                    color: [1.0; 4],
                })
                .to_vec(),
            indices: [0, 1, 2].repeat(indices / 3),
            material: MeshMaterial {
                metallic: 0.0,
                roughness: 1.0,
            },
            sidedness: MeshSidedness::Front,
            uv_sets: None,
        }])?;
        project.register_mesh(mesh, geometry);
        let scene = |count, different_bases| -> Result<EntityScene> {
            let entities = (0..count).map(|i| json!({
                "id": format!("plant-{i}"), "name": "Plant",
                "visual": {"type": "mesh", "asset": "mesh/test"},
                "transform": {"translation": [i,0,0], "rotation_degrees": [0,if different_bases {i} else {0},0]}
            })).collect::<Vec<_>>();
            Ok(serde_json::from_value(json!({"entities": entities}))?)
        };
        let shared = MAX_AUTHORED_INDEX_COUNT / indices + 1;
        project.validate_entity_assets(0, &scene(shared, false)?)?;
        let error = project
            .validate_entity_assets(0, &scene(shared, true)?)
            .unwrap_err();
        assert!(error.to_string().contains("packed geometry limit"));
        let overflow = scene(MAX_INDEXED_DRAW_INDICES / indices + 1, false)?;
        let error = project.validate_entity_assets(0, &overflow).unwrap_err();
        assert!(error.to_string().contains("expanded draw limit"));
        Ok(())
    }

    #[test]
    fn indexed_budget_counts_effective_blended_draws_per_placement() -> Result<()> {
        let draws = 8_192;
        let mut project = Project::read_manifest(
            br#"{
            "version":1,"title":"Blend budget","default_scene":"world",
            "materials":{"glass":{"version":1,"alpha_mode":"blend","opacity":0.5},
                         "solid":{"version":1}},
            "scenes":[{"id":"world","title":"World","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
            }"#
            .as_slice(),
        )?;
        let triangle = || MeshPrimitive {
            vertices: [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
                .map(|position| MeshVertex {
                    position,
                    normal: [0., 0., 1.],
                    uv: [0.; 2],
                    color: [1.; 4],
                })
                .to_vec(),
            indices: vec![0, 1, 2],
            material: Default::default(),
            sidedness: MeshSidedness::Front,
            uv_sets: None,
        };
        let asset =
            Mesh::new((0..draws).map(|_| triangle()).collect())?.with_materials(MeshMaterials {
                primitive_materials: (0..draws)
                    .map(|index| (index < draws / 2).then_some(0))
                    .collect(),
                materials: vec![ImportedMaterial {
                    name: None,
                    base_color: [1., 1., 1., 0.5],
                    metallic: 0.,
                    roughness: 1.,
                    base_color_texture: None,
                    metallic_roughness_texture: None,
                    normal_texture: None,
                    normal_scale: 1.,
                    occlusion_texture: None,
                    occlusion_strength: 1.,
                    emissive: [0.; 3],
                    emissive_texture: None,
                    alpha_mode: ImportedAlphaMode::Blend,
                    alpha_cutoff: 0.5,
                    samplers: [None; 5],
                }],
                textures: Default::default(),
            })?;
        project.register_mesh(AssetId::parse("mesh/window")?, asset);
        let scene = |glasses, imports, solids| -> Result<EntityScene> {
            let entities = std::iter::repeat_n(Some("glass"), glasses)
                .chain(std::iter::repeat_n(None, imports))
                .chain(std::iter::repeat_n(Some("solid"), solids))
                .enumerate()
                .map(|(index, material)| {
                    json!({
                        "id":format!("window-{index}"),"name":"Window",
                        "visual":{"type":"mesh","asset":"mesh/window","material":material}
                    })
                })
                .collect::<Vec<_>>();
            Ok(serde_json::from_value(json!({"entities":entities}))?)
        };
        let exact = scene(MAX_INDEXED_BLEND_INSTANCES / draws - 1, 2, 1)?;
        project.validate_entity_assets(0, &exact)?;
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            assert_eq!(project.indexed_spawn_capacity(&exact, None)?.blend_pairs, 0);
            assert_eq!(
                project
                    .indexed_spawn_cost(&scene(1, 1, 1)?, None)?
                    .blend_pairs,
                draws + draws / 2
            );
        }

        let overflow = scene(MAX_INDEXED_BLEND_INSTANCES / draws - 1, 3, 0)?;
        let error = project.validate_entity_assets(0, &overflow).unwrap_err();
        assert!(
            error.to_string().contains("indexed blend batch exceeds"),
            "{error:#}"
        );
        Ok(())
    }

    #[test]
    fn large_standard_entities_keep_terrain_in_the_streamed_budget() -> Result<()> {
        let entities: Vec<_> = (0..(zeph_rhi::MAX_VERTICES / CUBE_VERTICES + 1))
            .map(|index| {
                json!({
                    "id":format!("cube-{index}"), "name":"Cube", "visual":{"type":"cube"}
                })
            })
            .collect();
        let terrain = TerrainSettings::default();
        let mut manifest = json!({
            "version":1,"title":"Mixed budget","default_scene":"world","scenes":[
                {"id":"world","title":"World","background":[0,0,0],"hdr":{},
                 "geometry":{"type":"entities","entities":entities,"terrain":terrain}}
            ]
        });
        let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
        let before = session.manifest_json()?;
        session.execute(EditCommand::SetEntityHdr {
            scene: "world".into(),
            hdr: None,
        })?;
        let project = session.project();
        let scene = &project.scenes[0];
        let entities = scene.entities().unwrap();
        assert_eq!(
            project.authored_batching(0, entities)?,
            AuthoredBatching::Indexed
        );
        assert_eq!(
            project.checked_streamed_vertices(scene, entities)?,
            terrain.vertex_budget()
        );
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.manifest_json()?, before);

        manifest["scenes"][0].as_object_mut().unwrap().remove("hdr");
        manifest["scenes"][0]["geometry"]["particle_emitters"] =
            json!({"cube-0":{"enabled":false}});
        let error = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice()).unwrap_err();
        assert!(
            format!("{error:#}").contains("Particle emitters"),
            "{error:#}"
        );
        Ok(())
    }
}
