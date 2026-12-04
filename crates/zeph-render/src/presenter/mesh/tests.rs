use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use serde_json::{Value, json};
use zeph_asset::{
    Asset, AssetId, AssetKind, CookedAssetDir, Dependency, DependencyKind, ImportedAlphaMode,
    ImportedMagFilter, ImportedMaterial, ImportedMinFilter, ImportedSampler, ImportedWrap, Mesh,
    MeshMaterials, MeshPrimitive, MeshVertex, Texture, embedded_texture_id, encode,
};
use zeph_rhi::{
    AlphaMode, DrawTexture, Extent, TextureAddressMode, TextureFilter, TextureMipFilter,
    TextureSampler, TextureSlots,
};

use crate::{
    EntityVisual, Project, SceneRenderer, SceneTextureCache, TextureSource,
    editing::{EditCommand, EditSession},
};

const EXTENT: Extent = Extent {
    width: 640,
    height: 480,
};

#[test]
fn imported_primitives_use_shared_draws_in_entities_mesh_and_hybrid() -> Result<()> {
    let fixture = Fixture::new()?;
    let checker = AssetId::parse("texture/checker")?;
    fixture.texture(&checker, &source_texture(checker.as_str())?)?;
    fixture.manifest(
        json!({"solid": {"version":1, "base_color":[0.25, 0.5, 1.0]}}),
        vec![
            scene(
                "entity",
                json!({"type":"entities", "entities":[{"id":"sample", "name":"Sample",
                    "visual":{"type":"mesh", "asset":"mesh/import"}}]}),
            ),
            scene(
                "override",
                json!({"type":"entities", "entities":[{"id":"sample", "name":"Sample",
                    "visual":{"type":"mesh", "asset":"mesh/import", "material":"solid"}}]}),
            ),
            scene(
                "mesh",
                json!({"type":"mesh", "asset":"mesh/import", "spin_radians_per_second":0.0}),
            ),
            scene(
                "hybrid",
                json!({"type":"hybrid", "mesh":"mesh/import", "texture":checker,
                    "spin_radians_per_second":0.0,
                    "sprites":[{"position":[0.0, 0.0, 0.0], "size":[0.2, 0.2]}]}),
            ),
        ],
    )?;
    let project = Project::load(&fixture.directory)?;
    assert!(
        project
            .texture_assets()
            .any(|(id, _)| id == &fixture.normal)
    );
    assert!(!project.cooked_asset_ids().any(|id| id == &fixture.normal));
    let mut cache = SceneTextureCache::default();
    let mut handles = TextureSlots::default();
    let mut uploads = Vec::new();
    for (index, definition) in project.scenes.iter().enumerate() {
        let mut renderer = SceneRenderer::new(&project, index)?;
        renderer.prepare_textures(&project, &mut cache, |source| {
            let id = match source {
                TextureSource::Cooked(id, _) => Some(id.clone()),
                TextureSource::White
                | TextureSource::Environment(_)
                | TextureSource::Generated(_) => None,
            };
            uploads.push(id);
            Ok(handles.insert(()))
        })?;
        renderer
            .frame(&project, EXTENT, Duration::ZERO)?
            .with_textures(&cache, definition.texture_id(), |frame| {
                frame.validate()?;
                if definition.id == "override" {
                    assert_eq!(frame.draws.len(), 1);
                    assert_eq!(frame.draws[0].texture, None);
                    assert!(frame.material_details.is_empty());
                    assert!(
                        frame
                            .vertices
                            .iter()
                            .all(|vertex| vertex.color == [0.125, 0.25, 0.5, 1.0])
                    );
                    return Ok(());
                }
                assert_eq!(frame.draws[0].first_vertex, 3);
                assert_eq!(frame.draws[0].texture, None);
                assert_eq!(frame.draws[1].first_vertex, 6);
                assert_eq!(frame.draws[1].alpha, AlphaMode::Mask);
                let Some(DrawTexture::DetailedMaterial { samplers, .. }) = frame.draws[1].texture
                else {
                    anyhow::bail!("expected a detailed material draw");
                };
                let legacy = TextureSampler::default();
                let normal = TextureSampler {
                    address_u: TextureAddressMode::MirrorRepeat,
                    address_v: TextureAddressMode::Repeat,
                    mag_filter: TextureFilter::Linear,
                    min_filter: TextureFilter::Nearest,
                    mip_filter: TextureMipFilter::None,
                    ..TextureSampler::default()
                };
                assert_eq!(samplers, [legacy, legacy, normal, legacy, legacy]);
                assert_eq!(frame.vertices[3].color[3], 1.0);
                assert_eq!(frame.material_details[0].tangent, [0.0; 4]);
                assert_eq!(frame.material_details[6].normal_scale, 0.75);
                assert_eq!(frame.material_details[6].alpha_cutoff, 0.375);
                if definition.id == "entity" {
                    assert_eq!(frame.material_details[6].tangent, [-1.0, 0.0, 0.0, -1.0]);
                }
                let blend = if definition.id == "hybrid" {
                    assert!(matches!(
                        frame.draws[2].texture,
                        Some(DrawTexture::Sprite(_))
                    ));
                    &frame.draws[3..]
                } else {
                    &frame.draws[2..]
                };
                assert_eq!(blend.len(), 2);
                assert_eq!(blend[0].first_vertex, 9);
                assert_eq!(blend[1].first_vertex, 0);
                assert!(blend.iter().all(|draw| draw.alpha == AlphaMode::Blend));
                if definition.id != "hybrid" {
                    assert_eq!(frame.vertices[0].color, [0.25, 0.5, 0.125, 0.25]);
                }
                Ok(())
            })?;
    }
    assert_eq!(uploads, [Some(fixture.normal.clone()), None, Some(checker)]);
    let mut preload = SceneTextureCache::default();
    preload.prepare_project(&project, |_| Ok(handles.insert(())))?;
    assert_eq!(preload.resident_count(), 3);
    Ok(())
}

