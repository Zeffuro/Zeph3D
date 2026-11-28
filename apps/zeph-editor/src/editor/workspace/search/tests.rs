use std::{fs, path::Path, thread};

use super::*;
use crate::editor::{Document, workspace::recents};
use eframe::App;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};

fn project(root: &Path) -> Result<(Document, zeph_render::editing::EditSession)> {
    let path = root.join("project.json");
    fs::create_dir_all(root.join("assets/ui"))?;
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::write(
        root.join("assets/texture/canvas-font.zasset"),
        include_bytes!("../../../../../../projects/showcase/assets/texture/canvas-font.zasset"),
    )?;
    fs::write(
        root.join("assets/ui/route.json"),
        br#"{"schema_version":3,"layers":[{"layer":"map"}],"nodes":[
          {"id":1,"layer":"map","kind":{"type":"panel"}},
          {"id":2,"parent":1,"kind":{"type":"label"},"text":"Signal crossing"}
        ]}"#,
    )?;
    fs::write(
        &path,
        br#"{"version":1,"title":"Project Search","default_scene":"first",
          "scenes":[
            {"id":"first","title":"First level","background":[0,0,0],
             "geometry":{"type":"entities","entities":[{"id":"one","name":"Waypoint"}]}},
            {"id":"second","title":"Second level","background":[0,0,0],
             "geometry":{"type":"entities","entities":[{"id":"two","name":"Waypoint"}]},
             "runtime_ui":{"document":"ui/route","font":"texture/canvas-font"}}
          ]}"#,
    )?;
    Document::load(&path)
}

fn frame(app: &mut EditorApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(1024.0, 720.0),
            )),
            events,
            ..Default::default()
        },
        |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
    )
}

fn key(key: Key, modifiers: Modifiers) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}

fn text_pos(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.pos + text.galley.rect.center().to_vec2())
        }
        _ => None,
    })
}

#[test]
fn search_everywhere_opens_the_duplicate_entity_in_the_chosen_scene() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (document, session) = project(root.path())?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        root.path(),
        recents::RecentProjects::load(None),
    );
    let mut keys = key(Key::K, Modifiers::COMMAND);
    keys.push(Event::Text("Waypoint".into()));
    frame(&mut app, &ctx, keys);
    let hits = app
        .search
        .popup
        .as_ref()
        .unwrap()
        .named_results
        .as_ref()
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits[1].context.contains("Second level"));
    frame(&mut app, &ctx, key(Key::ArrowDown, Modifiers::NONE));
    frame(&mut app, &ctx, key(Key::Enter, Modifiers::NONE));
    assert_eq!(app.editor.selected, "second");
    assert_eq!(app.editor.entities.selected(), Some("two"));
    assert!(app.layout.panel_active(Panel::Inspector));
    assert!(!app.editor.session.is_dirty());
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn project_search_opens_the_rust_sibling_and_uses_the_matched_line() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (document, session) = project(root.path())?;
    let root = root.path().canonicalize()?;
    let relative = Path::new("parts/helper.rs");
    for crate_name in ["copper", "silver"] {
        let src = root.join("source/rust").join(crate_name).join("src");
        fs::create_dir_all(src.join("parts"))?;
        fs::write(src.join("lib.rs"), "// entry\n")?;
        fs::write(
            src.join(relative),
            format!("// Header\n\n// {crate_name}_marker\n"),
        )?;
    }
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        &root,
        recents::RecentProjects::load(None),
    );
    let mut keys = key(Key::K, Modifiers::COMMAND);
    keys.push(Event::Text("helper.rs".into()));
    frame(&mut app, &ctx, keys);
    let rows = app
        .search
        .popup
        .as_ref()
        .unwrap()
        .named_results
        .as_ref()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(matches!(&rows[1].target, Target::Script(file)
        if file.id.as_str() == "plugin/silver" && file.module.as_deref() == Some(relative)));
    frame(&mut app, &ctx, key(Key::ArrowDown, Modifiers::NONE));
    frame(&mut app, &ctx, key(Key::Enter, Modifiers::NONE));
    assert!(app.layout.panel_active(Panel::ScriptEditor));
    assert!(
        matches!(app.editor.script_editor.search_buffers(&root).next(), Some((file, _, _))
        if file.id.as_str() == "plugin/silver" && file.module.as_deref() == Some(relative))
    );

    frame(&mut app, &ctx, Vec::new());
    frame(
        &mut app,
        &ctx,
        key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT),
    );
    assert!(
        app.search
            .popup
            .as_ref()
            .is_some_and(|popup| popup.mode == Mode::Text)
    );
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, vec![Event::Text("copper_marker".into())]);
    assert_eq!(app.search.popup.as_ref().unwrap().query, "copper_marker");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        frame(&mut app, &ctx, Vec::new());
        if let Some(results) = app
            .search
            .popup
            .as_ref()
            .and_then(|popup| popup.results.as_ref())
        {
            assert_eq!(results.hits.len(), 1);
            assert!(
                matches!(&results.hits[0].target, TextTarget::Script { file, line: 3 }
                if file.id.as_str() == "plugin/copper" && file.module.as_deref() == Some(relative))
            );
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "Find in Files did not return the Rust module"
        );
        thread::sleep(Duration::from_millis(10));
    }
    frame(&mut app, &ctx, key(Key::Enter, Modifiers::NONE));
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, key(Key::End, Modifiers::NONE));
    frame(&mut app, &ctx, vec![Event::Text(" draft".into())]);
    let (_, _, text) = app
        .editor
        .script_editor
        .search_buffers(&root)
        .find(|(file, _, _)| file.id.as_str() == "plugin/copper")
        .unwrap();
    assert_eq!(text, "// Header\n\n// copper_marker draft\n");
    assert_eq!(
        fs::read_to_string(root.join("source/rust/copper/src").join(relative))?,
        "// Header\n\n// copper_marker\n"
    );
    Ok(())
}

