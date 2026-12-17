mod browse;
mod context;
mod intake;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use zeph_asset::{Asset, AssetId, AssetKind, Dependency, DependencyKind, encode};

use super::{
    AssetBrowser, BrowserKind, ImportRequest, MoveRequest, index, jobs::JobProgress, source,
};

pub(super) fn asset_fixture() -> Result<(MutexGuard<'static, ()>, TempDir)> {
    // Independent fixtures share the production process-wide asset worker limit.
    static FIXTURES: Mutex<()> = Mutex::new(());
    let guard = FIXTURES.lock().unwrap_or_else(|error| error.into_inner());
    Ok((guard, tempdir()?))
}

fn settle(browser: &mut AssetBrowser) {
    settle_using(browser, AssetBrowser::poll);
}

fn settle_using(browser: &mut AssetBrowser, mut poll: impl FnMut(&mut AssetBrowser) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while browser.is_busy() {
        poll(browser);
        assert!(Instant::now() < deadline, "asset job failed to complete");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn put(root: &Path, path: &str, data: &[u8]) -> Result<PathBuf> {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(&path, data)?;
    Ok(path)
}

fn inspect(browser: &AssetBrowser) -> Value {
    serde_json::to_value(browser.inspect(0, usize::MAX)).unwrap()
}

#[test]
fn runtime_move_restores_canonical_path_and_refuses_a_late_collision() -> Result<()> {
    let (_fixture, project) = asset_fixture()?;
    let root = project.path();
    let id = AssetId::parse("script/course")?;
    let canonical = "assets/script/course.luau";
    let alias = "assets/script/renamed.luau";
    let original = put(root, canonical, b"return 1")?;
    let request = |path: &str| MoveRequest {
        id: id.clone(),
        destination: path.into(),
    };
    let mut browser = AssetBrowser::new(root);
    settle(&mut browser);
    browser.start_move(request(alias))?;
    wait_for_job_progress(&browser, 1);
    browser.cancel();
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "cancelled");
    assert!(!root.join(alias).exists());
    assert!(original.exists());

    browser.start_move(request(alias))?;
    wait_for_job_progress(&browser, 1);
    let collision = put(root, alias, b"return 2")?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "failed");
    browser.start_scan(Default::default(), false)?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "failed");
    assert_eq!(fs::read(&collision)?, b"return 2");
    assert_eq!(fs::read(&original)?, b"return 1");
    fs::remove_file(&collision)?;

    browser.start_move(request(alias))?;
    settle(&mut browser);
    let state = inspect(&browser);
    assert_eq!(state["outcome"]["state"], "moved", "{state:#}");
    assert_eq!(state["selected"]["row"]["id"], id.as_str());
    assert_eq!(browser.scripts().as_ref(), std::slice::from_ref(&id));
    assert!(!original.exists());
    assert_eq!(zeph_asset::load_script(root, &id)?, "return 1");
    assert!(zeph_asset::load_script(root, &AssetId::parse("script/renamed")?).is_err());

    browser.start_move(request(canonical))?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "moved");
    assert!(!collision.exists());
    assert_eq!(fs::read(&original)?, b"return 1");
    assert_eq!(zeph_asset::load_script(root, &id)?, "return 1");
    assert!(
        zeph_asset::RuntimeAssetDir::open(&root.join("assets"))?
            .registered_id("script/course.luau")
            .is_none()
    );
    Ok(())
}

