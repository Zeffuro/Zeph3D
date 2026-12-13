use super::*;

use std::{ffi::OsString, io};

use tempfile::TempDir;
use zeph_asset::{Dependency, MeshMaterial, MeshPrimitive, MeshVertex, encode, load_script};

mod launch;
mod output_directory;
mod runtime_locations;
mod runtime_ui;
mod script_assets;
mod shared_textures;
mod sprite_image_sequences;
mod wasm_scripts;
mod workflow;

const PROJECT: &str = r#"{
    "version": 1,
    "title": "Export fixture",
    "default_scene": "beacon",
    "scenes": [
        {"id":"beacon","title":"Beacon","background":[0,0,0],
         "geometry":{"type":"mesh","asset":"mesh/beacon","spin_radians_per_second":0}},
        {"id":"repeat","title":"Repeat","background":[0,0,0],
         "geometry":{"type":"mesh","asset":"mesh/beacon","spin_radians_per_second":1}}
    ]
}"#;

const ENTITY_PROJECT: &str = r#"{
    "version": 1,
    "title": "Entity export fixture",
    "default_scene": "assembly",
    "scenes": [{
        "id": "assembly",
        "title": "Assembly",
        "background": [0, 0, 0],
        "geometry": {"type": "entities", "entities": [
            {"id":"first","name":"First","parent":"root","visual":{"type":"mesh","asset":"mesh/piece"}},
            {"id":"root","name":"Root","visual":{"type":"cube"}},
            {"id":"second","name":"Second","parent":"root","visual":{"type":"mesh","asset":"mesh/piece"}}
        ]}
    }]
}"#;

const AUDIO_PROJECT: &str = r#"{
    "version": 1,
    "title": "Audio fixture",
    "default_scene": "left-right",
    "scenes": [
        {"id":"left-right","title":"Left to right","background":[0,0,0],
         "geometry":{"type":"spatial_audio","asset":"audio/loop","center":[0,0,-1],"travel":1,"period_seconds":4,"gain":1}},
        {"id":"repeat","title":"Repeat","background":[0,0,0],
         "geometry":{"type":"spatial_audio","asset":"audio/loop","center":[0,0,-1],"travel":2,"period_seconds":2,"gain":1}}
    ]
}"#;
const WAVE: &[u8] = include_bytes!("../../../../projects/showcase/assets/audio/showcase-chime.wav");

const SCRIPT_PROJECT: &str = r#"{
    "version": 1,
    "title": "Script fixture",
    "default_scene": "scripted-motion",
    "scenes": [
        {"id":"scripted-motion","title":"Scripted motion","background":[0,0,0],
         "geometry":{"type":"scripted_motion","script":"script/formation"}},
        {"id":"repeat","title":"Repeat","background":[0,0,0],
         "geometry":{"type":"scripted_motion","script":"script/formation"}}
    ]
}"#;
const SCRIPT: &[u8] = include_bytes!("../../../../projects/showcase/assets/script/formation.luau");
const SCRIPT_FILE: &str = "assets/script/formation.luau";
const PLUGIN_PROJECT: &str = r#"{
    "version": 1,
    "title": "Plugin fixture",
    "default_scene": "plugin-motion",
    "scenes": [
        {"id":"plugin-motion","title":"Plugin motion","background":[0,0,0],
         "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}},
        {"id":"repeat","title":"Repeat","background":[0,0,0],
         "geometry":{"type":"plugin_motion","plugin":"plugin/shuttle"}}
    ]
}"#;
const PLUGIN_FILE: &str = "assets/plugin/shuttle.wasm";
const PLUGIN: &[u8] = include_bytes!("../../../../projects/showcase/assets/plugin/shuttle.wasm");