#[test]
fn hdr_uses_imported_material_bindings_and_sorts_transparency() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.manifest(
        json!({}),
        vec![scene(
            "entity",
            json!({"type":"hdr_lighting","asset":fixture.mesh,"exposure_ev":0.0,"sun_intensity":1.0}),
        )],
    )?;
    let project = Project::load(&fixture.directory)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut handles = TextureSlots::default();
    let mut textures = SceneTextureCache::default();
    scene.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
    let frame = scene.frame(&project, EXTENT, Duration::ZERO)?;
    assert_eq!(textures.resident_count(), 2);
    frame.with_textures(&textures, None, |frame| {
        frame.validate()?;
        assert_eq!(frame.vertices.len(), 9);
        assert!(frame.lighting.unwrap().vertices.len() > 9);
        assert_eq!(frame.vertices[0].color, [0.25, 0.5, 0.125, 0.25]);
        assert_eq!(frame.material_details[3].normal_scale, 0.75);
        assert_eq!(frame.material_details[3].alpha_cutoff, 0.375);
        assert_eq!(frame.material_uvs[4].normal, frame.vertices[4].uv);
        let (_, samplers) = frame.draws[0].lighting_material_bindings().unwrap();
        assert_eq!(samplers[2].address_u, TextureAddressMode::MirrorRepeat);
        let order: Vec<_> = frame
            .draws
            .iter()
            .map(|draw| (draw.first_vertex, draw.alpha))
            .collect();
        assert_eq!(
            order,
            [
                (3, AlphaMode::Mask),
                (6, AlphaMode::Blend),
                (0, AlphaMode::Blend)
            ]
        );
        assert!(
            zeph_rhi::Frame {
                material_uvs: &[],
                ..frame
            }
            .validate()
            .is_err()
        );
        let reversed = [frame.draws[1], frame.draws[0], frame.draws[2]];
        assert!(
            zeph_rhi::Frame {
                draws: &reversed,
                ..frame
            }
            .validate()
            .is_err()
        );
        Ok(())
    })
}

#[test]
fn first_use_mesh_conflict_preserves_revision_and_texture_cache() -> Result<()> {
    let fixture = Fixture::new()?;
    let conflict = source_texture("texture/swatch-metallic-roughness")?;
    fixture.texture(&fixture.normal, &conflict)?;
    let scene = || {
        scene(
            "entity",
            json!({"type":"entities", "entities":[{"id":"sample", "name":"Sample"}]}),
        )
    };
    fixture.manifest(
        json!({"conflict": {"version":1, "normal_texture":fixture.normal}}),
        vec![scene()],
    )?;
    let mut session = EditSession::load(&fixture.directory)?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Later".into(),
    })?;
    session.execute(EditCommand::Undo {})?;
    let before = session.manifest_json()?;
    let revision = session.revision();
    let assign = || EditCommand::SetEntityVisual {
        scene: "entity".into(),
        entity: "sample".into(),
        visual: Some(EntityVisual::Mesh {
            asset: fixture.mesh.clone(),
            material: None,
        }),
    };
    let error = session.execute(assign()).unwrap_err();
    assert!(format!("{error:#}").contains("different content"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);
    assert_eq!(session.project().textures[&fixture.normal], conflict);
    assert!(!session.project().mesh_ids.contains_key(&fixture.mesh));
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project().title, "Later");

    fixture.manifest(json!({}), vec![scene()])?;
    let mut session = EditSession::load(&fixture.directory)?;
    assert!(session.project().textures.is_empty());
    session.execute(assign())?;
    let project = session.project();
    let mesh = &project.meshes[project.mesh_ids[&fixture.mesh] as usize];
    let embedded = &mesh.imported_materials().unwrap().textures[&fixture.normal];
    assert!(std::ptr::eq(
        project.textures[&fixture.normal].ktx2(),
        embedded.ktx2()
    ));
    let mut renderer = SceneRenderer::new(project, 0)?;
    let mut cache = SceneTextureCache::default();
    let mut handles = TextureSlots::default();
    renderer.prepare_textures(project, &mut cache, |_| Ok(handles.insert(())))?;
    assert_eq!(cache.resident_count(), 2);
    renderer
        .frame(project, EXTENT, Duration::ZERO)?
        .with_textures(&cache, None, |frame| frame.validate())?;
    session.execute(EditCommand::Undo {})?;
    assert!(
        !session
            .project()
            .cooked_asset_ids()
            .any(|id| id == &fixture.mesh)
    );
    session.execute(EditCommand::Redo {})?;
    assert!(
        session
            .project()
            .cooked_asset_ids()
            .any(|id| id == &fixture.mesh)
    );
    Ok(())
}