#[test]
fn cooked_move_no_clobber_and_external_rename_preserve_identity() -> Result<()> {
    let (_fixture, project) = asset_fixture()?;
    let root = project.path();
    let original = "assets/mesh/beacon.zasset";
    let moved = "assets/props/Beacon relocated.zasset";
    let external = "assets/props/external.zasset";
    let id = AssetId::parse("mesh/beacon")?;
    let bytes = include_bytes!("../../../../../projects/showcase/assets/mesh/beacon.zasset");
    put(root, original, bytes)?;
    put(
        root,
        "source/beacon.gltf",
        include_bytes!("../../../../../projects/showcase/source/beacon.gltf"),
    )?;
    put(
        root,
        "source/beacon.bin",
        include_bytes!("../../../../../projects/showcase/source/beacon.bin"),
    )?;
    put(root, "assets/props/occupied.zasset", b"unrelated file")?;
    let mut browser = AssetBrowser::new(root);
    settle(&mut browser);
    let move_to = |path: &str| MoveRequest {
        id: id.clone(),
        destination: path.into(),
    };
    assert!(
        browser
            .start_move(move_to("assets/../outside.zasset"))
            .is_err()
    );
    browser.start_move(move_to("assets/props/occupied.zasset"))?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "failed");
    assert_eq!(fs::read(root.join(original))?, bytes);
    assert_eq!(
        fs::read(root.join("assets/props/occupied.zasset"))?,
        b"unrelated file"
    );
    browser.start_move(move_to(moved))?;
    assert!(browser.cancel());
    settle(&mut browser);
    assert!(!root.join(moved).exists());
    assert!(root.join(original).exists());
    browser.start_move(move_to(moved))?;
    wait_for_job_progress(&browser, 1);
    put(root, moved, b"late collision")?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "failed");
    assert_eq!(fs::read(root.join(moved))?, b"late collision");
    assert_eq!(fs::read(root.join(original))?, bytes);
    fs::remove_file(root.join(moved))?;
    browser.start_move(move_to(moved))?;
    settle(&mut browser);
    let state = inspect(&browser);
    assert_eq!(state["outcome"]["state"], "moved", "{state:#}");
    assert_eq!(state["selected"]["row"]["id"], id.as_str());
    assert_eq!(state["selected"]["row"]["problems"], 0, "{state:#}");
    assert!(!root.join(original).exists());
    assert_eq!(fs::read(root.join(moved))?, bytes);
    assert_eq!(browser.meshes().as_ref(), std::slice::from_ref(&id));

    fs::rename(root.join(moved), root.join(external))?;
    browser.refresh()?;
    settle(&mut browser);
    assert_eq!(browser.selected.as_deref(), Some(Path::new(external)));
    let assets = root.join("assets");
    let mesh = zeph_asset::load_mesh(&assets, &id)?;
    put(root, moved, bytes)?;
    browser.refresh()?;
    settle(&mut browser);
    assert!(browser.meshes().is_empty());
    assert!(
        format!("{:#}", zeph_asset::load_mesh(&assets, &id).unwrap_err())
            .contains("multiple relocated")
    );
    put(root, original, bytes)?;
    browser.refresh()?;
    settle(&mut browser);
    assert_eq!(browser.meshes().as_ref(), std::slice::from_ref(&id));
    assert_eq!(zeph_asset::load_mesh(&assets, &id)?, mesh);
    browser.select(Some(moved.into()))?;
    assert!(
        inspect(&browser)["selected"]["error"]
            .as_str()
            .unwrap()
            .contains("canonical asset path")
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn windows_canonical_file_spelling_takes_precedence_over_a_relocated_copy() -> Result<()> {
    let (_fixture, project) = asset_fixture()?;
    let root = project.path();
    let id = AssetId::parse("mesh/beacon")?;
    let data = include_bytes!("../../../../../projects/showcase/assets/mesh/beacon.zasset");
    let path = put(root, "assets/Mesh/Beacon.ZASSET", data)?;
    put(root, "assets/props/other.zasset", data)?;
    let directory = zeph_asset::CookedAssetDir::open(&root.join("assets"))?;
    assert_eq!(directory.require(&id)?, path.canonicalize()?);
    let mut browser = AssetBrowser::new(root);
    settle(&mut browser);
    assert_eq!(browser.meshes().as_ref(), std::slice::from_ref(&id));
    let row = browser.index.cooked_row(&id).unwrap();
    assert_eq!(
        browser.index.files[row].path,
        Path::new("assets/Mesh/Beacon.ZASSET")
    );
    Ok(())
}

#[test]
fn legacy_sources_and_cooked_dependencies_report_edits_and_missing_files() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let mesh = AssetId::parse("mesh/beacon")?;
    let texture = AssetId::parse("texture/base")?;
    let document =
        br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":3,"uri":"my%20buffer.bin"}]}"#;
    let buffer = b"abc";
    let original_doc = put(root.path(), "source/beacon.gltf", document)?;
    let buffer_path = put(root.path(), "source/my buffer.bin", buffer)?;
    let texture_v1 = encode(&texture, AssetKind::Texture, 1, &[], b"version 1")?;
    let texture_path = put(root.path(), "assets/texture/base.zasset", &texture_v1)?;
    let legacy = source::legacy_id(&mesh, true);
    let dependencies = [
        Dependency {
            kind: DependencyKind::Source,
            id: AssetId::parse(&legacy)?,
            hash: zeph_asset::content_hash(document),
        },
        Dependency {
            kind: DependencyKind::Source,
            id: AssetId::parse(format!(
                "{}buffer-0",
                legacy.strip_suffix("document").unwrap()
            ))?,
            hash: zeph_asset::content_hash(buffer),
        },
        Dependency {
            kind: DependencyKind::Asset,
            id: texture,
            hash: Asset::decode(&texture_v1)?.hash,
        },
    ];
    let mesh_data = encode(
        &mesh,
        AssetKind::Mesh,
        1,
        &dependencies,
        b"metadata fixture",
    )?;
    let relative = "assets/mesh/beacon.zasset";
    put(root.path(), relative, &mesh_data)?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.select(Some(relative.into()))?;
    assert_eq!(inspect(&browser)["selected"]["row"]["problems"], 0);

    fs::rename(original_doc, root.path().join("source/renamed.gltf"))?;
    fs::write(&buffer_path, b"new bytes")?;
    fs::remove_file(texture_path)?;
    browser.refresh()?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["reused"], 1);
    assert_eq!(data["selected"]["row"]["id"], "mesh/beacon");
    let dependencies = data["selected"]["dependencies"].as_array().unwrap();
    assert!(dependencies.iter().any(|entry| entry["state"] == "current"
        && entry["path"].as_str().unwrap().ends_with("renamed.gltf")));
    assert!(dependencies.iter().any(|entry| entry["state"] == "changed"
        && entry["path"].as_str().unwrap().ends_with("my buffer.bin")));
    assert!(dependencies.iter().any(|entry| entry["state"] == "missing"
        && entry["path"].as_str().unwrap().ends_with("base.zasset")));
    assert_eq!(fs::read(root.path().join(relative))?, mesh_data);
    Ok(())
}