struct Fixture {
    root: TempDir,
    player: PathBuf,
    project: PathBuf,
    output: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let player = root.path().join("player input");
        let project = root.path().join("project input");
        let output = root.path().join("standalone output");
        fs::create_dir(&project)?;
        fs::write(project.join(MANIFEST), PROJECT)?;
        fs::write(&player, b"player bytes")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&player, fs::Permissions::from_mode(0o751))?;
        }
        Ok(Self {
            root,
            player,
            project,
            output,
        })
    }

    fn write_asset(&self, id: &str, bytes: &[u8]) -> Result<()> {
        let path = self
            .project
            .join(ASSETS)
            .join(AssetId::parse(id)?.relative_path());
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)?;
        Ok(())
    }

    fn pack(&self) -> Result<()> {
        pack(&self.player, &self.project, &self.output)
    }

    fn assert_absent(&self) -> Result<()> {
        assert_eq!(names(self.root.path())?, ["player input", "project input"]);
        Ok(())
    }
}

#[test]
fn entity_luau_exports_direct_and_prefab_source_references() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = br#"{
        "version":1,"title":"Script export","default_scene":"lab",
        "prefabs":{"idle":{
            "version":1,"entities":[{"id":"root","name":"Root","components":[
                {"type":"zeph/luau-script","version":1,"required":false,"fields":{"source":"script/unused-template"}}
            ]}]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"beacon","name":"Beacon","visual":{"type":"cube"},
                "components":[{"type":"zeph/luau-script","version":1,"required":false,"fields":{"source":"script/lift"}}]}]
        }}]}"#;
    fs::write(fixture.project.join(MANIFEST), manifest)?;
    let directory = fixture.project.join("assets/script");
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("lift.luau"), SCRIPT)?;
    let error = fixture.pack().unwrap_err();
    assert!(
        format!("{error:#}").contains("script/unused-template"),
        "{error:#}"
    );
    fixture.assert_absent()?;
    fs::write(directory.join("unused-template.luau"), SCRIPT)?;
    fixture.pack()?;
    assert_eq!(
        fs::read(fixture.output.join("assets/script/lift.luau"))?,
        SCRIPT
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/script/unused-template.luau"))?,
        SCRIPT
    );
    assert_eq!(
        Project::load(&fixture.output)?.script_asset_ids().count(),
        2
    );
    Ok(())
}

fn mesh(id: &str, dependencies: &[Dependency], width: f32) -> Result<Vec<u8>> {
    mesh_with_triangles(id, dependencies, width, 1)
}

fn mesh_with_triangles(
    id: &str,
    dependencies: &[Dependency],
    width: f32,
    triangles: usize,
) -> Result<Vec<u8>> {
    let vertices =
        [[0.0, 0.0, 0.0], [width, 0.0, 0.0], [0.0, 1.0, 0.0]].map(|position| MeshVertex {
            position,
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            color: [1.0; 4],
        });
    let mesh = Mesh::new(vec![MeshPrimitive {
        vertices: vertices.to_vec(),
        indices: [0, 1, 2].repeat(triangles),
        material: MeshMaterial::default(),
        sidedness: Default::default(),
        uv_sets: None,
    }])?;
    encode(
        &AssetId::parse(id)?,
        AssetKind::Mesh,
        Mesh::SCHEMA_VERSION,
        dependencies,
        &mesh.encode_payload(),
    )
}

fn dependency(bytes: &[u8], kind: DependencyKind) -> Result<Dependency> {
    let asset = Asset::decode(bytes)?;
    Ok(Dependency {
        kind,
        id: asset.id,
        hash: asset.hash,
    })
}

