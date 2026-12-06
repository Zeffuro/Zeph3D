use serde_json::{Value, json};

pub(super) const NAMES: &[&str] = &[
    "inspect_project",
    "inspect_scene",
    "list_properties",
    "inspect_properties",
    "set_properties",
    "edit_project",
    "save_copy",
    "save_project",
];

pub(super) fn tools() -> Vec<Value> {
    let string = json!({"type":"string","minLength":1});
    let revision = json!({"type":"integer","minimum":0});
    let mut edit_group = object(json!({
        "scene":string, "entities":{"type":"array","minItems":1,"items":string},
        "present":{"type":"boolean"},
        "revert":{"description":"Restore prefab inheritance. Use true for a name, visual or component, or map transform fields to axes.","oneOf":[
            {"const":true},
            {"type":"object","minProperties":1,"additionalProperties":false,
             "properties":{"translation": axes(), "rotation_degrees": axes(), "scale": axes()}}
        ]},
        "component":string, "fields":{"type":"object","minProperties":1,
        "description":"Field IDs mapped to values. Use null to reset a field that has a default."}
    }));
    edit_group["required"] = json!(["scene", "entities", "component"]);
    edit_group["anyOf"] =
        json!([{"required":["fields"]},{"required":["present"]},{"required":["revert"]}]);
    let descriptions = [
        (
            "Read scene IDs, asset IDs, prefab IDs and the session revision.",
            json!({}),
        ),
        (
            "Read a scene including its hierarchy and authored entity IDs.",
            json!({"scene":string}),
        ),
        (
            "List component and field IDs, types, defaults and script access information.",
            json!({}),
        ),
        (
            "Read a scene entity's effective authored values, resolved animation graph and metadata for fields scripts can access through entity references.",
            json!({"scene":string,"entity":string}),
        ),
        (
            "Apply property edits together as one undoable change in this session.",
            json!({
                "revision":revision, "edits":{"type":"array","minItems":1,"items":edit_group}
            }),
        ),
        (
            "Run a typed zeph-edit command in this session, including undo or redo.",
            json!({
                "revision":revision, "edit":{"type":"object","required":["command"],"properties":{"command":string}}
            }),
        ),
        (
            "Save a new .json or .zephproject manifest beside the original. Existing files and the active session are preserved.",
            json!({
                "revision":revision, "filename":{"type":"string","minLength":1}
            }),
        ),
        (
            "Save to the opened project using the editor's conflict checks, including split scene files.",
            json!({"revision":revision}),
        ),
    ];
    NAMES.iter().zip(descriptions).map(|(name,(description,fields))| {
        json!({"name":name,"description":description,"inputSchema":object(fields)})
    }).collect()
}

fn axes() -> Value {
    json!({"type":"array","minItems":1,"uniqueItems":true,"items":{"enum":["x","y","z"]}})
}

fn object(fields: Value) -> Value {
    let required: Vec<_> = fields.as_object().expect("tool fields").keys().collect();
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}