#[test]
fn skinned_document_and_external_buffer_track_changes() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let id = AssetId::parse("anim/beacon")?;
    let document = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":3,"uri":"skin.bin"}]}"#;
    let document_path = put(root.path(), "source/beacon.gltf", document)?;
    let buffer_path = put(root.path(), "source/skin.bin", b"123")?;
    put(root.path(), "source/identical.bin", b"123")?;
    let legacy = source::legacy_id(&id, true);
    let buffer = Dependency {
        id: AssetId::parse(legacy.replace("document", "buffer-0"))?,
        kind: DependencyKind::Source,
        hash: zeph_asset::content_hash(b"123"),
    };
    let relative = "assets/anim/beacon.zasset";
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    for primary in [
        AssetId::parse(legacy)?,
        source::path_id(Path::new("source/beacon.gltf"))?,
    ] {
        fs::write(&buffer_path, b"123")?;
        fs::write(&document_path, document)?;
        put(
            root.path(),
            relative,
            &encode(
                &id,
                AssetKind::Animation,
                2,
                &[
                    Dependency {
                        id: primary,
                        kind: DependencyKind::Source,
                        hash: zeph_asset::content_hash(document),
                    },
                    buffer.clone(),
                ],
                b"dependency fixture",
            )?,
        )?;
        browser.refresh()?;
        settle(&mut browser);
        browser.select(Some(relative.into()))?;
        assert_eq!(browser.selected_animation(), Some(&id));
        assert_eq!(&**browser.animations(), std::slice::from_ref(&id));
        assert_eq!(inspect(&browser)["selected"]["row"]["problems"], 0);

        fs::write(&buffer_path, b"changed")?;
        fs::write(&document_path, [document.as_slice(), b" "].concat())?;
        browser.refresh()?;
        settle(&mut browser);
        let data = inspect(&browser);
        let dependencies = data["selected"]["dependencies"].as_array().unwrap();
        for path in ["beacon.gltf", "skin.bin"] {
            assert!(dependencies.iter().any(|dependency| {
                dependency["state"] == "changed"
                    && dependency["path"].as_str().unwrap().ends_with(path)
            }));
        }
    }
    Ok(())
}