fn scene(id: &str, geometry: Value) -> Value {
    json!({"id":id, "title":id, "background":[0.0, 0.0, 0.0], "geometry":geometry})
}

#[test]
fn shared_mesh_texture_edits_validate_before_registering_and_load_once() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.manifest(
        json!({}),
        vec![scene(
            "entity",
            json!({"type":"entities", "entities":[{"id":"one", "name":"One"}, {"id":"two", "name":"Two"}]}),
        )],
    )?;
    let texture = source_texture("texture/swatch-normal")?;
    let container = encode(
        &fixture.normal,
        AssetKind::Texture,
        Texture::SCHEMA_VERSION,
        &[],
        texture.ktx2(),
    )?;
    let dependency = Dependency {
        kind: DependencyKind::Asset,
        id: fixture.normal.clone(),
        hash: Asset::decode(&container)?.hash,
    };
    let write_mesh = |id: &AssetId, dependency: &Dependency, wrong_transfer| -> Result<()> {
        let mut material = imported(ImportedAlphaMode::Opaque, Some(dependency.id.clone()));
        if wrong_transfer {
            material.base_color_texture = material.normal_texture.take();
            material.samplers = [None; 5];
        }
        let dependencies = std::slice::from_ref(dependency);
        let mesh = Mesh::new(vec![triangle(0.0, 1.0)])?.with_material_dependencies(
            MeshMaterials {
                primitive_materials: vec![Some(0)],
                materials: vec![material],
                textures: BTreeMap::new(),
            },
            dependencies,
        )?;
        fixture.write_asset(
            id,
            &encode(
                id,
                AssetKind::Mesh,
                mesh.schema_version(),
                dependencies,
                &mesh.encode_payload(),
            )?,
        )
    };
    let one = AssetId::parse("mesh/one")?;
    let two = AssetId::parse("mesh/two")?;
    let assign = |entity: &str, asset: &AssetId| EditCommand::SetEntityVisual {
        scene: "entity".into(),
        entity: entity.into(),
        visual: Some(EntityVisual::Mesh {
            asset: asset.clone(),
            material: None,
        }),
    };
    let mut session = EditSession::load(&fixture.directory)?;
    let before = session.manifest_json()?;
    let revision = session.revision();
    write_mesh(&one, &dependency, false)?;
    let missing = session.execute(assign("one", &one)).unwrap_err();
    assert!(format!("{missing:#}").contains("is missing"));
    fixture.write_asset(&fixture.normal, &container)?;
    write_mesh(&one, &dependency, true)?;
    let transfer = session.execute(assign("one", &one)).unwrap_err();
    assert!(format!("{transfer:#}").contains("must be sRGB"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    assert!(session.project().texture_assets().next().is_none());

    write_mesh(&one, &dependency, false)?;
    session.execute(assign("one", &one))?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    let mut stale = dependency.clone();
    stale.hash = [0; 32];
    write_mesh(&two, &stale, false)?;
    let existing = session.revision();
    let conflict = session.execute(assign("two", &two)).unwrap_err();
    assert!(format!("{conflict:#}").contains("stale dependency hash"));
    assert_eq!(session.revision(), existing);
    write_mesh(&two, &dependency, false)?;
    session.execute(assign("two", &two))?;
    assert_eq!(
        session.project().texture_assets().collect::<Vec<_>>(),
        [(&fixture.normal, &texture)]
    );
    fs::write(
        fixture.directory.join("project.json"),
        session.manifest_json()?,
    )?;

    let project = Project::load(&fixture.directory)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut textures = SceneTextureCache::default();
    let mut handles = TextureSlots::default();
    let mut uploads = Vec::new();
    scene.prepare_textures(&project, &mut textures, |source| {
        if let TextureSource::Cooked(id, loaded) = source {
            assert_eq!(loaded, &texture);
            uploads.push(id.clone());
        }
        Ok(handles.insert(()))
    })?;
    assert_eq!(uploads.as_slice(), std::slice::from_ref(&fixture.normal));
    let frame = scene.frame(&project, EXTENT, Duration::ZERO)?;
    frame.with_textures(&textures, None, |frame| {
        frame.validate()?;
        assert_eq!(frame.draws.len(), 1);
        assert_eq!(frame.draws[0].vertex_count, 6);
        assert!(matches!(
            frame.draws[0].texture,
            Some(DrawTexture::DetailedMaterial { .. })
        ));
        Ok(())
    })
}

fn source_texture(id: &str) -> Result<Texture> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
    CookedAssetDir::open(&directory)?.load_texture(&AssetId::parse(id)?)
}

