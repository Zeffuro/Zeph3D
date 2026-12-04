use super::*;
use zeph_render::editing::{EditCommand, EditSession, RuntimeUiEdit};
use zeph_render::{GameplayItem, GameplayItems, GameplayValue, RuntimeUiMode};

const PROJECT: &str = r#"{
    "version": 1,
    "title": "UI fixture",
    "default_scene": "first",
    "scenes": [
        {"id":"first","title":"First","background":[0,0,0],
         "geometry":{"type":"input_workshop"},
         "runtime_ui":{"document":"ui/workshop","font":"texture/canvas-font"}},
        {"id":"second","title":"Second","background":[0,0,0],
         "geometry":{"type":"input_workshop"},
         "runtime_ui":{"document":"ui/workshop","font":"texture/canvas-font"}}
    ]
}"#;
pub(super) const DOCUMENT: &[u8] =
    include_bytes!("../../../../../projects/showcase/assets/ui/workshop.json");
pub(super) const FONT: &[u8] =
    include_bytes!("../../../../../projects/showcase/assets/texture/canvas-font.zasset");
const CHECKER: &[u8] =
    include_bytes!("../../../../../projects/showcase/assets/texture/checker.zasset");
const UI_PATH: &str = "assets/ui/workshop.json";

#[test]
fn item_list_icons_are_checked_and_packaged_with_the_gameplay_values() -> Result<()> {
    let fixture = Fixture::new()?;
    let manifest = fixture.project.join(MANIFEST);
    let base = br#"{
      "version":1,"title":"Inventory","default_scene":"first",
      "scenes":[{"id":"first","title":"First","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}],
      "game_variables":{"inventory":{"items":[{"id":"beacon","label":"Beacon"}]}}
    }"#;
    fs::write(&manifest, base)?;
    let icon = AssetId::parse("texture/checker")?;
    let mut session = EditSession::load(&fixture.project)?;
    let command = || -> Result<EditCommand> {
        Ok(EditCommand::SetGameVariable {
            name: "inventory".into(),
            value: Some(GameplayValue::Items(
                GameplayItems::try_from(vec![GameplayItem {
                    id: "beacon".into(),
                    label: "Beacon".into(),
                    icon: Some(icon.to_string()),
                }])
                .map_err(anyhow::Error::msg)?,
            )),
        })
    };
    let error = session.execute(command()?).unwrap_err();
    assert!(format!("{error:#}").contains(icon.as_str()), "{error:#}");
    assert!(session.project().asset_ids().next().is_none());
    assert!(!session.can_undo());

    fixture.write_asset(icon.as_str(), CHECKER)?;
    session.execute(command()?)?;
    assert_eq!(session.project().cooked_asset_ids().next(), Some(&icon));
    session.execute(EditCommand::Undo {})?;
    assert!(session.project().cooked_asset_ids().next().is_none());
    let texture = fixture.project.join("assets").join(icon.relative_path());
    fs::remove_file(&texture)?;
    let error = session.execute(command()?).unwrap_err();
    assert!(format!("{error:#}").contains(icon.as_str()), "{error:#}");
    assert!(session.project().cooked_asset_ids().next().is_none());
    fixture.write_asset(icon.as_str(), CHECKER)?;
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project().cooked_asset_ids().next(), Some(&icon));
    fs::write(&manifest, session.manifest_json()?)?;

    fs::remove_file(texture)?;
    let error = pack(&fixture.player, &manifest, &fixture.output).unwrap_err();
    assert!(format!("{error:#}").contains(icon.as_str()), "{error:#}");
    fixture.assert_absent()?;
    fixture.write_asset(icon.as_str(), CHECKER)?;
    pack(&fixture.player, &manifest, &fixture.output)?;
    let relocated = fixture.root.path().join("moved game");
    fs::rename(&fixture.output, &relocated)?;
    fs::rename(&fixture.project, fixture.root.path().join("parked source"))?;
    assert_eq!(
        fs::read(relocated.join("assets").join(icon.relative_path()))?,
        CHECKER
    );
    assert_eq!(
        Project::load(&relocated)?.cooked_asset_ids().next(),
        Some(&icon)
    );
    Ok(())
}