fn names(directory: &Path) -> Result<Vec<OsString>> {
    let mut names = fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

#[test]
fn split_scene_export_resolves_root_assets_and_flattens_the_dependency_closure() -> Result<()> {
    let fixture = Fixture::new()?;
    let shared = mesh("mesh/shared", &[], 1.0)?;
    let beacon = mesh(
        "mesh/beacon",
        &[dependency(&shared, DependencyKind::Asset)?],
        1.0,
    )?;
    fixture.write_asset("mesh/beacon", &beacon)?;
    fixture.write_asset("mesh/shared", &shared)?;
    let scenes = fixture.project.join("scenes/village");
    fs::create_dir_all(&scenes)?;
    fs::write(
        scenes.join("beacon.json"),
        br#"{"id":"beacon","title":"Beacon","background":[0,0,0],
        "geometry":{"type":"mesh","asset":"mesh/beacon","spin_radians_per_second":0}}"#,
    )?;
    let scene = scenes.join("repeat.json");
    let repeat = r#"{"id":"repeat","title":"Repeat","background":[0,0,0],
        "geometry":{"type":"mesh","asset":"mesh/beacon","spin_radians_per_second":1}}"#;
    fs::write(&scene, repeat)?;
    let manifest = br#"{"version":1,"title":"Split","default_scene":"beacon","scene_files":[
        {"id":"beacon","path":"scenes/village/beacon.json"},
        {"id":"repeat","path":"scenes/village/repeat.json"}]}"#;
    let index = fixture.project.join("split.json");
    fs::write(&index, manifest)?;
    let run = |mode| {
        execute(
            Request {
                project_root: &fixture.project,
                manifest,
                player: &fixture.player,
                mode,
            },
            |_| Ok(()),
        )
    };
    let before = run(Mode::Preflight)?;
    fs::write(scene, repeat.replace("Repeat", "Modified repeat"))?;
    let after = run(Mode::Export {
        output: &fixture.output,
        verify: false,
    })?;
    assert_ne!(after.manifest_hash, before.manifest_hash);
    assert_eq!(fs::read(&index)?, manifest);
    assert!(!fixture.output.join("scenes").exists());
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/beacon.zasset"))?,
        beacon
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/shared.zasset"))?,
        shared
    );
    let project = Project::load(&fixture.output)?;
    assert_eq!(project.scenes[1].id, "repeat");
    assert_eq!(project.scenes[1].title, "Modified repeat");
    Ok(())
}

#[test]
fn relocated_references_and_transitive_assets_export_by_declared_id() -> Result<()> {
    let fixture = Fixture::new()?;
    let shared = mesh("mesh/shared", &[], 1.0)?;
    let beacon = mesh(
        "mesh/beacon",
        &[dependency(&shared, DependencyKind::Asset)?],
        1.0,
    )?;
    let moved = fixture.project.join("assets/collection");
    fs::create_dir_all(&moved)?;
    fs::write(moved.join("Beacon Model.zasset"), &beacon)?;
    fs::write(moved.join("Transitive Asset.zasset"), &shared)?;
    fs::write(moved.join("Duplicate.zasset"), &shared)?;
    let error = fixture.pack().unwrap_err();
    assert!(
        format!("{error:#}").contains("multiple relocated cooked files declare ID mesh/shared")
    );
    fixture.assert_absent()?;
    fs::remove_file(moved.join("Duplicate.zasset"))?;
    Project::load(&fixture.project)?;
    fixture.pack()?;
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/beacon.zasset"))?,
        beacon
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/shared.zasset"))?,
        shared
    );
    assert!(!fixture.output.join("assets/collection").exists());
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, PROJECT.as_bytes());
    Ok(())
}

#[test]
fn exports_only_the_player_manifest_and_transitive_runtime_assets() -> Result<()> {
    let fixture = Fixture::new()?;
    let shared = mesh("mesh/shared", &[], 1.0)?;
    let shared_ref = dependency(&shared, DependencyKind::Asset)?;
    let helper = mesh("mesh/helper", std::slice::from_ref(&shared_ref), 1.0)?;
    let source = mesh("source/import", &[], 1.0)?;
    let beacon = mesh(
        "mesh/beacon",
        &[
            dependency(&helper, DependencyKind::Asset)?,
            shared_ref,
            dependency(&source, DependencyKind::Source)?,
        ],
        1.0,
    )?;
    for (id, bytes) in [
        ("mesh/beacon", beacon.as_slice()),
        ("mesh/helper", helper.as_slice()),
        ("mesh/shared", shared.as_slice()),
        ("source/import", source.as_slice()),
        (
            "mesh/unreferenced",
            mesh("mesh/unreferenced", &[], 1.0)?.as_slice(),
        ),
    ] {
        fixture.write_asset(id, bytes)?;
    }
    fs::create_dir(fixture.project.join(".dev_docs"))?;
    fs::write(fixture.project.join(".dev_docs/notes.md"), b"private notes")?;
    fs::create_dir(fixture.project.join("source"))?;
    fs::write(
        fixture.project.join("source/beacon.gltf"),
        b"original inputs",
    )?;
    fs::write(fixture.project.join("editor.json"), b"editor state")?;

    fixture.pack()?;

    let player_name = format!("zeph-player{}", std::env::consts::EXE_SUFFIX);
    assert_eq!(
        names(&fixture.output)?,
        [
            ".zeph-export-receipt.json",
            "Font Notices.txt",
            "assets",
            "project.json",
            &player_name
        ]
    );
    assert_eq!(names(&fixture.output.join(ASSETS))?, ["mesh"]);
    assert_eq!(
        names(&fixture.output.join("assets/mesh"))?,
        ["beacon.zasset", "helper.zasset", "shared.zasset"]
    );
    let player = fixture.output.join(player_name);
    assert_eq!(fs::read(&player)?, b"player bytes");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&player)?.permissions().mode() & 0o777, 0o751);
    }
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, PROJECT.as_bytes());
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/beacon.zasset"))?,
        beacon
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/helper.zasset"))?,
        helper
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/shared.zasset"))?,
        shared
    );
    assert_eq!(Project::load(&fixture.output)?.asset_ids().count(), 2);
    Ok(())
}

