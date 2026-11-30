use std::{fs, path::Path};

use serde_json::{Value, json};
use zeph_asset::{
    Asset, Dependency, DependencyKind, FontAsset, ImportedAlphaMode, ImportedMaterial, encode,
};

use crate::{
    AnimationPlayback, PROJECT_MANIFEST, SpriteAlphaMode, WorldSprite, editing::EditCommand,
};

use super::*;

const MESH: &str = "mesh/first";
const FOLLOWING_MESH: &str = "mesh/second";
const ANIMATION: &str = "anim/refresh";
const TEXTURE: &str = "texture/refresh";
const ENVIRONMENT: &str = "environment/refresh";
const FONT: &str = "font/refresh";

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Result<Self> {
        let fixture = Self(tempfile::tempdir()?);
        fixture.copy("mesh/beacon", MESH)?;
        fixture.copy("mesh/beacon", FOLLOWING_MESH)?;
        fixture.copy("anim/signal-arm", ANIMATION)?;
        fixture.copy("texture/checker", TEXTURE)?;
        Ok(fixture)
    }

    fn assets(&self) -> PathBuf {
        self.0.path().join("assets")
    }

    fn write(&self, id: &AssetId, bytes: Vec<u8>) -> Result<()> {
        let path = self.assets().join(id.relative_path());
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)?;
        Ok(())
    }

    fn copy(&self, source: &str, id: &str) -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
        let bytes = fs::read(root.join(AssetId::parse(source)?.relative_path()))?;
        let asset = Asset::decode(&bytes)?;
        let id = AssetId::parse(id)?;
        self.write(
            &id,
            encode(
                &id,
                asset.kind,
                asset.schema_version,
                &asset.dependencies,
                asset.payload,
            )?,
        )
    }

    fn sky(&self, red: u8) -> Result<()> {
        let id = AssetId::parse(ENVIRONMENT)?;
        let pixel = [red, 0x38, 0, 0, 0, 0, 0, 0x3c];
        let sky = EnvironmentMap::from_mips(2, vec![pixel.repeat(2), pixel.to_vec()])?;
        self.write(
            &id,
            encode(&id, AssetKind::Environment, 1, &[], &sky.payload())?,
        )
    }

    fn font(&self, pixel: u8) -> Result<()> {
        let id = AssetId::parse(FONT)?;
        let source = include_bytes!("../../../../zeph-text/fonts/Ubuntu-Light.ttf");
        let dimensions = zeph_text::Typeface::from_bytes(source.to_vec())?.dimensions();
        let atlas = one_mip_atlas(dimensions, pixel);
        self.write(&id, FontAsset::encode(&id, &[], source, &atlas)?)
    }

    fn session(&self, scenes: Vec<Value>, overrides: Value) -> Result<EditSession> {
        let manifest = json!({
            "version": 1,
            "title": "Refresh",
            "default_scene": scenes.first().unwrap()["id"],
            "scenes": scenes,
            "runtime_ui_overrides": overrides,
        });
        let path = self.0.path().join(PROJECT_MANIFEST);
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        EditSession::load_manifest(&path)
    }

    fn load(&self, ids: &[&str]) -> Result<PreparedCookedRefresh> {
        let ids = ids
            .iter()
            .copied()
            .map(AssetId::parse)
            .collect::<Result<Vec<_>>>()?;
        PreparedCookedRefresh::load(&self.assets(), ids)
    }
}