#[test]
fn button_sound_edit_and_relocated_package_keep_typed_wav_dependencies() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PROJECT)?;
    fixture.write_asset("texture/canvas-font", FONT)?;
    fs::create_dir_all(fixture.project.join("assets/ui"))?;
    fs::create_dir_all(fixture.project.join("assets/audio"))?;
    fs::write(
        fixture.project.join(UI_PATH),
        br#"{
          "schema_version": 2, "startup_layer": "pause",
          "button_appearances": {"menu": {}},
          "nodes": [{"id":1,"layer":"pause","kind":{"type":"button","intent":"resume"},"button_appearance":"menu"}]
        }"#,
    )?;
    let mut session = EditSession::load(&fixture.project)?;
    let doc = AssetId::parse("ui/workshop")?;
    let cue = AssetId::parse("audio/press")?;
    let mut sounds = session
        .project()
        .runtime_ui(&doc)
        .unwrap()
        .button_appearances["menu"]
        .sounds
        .clone();
    sounds.hover = Some(cue.clone());
    sounds.activate = Some(cue.clone());
    let change = || EditCommand::EditRuntimeUi {
        document: doc.clone(),
        operation: RuntimeUiEdit::SetButtonSounds {
            name: "menu".into(),
            sounds: Box::new(sounds.clone()),
        },
    };
    assert!(format!("{:#}", session.execute(change()).unwrap_err()).contains("audio/press"));
    let wav = b"RIFF(\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0data\x04\0\0\0\x10\x02\x01\x12";
    let source = fixture.project.join("assets/audio/press.wav");
    fs::write(&source, wav)?;
    fs::write(fixture.project.join("assets/audio/unreferenced.wav"), wav)?;
    session.execute(change())?;
    assert!(session.project().button_sound_path(&cue).is_some());
    session.execute(EditCommand::Undo {})?;
    assert!(session.project().button_sound_asset_ids().next().is_none());
    session.execute(EditCommand::Redo {})?;
    let manifest = fixture.project.join("edited.json");
    fs::write(&manifest, session.manifest_json()?)?;

    fs::write(&source, b"wrong format")?;
    let error = pack(&fixture.player, &manifest, &fixture.output).unwrap_err();
    assert!(format!("{error:#}").contains("audio/press"), "{error:#}");
    fixture.assert_absent()?;
    fs::write(source, wav)?;
    pack(&fixture.player, &manifest, &fixture.output)?;
    let relocated = fixture.root.path().join("moved package");
    fs::rename(&fixture.output, &relocated)?;
    fs::rename(&fixture.project, fixture.root.path().join("moved source"))?;
    assert_eq!(names(&relocated.join("assets/audio"))?, ["press.wav"]);
    assert_eq!(fs::read(relocated.join("assets/audio/press.wav"))?, wav);
    let project = Project::load(&relocated)?;
    assert_eq!(
        project.runtime_ui(&doc).unwrap().button_appearances["menu"]
            .sounds
            .activate
            .as_ref(),
        Some(&cue)
    );
    assert_eq!(
        project.button_sound_path(&cue),
        Some(
            relocated
                .join("assets/audio/press.wav")
                .canonicalize()?
                .as_path()
        )
    );
    Ok(())
}