#[test]
fn refresh_cancellation_and_path_collisions_keep_current_snapshot() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let id = AssetId::parse("mesh/valid")?;
    let asset = encode(&id, AssetKind::Mesh, 1, &[], b"metadata fixture")?;
    put(root.path(), "assets/mesh/valid.zasset", &asset)?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    put(root.path(), "assets/mesh/duplicate.zasset", &asset)?;
    browser.refresh()?;
    assert!(browser.cancel());
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["state"], "cancelled");
    assert_eq!(data["total"], 1);
    browser.refresh()?;
    settle(&mut browser);
    browser.select(Some("assets/mesh/duplicate.zasset".into()))?;
    let data = inspect(&browser);
    assert_eq!(data["total"], 2);
    assert_eq!(data["reused"], 1);
    assert!(
        data["selected"]["error"]
            .as_str()
            .unwrap()
            .contains("canonical asset path takes precedence")
    );
    Ok(())
}

#[test]
fn selected_texture_thumbnail_uses_cooked_data_and_snapshot_bounds() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let texture = include_bytes!("../../../../../projects/showcase/assets/texture/checker.zasset");
    put(root.path(), "assets/texture/checker.zasset", texture)?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.select(Some("assets/texture/checker.zasset".into()))?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["selected"]["thumbnail"], json!([96, 96]));
    browser.set_filter("CHECKER".into(), Some(BrowserKind::Texture))?;
    assert_eq!(inspect(&browser)["matched"], 1);
    assert!(browser.set_filter("x".repeat(257), None).is_err());
    assert_eq!(inspect(&browser)["query"], "CHECKER");
    assert!(browser.select(Some("../outside.zasset".into())).is_err());
    assert_eq!(
        inspect(&browser)["selected"]["row"]["id"],
        "texture/checker"
    );
    Ok(())
}

