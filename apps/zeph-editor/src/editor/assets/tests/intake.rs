use super::{asset_fixture, inspect, put, settle, wait_for_job_progress};
use crate::editor::assets::{
    AssetBrowser, BrowserKind, ImportDestination, ImportPlacement, ReimportRequest, browse::Area,
};
use std::{fs, path::PathBuf};

use anyhow::Result;
use eframe::egui;
use serde_json::{Value, json};
use tempfile::tempdir;
use zeph_asset::{Asset, AssetId, AssetKind, Mesh, Texture};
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
    let (target, asset) = browser
        .take_imported_placement()
        .expect("placement result")
        .map_err(anyhow::Error::msg)?;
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
    browser.start_intake(paths.clone(), Some(cooker.clone()))?;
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

    browser.start_intake(paths, Some(cooker.clone()))?;
    settle(&mut browser);
    assert_eq!(
        inspect(&browser)["outcome"]["message"]["imported"],
        json!([])
    );
    assert_eq!(fs::read(&output)?, raw);
    assert_eq!(fs::read(bundle.join("Painted Panel.gltf"))?, document);

    let mut changed_buffer = BUFFER.to_vec();
    changed_buffer.push(0);
    let relative = "source/imported/mesh/painted-panel/buffers/model data.bin";
    put(root.path(), relative, &changed_buffer)?;
    browser.start_reimport(ReimportRequest {
        source: relative.into(),
        cooker: Some(cooker),
    })?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["state"], "reimported", "{data:#}");
    assert_eq!(data["selected"]["row"]["id"], json!(expected));
    assert_eq!(data["selected"]["row"]["problems"], 0);
    assert_ne!(fs::read(&output)?, raw);
    Ok(())
}