struct Fixture {
    directory: PathBuf,
    mesh: AssetId,
    normal: AssetId,
}

impl Fixture {
    fn new() -> Result<Self> {
        static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

        let normal = source_texture("texture/swatch-normal")?;
        let normal_id = embedded_texture_id(normal.ktx2());
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "zeph-render-{}-{stamp}-{sequence}",
            std::process::id(),
        ));
        fs::create_dir(&directory)?;
        let fixture = Self {
            directory,
            mesh: AssetId::parse("mesh/import")?,
            normal: normal_id.clone(),
        };
        let mesh = Mesh::new(vec![
            triangle(1.0, 1.0),
            triangle(0.5, 1.0),
            triangle(0.0, -1.0),
            triangle(-1.0, 1.0),
        ])?
        .with_materials(MeshMaterials {
            primitive_materials: vec![Some(0), None, Some(1), Some(0)],
            materials: vec![
                imported(ImportedAlphaMode::Blend, None),
                imported(ImportedAlphaMode::Mask, Some(normal_id.clone())),
            ],
            textures: BTreeMap::from([(normal_id, normal)]),
        })?;
        fixture.asset(
            &fixture.mesh,
            AssetKind::Mesh,
            mesh.schema_version(),
            &mesh.encode_payload(),
        )?;
        Ok(fixture)
    }

    fn texture(&self, id: &AssetId, texture: &Texture) -> Result<()> {
        self.asset(
            id,
            AssetKind::Texture,
            Texture::SCHEMA_VERSION,
            texture.ktx2(),
        )
    }

    fn asset(&self, id: &AssetId, kind: AssetKind, version: u16, bytes: &[u8]) -> Result<()> {
        self.write_asset(id, &encode(id, kind, version, &[], bytes)?)
    }

    fn write_asset(&self, id: &AssetId, bytes: &[u8]) -> Result<()> {
        let path = self.directory.join("assets").join(id.relative_path());
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)?;
        Ok(())
    }

    fn manifest(&self, materials: Value, scenes: Vec<Value>) -> Result<()> {
        fs::write(
            self.directory.join("project.json"),
            serde_json::to_vec(&json!({
                "version":1, "title":"Test", "default_scene":"entity", "materials":materials, "scenes":scenes
            }))?,
        )?;
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn triangle(depth: f32, u: f32) -> MeshPrimitive {
    let vertices = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]
        .map(|[x, y]| MeshVertex {
            position: [x, y, depth],
            uv: [x * u, y],
            normal: [0.0, 0.0, 1.0],
            color: [0.5; 4],
        })
        .to_vec();
    MeshPrimitive {
        vertices,
        indices: vec![0, 1, 2],
        material: Default::default(),
        sidedness: Default::default(),
        uv_sets: None,
    }
}

fn imported(alpha_mode: ImportedAlphaMode, normal_texture: Option<AssetId>) -> ImportedMaterial {
    let normal_sampler = normal_texture.as_ref().map(|_| ImportedSampler {
        wrap_u: ImportedWrap::MirrorRepeat,
        wrap_v: ImportedWrap::Repeat,
        mag_filter: ImportedMagFilter::Linear,
        min_filter: ImportedMinFilter::Nearest,
    });
    ImportedMaterial {
        name: None,
        base_color: [0.5, 1.0, 0.25, 0.5],
        metallic: 0.3,
        roughness: 0.6,
        base_color_texture: None,
        metallic_roughness_texture: None,
        normal_texture,
        normal_scale: 0.75,
        occlusion_texture: None,
        occlusion_strength: 1.0,
        emissive: [0.0; 3],
        emissive_texture: None,
        alpha_mode,
        alpha_cutoff: 0.375,
        samplers: [None, None, normal_sampler, None, None],
    }
}