#[test]
fn exports_entity_meshes_and_checks_the_combined_expanded_vertex_limit() -> Result<()> {
    let fixture = Fixture::new()?;
    let id = "mesh/piece";
    let asset = mesh_with_triangles(id, &[], 1.0, 677)?;
    fixture.write_asset(id, &asset)?;
    let streamed = streamed_entity_project();
    fs::write(fixture.project.join(MANIFEST), streamed)?;
    let error = fixture.pack().unwrap_err();
    assert!(
        format!("{error:#}").contains("entity scene exceeds the vertex submission limit"),
        "{error:#}"
    );
    fixture.assert_absent()?;

    fs::write(fixture.project.join(MANIFEST), ENTITY_PROJECT)?;
    fixture.pack()?;
    assert_eq!(
        names(&fixture.output.join("assets/mesh"))?,
        ["piece.zasset"]
    );
    assert_eq!(
        fs::read(fixture.output.join("assets/mesh/piece.zasset"))?,
        asset
    );
    assert_eq!(
        fs::read(fixture.output.join(MANIFEST))?,
        ENTITY_PROJECT.as_bytes()
    );
    assert_eq!(
        Project::load(&fixture.output)?.scenes[0]
            .mesh_ids()
            .map(AssetId::as_str)
            .collect::<Vec<_>>(),
        [id, id]
    );
    Ok(())
}

fn streamed_entity_project() -> String {
    ENTITY_PROJECT.replacen(
        r#""type": "entities", "entities""#,
        r#""type": "entities", "particle_emitters": {"root":{"enabled":false}}, "entities""#,
        1,
    )
}

#[test]
fn exports_skins_referenced_only_by_a_prefab_and_its_override() -> Result<()> {
    let fixture = Fixture::new()?;
    let base = "anim/signal-arm";
    let textured = "anim/textured-signal-arm";
    fixture.write_asset(
        base,
        include_bytes!("../../../../projects/showcase/assets/anim/signal-arm.zasset"),
    )?;
    fixture.write_asset(
        textured,
        include_bytes!("../../../../projects/showcase/assets/anim/textured-signal-arm.zasset"),
    )?;
    let manifest = r#"{
        "version": 1,
        "title": "Skinned prefabs",
        "default_scene": "workshop",
        "prefabs": {"arm": {"version": 1, "entities": [
            {"id": "rig", "name": "Rig", "visual": {"type": "skinned", "asset": "anim/signal-arm"}}
        ]}},
        "scenes": [{
            "id": "workshop",
            "title": "Workshop",
            "background": [0.0, 0.0, 0.0],
            "geometry": {
                "type": "entities",
                "entities": [{"id": "display", "name": "Display"}],
                "prefab_instances": [{
                    "anchor": "display",
                    "prefab": "arm",
                    "overrides": {"rig": {"visual": {
                        "type": "skinned", "asset": "anim/textured-signal-arm",
                        "playback": {"speed": 0.5, "looping": false}
                    }}}
                }]
            }
        }]
    }"#;
    fs::write(fixture.project.join(MANIFEST), manifest)?;
    fixture.pack()?;
    assert_eq!(
        names(&fixture.output.join("assets/anim"))?,
        ["signal-arm.zasset", "textured-signal-arm.zasset"]
    );
    let project = Project::load(&fixture.output)?;
    let base = AssetId::parse(base)?;
    let textured = AssetId::parse(textured)?;
    let base_skin = project
        .animation_asset(&base)
        .context("missing prefab skin")?;
    let textured_skin = project
        .animation_asset(&textured)
        .context("missing override skin")?;
    assert_ne!(base_skin, textured_skin);
    let materials = textured_skin
        .surfaces()
        .unwrap()
        .materials
        .as_ref()
        .unwrap();
    assert!(!materials.textures.is_empty());
    for (id, texture) in &materials.textures {
        assert!(project.texture_assets().any(|entry| entry == (id, texture)));
    }
    let scene = project.scenes[0].entities().unwrap();
    let resolved = &scene
        .entities
        .iter()
        .find(|row| row.id != "display")
        .unwrap()
        .visual;
    assert_eq!(
        resolved,
        &Some(zeph_render::EntityVisual::Skinned {
            asset: textured,
            playback: zeph_render::AnimationPlayback {
                speed: 0.5,
                looping: false,
                ..Default::default()
            },
            markers: Vec::new(),
        })
    );
    Ok(())
}

