use super::{asset_fixture, inspect, put, settle, settle_using, wait_for_job_progress};
use crate::editor::assets::{
    AssetBrowser, BrowserKind, ImportDestination, ImportPlacement, IntakeDisposition,
    ReimportRequest, browse::Area, intake, jobs::JobProgress, source, texture_policy::Encoding,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use eframe::egui;
use serde_json::{Value, json};
use tempfile::tempdir;
use zeph_asset::{Asset, AssetId, AssetKind, CookedAssetDir, Mesh, Texture, TextureEncoding};
use zeph_ui::{Layer, Layout};

const SWATCH: &[u8] =
    include_bytes!("../../../../../../projects/showcase/source/material-swatch.gltf");
const BUFFER: &[u8] =
    include_bytes!("../../../../../../projects/showcase/source/material-swatch.bin");
const PAINT: &[u8] =
    include_bytes!("../../../../../../projects/showcase/source/swatch-base-color.png");

#[test]
fn asset_intake_routes_file_drops_to_assets_only() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let path = put(external.path(), "notes.txt", b"unrelated file")?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    let context = egui::Context::default();
    let draw = |browser: &mut AssetBrowser, point: Option<egui::Pos2>| {
        let _ = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 320.0),
                )),
                events: point.into_iter().map(egui::Event::PointerMoved).collect(),
                dropped_files: point
                    .into_iter()
                    .map(|_| egui::DroppedFile {
                        path: Some(path.clone()),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            },
            |ui| {
                egui::Panel::left("assets")
                    .exact_size(220.0)
                    .show(ui, |ui| browser.show(ui));
                egui::CentralPanel::default().show(ui, |_| {});
            },
        );
    };
    draw(&mut browser, None);
    draw(&mut browser, Some(egui::pos2(350.0, 100.0)));
    assert!(!browser.is_busy());
    draw(&mut browser, Some(egui::pos2(100.0, 100.0)));
    assert!(browser.is_busy());
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["state"], "intake");
    assert_eq!(data["outcome"]["message"]["imported"], json!([]));
    let error = data["outcome"]["message"]["errors"][0].as_str().unwrap();
    assert!(
        error.contains("notes.txt") && error.contains("glTF"),
        "{error}"
    );
    assert!(!root.path().join("source").exists());
    assert!(!root.path().join("assets").exists());
    Ok(())
}

#[test]
fn asset_intake_rejects_bad_gl_tf_dependency_paths_before_publishing() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    for (uri, diagnostic) in [
        (
            "../outside.bin",
            "relative file inside the source directory",
        ),
        ("buffers/malformed%Q0.bin", "Malformed percent escape"),
        ("buffers/missing.bin", "glTF buffer-0"),
    ] {
        let mut document: Value = serde_json::from_slice(SWATCH)?;
        document["buffers"][0]["uri"] = json!(uri);
        let path = put(
            external.path(),
            "panel.gltf",
            &serde_json::to_vec(&document)?,
        )?;
        browser.start_intake(vec![path], None)?;
        settle(&mut browser);
        let data = inspect(&browser);
        assert_eq!(data["outcome"]["message"]["imported"], json!([]));
        let error = data["outcome"]["message"]["errors"][0].as_str().unwrap();
        assert!(error.contains(diagnostic), "{data:#}");
        assert!(!root.path().join("source").exists());
        assert!(!root.path().join("assets").exists());
    }
    Ok(())
}

#[test]
fn failed_viewport_intake_reports_once_without_a_placement() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let path = put(external.path(), "invalid.glb", b"not a GLB")?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.start_placement_intake(
        path,
        ImportPlacement {
            document: root.path().join("project.json"),
            scene: "main".into(),
            revision: 0,
            wayland_generation: None,
            destination: ImportDestination::Model {
                point: [1.0, 2.0, 3.0],
                on_ground: false,
            },
        },
    )?;
    assert!(browser.placing_import());
    settle(&mut browser);
    assert!(
        matches!(browser.take_imported_placement(), Some(Err(error)) if error.contains("invalid.glb"))
    );
    assert!(browser.take_imported_placement().is_none());
    assert!(!root.path().join("assets").exists());
    Ok(())
}