#[test]
fn project_search_text_reveals_the_widget_caption_field_and_undoes_one_edit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (document, session) = project(root.path())?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        root.path(),
        recents::RecentProjects::load(None),
    );
    frame(
        &mut app,
        &ctx,
        key(Key::F, Modifiers::COMMAND | Modifiers::SHIFT),
    );
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, vec![Event::Text("crossing".into())]);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let output = frame(&mut app, &ctx, Vec::new());
        if text_pos(&output, "Edit Text").is_some() {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "Find in Files did not return the widget: {:?}",
            app.search.popup.as_ref().map(|popup| (
                popup.query.as_str(),
                popup.results.as_ref().map(|results| results.hits.len()),
                popup.error.as_deref()
            ))
        );
        thread::sleep(Duration::from_millis(10));
    }
    let output = frame(&mut app, &ctx, Vec::new());
    let edit_text = text_pos(&output, "Edit Text").expect("Edit Text is still visible");
    frame(&mut app, &ctx, vec![Event::PointerMoved(edit_text)]);
    for pressed in [true, false] {
        frame(
            &mut app,
            &ctx,
            vec![Event::PointerButton {
                pos: edit_text,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    frame(&mut app, &ctx, Vec::new());
    let original = app.editor.inspect_ui_authoring()?;
    assert_eq!(app.editor.selected, "second");
    assert_eq!(original["selection"]["widget"], 2);
    assert!(ctx.text_edit_focused());
    frame(&mut app, &ctx, key(Key::A, Modifiers::COMMAND));
    frame(&mut app, &ctx, vec![Event::Text("North crossing".into())]);
    frame(&mut app, &ctx, key(Key::Enter, Modifiers::NONE));
    let changed = app.editor.inspect_ui_authoring()?;
    assert_eq!(changed["document"]["nodes"][1]["text"], "North crossing");
    app.editor.invoke_action("undo", None)?;
    assert_eq!(
        app.editor.inspect_ui_authoring()?["document"],
        original["document"]
    );
    assert!(!app.editor.session.is_dirty());
    Ok(())
}