#[test]
fn missing_stale_and_wrong_id_dependencies_leave_no_package_or_staging_files() -> Result<()> {
    for (replacement, expected_error) in [
        (None, "cooked asset mesh/dependency is missing"),
        (
            Some(mesh("mesh/dependency", &[], 2.0)?),
            "has a stale dependency hash",
        ),
        (
            Some(mesh("mesh/wrong", &[], 1.0)?),
            "declares a different ID",
        ),
    ] {
        let fixture = Fixture::new()?;
        let expected = mesh("mesh/dependency", &[], 1.0)?;
        let reference = dependency(&expected, DependencyKind::Asset)?;
        fixture.write_asset("mesh/beacon", &mesh("mesh/beacon", &[reference], 1.0)?)?;
        if let Some(replacement) = replacement {
            fixture.write_asset("mesh/dependency", &replacement)?;
        }
        let error = fixture.pack().unwrap_err();
        assert!(format!("{error:#}").contains(expected_error), "{error:#}");
        fixture.assert_absent()?;
    }
    Ok(())
}

#[test]
fn repeated_dependency_hashes_are_checked_even_after_the_asset_is_staged() -> Result<()> {
    let fixture = Fixture::new()?;
    let shared = mesh("mesh/shared", &[], 1.0)?;
    let mut shared_ref = dependency(&shared, DependencyKind::Asset)?;
    let support = mesh("mesh/support", std::slice::from_ref(&shared_ref), 1.0)?;
    shared_ref.hash[0] ^= 1;
    let beacon = mesh(
        "mesh/beacon",
        &[shared_ref, dependency(&support, DependencyKind::Asset)?],
        1.0,
    )?;
    fixture.write_asset("mesh/beacon", &beacon)?;
    fixture.write_asset("mesh/shared", &shared)?;
    fixture.write_asset("mesh/support", &support)?;

    let error = fixture.pack().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("asset mesh/shared has a stale dependency hash")
    );
    fixture.assert_absent()?;
    Ok(())
}

#[test]
fn exports_each_referenced_audio_stream_once_using_its_actual_extension() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), AUDIO_PROJECT)?;
    let directory = fixture.project.join("assets/audio");
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("loop.wav"), WAVE)?;
    fs::write(directory.join("loop.zasset"), b"unreferenced data")?;
    fs::write(directory.join("unreferenced.wav"), WAVE)?;

    fixture.pack()?;

    let directory = fixture.output.join("assets/audio");
    assert_eq!(names(&directory)?, ["loop.wav"]);
    assert_eq!(fs::read(directory.join("loop.wav"))?, WAVE);
    let project = Project::load(&fixture.output)?;
    let ids = project.audio_asset_ids().collect::<Vec<_>>();
    assert_eq!(ids.len(), 1);
    assert_eq!(
        project.audio_path(ids[0]),
        Some(directory.join("loop.wav").canonicalize()?.as_path())
    );
    Ok(())
}

