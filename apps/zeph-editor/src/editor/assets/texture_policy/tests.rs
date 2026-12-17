use std::{fs, time::Instant};

use super::*;
use crate::editor::assets::{BrowserKind, ImportRequest, Outcome, tests::asset_fixture};

#[test]
fn choices_round_trip_and_only_apply_to_static_meshes() -> Result<()> {
    let mut request: ImportRequest =
        serde_json::from_str(r#"{"kind":"mesh","source":"source/panel.gltf","id":"mesh/panel"}"#)?;
    assert_eq!(request.texture_encoding, None);
    for choice in Encoding::ALL {
        assert_eq!(serde_json::to_value(choice)?, choice.argument());
        request.texture_encoding = Some(choice);
        request.validate()?;
    }
    request.kind = BrowserKind::Animation;
    request.id = AssetId::parse("anim/panel")?;
    assert!(request.validate().is_err());
    request.texture_encoding = None;
    request.validate()
}

#[test]
fn explicit_overrides_survive_project_default_changes_and_id_reuse() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let panel = AssetId::parse("mesh/panel")?;
    let arch = AssetId::parse("mesh/arch")?;
    let initial = Project::load(&root)?;
    let inherited = NewMesh::resolve(&initial, &arch, None);
    assert_eq!(inherited.encoding, Encoding::Auto);
    assert!(inherited.prepare(&root, &arch)?.is_none());
    assert!(!root.join(FILE).exists());
    let manual = NewMesh::resolve(&initial, &panel, Some(Encoding::Rgba8));
    let update = manual.prepare(&root, &panel)?.unwrap();
    assert!(!root.join(FILE).exists());
    update.install()?;
    let mut project = Project::load(&root)?;
    project.settings.mesh_textures = Encoding::Balanced;
    project.prepare()?.install()?;
    let current = Project::load(&root)?;
    assert_eq!(current.reimport(&panel), Encoding::Rgba8);
    assert_eq!(current.reimport(&arch), Encoding::Balanced);
    assert!(inherited.prepare(&root, &arch).is_err());
    NewMesh::resolve(&current, &panel, None)
        .prepare(&root, &panel)?
        .unwrap()
        .install()?;
    assert_eq!(Project::load(&root)?.reimport(&panel), Encoding::Balanced);
    assert!(current.verify().is_err());
    Ok(())
}

#[test]
fn import_settings_publish_before_mesh_and_restore_only_our_changes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let path = root.join(FILE);
    let id = AssetId::parse("mesh/gate")?;
    let prepare = || -> Result<Update> {
        let project = Project::load(&root)?;
        Ok(NewMesh::resolve(&project, &id, Some(Encoding::Etc1s))
            .prepare(&root, &id)?
            .unwrap())
    };
    let failed_install = || -> Result<()> {
        assert_eq!(Project::load(&root)?.reimport(&id), Encoding::Etc1s);
        anyhow::bail!("asset target occupied")
    };
    assert!(prepare()?.publish(failed_install).is_err());
    assert!(!path.exists());
    let original = br#"{"version":1, "mesh_textures": "balanced"}"#;
    fs::write(&path, original)?;
    assert!(prepare()?.publish(failed_install).is_err());
    assert_eq!(fs::read(&path)?, original);
    let delayed = prepare()?;
    fs::write(&path, b"concurrent edit")?;
    assert!(
        delayed
            .publish(|| -> Result<()> { panic!("mesh must not publish") })
            .is_err()
    );
    assert_eq!(fs::read(&path)?, b"concurrent edit");
    fs::write(&path, original)?;
    let failure = prepare()?
        .publish(|| -> Result<()> {
            fs::write(&path, b"new edit")?;
            anyhow::bail!("source collision")
        })
        .unwrap_err();
    assert!(failure.to_string().contains("Could not restore"));
    assert_eq!(fs::read(&path)?, b"new edit");
    Ok(())
}

#[test]
fn in_flight_import_preserves_other_overrides_and_rejects_changes_to_its_own() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let one = AssetId::parse("mesh/one")?;
    let two = AssetId::parse("mesh/two")?;
    let project = Project::load(&root)?;
    let inherited = NewMesh::resolve(&project, &one, None);
    let other = NewMesh::resolve(&project, &two, Some(Encoding::Balanced));
    NewMesh::resolve(&project, &one, Some(Encoding::Rgba8))
        .prepare(&root, &one)?
        .unwrap()
        .install()?;
    assert!(inherited.prepare(&root, &one).is_err());
    other.prepare(&root, &two)?.unwrap().install()?;
    let result = Project::load(&root)?;
    assert_eq!(result.reimport(&one), Encoding::Rgba8);
    assert_eq!(result.reimport(&two), Encoding::Balanced);
    Ok(())
}