#[test]
fn image_placement_intake_rejects_model_sources_and_reports_missing_textures_once() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    let document = AssetId::parse("ui/hud")?;
    let target = || ImportPlacement {
        document: root.path().join("project.json"),
        scene: "main".into(),
        revision: 0,
        wayland_generation: None,
        destination: ImportDestination::UiImage {
            document: document.clone(),
            layer: Layer::Hud,
            layout: Layout::default(),
        },
    };
    let path = put(external.path(), "model.gltf", SWATCH)?;
    let error = browser.start_placement_intake(path, target()).unwrap_err();
    assert!(error.to_string().contains("PNG, JPEG or KTX2"));
    assert!(!browser.is_busy());
    assert!(browser.take_imported_placement().is_none());

    browser.start_placement_intake(external.path().join("missing.jpeg"), target())?;
    assert!(browser.placing_image_import() && !browser.placing_import());
    settle(&mut browser);
    assert!(
        matches!(browser.take_imported_placement(), Some(Err(error)) if error.contains("missing.jpeg"))
    );
    assert!(browser.take_imported_placement().is_none());
    assert!(!root.path().join("assets").exists());
    assert!(!root.path().join("source").exists());
    Ok(())
}

#[test]
fn image_placement_intake_returns_cooked_texture_and_target() -> Result<()> {
    let Some(cooker) = std::env::var_os("ZEPH_TEST_COOKER").map(PathBuf::from) else {
        return Ok(());
    };
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let path = put(external.path(), "Trail Sign.PNG", PAINT)?;
    let project = root.path().join("project.json");
    let ui = AssetId::parse("ui/pause")?;
    let layout = Layout {
        offset: [14.0, 21.0],
        size: Some([128.0, 64.0]),
        ..Layout::default()
    };
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.queue_intake(
        vec![path],
        Some(cooker),
        Some(ImportPlacement {
            document: project.clone(),
            scene: "main".into(),
            revision: 23,
            wayland_generation: None,
            destination: ImportDestination::UiImage {
                document: ui.clone(),
                layer: Layer::Pause,
                layout,
            },
        }),
    )?;
    assert!(browser.placing_image_import() && !browser.placing_import());
    settle(&mut browser);
    assert!(!browser.placing_image_import());
    let (target, intake) = browser
        .take_imported_placement()
        .expect("placement result")
        .map_err(anyhow::Error::msg)?;
    assert_eq!(intake.disposition, IntakeDisposition::Imported);
    let asset = intake.asset;
    assert!(browser.take_imported_placement().is_none());
    assert_eq!(target.document, project);
    assert_eq!(target.scene, "main");
    assert_eq!(target.revision, 23);
    assert!(matches!(
        target.destination,
        ImportDestination::UiImage { document, layer: Layer::Pause, layout: saved }
            if document == ui && saved == layout
    ));
    assert_eq!(asset.id, AssetId::parse("texture/trail-sign")?);
    assert_eq!(asset.kind, BrowserKind::Texture);
    assert_eq!(asset.project_root, root.path());
    let output = root.path().join("assets").join(asset.id.relative_path());
    Texture::decode(&Asset::decode(&fs::read(output)?)?)?.transcode(false)?;
    let source = root
        .path()
        .join("source/imported/texture/trail-sign/Trail Sign.PNG");
    assert_eq!(fs::read(source)?, PAINT);
    Ok(())
}

#[cfg(unix)]
#[test]
fn asset_intake_rejects_a_dependency_directory_symlink_outside_the_drop() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let outside = tempdir()?;
    put(outside.path(), "private.bin", BUFFER)?;
    std::os::unix::fs::symlink(outside.path(), external.path().join("buffers"))?;
    let mut document: Value = serde_json::from_slice(SWATCH)?;
    document["buffers"][0]["uri"] = json!("buffers/private.bin");
    let path = put(
        external.path(),
        "panel.gltf",
        &serde_json::to_vec(&document)?,
    )?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.start_intake(vec![path], None)?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["message"]["imported"], json!([]));
    assert!(
        data["outcome"]["message"]["errors"][0]
            .as_str()
            .unwrap()
            .contains("outside the dropped file directory")
    );
    assert!(!root.path().join("source").exists());
    Ok(())
}