#[test]
fn grid_loads_visible_texture_previews_without_selecting_an_asset() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let texture = include_bytes!("../../../../../projects/showcase/assets/texture/checker.zasset");
    put(root.path(), "assets/texture/checker.zasset", texture)?;
    let mesh = include_bytes!("../../../../../projects/showcase/assets/mesh/beacon.zasset");
    put(root.path(), "assets/mesh/beacon.zasset", mesh)?;
    let animation =
        include_bytes!("../../../../../projects/showcase/assets/anim/signal-arm.zasset");
    put(root.path(), "assets/anim/signal-arm.zasset", animation)?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    browser.layout = super::view::Layout::Grid;
    let context = egui::Context::default();
    for (kind, bytes, size) in [
        (BrowserKind::Texture, texture.as_slice(), [96, 96]),
        (BrowserKind::Mesh, mesh.as_slice(), [144, 144]),
        (BrowserKind::Animation, animation.as_slice(), [144, 144]),
    ] {
        browser.set_filter(String::new(), Some(kind))?;
        let _ = draw_asset_frame(&mut browser, &context);
        assert!(browser.job.is_none() && browser.selected.is_none());
        let hash = Asset::decode(bytes)?.hash;
        let deadline = Instant::now() + Duration::from_secs(30);
        let thumbnail = loop {
            browser.poll();
            if let Some(index) = browser
                .thumbnails
                .get_mut()
                .iter()
                .position(|entry| entry.thumbnail.hash == hash)
            {
                break index;
            }
            assert!(
                Instant::now() < deadline,
                "visible {kind:?} preview did not complete"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(
            browser.thumbnails.get_mut()[thumbnail].thumbnail.image.size,
            size
        );
        let _ = draw_asset_frame(&mut browser, &context);
        assert!(
            browser
                .thumbnails
                .get_mut()
                .back()
                .unwrap()
                .texture
                .is_some()
        );
    }
    assert!(browser.selected.is_none());
    Ok(())
}

#[test]
fn asset_details_are_explicit_and_never_shift_list_rows() -> Result<()> {
    let mut browser = AssetBrowser::scale_fixture(10_000)?;
    browser.set_filter("g00001".into(), Some(BrowserKind::Mesh))?;
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let row_position = |frame: &egui::FullOutput| {
        frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "g00001" => Some(text.pos),
                _ => None,
            })
            .expect("asset row was painted")
    };
    let before = row_position(&draw_asset_frame(&mut browser, &context));
    let selected = browser.index.files[browser.displayed()[0]].path.clone();
    browser.select(Some(selected))?;
    assert!(!browser.details_open);
    let after = row_position(&draw_asset_frame(&mut browser, &context));
    assert_eq!(before, after);
    browser.details_open = true;
    let _ = draw_asset_frame(&mut browser, &context);
    let _ = draw_asset_frame(&mut browser, &context);
    let detailed = draw_asset_frame(&mut browser, &context);
    assert_eq!(row_position(&detailed), before);
    fn title_visible(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text() == "Asset details",
            egui::Shape::Vec(children) => children.iter().any(title_visible),
            _ => false,
        }
    }
    assert!(
        detailed
            .shapes
            .iter()
            .any(|shape| title_visible(&shape.shape))
    );
    Ok(())
}

fn draw_asset_frame(browser: &mut AssetBrowser, context: &egui::Context) -> egui::FullOutput {
    context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(480.0, 320.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| browser.show(ui));
        },
    )
}

#[test]
fn asset_search_rejects_oversized_ui_input_and_keeps_editing() {
    let mut browser = AssetBrowser::with_index(Path::new(""), Default::default());
    let context = egui::Context::default();
    let mut frame = |events| {
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 320.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| browser.show(ui));
            },
        );
        (output, inspect(&browser))
    };
    let (rendered, _) = frame(Vec::new());
    let pos = browse::painted_label(&rendered, "Search assets").expect("visible asset search");
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![egui::Event::PointerMoved(pos)]);
    frame(vec![click(true)]);
    frame(vec![click(false)]);
    let (_, rejected) = frame(vec![egui::Event::Paste("é".repeat(129))]);
    assert_eq!(rejected["query"], "");
    assert_eq!(rejected["outcome"]["state"], "failed");
    let (_, accepted) = frame(vec![egui::Event::Text("glTF".into())]);
    assert_eq!(accepted["query"], "glTF");
}