#[test]
fn invalid_streamed_audio_leaves_no_package_or_staging_files() -> Result<()> {
    for (audio, message) in [
        (None, "find project file"),
        (Some(&WAVE[..44]), "WAV RIFF length"),
    ] {
        let fixture = Fixture::new()?;
        fs::write(fixture.project.join(MANIFEST), AUDIO_PROJECT)?;
        if let Some(audio) = audio {
            let directory = fixture.project.join("assets/audio");
            fs::create_dir_all(&directory)?;
            fs::write(directory.join("loop.wav"), audio)?;
        }
        let error = fixture.pack().unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        fixture.assert_absent()?;
    }
    Ok(())
}

#[test]
fn exports_each_referenced_script_once_using_its_actual_extension() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), SCRIPT_PROJECT)?;
    let directory = fixture.project.join("assets/script");
    fs::create_dir_all(&directory)?;
    fs::write(fixture.project.join(SCRIPT_FILE), SCRIPT)?;
    fs::write(directory.join("formation.zasset"), b"unreferenced data")?;
    fs::write(directory.join("unreferenced.luau"), SCRIPT)?;

    fixture.pack()?;

    assert_eq!(
        names(&fixture.output.join("assets/script"))?,
        ["formation.luau"]
    );
    assert_eq!(fs::read(fixture.output.join(SCRIPT_FILE))?, SCRIPT);
    assert_eq!(
        Project::load(&fixture.output)?.script_asset_ids().count(),
        1
    );
    fs::write(
        fixture.project.join(SCRIPT_FILE),
        b"return function() return {} end",
    )?;
    assert!(
        fixture
            .pack()
            .unwrap_err()
            .to_string()
            .contains("already exists")
    );
    assert_eq!(fs::read(fixture.output.join(SCRIPT_FILE))?, SCRIPT);
    Ok(())
}

#[test]
fn invalid_script_sources_leave_no_package_or_staging_files() -> Result<()> {
    let oversized = vec![b' '; 64 * 1024 + 1];
    for (script, message) in [
        (None, "find script asset"),
        (Some(&[0xff][..]), "not valid UTF-8"),
        (Some(&b"return\0"[..]), "contains a NUL byte"),
        (Some(oversized.as_slice()), "exceeds the asset size limit"),
    ] {
        let fixture = Fixture::new()?;
        fs::write(fixture.project.join(MANIFEST), SCRIPT_PROJECT)?;
        if let Some(script) = script {
            fs::create_dir_all(fixture.project.join("assets/script"))?;
            fs::write(fixture.project.join(SCRIPT_FILE), script)?;
        }
        let error = fixture.pack().unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        fixture.assert_absent()?;
    }
    Ok(())
}

#[test]
fn script_accepts_the_exact_size_limit_and_checks_the_namespace() -> Result<()> {
    let fixture = Fixture::new()?;
    let expected = format!("-- {}", " ".repeat(64 * 1024 - 3));
    fs::create_dir_all(fixture.project.join("assets/script"))?;
    fs::write(fixture.project.join(SCRIPT_FILE), &expected)?;
    let source = load_script(&fixture.project, &AssetId::parse("script/formation")?)?;
    assert_eq!(source, expected);
    let error = load_script(&fixture.project, &AssetId::parse("mesh/formation")?).unwrap_err();
    assert!(error.to_string().contains("must start with script/"));
    Ok(())
}

#[test]
fn exports_each_plugin_once_without_its_source() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PLUGIN_PROJECT)?;
    fs::create_dir_all(fixture.project.join("assets/plugin"))?;
    fs::write(fixture.project.join(PLUGIN_FILE), PLUGIN)?;
    fs::create_dir(fixture.project.join("source"))?;
    fs::write(fixture.project.join("source/shuttle.wat"), b"(module)")?;

    fixture.pack()?;
    assert_eq!(
        names(&fixture.output.join("assets/plugin"))?,
        ["shuttle.wasm"]
    );
    assert_eq!(fs::read(fixture.output.join(PLUGIN_FILE))?, PLUGIN);
    assert!(!fixture.output.join("source").exists());
    Ok(())
}

