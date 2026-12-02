use std::{
    fs,
    path::{Path, PathBuf},
};

use super::*;
use crate::editor::script_editor::{ScriptFile, tests::project};

#[test]
fn rust_module_creation_saves_only_the_consented_entry_and_refreshes_search() -> Result<()> {
    let root = tempfile::tempdir()?;
    let src = root.path().join("source/rust/motion/src");
    fs::create_dir_all(&src)?;
    fs::write(src.join("lib.rs"), "mod motion;\n")?;
    fs::write(src.join("motion.rs"), "fn update() {}\n")?;
    let mut app = project(root.path())?;
    let editor = &mut app.editor;
    let id = AssetId::parse("plugin/motion")?;
    let sibling = PathBuf::from("motion.rs");
    editor.script_editor.open_file(&editor.assets, id.clone())?;
    editor
        .script_editor
        .open_source(&editor.assets, id.clone(), Some(sibling))?;
    editor.script_editor.documents[0]
        .text
        .push_str("fn local() {}\n");
    editor.script_editor.documents[1]
        .text
        .push_str("fn motion_draft() {}\n");
    editor.refresh_project_search_scripts();
    assert_eq!(editor.script_editor.project_search_scripts().count(), 2);

    let blocked = editor
        .create_rust_module(&id, "helpers", false)
        .unwrap_err();
    assert!(blocked.to_string().contains("Save lib.rs"));
    assert!(!src.join("helpers.rs").exists());
    fs::write(src.join("lib.rs"), "mod motion;\nfn external() {}\n")?;
    let blocked = editor.create_rust_module(&id, "helpers", true).unwrap_err();
    assert!(blocked.to_string().contains("changed on disk"));
    assert!(!src.join("helpers.rs").exists());
    assert!(editor.script_editor.documents[0].is_dirty());
    fs::write(src.join("lib.rs"), "mod motion;\n")?;

    editor.create_rust_module(&id, "helpers", true)?;
    assert_eq!(
        fs::read_to_string(src.join("lib.rs"))?,
        "mod motion;\nfn local() {}\nmod helpers;\n"
    );
    assert_eq!(
        fs::read_to_string(src.join("motion.rs"))?,
        "fn update() {}\n"
    );
    assert_eq!(fs::read(src.join("helpers.rs"))?, b"");
    let dock = &editor.script_editor;
    assert!(!dock.documents[0].is_dirty());
    assert!(dock.documents[1].is_dirty());
    assert!(dock.documents[1].text.contains("motion_draft"));
    assert_eq!(
        dock.documents[dock.active.unwrap()].module.as_deref(),
        Some(Path::new("helpers.rs"))
    );
    assert!(dock.focus_source);
    editor.refresh_project_search_scripts();
    assert!(
        editor
            .script_editor
            .project_search_scripts()
            .any(|(file, path)| {
                *file
                    == ScriptFile {
                        id: id.clone(),
                        module: Some("helpers.rs".into()),
                    }
                    && path == "source/rust/motion/src/helpers.rs"
            })
    );
    Ok(())
}

#[test]
fn rust_module_creation_focuses_the_new_source_after_confirmation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let src = root.path().join("source/rust/motion/src");
    fs::create_dir_all(&src)?;
    fs::write(src.join("lib.rs"), "fn update() {}\n")?;
    let mut app = project(root.path())?;
    let editor = &mut app.editor;
    editor
        .script_editor
        .open(&editor.assets, AssetId::parse("plugin/motion")?)?;
    let ctx = egui::Context::default();
    let frame = |editor: &mut Editor, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1050.0, 750.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| editor.script_editor_panel(ui));
            },
        )
    };
    let point = |frame: &egui::FullOutput, caption| {
        frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == caption => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .with_context(|| format!("Find {caption}"))
    };
    let click = |editor: &mut Editor, pos| {
        for pressed in [true, false] {
            frame(
                editor,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pos,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    let initial = frame(editor, Vec::new());
    click(editor, point(&initial, "File")?);
    let file_menu = frame(editor, Vec::new());
    click(editor, point(&file_menu, "New Module…")?);
    frame(editor, Vec::new());
    let named = frame(editor, vec![egui::Event::Text("movement".into())]);
    click(editor, point(&named, "Create Module")?);
    frame(editor, Vec::new());
    frame(editor, Vec::new());
    frame(editor, vec![egui::Event::Text("fn speed() {}".into())]);
    let module = &editor.script_editor.documents[editor.script_editor.active.unwrap()];
    assert_eq!(module.module.as_deref(), Some(Path::new("movement.rs")));
    assert_eq!(module.text, "fn speed() {}");
    assert!(module.is_dirty());
    assert_eq!(fs::read(src.join("movement.rs"))?, b"");
    Ok(())
}
