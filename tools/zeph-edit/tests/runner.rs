use std::{fs, path::Path, process::Command};

use anyhow::Result;
use serde_json::Value;
use zeph_render::Project;

#[path = "runner/ordinary_properties.rs"]
mod ordinary_properties;
#[path = "runner/properties.rs"]
mod properties;

const PROJECT: &str = r#"{
  "version": 1,
  "title": "Original",
  "default_scene": "cube",
  "scenes": [
    {"id":"cube","title":"Cube","background":[0,0,0],"geometry":{"type":"cube","spin_radians_per_second":0.5}},
    {"id":"triangle","title":"Triangle","background":[0,0,0],"geometry":{"type":"triangle"}},
    {"id":"workshop","title":"Workshop","background":[0,0,0],"geometry":{"type":"entities","entities":[]}}
  ]
}"#;

fn editor(directory: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeph-edit"));
    command.current_dir(directory);
    command
}

#[test]
fn cli_save_keeps_a_split_project_and_rejects_partial_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("project.json"), PROJECT)?;
    let split = "game.zephproject";
    let result = editor(root)
        .args(["split-scenes", ".", "--output", split])
        .output()?;
    assert!(result.status.success(), "{result:?}");
    let commands = root.join("commands.json");
    let first = serde_json::json!({"command":"set_scene_title","scene":"cube","title":"Edited"});
    let bad = serde_json::json!({"command":"set_scene_title","scene":"missing","title":"Rejected"});
    fs::write(&commands, serde_json::to_vec(&[&first, &bad])?)?;
    let run = || {
        editor(root)
            .args(["apply", split, "commands.json", "--save"])
            .output()
    };
    assert!(!run()?.status.success());
    let manifest = root.join(split);
    assert_eq!(Project::load_manifest(&manifest)?.scenes[0].title, "Cube");
    fs::write(commands, serde_json::to_vec(&[first])?)?;
    let result = run()?;
    assert!(result.status.success(), "{result:?}");
    let edited = Project::load_manifest(&manifest)?;
    assert_eq!(edited.scenes[0].title, "Edited");
    assert!(edited.scene_documents().is_split());
    assert_eq!(fs::read(root.join("project.json"))?, PROJECT.as_bytes());
    Ok(())
}

#[test]
fn split_scene_cli_preserves_order_and_reopens_a_moved_document() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("project.json"), PROJECT)?;
    let output = editor(root)
        .args(["split-scenes", ".", "--output", "split.json"])
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let index = root.join("split.json");
    let mut document: Value = serde_json::from_slice(&fs::read(&index)?)?;
    assert!(document.get("scenes").is_none());
    let mut inspect = editor(root).args(["inspect", "split.json"]).output()?;
    assert!(inspect.status.success(), "{inspect:?}");
    let project = Project::load_manifest(&index)?;
    assert_eq!(
        project
            .scenes
            .iter()
            .map(|scene| scene.id.as_str())
            .collect::<Vec<_>>(),
        ["cube", "triangle", "workshop"]
    );
    let previous = root.join(document["scene_files"][1]["path"].as_str().unwrap());
    fs::create_dir(root.join("scenes/moved"))?;
    fs::rename(previous, root.join("scenes/moved/triangle.json"))?;
    assert!(Project::load_manifest(&index).is_err());
    document["scene_files"][1]["path"] = "scenes/moved/triangle.json".into();
    fs::write(&index, serde_json::to_vec(&document)?)?;
    inspect = editor(root)
        .args(["inspect", "split.json", "triangle"])
        .output()?;
    assert!(inspect.status.success(), "{inspect:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&inspect.stdout)?["geometry"]["type"],
        "triangle"
    );
    assert_eq!(fs::read(root.join("project.json"))?, PROJECT.as_bytes());
    Ok(())
}