#[test]
fn exports_shared_runtime_ui_document_and_font_once() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PROJECT)?;
    fixture.write_asset("texture/canvas-font", FONT)?;
    fs::create_dir_all(fixture.project.join("assets/ui"))?;
    fs::write(fixture.project.join(UI_PATH), DOCUMENT)?;
    fs::write(
        fixture.project.join("assets/ui/unused.json"),
        b"unreferenced",
    )?;

    fixture.pack()?;

    assert_eq!(names(&fixture.output.join("assets/ui"))?, ["workshop.json"]);
    assert_eq!(
        names(&fixture.output.join("assets/texture"))?,
        ["canvas-font.zasset"]
    );
    assert_eq!(fs::read(fixture.output.join(UI_PATH))?, DOCUMENT);
    let project = Project::load(&fixture.output)?;
    let id = project.runtime_ui_asset_ids().next().unwrap();
    assert_eq!(id.as_str(), "ui/workshop");
    assert!(project.runtime_ui(id).is_some());

    let mut session = EditSession::load(&fixture.output)?;
    session.execute(EditCommand::SetSceneTitle {
        scene: "first".into(),
        title: "Edited workshop".into(),
    })?;
    let alternate = fixture.output.join("alternate.json");
    fs::write(&alternate, session.manifest_json()?)?;
    let reopened = Project::load_manifest(&alternate)?;
    assert_eq!(reopened.scenes[0].title, "Edited workshop");
    assert_eq!(reopened.scenes[0].runtime_ui_id(), Some(id));
    assert_eq!(reopened.runtime_ui(id), project.runtime_ui(id));
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, PROJECT.as_bytes());
    assert_eq!(fs::read(fixture.output.join(UI_PATH))?, DOCUMENT);
    Ok(())
}

#[test]
fn exports_project_default_runtime_ui_with_scene_override_and_opt_out() -> Result<()> {
    let fixture = Fixture::new()?;
    let source = br#"{
        "version":1,"title":"Project UI","default_scene":"title",
        "game_variables":{"score":7},
        "default_runtime_ui":{"document":"ui/hud","font":"texture/canvas-font",
            "gameplay_labels":[{"widget":1,"variable":"game/score","prefix":"Score "}]},
        "scenes":[
            {"id":"title","title":"Title","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]},
             "runtime_ui":{"document":"ui/title","font":"texture/canvas-font"}},
            {"id":"level-one","title":"Level One","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]}},
            {"id":"cutscene","title":"Cutscene","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]}}
        ]
    }"#;
    let hud = br#"{"schema_version":1,"nodes":[
        {"id":1,"kind":{"type":"label"},"text":"Score"},
        {"id":2,"kind":{"type":"image"},"image":{"texture":"texture/checker"},
         "layout":{"size":[32,32]}}
    ]}"#;
    let title = br#"{"schema_version":2,"startup_layer":"pause",
        "layers":[{"layer":"pause","focus":1}],"nodes":[
            {"id":1,"layer":"pause","kind":{"type":"button",
             "intent":{"host_action":{"id":"scene/start/level-two"}}},"text":"Start"}
        ]}"#;
    let ui_dir = fixture.project.join("assets/ui");
    fs::create_dir_all(&ui_dir)?;
    fs::write(ui_dir.join("hud.json"), hud)?;
    fs::write(ui_dir.join("title.json"), title)?;
    fixture.write_asset("texture/canvas-font", FONT)?;

    let mut session = EditSession::read_manifest(source.as_slice())?;
    session.execute(EditCommand::CreateScene {
        id: "level-two".into(),
        title: "Level Two".into(),
    })?;
    session.execute(EditCommand::SetSceneRuntimeUiMode {
        scene: "cutscene".into(),
        mode: RuntimeUiMode::Disabled,
    })?;
    fs::write(fixture.project.join(MANIFEST), session.manifest_json()?)?;

    let error = fixture.pack().unwrap_err();
    assert!(
        format!("{error:#}").contains("texture/checker"),
        "{error:#}"
    );
    fixture.assert_absent()?;
    fixture.write_asset("texture/checker", CHECKER)?;
    fixture.pack()?;

    let manifest = fs::read_to_string(fixture.output.join(MANIFEST))?;
    assert_eq!(manifest.matches("\"default_runtime_ui\"").count(), 1);
    assert_eq!(manifest.matches("\"runtime_ui\"").count(), 1);
    assert_eq!(
        names(&fixture.output.join("assets/ui"))?,
        ["hud.json", "title.json"]
    );
    assert_eq!(
        names(&fixture.output.join("assets/texture"))?,
        ["canvas-font.zasset", "checker.zasset"]
    );
    assert_eq!(fs::read(fixture.output.join("assets/ui/hud.json"))?, hud);
    assert_eq!(
        fs::read(fixture.output.join("assets/ui/title.json"))?,
        title
    );

    let package = Project::load(&fixture.output)?;
    let hud = AssetId::parse("ui/hud")?;
    let title = AssetId::parse("ui/title")?;
    assert_eq!(package.default_runtime_ui_id(), Some(&hud));
    assert_eq!(
        package.game_variables().get("score"),
        Some(&GameplayValue::Integer(7))
    );
    for (scene, mode, document) in [
        ("title", RuntimeUiMode::Override, Some(&title)),
        ("level-one", RuntimeUiMode::Inherit, Some(&hud)),
        ("cutscene", RuntimeUiMode::Disabled, None),
        ("level-two", RuntimeUiMode::Inherit, Some(&hud)),
    ] {
        let scene = &package.scenes[package.scene_index(Some(scene))?];
        assert_eq!(scene.runtime_ui_mode(), mode);
        assert_eq!(scene.runtime_ui_id(), document);
        assert_eq!(
            scene.hud_gameplay_label(1).map(|label| label.variable),
            (document == Some(&hud)).then(|| "game/score".to_owned())
        );
    }
    Ok(())
}

