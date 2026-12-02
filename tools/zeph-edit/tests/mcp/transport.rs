use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use anyhow::Result;
use serde_json::{Value, json};

const PROJECT: &str = r#"{"version":1,"title":"Studio","default_scene":"main","scenes":[{
    "id":"main","title":"Main","background":[0,0,0],"geometry":{"type":"entities",
    "entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"}}]}}]}"#;

struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Mcp {
    fn open(manifest: &Path) -> Result<Self> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_zeph-edit"))
            .arg("mcp")
            .arg(manifest)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        })
    }

    fn send(&mut self, message: Value) -> Result<()> {
        writeln!(self.input, "{message}")?;
        self.input.flush()?;
        Ok(())
    }

    fn reply(&mut self) -> Result<Value> {
        let mut line = Vec::new();
        self.output.read_until(b'\n', &mut line)?;
        Ok(serde_json::from_slice(&line)?)
    }

    fn initialize(&mut self) -> Result<()> {
        self.send(
            json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
                "protocolVersion":"2025-11-25","capabilities":{},
                "clientInfo":{"name":"zeph-test","version":"1"}
            }}),
        )?;
        assert_eq!(self.reply()?["id"], 0);
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
    }

    fn call(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.send(
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name":name,"arguments":arguments
            }}),
        )?;
        let reply = self.reply()?;
        assert_eq!(reply["id"], 1);
        Ok(reply["result"].clone())
    }

    fn close(self) -> Result<()> {
        let Self {
            mut child, input, ..
        } = self;
        drop(input);
        assert!(child.wait()?.success());
        Ok(())
    }
}

#[test]
fn property_mcp_recovers_from_oversized_and_invalid_utf8_records() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let manifest = directory.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let mut mcp = Mcp::open(&manifest)?;
    mcp.initialize()?;
    mcp.input.write_all(&vec![b' '; 512 * 1024 + 128])?;
    mcp.input.write_all(b"\n")?;
    let oversized = mcp.reply()?;
    assert_eq!(oversized["error"]["code"], -32600);
    assert_eq!(oversized["id"], Value::Null);

    mcp.input.write_all(b"{\"invalid\":\"\xff\"}\n")?;
    let malformed = mcp.reply()?;
    assert_eq!(malformed["error"]["code"], -32700);
    assert_eq!(malformed["id"], Value::Null);
    assert_eq!(
        mcp.call("inspect_project", json!({}))?["structuredContent"]["revision"],
        0
    );
    mcp.close()
}

fn split_scene(index: &Path) -> Result<PathBuf> {
    let manifest: Value = serde_json::from_slice(&fs::read(index)?)?;
    assert!(manifest.get("scenes").is_none());
    Ok(index
        .parent()
        .unwrap()
        .join(manifest["scene_files"][0]["path"].as_str().unwrap()))
}

#[test]
fn property_mcp_preserves_split_copies_and_rejects_external_scene_changes() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::write(root.join("project.json"), PROJECT)?;
    let output = Command::new(env!("CARGO_BIN_EXE_zeph-edit"))
        .current_dir(root)
        .args([
            "split-scenes",
            "project.json",
            "--output",
            "source.zephproject",
        ])
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let manifest = root.join("source.zephproject");
    let original = fs::read(&manifest)?;
    let scene = split_scene(&manifest)?;
    let baseline_scene = fs::read_to_string(&scene)?;
    let mut mcp = Mcp::open(&manifest)?;
    mcp.initialize()?;
    let edit = mcp.call(
        "edit_project",
        json!({"revision":0,"edit":{
            "command":"set_scene_title","scene":"main","title":"Edited"
        }}),
    )?;
    assert_eq!(edit["structuredContent"]["revision"], 1);

    for filename in ["copy.json", "copy.zephproject"] {
        assert_eq!(
            mcp.call("save_copy", json!({"revision":1,"filename":filename}))?["structuredContent"]
                ["filename"],
            filename
        );
        let copied = split_scene(&root.join(filename))?;
        assert_ne!(copied, scene);
        assert!(fs::read_to_string(copied)?.contains("Edited"));
    }
    assert_eq!(fs::read(&manifest)?, original);
    assert_eq!(fs::read_to_string(&scene)?, baseline_scene);

    let external = baseline_scene.replace("Main", "External");
    fs::write(&scene, &external)?;
    let conflict = mcp.call("save_project", json!({"revision":1}))?;
    assert_eq!(conflict["isError"], true);
    assert!(
        conflict["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("changed on disk")
    );
    assert_eq!(fs::read(&manifest)?, original);
    assert_eq!(fs::read_to_string(&scene)?, external);
    assert_eq!(
        mcp.call(
            "save_copy",
            json!({"revision":1,"filename":"recovery.json"})
        )?["structuredContent"]["filename"],
        "recovery.json"
    );
    assert!(fs::read_to_string(split_scene(&root.join("recovery.json"))?)?.contains("Edited"));
    mcp.close()
}

#[cfg(unix)]
#[test]
fn property_mcp_rejects_copy_and_save_after_project_root_is_retargeted() -> Result<()> {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let original = root.join("original");
    let other = root.join("other");
    let alias = root.join("project");
    for path in [&original, &other] {
        fs::create_dir(path)?;
        fs::write(path.join("project.json"), PROJECT)?;
    }
    symlink(&original, &alias)?;
    let mut mcp = Mcp::open(&alias)?;
    mcp.initialize()?;
    fs::remove_file(&alias)?;
    symlink(&other, &alias)?;

    for (name, arguments) in [
        ("save_copy", json!({"revision":0,"filename":"copy.json"})),
        ("save_project", json!({"revision":0})),
    ] {
        let response = mcp.call(name, arguments)?;
        assert_eq!(response["isError"], true);
        assert!(
            response["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("directory changed")
        );
    }
    for path in [&original, &other] {
        assert_eq!(fs::read_to_string(path.join("project.json"))?, PROJECT);
        assert!(!path.join("copy.json").exists());
    }
    mcp.close()
}