#[test]
fn asset_intake_cooks_external_model_and_reimports_managed_dependencies() -> Result<()> {
    let Some(cooker) = std::env::var_os("ZEPH_TEST_COOKER").map(PathBuf::from) else {
        return Ok(());
    };
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let mut document: Value = serde_json::from_slice(SWATCH)?;
    document["buffers"][0]["uri"] = json!("./buffers/model%20data.bin");
    document["images"] = json!([{ "uri": "./textures/panel%20paint.png" }]);
    document["textures"] = json!([{ "source": 0 }]);
    document["materials"] = json!([{
        "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } }
    }]);
    document["meshes"][0]["primitives"][0]["material"] = json!(0);
    let document = serde_json::to_vec(&document)?;
    let model = put(external.path(), "Painted Panel.gltf", &document)?;
    let buffer = put(external.path(), "buffers/model data.bin", BUFFER)?;
    let paint = put(external.path(), "textures/panel paint.png", PAINT)?;
    let paths = vec![paint, model, buffer];
    let expected = AssetId::parse("mesh/painted-panel")?;
    let bundle = root.path().join("source/imported").join(expected.as_str());
    let output = root.path().join("assets").join(expected.relative_path());

    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.start_intake(paths.clone(), Some(cooker.clone()))?;
    assert!(browser.cancel());
    settle(&mut browser);
    assert!(!bundle.exists() && !output.exists());

    browser.start_intake(paths.clone(), Some(cooker.clone()))?;
    wait_for_job_progress(&browser, 5);
    let marker = put(&bundle, "keep.txt", b"someone else's sources")?;
    settle(&mut browser);
    assert!(!output.exists());
    assert!(!bundle.join("Painted Panel.gltf").exists());
    assert_eq!(fs::read(marker)?, b"someone else's sources");
    fs::rename(&bundle, bundle.with_file_name("previous-sources"))?;

    let mut paths = paths;
    paths.insert(0, put(external.path(), "Trail Sign.PNG", PAINT)?);
    paths.insert(0, put(external.path(), "corrupt.png", b"invalid PNG")?);
    let sign = AssetId::parse("texture/trail-sign")?;
    let sign_bundle = root.path().join("source/imported").join(sign.as_str());
    let sign_output = root.path().join("assets").join(sign.relative_path());
    browser.set_filter("texture-only query".into(), Some(BrowserKind::Texture))?;
    browser.change_area(Area::Files);
    browser.form.texture_encoding = Some(Encoding::Rgba8);
    browser.start_intake(paths.clone(), Some(cooker.clone()))?;
    assert!(browser.form.texture_encoding.is_none());
    settle(&mut browser);
    let data = inspect(&browser);
    let errors = data["outcome"]["message"]["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{data:#}");
    let error = errors[0].as_str().unwrap();
    assert!(
        error.contains("corrupt.png") && error.contains("Cooker failed"),
        "{data:#}"
    );
    assert_eq!(
        data["outcome"]["message"]["imported"],
        json!([sign, expected])
    );
    assert!(!root.path().join("source/imported/texture/corrupt").exists());
    assert!(!root.path().join("assets/texture/corrupt.zasset").exists());
    assert!(
        !root
            .path()
            .join("assets/texture/panel-paint.zasset")
            .exists()
    );
    assert_eq!(fs::read(sign_bundle.join("Trail Sign.PNG"))?, PAINT);
    let sign_bytes = fs::read(sign_output)?;
    let sign_asset = Asset::decode(&sign_bytes)?;
    assert_eq!(sign_asset.kind, AssetKind::Texture);
    Texture::decode(&sign_asset)?.transcode(false)?;
    assert_eq!(data["selected"]["row"]["id"], json!(expected));
    assert_eq!(data["selected"]["row"]["problems"], 0);
    assert_eq!(data["selected"]["dependency_count"], 4);
    assert!(browser.area == Area::Assets);
    assert!(browser.take_selection_scroll().is_some());
    assert_eq!(fs::read(bundle.join("Painted Panel.gltf"))?, document);
    assert_eq!(fs::read(bundle.join("buffers/model data.bin"))?, BUFFER);
    assert_eq!(fs::read(bundle.join("textures/panel paint.png"))?, PAINT);
    let raw = fs::read(&output)?;
    let asset = Asset::decode(&raw)?;
    let mesh = Mesh::decode(&asset)?;
    assert_eq!(mesh.shared_texture_dependencies().len(), 1);
    let settings = root.path().join("zeph-import.json");
    let mut policy: Value = serde_json::from_slice(&fs::read(&settings)?)?;
    assert_eq!(
        policy["mesh_overrides"],
        json!({"mesh/painted-panel": "rgba8"})
    );
    policy["mesh_textures"] = json!("uastc");
    fs::write(&settings, serde_json::to_vec(&policy)?)?;

    let modified = fs::metadata(&output)?.modified()?;
    browser.start_intake(paths, Some(cooker.clone()))?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["message"]["imported"], json!([]));
    assert_eq!(
        data["outcome"]["message"]["reused"],
        json!([sign, expected])
    );
    let errors = data["outcome"]["message"]["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{data:#}");
    assert!(errors[0].as_str().unwrap().contains("corrupt.png"));
    assert_eq!(fs::read(&output)?, raw);
    assert_eq!(fs::metadata(&output)?.modified()?, modified);
    assert_eq!(fs::read(bundle.join("Painted Panel.gltf"))?, document);

    let mut changed_buffer = BUFFER.to_vec();
    changed_buffer.push(0);
    let relative = "source/imported/mesh/painted-panel/buffers/model data.bin";
    put(root.path(), relative, &changed_buffer)?;
    let manifest = put(
        root.path(),
        "project.json",
        &serde_json::to_vec(&json!({
            "version": 1, "title": "Reimport", "default_scene": "room",
            "scenes": [{"id":"room", "title":"Room","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
        }))?,
    )?;
    let mut session = zeph_render::editing::EditSession::load_manifest(&manifest)?;
    browser.start_reimport(ReimportRequest {
        source: relative.into(),
        cooker: Some(cooker),
        recook_current: false,
    })?;
    settle_using(&mut browser, |browser| {
        browser.poll_with_session(&mut session)
    });
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["state"], "reimported", "{data:#}");
    assert_eq!(data["selected"]["row"]["id"], json!(expected));
    assert_eq!(data["selected"]["row"]["problems"], 0);
    assert_ne!(fs::read(&output)?, raw);
    let updated = Mesh::decode(&Asset::decode(&fs::read(&output)?)?)?;
    let assets = CookedAssetDir::open(&root.path().join("assets"))?;
    let map = assets.load_shared_texture(&updated.shared_texture_dependencies()[0])?;
    assert_eq!(map.encoding(), TextureEncoding::Rgba8);
    Ok(())
}