#[test]
fn editor_import_with_real_cooker() -> Result<()> {
    let Some(cooker) = std::env::var_os("ZEPH_TEST_COOKER") else {
        return Ok(());
    };
    let cooker = PathBuf::from(cooker);
    let (_fixture, root) = asset_fixture()?;
    let source = include_bytes!("../../../../../projects/showcase/source/beacon.gltf");
    let buffer = include_bytes!("../../../../../projects/showcase/source/beacon.bin");
    put(root.path(), "source/custom-name.gltf", source)?;
    put(root.path(), "source/beacon.bin", buffer)?;
    put(root.path(), "source/bad.gltf", b"malformed")?;
    let id = AssetId::parse("mesh/imported")?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    let request = ImportRequest {
        kind: BrowserKind::Mesh,
        source: "source/custom-name.gltf".into(),
        id: id.clone(),
        cooker: Some(cooker),
        mesh_lods: false,
        texture_encoding: None,
    };
    let output = root.path().join("assets").join(id.relative_path());
    browser.start_import(request.clone())?;
    assert!(browser.cancel());
    settle(&mut browser);
    assert!(!output.exists());
    browser.start_import(ImportRequest {
        source: "source/bad.gltf".into(),
        ..request.clone()
    })?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "failed");
    assert!(!output.exists());
    browser.start_import(request.clone())?;
    settle(&mut browser);
    let data = inspect(&browser);
    assert_eq!(data["outcome"]["state"], "imported", "{data:#}");
    assert_eq!(data["selected"]["row"]["problems"], 0);
    assert_eq!(data["selected"]["dependency_count"], 2);
    assert_eq!(browser.meshes().as_ref(), std::slice::from_ref(&id));
    let first = fs::read(&output)?;
    let asset = Asset::decode(&first)?;
    zeph_asset::Mesh::decode(&asset)?;
    browser.start_import(request.clone())?;
    settle(&mut browser);
    assert_eq!(inspect(&browser)["outcome"]["state"], "failed");
    assert_eq!(fs::read(&output)?, first);
    let second_project = tempdir()?;
    put(second_project.path(), "source/custom-name.gltf", source)?;
    put(second_project.path(), "source/beacon.bin", buffer)?;
    let mut other = AssetBrowser::new(second_project.path());
    settle(&mut other);
    other.start_import(request.clone())?;
    settle(&mut other);
    assert_eq!(inspect(&other)["outcome"]["state"], "imported");
    assert_eq!(
        fs::read(
            second_project
                .path()
                .join("assets")
                .join(id.relative_path())
        )?,
        first
    );

    for (kind, path, id, fixture) in [
        (
            BrowserKind::Texture,
            "source/base.ktx2",
            "texture/new",
            include_bytes!("../../../../../crates/zeph-asset/tests/fixtures/odd-uastc.ktx2")
                .as_slice(),
        ),
        (
            BrowserKind::Animation,
            "source/workpiece.json",
            "anim/new",
            include_bytes!("../../../../../projects/showcase/source/signal-arm.json").as_slice(),
        ),
    ] {
        put(second_project.path(), path, fixture)?;
        other.start_import(ImportRequest {
            kind,
            source: path.into(),
            id: AssetId::parse(id)?,
            cooker: request.cooker.clone(),
            mesh_lods: false,
            texture_encoding: None,
        })?;
        settle(&mut other);
        let data = inspect(&other);
        assert_eq!(data["outcome"]["state"], "imported", "{data:#}");
        assert_eq!(data["selected"]["row"]["problems"], 0);
        assert_eq!(data["selected"]["row"]["id"], id);
    }

    let request = ImportRequest {
        id: AssetId::parse("mesh/race")?,
        ..request
    };
    other.start_import(request.clone())?;
    wait_for_job_progress(&other, 2);
    let competing_path = put(second_project.path(), "assets/mesh/race.zasset", &first)?;
    settle(&mut other);
    assert_eq!(inspect(&other)["outcome"]["state"], "failed");
    assert_eq!(fs::read(competing_path)?, first);

    let old_output = second_project.path().join("assets/mesh/stale.zasset");
    other.start_import(ImportRequest {
        id: AssetId::parse("mesh/stale")?,
        ..request
    })?;
    wait_for_job_progress(&other, 2);
    drop(other);
    assert!(!old_output.exists());
    Ok(())
}

