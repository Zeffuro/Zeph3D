use serde_json::Value;

pub(super) fn normalize_message(message: &mut Value) {
    let Some(params) = message.get_mut("params") else {
        return;
    };
    if let Some(root) = params.get_mut("rootUri") {
        normalize_drive(root);
    }
    if let Some(folders) = params
        .get_mut("workspaceFolders")
        .and_then(Value::as_array_mut)
    {
        for uri in folders
            .iter_mut()
            .filter_map(|folder| folder.get_mut("uri"))
        {
            normalize_drive(uri);
        }
    }
    if let Some(uri) = params
        .get_mut("textDocument")
        .and_then(|document| document.get_mut("uri"))
    {
        normalize_drive(uri);
    }
}

fn normalize_drive(uri: &mut Value) {
    let Value::String(uri) = uri else { return };
    // Luau resolves disk imports using a lowercase drive as part of the module name.
    if matches!(
        uri.as_bytes(),
        [
            b'f',
            b'i',
            b'l',
            b'e',
            b':',
            b'/',
            b'/',
            b'/',
            b'A'..=b'Z',
            b':',
            b'/',
            ..
        ]
    ) {
        uri[8..9].make_ascii_lowercase();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn luau_wire_uris_use_the_same_drive_as_disk_module_names() {
        let mut message = json!({"params": {
            "rootUri": "file:///F:/Project%20Root",
            "workspaceFolders": [
                {"uri": "file:///F:/Project%20Root", "name": "Project"},
                {"uri": "file://host/Share", "name": "Network"},
                {"uri": "file:///F:/Work/Éléments", "name": "Second"},
                {"uri": "file:///tmp/Scene"}, {"uri": "untitled:F:/Draft"}
            ],
            "textDocument": {"uri": "file:///F:/Code/run.luau", "text": "file:///F:/keep"}
        }});
        normalize_message(&mut message);
        let params = &message["params"];
        assert_eq!(params["rootUri"], "file:///f:/Project%20Root");
        assert_eq!(params["workspaceFolders"][0]["uri"], params["rootUri"]);
        assert_eq!(params["workspaceFolders"][1]["uri"], "file://host/Share");
        assert_eq!(
            params["workspaceFolders"][2]["uri"],
            "file:///f:/Work/Éléments"
        );
        assert_eq!(params["workspaceFolders"][3]["uri"], "file:///tmp/Scene");
        assert_eq!(params["workspaceFolders"][4]["uri"], "untitled:F:/Draft");
        assert_eq!(params["textDocument"]["uri"], "file:///f:/Code/run.luau");
        assert_eq!(params["textDocument"]["text"], "file:///F:/keep");
    }
}