fn one_mip_atlas([width, height]: [u32; 2], color: u8) -> Vec<u8> {
    let template = include_bytes!("../../../../zeph-asset/tests/fixtures/odd-rgba.ktx2");
    let dfd = u32::from_le_bytes(template[48..52].try_into().unwrap()) as usize;
    let dfd_len = u32::from_le_bytes(template[52..56].try_into().unwrap()) as usize;
    let mut atlas = template[..80].to_vec();
    for (offset, value) in [
        (20, width),
        (24, height),
        (40, 1),
        (48, 104),
        (56, 0),
        (60, 0),
    ] {
        atlas[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let data_offset = (104 + dfd_len).next_multiple_of(8);
    let length = u64::from(width) * u64::from(height) * 4;
    for field in [data_offset as u64, length, length] {
        atlas.extend(field.to_le_bytes());
    }
    atlas.extend_from_slice(&template[dfd..dfd + dfd_len]);
    atlas.resize(data_offset, 0);
    atlas.resize(data_offset + length as usize, color);
    atlas
}

fn scene(id: &str, geometry: Value) -> Value {
    json!({"id":id, "title":id, "background":[0,0,0], "geometry":geometry})
}

fn mesh_scene(id: &str, asset: &str) -> Value {
    scene(
        id,
        json!({"type":"mesh", "asset":asset, "spin_radians_per_second":0}),
    )
}

#[test]
fn cooked_refresh_updates_resident_kinds_and_preserves_dirty_history() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.sky(0)?;
    fixture.font(0)?;
    fixture.copy("texture/shaped-ui-font", "texture/shaped-ui-font")?;
    let mut ui = scene("ui", json!({"type":"input_workshop"}));
    ui["runtime_ui"] =
        json!({"document":"ui/demo", "font":"texture/shaped-ui-font", "shaped_font":true});
    let mut entity = scene("entities", json!({"type":"entities", "entities":[]}));
    entity["hdr"] = json!({"environment_map":ENVIRONMENT});
    let mut session = fixture.session(
        vec![
            mesh_scene("a", MESH),
            mesh_scene("b", FOLLOWING_MESH),
            scene("texture", json!({"type":"textured_quad", "asset":TEXTURE})),
            entity,
            ui,
        ],
        json!({"ui/demo":{"schema_version":3, "nodes":[
            {"id":1, "layer":"hud", "typeface":FONT, "text":"Refresh", "kind":{"type":"shaped_label"}}
        ]}}),
    )?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Unsaved title".into(),
    })?;
    session.execute(EditCommand::CreateSkinnedScene {
        id: "rig".into(),
        title: "Rig".into(),
        asset: AssetId::parse(ANIMATION)?,
        playback: AnimationPlayback::default(),
    })?;
    let old_skin = Arc::clone(
        session
            .project
            .shared_animation_asset(&AssetId::parse(ANIMATION)?)
            .unwrap(),
    );
    session.execute(EditCommand::Undo {})?;
    let old_manifest = session.manifest_json()?;
    let revision = session.revision();
    let saved_revision = session.saved_revision();

    fixture.copy("mesh/lod-panel", MESH)?;
    fixture.copy("anim/gltf-signal-arm", ANIMATION)?;
    fixture.copy("texture/signal-ring", TEXTURE)?;
    fixture.sky(1)?;
    fixture.font(127)?;
    let prepared = fixture.load(&[MESH, ANIMATION, TEXTURE, ENVIRONMENT, FONT])?;
    let new_skin = Arc::clone(&prepared.animations[&AssetId::parse(ANIMATION)?]);
    assert!(session.apply_cooked_refresh(prepared)?);
    assert_eq!(session.manifest_json()?, old_manifest);
    assert_eq!(session.revision(), revision);
    assert_eq!(session.saved_revision(), saved_revision);
    assert_eq!(
        session.undo_history().collect::<Vec<_>>(),
        ["Rename project"]
    );
    assert_eq!(
        session.redo_history().collect::<Vec<_>>(),
        ["Create animation scene"]
    );
    assert!(session.is_dirty());

    let project = session.project();
    let first = project.mesh_ids[&AssetId::parse(MESH)?];
    let second = project.mesh_ids[&AssetId::parse(FOLLOWING_MESH)?];
    assert!(second > first + 1);
    assert!(
        project.mesh_lods[first as usize]
            .meshes()
            .eq(first + 1..second)
    );
    let assets = CookedAssetDir::open(&fixture.assets())?;
    assert_eq!(
        project.meshes[second as usize],
        assets.load_mesh(&AssetId::parse(FOLLOWING_MESH)?)?
    );
    assert_eq!(
        project.textures[&AssetId::parse(TEXTURE)?],
        assets.load_texture(&AssetId::parse(TEXTURE)?)?
    );
    let sky = AssetId::parse(ENVIRONMENT)?;
    assert_eq!(*project.environments[&sky], assets.load_environment(&sky)?);
    assert_eq!(
        project.ui_typefaces[&AssetId::parse(FONT)?]
            .atlas
            .transcode(false)?
            .mips[0][0],
        127
    );

    session.execute(EditCommand::Redo {})?;
    let loaded = session
        .project
        .shared_animation_asset(&AssetId::parse(ANIMATION)?)
        .unwrap();
    assert!(Arc::ptr_eq(loaded, &new_skin));
    assert!(!Arc::ptr_eq(loaded, &old_skin));
    assert!(!session.apply_cooked_refresh(fixture.load(&[
        MESH,
        ANIMATION,
        TEXTURE,
        ENVIRONMENT,
        FONT
    ])?)?);
    Ok(())
}