fn wait_for_job_progress(browser: &AssetBrowser, processed: usize) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while browser.job.as_ref().unwrap().progress.processed() < processed {
        assert!(
            Instant::now() < deadline,
            "import failed to stage a candidate"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "file-backed scale fixture"]
fn scale_10k_incremental_index_and_virtual_rows() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let source = root.path().join("source");
    fs::create_dir(&source)?;
    for row in 0..10_000 {
        fs::write(source.join(format!("import-{row:04}.png")), [42])?;
    }
    let started = Instant::now();
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    let initial = started.elapsed();
    let started = Instant::now();
    browser.refresh()?;
    settle(&mut browser);
    let refreshed = started.elapsed();
    let data = inspect(&browser);
    assert_eq!(data["total"], 10_000);
    assert_eq!(data["reused"], 10_000);
    assert_eq!(data["rows"].as_array().unwrap().len(), 200);
    let started = Instant::now();
    browser.set_filter("import-99".into(), Some(BrowserKind::Texture))?;
    let search = started.elapsed();
    assert_eq!(inspect(&browser)["matched"], 100);
    browser.set_filter(String::new(), None)?;
    let context = egui::Context::default();
    let started = Instant::now();
    let frame = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(480.0, 320.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| browser.show(ui));
        },
    );
    assert!(!frame.shapes.is_empty() && frame.shapes.len() < 150);
    eprintln!(
        "10,000 files, initial {initial:?}, refresh {refreshed:?}, search {search:?}, virtual frame {:?}, {} paint shapes, {} estimated retained bytes",
        started.elapsed(),
        frame.shapes.len(),
        data["retained_bytes_estimate"]
    );
    Ok(())
}

#[test]
fn asset_grid_virtualizes_and_drags_a_filtered_cooked_asset() -> Result<()> {
    let mut browser = AssetBrowser::scale_fixture(10_000)?;
    browser.layout = super::view::Layout::Grid;
    browser.root = PathBuf::from("test-project");
    let context = egui::Context::default();
    let draw = |browser: &mut AssetBrowser, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 320.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| browser.show(ui));
            },
        )
    };
    draw(&mut browser, vec![]);
    assert!(
        (1..=16).contains(&browser.drawn_rows),
        "{}",
        browser.drawn_rows
    );
    assert!(browser.job.is_none() && browser.thumbnails.get_mut().is_empty());

    browser.folder = "assets/mesh".to_owned();
    browser.rebuild_displayed();
    assert_eq!(browser.displayed().len(), 1_000);
    assert_eq!(inspect(&browser)["matched"], 10_000);

    browser.set_filter("g00001".into(), Some(BrowserKind::Mesh))?;
    assert_eq!(browser.displayed().len(), 1);
    let number = browser.displayed()[0];
    assert!(browser.index.movable(number));
    assert!(browser.asset_sense(number).senses_drag());
    let frame = draw(&mut browser, vec![]);
    let origin = frame
        .shapes
        .iter()
        .rev()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "g00001" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("visible cooked mesh card");
    let press = egui::Event::PointerButton {
        pos: origin,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    draw(&mut browser, vec![egui::Event::PointerMoved(origin)]);
    draw(&mut browser, vec![press]);
    draw(
        &mut browser,
        vec![egui::Event::PointerMoved(origin + egui::vec2(45.0, 0.0))],
    );
    let asset = egui::DragAndDrop::payload::<super::DraggedAsset>(&context)
        .unwrap_or_else(|| panic!("card drag at {origin}, widget {:?}", context.dragged_id()));
    assert_eq!(asset.id.as_str(), "mesh/g00001");
    assert_eq!(asset.kind, BrowserKind::Mesh);
    assert_eq!(asset.project_root, browser.root);
    assert!(browser.selected.is_none());
    assert!(browser.job.is_none() && browser.thumbnails.get_mut().is_empty());
    Ok(())
}

#[test]
fn source_identity_paths_remain_project_relative() -> Result<()> {
    let path = Path::new("source/folder/some file.ktx2");
    assert_eq!(
        source::decode_path(&source::path_id(path)?).as_deref(),
        Some(path)
    );
    for path in [
        "source/../outside",
        "source//entry",
        "source/./entry",
        "assets/file",
    ] {
        assert!(source::path_id(Path::new(path)).is_err());
    }
    let (_fixture, root) = asset_fixture()?;
    let mut browser = AssetBrowser::new(root.path());
    settle(&mut browser);
    let elapsed = JobProgress::default();
    assert!(
        index::scan(
            root.path(),
            &Default::default(),
            &Default::default(),
            &elapsed
        )?
        .files
        .is_empty()
    );
    Ok(())
}
