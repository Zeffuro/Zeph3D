use std::{fs, path::Path};

use super::*;
use crate::editor::script_editor::tests::project;

#[test]
fn source_file_drop_imports_editable_rust_entry_and_module_without_build_or_attachment()
-> Result<()> {
    let directory = tempfile::tempdir()?;
    let external = tempfile::tempdir()?;
    let input = external.path().join("receiver.rs");
    let mut app = project(directory.path())?;
    let editor = &mut app.editor;
    let make_dialog = |source: &str, name: &str, crate_id| Dialog {
        file: RustImport {
            input: input.clone(),
            name: name.into(),
            source: source.into(),
        },
        crates: None,
        crate_id,
        error: None,
    };
    let entry = make_dialog("fn entry() {}\n", "receiver", None);
    editor.import_rust_file(&entry, false)?;
    editor.import_rust_file(&entry, false)?;
    let path = directory.path().join("source/rust/receiver/src");
    assert_eq!(fs::read_to_string(path.join("lib.rs"))?, "fn entry() {}\n");
    let id = AssetId::parse("plugin/receiver")?;
    let module = make_dialog("fn unfinished(", "input", Some(id.clone()));
    editor.import_rust_file(&module, false)?;
    editor.import_rust_file(&module, false)?;
    assert_eq!(fs::read_to_string(path.join("input.rs"))?, "fn unfinished(");
    assert_eq!(
        fs::read_to_string(path.join("lib.rs"))?,
        "fn entry() {}\nmod input;\n"
    );
    let conflict = make_dialog("replace?", "input", Some(id));
    assert!(editor.import_rust_file(&conflict, false).is_err());
    assert_eq!(fs::read_to_string(path.join("input.rs"))?, "fn unfinished(");
    let active = &editor.script_editor.documents[editor.script_editor.active.unwrap()];
    assert_eq!(active.module.as_deref(), Some(Path::new("input.rs")));
    assert!(
        !directory
            .path()
            .join("assets/plugin/receiver.wasm")
            .exists()
    );
    assert!(!editor.rust_build_running());
    assert!(!input.exists());
    Ok(())
}