#[test]
fn incompatible_cooked_refresh_restores_caches_and_both_history_branches() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut session = fixture.session(
        vec![
            mesh_scene("a", MESH),
            scene("hybrid", json!({
                "type":"hybrid", "mesh":FOLLOWING_MESH, "texture":TEXTURE, "spin_radians_per_second":0,
                "sprites":[{"position":[0,0,0], "size":[1,1]}],
            })),
        ],
        json!({}),
    )?;
    session.execute(EditCommand::SetHybridSprite {
        scene: "hybrid".into(),
        index: 0,
        sprite: WorldSprite {
            position: [0.0; 3],
            size: [1.0; 2],
            tint: [1.0; 4],
            alpha_mode: SpriteAlphaMode::Blend,
        },
    })?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Redo title".into(),
    })?;
    session.execute(EditCommand::Undo {})?;
    let manifest = session.manifest_json()?;
    let revision = session.revision();
    let mesh = AssetId::parse(MESH)?;
    let texture = AssetId::parse(TEXTURE)?;
    let assets = CookedAssetDir::open(&fixture.assets())?;
    let old_mesh = assets.load_mesh(&mesh)?;
    let old_texture = assets.load_texture(&texture)?;

    fixture.copy("mesh/lod-panel", MESH)?;
    fixture.copy("texture/signal-ring", TEXTURE)?;
    let error = session
        .apply_cooked_refresh(fixture.load(&[MESH, TEXTURE])?)
        .unwrap_err();
    assert!(format!("{error:#}").contains("undo entry \"Edit world sprite\""));
    assert_eq!(session.manifest_json()?, manifest);
    assert_eq!(session.revision(), revision);
    assert_eq!(
        session.project.meshes[session.project.mesh_ids[&mesh] as usize],
        old_mesh
    );
    assert_eq!(session.project.textures[&texture], old_texture);
    assert_eq!(
        session.project.mesh_ids[&AssetId::parse(FOLLOWING_MESH)?],
        1
    );
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project.title, "Redo title");
    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Undo {})?;
    assert!(session.project.scenes.iter().any(|scene| {
        matches!(&scene.geometry, Geometry::Hybrid(hybrid) if hybrid.sprites[0].alpha_mode == SpriteAlphaMode::Opaque && hybrid.pick_texture.as_ref().is_some_and(|sprite| sprite.opaque))
    }));
    Ok(())
}

#[test]
fn cooked_refresh_checks_redo_before_rebinding_a_live_hybrid_texture() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut session = fixture.session(
        vec![scene(
            "hybrid",
            json!({
                "type":"hybrid", "mesh":MESH, "texture":TEXTURE, "spin_radians_per_second":0,
                "sprites":[{"position":[0,0,0], "size":[1,1], "alpha_mode":"blend"}],
            }),
        )],
        json!({}),
    )?;
    session.execute(EditCommand::SetHybridSprite {
        scene: "hybrid".into(),
        index: 0,
        sprite: WorldSprite {
            position: [0.0; 3],
            size: [1.0; 2],
            tint: [1.0; 4],
            alpha_mode: SpriteAlphaMode::Opaque,
        },
    })?;
    session.execute(EditCommand::Undo {})?;
    let manifest = session.manifest_json()?;
    fixture.copy("texture/signal-ring", TEXTURE)?;
    let error = session
        .apply_cooked_refresh(fixture.load(&[TEXTURE])?)
        .unwrap_err();
    assert!(format!("{error:#}").contains("redo entry \"Edit world sprite\""));
    assert_eq!(session.manifest_json()?, manifest);
    session.execute(EditCommand::Redo {})?;
    assert!(
        matches!(&session.project.scenes[0].geometry, Geometry::Hybrid(hybrid)
        if hybrid.sprites[0].alpha_mode == SpriteAlphaMode::Opaque
        && hybrid.pick_texture.as_ref().is_some_and(|sprite| sprite.opaque))
    );
    Ok(())
}