#[test]
fn asset_intake_distinguishes_same_named_gl_tf_bundles_and_reuses_for_placement() -> Result<()> {
    let Some(cooker) = std::env::var_os("ZEPH_TEST_COOKER").map(PathBuf::from) else {
        return Ok(());
    };
    let (_fixture, root) = asset_fixture()?;
    let external = tempdir()?;
    let buffer_name = format!("buffers/{}.bin", "sidecar".repeat(16));
    let mut document: Value = serde_json::from_slice(SWATCH)?;
    document["buffers"][0]["uri"] = json!(buffer_name);
    let document = serde_json::to_vec(&document)?;
    let mut paths = Vec::new();
    let mut buffers = Vec::new();
    for (index, red) in [0.125_f32, 0.25, 0.5, 0.75].into_iter().enumerate() {
        let directory = external.path().join(index.to_string());
        paths.push(put(&directory, "Panel.gltf", &document)?);
        let mut buffer = BUFFER.to_vec();
        buffer[3872..3876].copy_from_slice(&red.to_le_bytes());
        put(&directory, &buffer_name, &buffer)?;
        buffers.push(buffer);
    }
    let ids = ["mesh/panel", "mesh/panel-2", "mesh/panel-3", "mesh/panel-5"]
        .map(|id| AssetId::parse(id).unwrap());
    let cooked = |id: &AssetId| root.path().join("assets").join(id.relative_path());
    let bundle = |id: &AssetId| root.path().join("source/imported").join(id.as_str());
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.start_intake(paths[..2].to_vec(), Some(cooker.clone()))?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["message"]["errors"], json!([]), "{data:#}");
    assert_eq!(data["outcome"]["message"]["imported"], json!(ids[..2]));
    assert!(data["outcome"]["message"].get("reused").is_none());
    let first = fs::read(cooked(&ids[0]))?;
    let second = fs::read(cooked(&ids[1]))?;
    let second_modified = fs::metadata(cooked(&ids[1]))?.modified()?;

    let project = root.path().join("project.json");
    browser.queue_intake(
        vec![paths[1].clone()],
        Some(root.path().join("missing-cooker.exe")),
        Some(ImportPlacement {
            document: project.clone(),
            scene: "main".into(),
            revision: 7,
            wayland_generation: None,
            destination: ImportDestination::Model {
                point: [1.0, 2.0, 3.0],
                on_ground: true,
            },
        }),
    )?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["message"]["errors"], json!([]), "{data:#}");
    assert_eq!(data["outcome"]["message"]["imported"], json!([]));
    assert_eq!(data["outcome"]["message"]["reused"], json!([ids[1]]));
    let (target, intake) = browser
        .take_imported_placement()
        .expect("placement result")
        .map_err(anyhow::Error::msg)?;
    assert_eq!(intake.disposition, IntakeDisposition::Reused);
    let asset = intake.asset;
    assert_eq!(target.document, project);
    assert_eq!(target.revision, 7);
    assert_eq!(asset.id, ids[1]);
    assert_eq!(asset.kind, BrowserKind::Mesh);
    assert_eq!(asset.project_root, root.path());
    assert!(browser.take_imported_placement().is_none());
    assert!(!cooked(&ids[2]).exists());

    let orphan = put(
        root.path(),
        "source/imported/mesh/panel-4/keep.txt",
        b"existing source bundle",
    )?;
    browser.start_intake(paths[2..].to_vec(), Some(cooker))?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["message"]["errors"], json!([]), "{data:#}");
    assert_eq!(data["outcome"]["message"]["imported"], json!(ids[2..]));
    assert_eq!(fs::read(orphan)?, b"existing source bundle");
    assert!(!cooked(&AssetId::parse("mesh/panel-4")?).exists());
    assert_eq!(fs::read(cooked(&ids[0]))?, first);
    assert_eq!(fs::read(cooked(&ids[1]))?, second);
    assert_eq!(fs::metadata(cooked(&ids[1]))?.modified()?, second_modified);
    for (id, buffer) in ids.iter().zip(buffers) {
        assert_eq!(fs::read(bundle(id).join("Panel.gltf"))?, document);
        assert_eq!(fs::read(bundle(id).join(&buffer_name))?, buffer);
        Mesh::decode(&Asset::decode(&fs::read(cooked(id))?)?)?;
    }
    assert!(
        source::input_path_id(&Path::new("source/imported/mesh/panel-2").join(&buffer_name))
            .is_err()
    );
    fs::rename(cooked(&ids[0]), root.path().join("original.zasset"))?;
    fs::rename(bundle(&ids[0]), root.path().join("original-sources"))?;
    fs::rename(bundle(&ids[1]), root.path().join("second-sources"))?;
    let relocated = root.path().join("assets/relocated/second.zasset");
    fs::create_dir(relocated.parent().unwrap())?;
    fs::rename(cooked(&ids[1]), &relocated)?;
    browser.start_intake(
        vec![paths[1].clone()],
        Some(root.path().join("missing-cooker.exe")),
    )?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["message"]["errors"], json!([]), "{data:#}");
    assert_eq!(data["outcome"]["message"]["imported"], json!([]));
    assert_eq!(data["outcome"]["message"]["reused"], json!([ids[1]]));
    assert_eq!(data["selected"]["row"]["id"], json!(ids[1]));
    assert_eq!(fs::read(&relocated)?, second);
    assert!(!cooked(&ids[0]).exists());

    let staged = intake::stage(
        root.path(),
        vec![paths[1].clone()],
        intake::Options {
            cooker: Some(root.path().join("missing-cooker.exe")),
            ..Default::default()
        },
        &JobProgress::default(),
    )?;
    fs::copy(&relocated, cooked(&ids[1]))?;
    let rejected = staged.install();
    assert!(rejected.reused.is_empty());
    assert!(rejected.errors[0].contains("changed during import"));
    Ok(())
}
