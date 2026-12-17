use super::*;
use crate::editor::project_rust::Diagnostic;

#[test]
fn compiler_link_requests_scripts_even_if_the_source_is_already_open() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source/rust/lift/src");
    fs::create_dir_all(&src)?;
    let source = "// café\npub fn lift() { missing(); }\n";
    fs::write(src.join("lib.rs"), source)?;
    fs::write(src.join("peer.rs"), "pub fn peer() {}")?;
    let app = project(dir.path())?;
    let assets = &app.editor.assets;
    let id = AssetId::parse("plugin/lift")?;
    let mut dock = ScriptEditor::default();
    let mut location = Diagnostic {
        is_warning: false,
        relative: "lib.rs".into(),
        source_hash: blake3::hash(source.as_bytes()),
        byte: source.find("missing").unwrap(),
        label: "src/lib.rs:2:17".into(),
        message: "missing function".into(),
    };

    for _ in 0..2 {
        dock.open_rust_diagnostic(assets, id.clone(), &location)?;
        assert!(dock.take_focus_request());
        assert!(!dock.take_focus_request());
        assert!(std::mem::take(&mut dock.focus_source));
        assert_eq!(dock.active, Some(0));
        assert_eq!(dock.documents.len(), 1);
    }

    dock.documents[0].text.push_str("// draft");
    dock.open_source(assets, id.clone(), Some("peer.rs".into()))?;
    dock.focus_source = false;
    let reject = |dock: &mut ScriptEditor, location: &Diagnostic| {
        assert!(
            dock.open_rust_diagnostic(assets, id.clone(), location)
                .is_err()
        );
        assert_eq!(dock.active, Some(1));
        assert!(!dock.take_focus_request());
        assert!(!dock.focus_source);
    };
    reject(&mut dock, &location);
    assert!(dock.documents[0].text.ends_with("// draft"));
    dock.documents[0].text = source.to_owned();
    location.byte = source.find('é').unwrap() + 1;
    reject(&mut dock, &location);
    location.byte = source.find("missing").unwrap();
    fs::write(src.join("lib.rs"), "pub fn lift() {}")?;
    reject(&mut dock, &location);
    Ok(())
}