#[test]
fn cooked_refresh_retires_shared_textures_after_their_last_resident_mesh() -> Result<()> {
    let fixture = Fixture::new()?;
    let assets = CookedAssetDir::open(&fixture.assets())?;
    let texture = assets.load_texture(&AssetId::parse(TEXTURE)?)?;
    let texture_id = embedded_texture_id(texture.ktx2());
    let bytes = encode(
        &texture_id,
        AssetKind::Texture,
        Texture::SCHEMA_VERSION,
        &[],
        texture.ktx2(),
    )?;
    let dependency = Dependency {
        kind: DependencyKind::Asset,
        id: texture_id.clone(),
        hash: Asset::decode(&bytes)?.hash,
    };
    fixture.write(&texture_id, bytes)?;
    let dependencies = std::slice::from_ref(&dependency);
    for id in [MESH, FOLLOWING_MESH] {
        let id = AssetId::parse(id)?;
        let mesh = assets.load_mesh(&id)?;
        let data = MeshMaterials {
            primitive_materials: vec![Some(0); mesh.primitives().len()],
            materials: vec![ImportedMaterial {
                name: None,
                base_color: [1.0; 4],
                metallic: 0.0,
                roughness: 1.0,
                base_color_texture: Some(texture_id.clone()),
                metallic_roughness_texture: None,
                normal_texture: None,
                normal_scale: 1.0,
                occlusion_texture: None,
                occlusion_strength: 1.0,
                emissive: [0.0; 3],
                emissive_texture: None,
                alpha_mode: ImportedAlphaMode::Opaque,
                alpha_cutoff: 0.5,
                samplers: [None; 5],
            }],
            textures: BTreeMap::new(),
        };
        let mesh = mesh.with_material_dependencies(data, dependencies)?;
        fixture.write(
            &id,
            encode(
                &id,
                AssetKind::Mesh,
                mesh.schema_version(),
                dependencies,
                &mesh.encode_payload(),
            )?,
        )?;
    }
    let mut session = fixture.session(
        vec![
            mesh_scene("a", MESH),
            scene(
                "b",
                json!({"type":"entities", "entities":[{"id":"target", "name":"Target"}]}),
            ),
        ],
        json!({}),
    )?;
    session.execute(EditCommand::SetEntityVisual {
        scene: "b".into(),
        entity: "target".into(),
        visual: Some(crate::EntityVisual::Mesh {
            asset: AssetId::parse(FOLLOWING_MESH)?,
            material: None,
        }),
    })?;
    session.execute(EditCommand::Undo {})?;
    assert!(
        !session
            .project
            .cooked_asset_ids()
            .any(|id| id.as_str() == FOLLOWING_MESH)
    );

    fixture.copy("mesh/beacon", MESH)?;
    assert!(session.apply_cooked_refresh(fixture.load(&[MESH])?)?);
    assert_eq!(session.project.textures[&texture_id], texture);
    assert_eq!(
        session.project.shared_texture_hashes[&texture_id],
        dependency.hash
    );

    fixture.copy("mesh/beacon", FOLLOWING_MESH)?;
    assert!(session.apply_cooked_refresh(fixture.load(&[FOLLOWING_MESH])?)?);
    assert!(!session.project.textures.contains_key(&texture_id));
    assert!(
        !session
            .project
            .shared_texture_hashes
            .contains_key(&texture_id)
    );
    session.execute(EditCommand::Redo {})?;
    assert!(
        session
            .project
            .cooked_asset_ids()
            .any(|id| id.as_str() == FOLLOWING_MESH)
    );
    Ok(())
}