#[test]
fn invalid_or_concurrently_edited_import_settings_are_never_overwritten() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let path = root.join(FILE);
    let delayed = Project::load(&root)?.prepare()?;
    for document in [
        r#"{"version":2,"mesh_textures":"auto"}"#,
        r#"{"version":1,"mesh_textures":"unknown"}"#,
        r#"{"version":1,"mesh_textures":"auto","ktx":"anything"}"#,
        r#"{"version":1,"mesh_textures":"auto","mesh_overrides":{"anim/hero":"uastc"}}"#,
        r#"{"version":1,"mesh_textures":"auto","mesh_overrides":{"mesh/arch":"uastc","mesh/arch":"rgba8"}}"#,
    ] {
        fs::write(&path, document)?;
        assert!(Project::load(&root).is_err());
        assert_eq!(fs::read_to_string(&path)?, document);
    }
    fs::write(&path, vec![b' '; MAX_BYTES as usize + 1])?;
    assert!(Project::load(&root).is_err());
    fs::write(&path, b"preserve")?;
    assert!(delayed.install().is_err());
    assert_eq!(fs::read(&path)?, b"preserve");
    Ok(())
}

fn wait_for_prompt(browser: &mut AssetBrowser) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        browser.poll();
        let job = browser
            .job
            .as_ref()
            .expect("expected an import in progress");
        if job.progress.texture_prompt.lock().unwrap().is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "texture prompt did not open");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn finish_without_prompt(browser: &mut AssetBrowser) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Some(job) = &browser.job {
        assert!(job.progress.texture_prompt.lock().unwrap().is_none());
        assert!(Instant::now() < deadline, "import did not finish");
        browser.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn static_model_batch_prompts_once_and_escape_cancels_before_publication() -> Result<()> {
    let (_fixture, temp) = asset_fixture()?;
    let root = temp.path().canonicalize()?;
    let external = tempfile::tempdir()?;
    let input = external.path();
    let paths = vec![input.join("Gate.gltf"), input.join("Lantern.gltf")];
    for path in &paths {
        fs::write(
            path,
            include_bytes!("../../../../../../projects/showcase/source/beacon.gltf"),
        )?;
    }
    fs::write(
        input.join("beacon.bin"),
        include_bytes!("../../../../../../projects/showcase/source/beacon.bin"),
    )?;
    let mut browser = AssetBrowser::with_index(&root, Default::default());
    browser.ask_mesh_textures = true;
    browser.start_intake(paths.clone(), None)?;
    wait_for_prompt(&mut browser);
    assert!(!root.join("assets").exists());
    let context = egui::Context::default();
    for events in [
        vec![],
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        let _ = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                browser.show_texture_prompt(ui.ctx());
            },
        );
    }
    finish_without_prompt(&mut browser);
    assert!(matches!(browser.outcome, Outcome::Cancelled));
    assert!(!root.join("source").exists() && !root.join("assets").exists());
    assert!(!root.join(FILE).exists());

    let cooker = std::env::var_os("ZEPH_TEST_COOKER").map(PathBuf::from);
    let missing = root.join("missing-cooker");
    browser.start_intake(
        paths.clone(),
        Some(cooker.clone().unwrap_or_else(|| missing.clone())),
    )?;
    wait_for_prompt(&mut browser);
    let progress = &browser.job.as_ref().unwrap().progress;
    let prompt = progress.texture_prompt.lock().unwrap().take().unwrap();
    assert_eq!(prompt.file, "Gate.gltf");
    assert_eq!(prompt.default, Encoding::Auto);
    assert_eq!(prompt.choice, None);
    prompt.answer.send(Some(Encoding::Rgba8))?;
    finish_without_prompt(&mut browser);
    let Outcome::Intake(report) = &browser.outcome else {
        panic!("expected intake report");
    };
    if cooker.is_some() {
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.imported.len(), 2);
        let project = Project::load(&root)?;
        for id in &report.imported {
            assert_eq!(project.reimport(id), Encoding::Rgba8);
        }
        browser.start_intake(paths, Some(missing))?;
        finish_without_prompt(&mut browser);
        assert!(matches!(&browser.outcome, Outcome::Intake(report) if report.reused.len() == 2));
    } else {
        assert_eq!(report.errors.len(), 2);
        assert!(
            report
                .errors
                .iter()
                .all(|error| error.contains("missing-cooker"))
        );
        assert!(!root.join(FILE).exists());
    }
    Ok(())
}