#[test]
fn exports_runtime_ui_with_named_full_screen_pages() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PROJECT)?;
    fixture.write_asset("texture/canvas-font", FONT)?;
    let source = fixture.project.join(UI_PATH);
    fs::create_dir_all(source.parent().unwrap())?;
    let document = br#"{
        "schema_version":3,"startup_layer":"main-menu",
        "layers":[{"layer":"main-menu","focus":2},{"layer":"credits","focus":4}],
        "nodes":[
            {"id":1,"layer":"main-menu","kind":{"type":"panel"},"layout":{"anchor":["stretch","stretch"]}},
            {"id":2,"parent":1,"kind":{"type":"button","intent":{"open_page":{"page":"credits"}}},"text":"Credits"},
            {"id":3,"layer":"credits","kind":{"type":"panel"},"layout":{"anchor":["stretch","stretch"]}},
            {"id":4,"parent":3,"kind":{"type":"button","intent":"back"},"text":"Return"}
        ]
    }"#;
    fs::write(source, document)?;
    fixture.pack()?;

    let package = Project::load(&fixture.output)?;
    let id = AssetId::parse("ui/workshop")?;
    let ui = package
        .runtime_ui(&id)
        .context("Missing packaged UI document")?;
    assert_eq!(ui.startup_layer.as_str(), "main-menu");
    assert_eq!(ui.named_pages().count(), 2);
    assert_eq!(fs::read(fixture.output.join(UI_PATH))?, document);
    Ok(())
}