#[test]
fn bad_plugin_files_leave_no_package_or_staging_files() -> Result<()> {
    let mut oversized = PLUGIN.to_vec();
    oversized.resize(zeph_asset::MAX_WASM_PLUGIN_BYTES + 1, 0);
    for (bytes, diagnostic) in [
        (None, "find Wasm plugin asset"),
        (Some(&b"(module)"[..]), "invalid core Wasm header"),
        (Some(oversized.as_slice()), "exceeds the asset size limit"),
    ] {
        let fixture = Fixture::new()?;
        fs::write(fixture.project.join(MANIFEST), PLUGIN_PROJECT)?;
        if let Some(bytes) = bytes {
            fs::create_dir_all(fixture.project.join("assets/plugin"))?;
            fs::write(fixture.project.join(PLUGIN_FILE), bytes)?;
        }
        let error = fixture.pack().unwrap_err();
        assert!(format!("{error:#}").contains(diagnostic), "{error:#}");
        fixture.assert_absent()?;
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn plugin_links_outside_the_selected_project_are_rejected() -> Result<()> {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PLUGIN_PROJECT)?;
    let outside = tempfile::tempdir()?;
    let source = outside.path().join("shuttle.wasm");
    fs::write(&source, PLUGIN)?;
    fs::create_dir_all(fixture.project.join("assets/plugin"))?;
    symlink(source, fixture.project.join(PLUGIN_FILE))?;

    let error = fixture.pack().unwrap_err();
    assert!(error.to_string().contains("resolves to a different path"));
    fixture.assert_absent()?;
    Ok(())
}

#[test]
fn preexisting_and_late_colliding_output_directories_are_preserved() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir(&fixture.output)?;
    fs::write(fixture.output.join("existing"), b"keep")?;
    let error = fixture.pack().unwrap_err();
    assert!(error.to_string().contains("already exists"));
    assert_eq!(fs::read(fixture.output.join("existing"))?, b"keep");

    let stage = tempfile::tempdir_in(fixture.root.path())?;
    fs::write(stage.path().join("new"), b"package bytes")?;
    let late = fixture.root.path().join("empty collision");
    fs::create_dir(&late)?;
    assert!(install(stage.path(), &late).is_err());
    assert!(names(&late)?.is_empty());
    assert_eq!(fs::read(stage.path().join("new"))?, b"package bytes");
    Ok(())
}

#[cfg(unix)]
#[test]
fn asset_links_outside_the_selected_project_are_rejected() -> Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new()?;
    let outside = tempfile::tempdir()?;
    fs::create_dir(outside.path().join("mesh"))?;
    fs::write(
        outside.path().join("mesh/beacon.zasset"),
        mesh("mesh/beacon", &[], 1.0)?,
    )?;
    symlink(outside.path(), fixture.project.join(ASSETS))?;

    let error = fixture.pack().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("must be an ordinary cooked asset directory")
    );
    fixture.assert_absent()?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn audio_links_outside_the_selected_project_are_rejected() -> Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), AUDIO_PROJECT)?;
    let outside = tempfile::tempdir()?;
    let source = outside.path().join("loop.wav");
    fs::write(&source, WAVE)?;
    let directory = fixture.project.join("assets/audio");
    fs::create_dir_all(&directory)?;
    symlink(source, directory.join("loop.wav"))?;

    let error = fixture.pack().unwrap_err();
    assert!(error.to_string().contains("resolves to a different path"));
    let error = Project::load(&fixture.project).unwrap_err();
    assert!(format!("{error:#}").contains("resolves to a different path"));
    fixture.assert_absent()?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn script_links_outside_the_selected_project_are_rejected() -> Result<()> {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), SCRIPT_PROJECT)?;
    let outside = tempfile::tempdir()?;
    let source = outside.path().join("formation.luau");
    fs::write(&source, SCRIPT)?;
    fs::create_dir_all(fixture.project.join("assets/script"))?;
    symlink(source, fixture.project.join(SCRIPT_FILE))?;

    let error = fixture.pack().unwrap_err();
    assert!(error.to_string().contains("resolves to a different path"));
    fixture.assert_absent()?;
    Ok(())
}
