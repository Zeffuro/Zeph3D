use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

use anyhow::Result;
use serde_json::{Value, json};

#[path = "mcp/transport.rs"]
mod transport;

#[test]
fn property_mcp_session_discovers_edits_recovers_and_saves_a_reopenable_copy() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let source = json!({"version":1,"title":"Studio","default_scene":"main",
    "prefabs":{"health-pickup":{"version":1,"entities":[{"id":"shape","name":"Shape"}]}},
    "scenes":[{
    "id":"main","title":"Main","background":[0,0,0],"geometry":{"type":"entities",
    "entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"},"components":[
        {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawner"}}
    ]}]}}]})
    .to_string();
    let manifest = directory.path().join("project.json");
    fs::write(&manifest, &source)?;
    let scripts = directory.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawner.luau"),
        "--@property {\"name\":\"pickup\",\"type\":\"prefab\",\"default\":null}\nreturn function() return {} end\n",
    )?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_zeph-edit"))
        .arg("mcp")
        .arg(&manifest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut request = |method: &str, params: Value, id: Option<u32>| -> Result<Value> {
        let mut message = json!({"jsonrpc":"2.0","method":method,"params":params});
        if let Some(id) = id {
            message["id"] = id.into();
        }
        writeln!(input, "{message}")?;
        input.flush()?;
        if id.is_none() {
            return Ok(Value::Null);
        }
        let mut line = String::new();
        output.read_line(&mut line)?;
        let reply: Value = serde_json::from_str(&line)?;
        assert_eq!(reply["id"], message["id"]);
        Ok(reply)
    };
    assert!(request("tools/list", json!({}), Some(1))?["error"].is_object());
    let init = request(
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},
       "clientInfo":{"name":"zeph-test","version":"1"}}),
        Some(2),
    )?;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    request("notifications/initialized", json!({}), None)?;
    assert!(init["result"]["capabilities"]["resources"].is_object());
    let resources = request("resources/list", json!({}), Some(10))?;
    let uri = &resources["result"]["resources"][0]["uri"];
    let help = request("resources/read", json!({"uri":uri}), Some(11))?;
    assert!(
        help["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("set-properties")
    );
    let missing = request(
        "resources/read",
        json!({"uri":"zeph://reference/missing"}),
        Some(12),
    )?;
    assert_eq!(missing["error"]["code"], -32002);
    let listed = request("tools/list", json!({}), Some(3))?;
    assert!(
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "set_properties")
    );
    let mut call = |name, args| -> Result<Value> {
        Ok(
            request("tools/call", json!({"name":name,"arguments":args}), Some(4))?["result"]
                .clone(),
        )
    };
    let target = json!({"scene":"main","entity":"actor"});
    let project = call("inspect_project", json!({}))?;
    assert_eq!(
        project["structuredContent"]["project"]["prefabs"],
        json!(["health-pickup"])
    );
    let initial = call("inspect_properties", target.clone())?;
    assert_eq!(initial["structuredContent"]["revision"], 0);
    let field = "script_property/script/spawner/pickup";
    let snapshot = |report: &Value| {
        report["structuredContent"]["components"]["zeph/luau-script"]["fields"][field].clone()
    };
    assert_eq!(snapshot(&initial)["schema"]["kind"], "prefab");
    assert_eq!(snapshot(&initial)["schema"]["runtime"]["write"], false);
    let make_patch = |prefab| {
        json!({"revision":0,"edits":[
            {"scene":"main","entities":["actor"],"component":"zeph/transform","fields":{"translation":[2,1,3]}},
            {"scene":"main","entities":["actor"],"component":"zeph/luau-script",
                "fields":{ (field):{"type":"prefab","value":prefab}} }
        ]})
    };
    let bad = call("set_properties", make_patch("missing"))?;
    assert_eq!(bad["isError"], true);
    assert!(
        bad["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown prefab")
    );
    assert_eq!(
        call("inspect_properties", target.clone())?["structuredContent"],
        initial["structuredContent"]
    );
    let patch = make_patch("health-pickup");
    let changed = call("set_properties", patch.clone())?;
    let rev = &changed["structuredContent"]["revision"];
    assert_eq!(rev, 1);
    assert_eq!(call("set_properties", patch)?["isError"], true);
    let after = call("inspect_properties", target)?;
    assert_eq!(
        snapshot(&after)["value"],
        json!({"type":"prefab","value":"health-pickup"})
    );
    assert_eq!(
        after["structuredContent"]["components"]["zeph/transform"]["fields"]["translation"]["value"],
        json!([2.0, 1.0, 3.0])
    );
    for path in ["../outside.json", "project.json"] {
        assert_eq!(
            call("save_copy", json!({"filename":path,"revision":rev}))?["isError"],
            true
        );
    }
    let saved = call(
        "save_copy",
        json!({"filename":"changed.json","revision":rev}),
    )?;
    assert_eq!(saved["structuredContent"]["filename"], "changed.json");
    assert_eq!(fs::read_to_string(&manifest)?, source);
    assert_eq!(
        call("save_project", json!({"revision":rev}))?["structuredContent"]["saved"],
        true
    );
    let external = fs::read_to_string(&manifest)?.replace("Studio", "External");
    fs::write(&manifest, &external)?;
    assert_eq!(
        call("save_project", json!({"revision":rev}))?["isError"],
        true
    );
    drop(input);
    assert!(child.wait()?.success());
    assert_eq!(fs::read_to_string(manifest)?, external);
    let reopened = Command::new(env!("CARGO_BIN_EXE_zeph-edit"))
        .arg("inspect-properties")
        .arg(directory.path().join("changed.json"))
        .args(["main", "actor"])
        .output()?;
    assert!(reopened.status.success());
    let reopened: Value = serde_json::from_slice(&reopened.stdout)?;
    assert_eq!(
        reopened["components"],
        after["structuredContent"]["components"]
    );
    Ok(())
}
