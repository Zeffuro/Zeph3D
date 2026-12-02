use serde_json::{Value, json};

struct Reference {
    uri: &'static str,
    title: &'static str,
    text: &'static str,
}

const REFERENCES: &[Reference] = &[
    Reference {
        uri: "zeph://reference/editor-control",
        title: "Editor commands and property edits",
        text: include_str!("../../../../docs/editor-control.md"),
    },
    Reference {
        uri: "zeph://reference/script-api",
        title: "Luau and Rust script API",
        text: include_str!("../../../../docs/script-api.md"),
    },
];

pub(super) fn list() -> Value {
    let rows: Vec<_> = REFERENCES
        .iter()
        .map(|r| {
            json!({"uri":r.uri,"name":r.title,
        "mimeType":"text/markdown","size":r.text.len()})
        })
        .collect();
    json!({"resources":rows})
}

pub(super) fn read(uri: &str) -> Option<Value> {
    let r = REFERENCES.iter().find(|r| r.uri == uri)?;
    Some(json!({"contents":[{"uri":uri,"mimeType":"text/markdown","text":r.text}]}))
}