#[test]
fn inspect_preview_and_install_edits_through_cli() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("project.json"), PROJECT)?;
    fs::write(
        root.join("commands.json"),
        r#"[
            {"command":"set_default_scene","scene":"triangle"},
            {"command":"set_scene_title","scene":"triangle","title":"Edited Triangle"},
            {"command":"undo"},
            {"command":"redo"}
        ]"#,
    )?;

    let inspected = editor(root).args(["inspect", ".", "cube"]).output()?;
    assert!(inspected.status.success(), "{inspected:?}");
    let inspected: Value = serde_json::from_slice(&inspected.stdout)?;
    assert_eq!(inspected["geometry"]["type"], "cube");
    assert_eq!(inspected["camera_editable"], true);

    let preview = editor(root)
        .args(["apply", ".", "commands.json"])
        .output()?;
    assert!(preview.status.success(), "{preview:?}");
    let preview: Value = serde_json::from_slice(&preview.stdout)?;
    assert_eq!(preview["default_scene"], "triangle");
    assert_eq!(preview["scenes"][1]["title"], "Edited Triangle");
    assert_eq!(preview["can_undo"], true);
    assert_eq!(preview["can_redo"], false);
    assert_eq!(fs::read_dir(root)?.count(), 2);

    let installed = editor(root)
        .args(["apply", ".", "commands.json", "--output", "result.json"])
        .output()?;
    assert!(installed.status.success(), "{installed:?}");
    let result = fs::read(root.join("result.json"))?;
    let result = Project::read_manifest(result.as_slice())?;
    assert_eq!(
        result.scenes[result.scene_index(None)?].title,
        "Edited Triangle"
    );
    assert_eq!(fs::read(root.join("project.json"))?, PROJECT.as_bytes());
    Ok(())
}

#[test]
fn failures_leave_existing_files_intact_and_emit_no_partial_manifest() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("project.json"), PROJECT)?;
    fs::write(root.join("keep.json"), b"keep original bytes")?;
    let apply = |output| {
        editor(root)
            .args(["apply", ".", "commands.json", "--output", output])
            .output()
    };

    for (script, diagnostic) in [
        (
            r#"[
                {"command":"set_project_title","title":"Partial"},
                {"command":"set_default_scene","scene":"missing"}
            ]"#,
            "command 2",
        ),
        (r#"[{"command":"undo","extra":0}]"#, "parse commands"),
    ] {
        fs::write(root.join("commands.json"), script)?;
        let failed = apply("absent.json")?;
        assert!(!failed.status.success(), "{failed:?}");
        assert!(String::from_utf8_lossy(&failed.stderr).contains(diagnostic));
        assert!(!root.join("absent.json").exists());
    }

    fs::write(
        root.join("commands.json"),
        r#"[{"command":"set_project_title","title":"Valid"}]"#,
    )?;
    for path in ["keep.json", "project.json", "missing/result.json"] {
        let failed = apply(path)?;
        assert!(!failed.status.success(), "{failed:?}");
    }
    assert_eq!(fs::read(root.join("project.json"))?, PROJECT.as_bytes());
    assert_eq!(fs::read(root.join("keep.json"))?, b"keep original bytes");
    assert_eq!(fs::read_dir(root)?.count(), 3);
    Ok(())
}

#[test]
fn creates_and_inspects_parented_entities_through_the_cli() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("project.json"), PROJECT)?;
    fs::write(
        root.join("commands.json"),
        r#"[
            {"command":"create_entity","scene":"workshop","entity":{"id":"root","name":"Root"}},
            {"command":"create_entity","scene":"workshop","entity":{"id":"child","name":"Child","parent":"root","visual":{"type":"cube"}}},
            {"command":"set_entity_transform","scene":"workshop","entity":"child","transform":{"translation":[1,2,3]}},
            {"command":"rename_entity","scene":"workshop","entity":"child","name":"Edited"},
            {"command":"undo"},
            {"command":"redo"}
        ]"#,
    )?;
    let result = editor(root)
        .args(["apply", ".", "commands.json", "--output", "result.json"])
        .output()?;
    assert!(result.status.success(), "{result:?}");
    let installed = root.join("saved");
    fs::create_dir(&installed)?;
    fs::copy(root.join("result.json"), installed.join("project.json"))?;
    let inspected = editor(&installed)
        .args(["inspect", ".", "workshop"])
        .output()?;
    assert!(inspected.status.success(), "{inspected:?}");
    let scene: Value = serde_json::from_slice(&inspected.stdout)?;
    let child = &scene["geometry"]["entities"][1];
    assert_eq!(child["id"], "child");
    assert_eq!(child["name"], "Edited");
    assert_eq!(child["parent"], "root");
    assert_eq!(
        child["transform"]["translation"],
        serde_json::json!([1.0, 2.0, 3.0])
    );
    assert_eq!(child["visual"]["type"], "cube");
    assert_eq!(fs::read(root.join("project.json"))?, PROJECT.as_bytes());
    Ok(())
}
