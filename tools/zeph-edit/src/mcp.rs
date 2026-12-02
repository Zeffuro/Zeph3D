use std::{
    io::{self, BufRead, Read, Write},
    path::{Component, Path},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use zeph_render::editing::{EditSession, document::ProjectDocument, property_schema};

mod reference;
mod schema;

const VERSION: &str = "2025-11-25";
const MAX_LINE_BYTES: u64 = 512 * 1024;

pub(super) fn serve(path: &Path) -> Result<()> {
    let (mut document, mut session) = ProjectDocument::load(path)?;
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    let mut phase = Phase::New;
    let mut line = Vec::new();
    while let Some(complete) = read_record(&mut input, &mut line)? {
        let response = if complete {
            match serde_json::from_slice::<Value>(&line) {
                Ok(message) => handle(message, &mut phase, &mut session, &mut document),
                Err(_) => Some(error(Value::Null, -32700, "Invalid JSON")),
            }
        } else {
            Some(error(Value::Null, -32600, "MCP request exceeds 512 KiB"))
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            writeln!(output)?;
            output.flush()?;
        }
    }
    Ok(())
}

fn read_record(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<bool>> {
    line.clear();
    let size = (&mut *input)
        .take(MAX_LINE_BYTES + 1)
        .read_until(b'\n', line)?;
    if size as u64 > MAX_LINE_BYTES {
        if line.last() != Some(&b'\n') {
            input.skip_until(b'\n')?;
        }
        return Ok(Some(false));
    }
    Ok((size != 0).then_some(true))
}

#[derive(PartialEq)]
enum Phase {
    New,
    Negotiated,
    Ready,
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn handle(
    message: Value,
    phase: &mut Phase,
    session: &mut EditSession,
    document: &mut ProjectDocument,
) -> Option<Value> {
    let Some(method) = message["method"]
        .as_str()
        .filter(|_| message["jsonrpc"] == "2.0")
    else {
        return Some(error(Value::Null, -32600, "Invalid JSON-RPC request"));
    };
    let Some(id) = message.get("id") else {
        if method == "notifications/initialized" && *phase == Phase::Negotiated {
            *phase = Phase::Ready;
        }
        return None;
    };
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Some(error(
            Value::Null,
            -32600,
            "Expected a string or integer request ID",
        ));
    }
    let params = &message["params"];
    let result = match method {
        "ping" => json!({}),
        "initialize" if *phase == Phase::New => {
            if !params["protocolVersion"].is_string()
                || !params["capabilities"].is_object()
                || !params["clientInfo"]["name"].is_string()
                || !params["clientInfo"]["version"].is_string()
            {
                return Some(error(
                    id.clone(),
                    -32602,
                    "Expected protocolVersion, capabilities and clientInfo",
                ));
            }
            *phase = Phase::Negotiated;
            json!({"protocolVersion":VERSION, "capabilities":{"tools":{},"resources":{}},
                   "serverInfo":{"name":"zeph-edit","version":env!("CARGO_PKG_VERSION")}})
        }
        _ if *phase != Phase::Ready => {
            return Some(error(id.clone(), -32002, "Initialize this session first"));
        }
        "tools/list" => json!({"tools":schema::tools()}),
        "resources/list" => reference::list(),
        "resources/templates/list" => json!({"resourceTemplates":[]}),
        "resources/read" => {
            let Some(uri) = params["uri"].as_str() else {
                return Some(error(id.clone(), -32602, "Expected a resource URI"));
            };
            let Some(reference) = reference::read(uri) else {
                return Some(error(id.clone(), -32002, "Resource not found"));
            };
            reference
        }
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Some(error(id.clone(), -32602, "Missing tool name"));
            };
            if !schema::NAMES.contains(&name) {
                return Some(error(id.clone(), -32602, "Unknown tool name"));
            }
            let empty = json!({});
            let args = params.get("arguments").unwrap_or(&empty);
            if !args.is_object() {
                return Some(error(id.clone(), -32602, "Expected an arguments object"));
            }
            match call(name, args, session, document) {
                Ok(data) => {
                    json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data})
                }
                Err(reason) => {
                    json!({"content":[{"type":"text","text":format!("{reason:#}")}],"isError":true})
                }
            }
        }
        _ => return Some(error(id.clone(), -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn call(
    name: &str,
    args: &Value,
    session: &mut EditSession,
    document: &mut ProjectDocument,
) -> Result<Value> {
    let revision = session.revision();
    let text = |key| {
        args.get(key)
            .and_then(Value::as_str)
            .with_context(|| format!("expected {key} as a string"))
    };
    match name {
        "inspect_project" => Ok(json!({"revision":revision,"project":session.inspect()})),
        "inspect_scene" => {
            Ok(json!({"revision":revision,"scene":session.inspect_scene(text("scene")?)?}))
        }
        "list_properties" => Ok(property_schema()),
        "inspect_properties" => session.inspect_entity_properties(text("scene")?, text("entity")?),
        "set_properties" => Ok(serde_json::to_value(
            session.apply_property_patch(serde_json::from_value(args.clone())?)?,
        )?),
        "edit_project" => {
            ensure!(
                args["revision"].as_u64() == Some(revision),
                "expected current revision {revision}"
            );
            session.execute(serde_json::from_value(args["edit"].clone())?)?;
            Ok(json!({"revision": session.revision()}))
        }
        "save_copy" => {
            ensure!(
                args["revision"].as_u64() == Some(revision),
                "expected current revision {revision}"
            );
            let filename = text("filename")?;
            let path = Path::new(filename);
            let mut components = path.components();
            ensure!(
                matches!(components.next(), Some(Component::Normal(_)))
                    && components.next().is_none()
                    && !filename.contains(['/', '\\', ':']),
                "choose a new filename in the project directory"
            );
            document.save_copy(session, &document.root().join(path))?;
            Ok(json!({"filename":filename,"revision":revision}))
        }
        "save_project" => {
            ensure!(
                args["revision"].as_u64() == Some(revision),
                "expected current revision {revision}"
            );
            document.save(session)?;
            Ok(json!({"revision":revision,"saved":true}))
        }
        _ => bail!("unknown tool {name}"),
    }
}
