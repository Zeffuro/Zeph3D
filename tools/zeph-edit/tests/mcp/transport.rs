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

fn inspect_cli(project: &Path, entity: Option<&str>) -> Result<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeph-edit"));
    command.arg("inspect-properties").arg(project);
    if let Some(entity) = entity {
        command.args(["main", entity]);
    }
    let output = command.output()?;
    assert!(output.status.success(), "{output:?}");
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn animation_property_discovery_matches_cli_and_mcp_for_inline_and_shared_graphs() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let manifest = root.join("project.json");
    let component = zeph_render::ANIMATION_COMPONENT_ID;
    let graph = json!({
        "initial":"Idle",
        "states":[{"name":"Idle","clip":"Idle","looping":true}, {"name":"Move","clip":"Walk","looping":true}],
        "inputs":{"armed":false, "speed":0.5},
        "transitions":[
            {"from":"Idle","to":"Move","when":{"type":"input_equals","input":"armed","value":true}}
        ]
    });
    let sprite = |id, definition| {
        json!({
            "id":id,"name":id,"visual":{"type":"sprite","texture":"texture/checker","size":[1,1]},
            "components":[
                {"type":"zeph/sprite-animation","version":1,"fields":{"initial":"Idle","clips":[
                    {"name":"Idle","fps":12,"frames":[[0,0,1,1]]},
                    {"name":"Walk","fps":12,"frames":[[1,0,1,1]]}
                ]}},
                {"type":component,"version":1,"fields":definition}
            ]
        })
    };
    let graph_id = "animation-graph/pickup";
    let source = json!({
        "version":1,"title":"Animation properties","default_scene":"main",
        "animation_graphs":{ (graph_id): graph },
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{"type":"entities",
            "entities":[
                sprite("inline", graph.clone()),
                sprite("shared", json!({"graph":graph_id,"clips":{"Idle":"Walk","Walk":"Idle"}}))
            ]
        }}]
    });
    fs::write(&manifest, serde_json::to_vec(&source)?)?;
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase/assets/texture/checker.zasset"),
        root.join("assets/texture/checker.zasset"),
    )?;
    let mut mcp = Mcp::open(&manifest)?;
    mcp.initialize()?;
    let schema = inspect_cli(&manifest, None)?;
    assert_eq!(
        mcp.call("list_properties", json!({}))?["structuredContent"],
        schema
    );
    let descriptor = schema["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ty| ty["id"] == component)
        .unwrap();
    assert_eq!(descriptor["referenced_fields"][0]["id"], "state");
    assert_eq!(descriptor["referenced_fields"][0]["write"], false);
    assert_eq!(
        descriptor["referenced_fields_dynamic"]["kinds"],
        json!(["toggle", "number"])
    );

    for (entity, asset, first_clip) in [
        ("inline", Value::Null, "Idle"),
        ("shared", json!(graph_id), "Walk"),
    ] {
        let report = inspect_cli(&manifest, Some(entity))?;
        let target = json!({"scene":"main","entity":entity});
        assert_eq!(
            mcp.call("inspect_properties", target.clone())?["structuredContent"],
            report
        );
        let animator = &report["components"][component];
        assert_eq!(animator["animation_graph"]["asset"], asset);
        assert_eq!(animator["animation_graph"]["states"][0]["clip"], first_clip);
        assert_eq!(
            animator["animation_graph"]["transitions"][0]["when"]["input"],
            "armed"
        );
        let fields = &animator["referenced_fields"];
        assert_eq!(fields[0]["id"], "state");
        assert!(fields[0].get("default").is_none());
        assert_eq!(fields[1]["id"], "armed");
        assert_eq!(fields[1]["default"], false);
        assert_eq!(fields[1]["write"], true);
        assert_eq!(fields[2]["id"], "speed");
        assert_eq!(fields[2]["kind"], "number");
        assert_eq!(fields[2]["default"], 0.5);
        let patch = json!({"revision":0,"edits":[{
            "scene":"main","entities":[entity],"component":component,"fields":{"state":"Move"}
        }]});
        assert_eq!(mcp.call("set_properties", patch)?["isError"], true);
        assert_eq!(
            mcp.call("inspect_properties", target)?["structuredContent"],
            report
        );
    }
    mcp.close()
}

