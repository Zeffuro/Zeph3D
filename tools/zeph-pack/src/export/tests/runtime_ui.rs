use super::*;
use zeph_render::editing::{EditCommand, EditSession, RuntimeUiEdit};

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
        ("ui/workshop", 2, "", "unsupported UI schema version 2"),
        (
            "ui/workshop",
            1,
            &oversized,
            "exceed the vertex submission limit",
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
        br#"{"schema_version":2,"nodes":[]}"#,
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
    assert!(
        format!("{error:#}").contains("runtime UI and scene exceed the vertex submission limit")
    );
    fixture.assert_absent()?;

    fs::write(fixture.project.join(UI_PATH), DOCUMENT)?;
    let bad_font = PROJECT.replace("texture/canvas-font", "texture/checker");
    fs::write(fixture.project.join(MANIFEST), bad_font)?;
    fixture.write_asset("texture/checker", CHECKER)?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("runtime UI font texture/checker expects 128x64"));
    fixture.assert_absent()
}