#[test]
fn authored_runtime_ui_snapshot_exports_without_the_overridden_source() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PROJECT)?;
    fixture.write_asset("texture/canvas-font", FONT)?;
    let source = fixture.project.join(UI_PATH);
    fs::create_dir_all(source.parent().unwrap())?;
    fs::write(&source, DOCUMENT)?;
    let id = AssetId::parse("ui/workshop")?;
    let mut session = EditSession::load(&fixture.project)?;
    session.execute(EditCommand::EditRuntimeUi {
        document: id.clone(),
        operation: RuntimeUiEdit::SetText {
            widget: 3,
            text: "STAGED HUD".into(),
        },
    })?;
    let manifest = session.manifest_json()?;
    let alternate = fixture.project.join("alternate.json");
    fs::write(&alternate, &manifest)?;
    let reopened = Project::load_manifest(&alternate)?;
    assert_eq!(reopened.runtime_ui(&id), session.project().runtime_ui(&id));
    assert_eq!(fs::read(&source)?, DOCUMENT);

    fs::write(&source, b"broken source")?;
    pack(&fixture.player, &alternate, &fixture.output)?;
    assert!(!fixture.output.join(UI_PATH).exists());
    assert_eq!(fs::read(fixture.output.join(MANIFEST))?, manifest);
    let packaged = Project::load(&fixture.output)?;
    assert_eq!(packaged.runtime_ui(&id), reopened.runtime_ui(&id));
    assert!(
        packaged
            .scenes
            .iter()
            .all(|scene| scene.runtime_ui_id() == Some(&id))
    );
    assert_eq!(
        fs::read(fixture.project.join(MANIFEST))?,
        PROJECT.as_bytes()
    );
    assert_eq!(fs::read(&source)?, b"broken source");
    Ok(())
}

#[test]
fn invalid_or_unreferenced_manifest_overrides_leave_no_package() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.write_asset("texture/canvas-font", FONT)?;
    let panel = "X".repeat(256);
    let oversized = (1..=3)
        .map(|id| format!(r#"{{"id":{id},"kind":{{"type":"label"}},"text":"{panel}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    for (id, version, nodes, expected) in [
        ("ui/unused", 1, "", "is not referenced by any scene"),
        ("ui/workshop", 0, "", "unsupported UI schema version 0"),
        (
            "ui/workshop",
            1,
            &oversized,
            "runtime UI exceeds the vertex submission limit",
        ),
    ] {
        let manifest = format!(
            r#"{},"runtime_ui_overrides":{{"{id}":{{"schema_version":{version},"nodes":[{nodes}]}}}}}}"#,
            PROJECT.strip_suffix('}').unwrap()
        );
        fs::write(fixture.project.join(MANIFEST), manifest)?;
        let error = fixture.pack().unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        fixture.assert_absent()?;
    }
    Ok(())
}

#[test]
fn missing_invalid_or_mismatched_runtime_ui_assets_leave_no_package() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), PROJECT)?;
    fixture.write_asset("texture/canvas-font", FONT)?;

    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("find runtime UI document ui/workshop"));
    fixture.assert_absent()?;

    fs::create_dir_all(fixture.project.join("assets/ui"))?;
    fs::write(
        fixture.project.join(UI_PATH),
        br#"{"schema_version":0,"nodes":[]}"#,
    )?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("validate runtime UI document ui/workshop"));
    fixture.assert_absent()?;

    fs::write(
        fixture.project.join(UI_PATH),
        br#"{"schema_version":1,"nodes":[
            {"id":1,"layer":"settings","kind":{
                "type":"slider","setting":"master_volume","min":0.0,"max":1.0,"step":0.1,"value":1.0
            }}
        ]}"#,
    )?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("unsupported runtime menu slider or range"));
    fixture.assert_absent()?;

    let panel = "X".repeat(256);
    let nodes = (1..=3)
        .map(|id| format!(r#"{{"id":{id},"kind":{{"type":"label"}},"text":"{panel}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    fs::write(
        fixture.project.join(UI_PATH),
        format!(r#"{{"schema_version":1,"nodes":[{nodes}]}}"#),
    )?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("runtime UI exceeds the vertex submission limit"));
    fixture.assert_absent()?;

    fs::write(fixture.project.join(UI_PATH), DOCUMENT)?;
    let bad_font = PROJECT.replace("texture/canvas-font", "texture/checker");
    fs::write(fixture.project.join(MANIFEST), bad_font)?;
    fixture.write_asset("texture/checker", CHECKER)?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("runtime UI font texture/checker expects 128x64"));
    fixture.assert_absent()
}