#[test]
fn registered_property_inspection_matches_cli_and_mcp_for_both_patrol_versions() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let manifest = directory.path().join("project.json");
    let component = "showcase/patrol";
    let source = json!({
        "version":1,"title":"Patrol properties","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"legacy","name":"Legacy","components":[
                    {"type":component,"version":1,"fields":{"enabled":false}}
                ]},
                {"id":"current","name":"Current","components":[
                    {"type":component,"version":2,"fields":{"range":3.0}}
                ]},
                {"id":"opaque","name":"Opaque","components":[
                    {"type":component,"version":99,"required":false,"fields":{"future_field":[1,"two"]}}
                ]},
                {"id":"plain","name":"Plain"}
            ]
        }}]
    });
    let original = serde_json::to_vec(&source)?;
    fs::write(&manifest, &original)?;
    let mut mcp = Mcp::open(&manifest)?;
    mcp.initialize()?;
    let catalog = inspect_cli(&manifest, None)?;
    assert_eq!(
        mcp.call("list_properties", json!({}))?["structuredContent"],
        catalog
    );
    let catalog_fields = &catalog["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ty| ty["id"] == component)
        .unwrap()["referenced_fields"];
    let script_fields = catalog_fields.as_array().unwrap();
    assert_eq!(script_fields.len(), 4);
    for (id, kind, writable) in [
        ("enabled", "bool", true),
        ("speed", "number", true),
        ("range", "number", true),
        ("distance", "number", false),
    ] {
        let field = script_fields
            .iter()
            .find(|field| field["id"] == id)
            .unwrap();
        assert_eq!(field["read"], true);
        assert_eq!(field["write"], writable);
        assert_eq!(field["kind"]["type"], kind);
        assert!(!field["label"].as_str().unwrap().is_empty());
        assert!(!field["description"].as_str().unwrap().is_empty());
        assert!(field.get("value").is_none());
        assert!(field.get("default").is_none());
    }

    let inspect = |mcp: &mut Mcp, entity: &str| -> Result<Value> {
        Ok(mcp.call(
            "inspect_properties",
            json!({"scene":"main","entity":entity}),
        )?["structuredContent"]
            .clone())
    };
    let mut expected = Vec::new();
    for (entity, version, speed, enabled) in [("legacy", 1, 1.0, false), ("current", 2, 1.5, true)]
    {
        let report = inspect(&mut mcp, entity)?;
        assert_eq!(report, inspect_cli(&manifest, Some(entity))?);
        let patrol = &report["components"][component];
        assert_eq!(patrol["version"], version);
        assert_eq!(patrol["referenced_fields"], *catalog_fields);
        let fields = &patrol["fields"];
        assert_eq!(fields["speed"]["value"], speed);
        assert_eq!(fields["speed"]["schema"]["default"], speed);
        assert_eq!(fields["speed"]["authored"], false);
        assert_eq!(
            fields["speed"]["schema"]["runtime"],
            json!({"read":false,"write":false})
        );
        assert_eq!(fields["enabled"]["value"], enabled);
        assert_eq!(fields["enabled"]["authored"], !enabled);
        assert!(fields.get("distance").is_none());
        if version == 2 {
            assert_eq!(fields["range"]["value"], 3.0);
            assert_eq!(fields["range"]["authored"], true);
        } else {
            assert!(fields.get("range").is_none());
        }
        expected.push((entity, report));
    }
    let plain = inspect(&mut mcp, "plain")?;
    assert_eq!(plain, inspect_cli(&manifest, Some("plain"))?);
    assert!(plain["components"].get(component).is_none());
    let opaque = inspect(&mut mcp, "opaque")?;
    assert_eq!(opaque, inspect_cli(&manifest, Some("opaque"))?);
    assert_eq!(
        opaque["components"][component],
        json!({"version":99,"required":false,"schema_available":false,
            "stored_fields":{"future_field":[1,"two"]}})
    );

    let rejected = mcp.call(
        "set_properties",
        json!({"revision":0,"edits":[
            {"scene":"main","entities":["legacy"],"component":component,"fields":{"speed":2.5}},
            {"scene":"main","entities":["current"],"component":component,"fields":{"distance":1.0}}
        ]}),
    )?;
    assert_eq!(rejected["isError"], true);
    assert!(
        rejected["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("distance")
    );
    for (entity, report) in &expected {
        assert_eq!(inspect(&mut mcp, entity)?, *report);
    }
    let edit = mcp.call("set_properties", json!({"revision":0,"edits":[{
        "scene":"main","entities":["legacy","current"],"component":component,"fields":{"speed":2.5}
    }]}))?;
    assert_eq!(
        edit["structuredContent"],
        json!({"changed":true,"revision":1})
    );
    assert_eq!(
        mcp.call("save_copy", json!({"revision":1,"filename":"changed.json"}))?["structuredContent"]
            ["filename"],
        "changed.json"
    );
    assert_eq!(fs::read(&manifest)?, original);
    for (entity, mut report) in expected {
        let speed = &mut report["components"][component]["fields"]["speed"];
        speed["value"] = json!(2.5);
        speed["authored"] = json!(true);
        report["revision"] = json!(1);
        assert_eq!(inspect(&mut mcp, entity)?, report);
        report["revision"] = json!(0);
        assert_eq!(
            inspect_cli(&directory.path().join("changed.json"), Some(entity))?,
            report
        );
    }
    assert_eq!(
        inspect_cli(&directory.path().join("changed.json"), Some("opaque"))?,
        opaque
    );
    mcp.close()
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
