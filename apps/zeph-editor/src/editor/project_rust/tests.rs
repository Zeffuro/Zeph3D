use std::{fs, thread, time::Instant};

use super::*;
use crate::editor::Document;

#[cfg(feature = "luau")]
mod locations;

const PROJECT: &str = r#"{"version":1,"title":"Project Rust","default_scene":"lab",
    "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
        "type":"entities","entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"},
        "components":[{"type":"zeph/wasm-script","version":1,"fields":{}}]}]}}]}"#;

#[cfg(feature = "luau")]
#[test]
fn rust_build_preflight_and_output_keep_the_source_pane_stable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut manifest: serde_json::Value = serde_json::from_str(PROJECT)?;
    manifest["scenes"][0]["geometry"]["entities"][0]["components"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"type":LUAU_SCRIPT_ID,"version":1,"fields":{}}));
    fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
    fs::create_dir_all(root.join("assets/script"))?;
    fs::write(
        root.join("assets/script/motion.luau"),
        "return function() return {} end\n",
    )?;
    let ctx = egui::Context::default();
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::new(&ctx, None, document, session, root);
    editor.refresh_entities(Some("actor"));
    editor.create_entity_rust_script("motion", true)?;
    let asset = AssetId::parse("plugin/motion")?;
    let (_, source) = editor.assets.read_script(&asset)?;

    let idle = rust_panel(&ctx, &mut editor, Vec::new());
    let origin = painted_text(&idle, &source).context("Rust source in idle panel")?;
    editor.apply_edit(EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec!["actor".into()],
        property: EntityPropertyEdit::Component {
            component: LUAU_SCRIPT_ID.into(),
            property: "source".into(),
            value: Some(ComponentValue::Reference("script/motion".into())),
        },
    })?;
    let error = editor.start_rust_build(&asset, true).unwrap_err();
    assert!(error.to_string().contains("already runs a Luau Script"));
    let panel = rust_panel(&ctx, &mut editor, Vec::new());
    let build = painted_text(&panel, "Build & Play")
        .context("Build & Play button")?
        .0
        .center();
    let click = |pos, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    for pressed in [true, false] {
        rust_panel(&ctx, &mut editor, click(build, pressed));
    }

    let draw_console = |editor: &mut Editor, events| {
        let mut target = None;
        let output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                target = editor.profiler.show_console(ui, None, Default::default());
            },
        );
        (output, target)
    };
    use crate::editor::{layout::Panel, workspace::EditorApp};
    let mut app = EditorApp::from_editor(editor, root, None);
    app.editor.entities.clear_selection();
    app.editor
        .script_editor
        .open(&app.editor.assets, AssetId::parse("script/motion")?)?;
    assert!(app.editor.script_editor.take_focus_request());
    draw_console(&mut app.editor, Vec::new());
    let (console, _) = draw_console(&mut app.editor, Vec::new());
    for (label, expected) in [
        (
            "actor",
            LogTarget::Entity(LogLocation {
                scene: "lab".into(),
                entity: "actor".into(),
            }),
        ),
        (asset.as_str(), LogTarget::Script(asset.clone())),
    ] {
        let pos = crate::editor::profiler::link_rect(&console, label)
            .context("Console link")?
            .center();
        draw_console(&mut app.editor, click(pos, true));
        let (_, target) = draw_console(&mut app.editor, click(pos, false));
        let target = target.context("Clicked Console target")?;
        assert_eq!(target, expected);
        app.open_console_target(target)?;
    }
    assert_eq!(app.editor.entities.selected(), Some("actor"));
    assert!(app.layout.panel_active(Panel::Hierarchy));
    assert!(app.layout.panel_active(Panel::Inspector));
    assert!(app.editor.script_editor.take_focus_request());
    let mut editor = app.editor;
    assert!(editor.project_rust.running.is_none());
    assert!(!editor.assets.rust_plugin_destination(&asset)?.exists());
    editor.project_rust.completed = Some(Completed {
        asset,
        status: error.to_string(),
        failed: true,
        log: "Compiler output example".into(),
        diagnostics: Vec::new(),
        last_location: None,
        output_page: None,
    });
    let failed = rust_panel(&ctx, &mut editor, Vec::new());
    assert_eq!(painted_text(&failed, &source), Some(origin));
    let button = painted_text(&failed, "Build Output")
        .context("Build Output button")?
        .0
        .center();
    for pressed in [true, false] {
        rust_panel(
            &ctx,
            &mut editor,
            vec![
                egui::Event::PointerMoved(button),
                egui::Event::PointerButton {
                    pos: button,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let expanded = rust_panel(&ctx, &mut editor, Vec::new());
    assert_eq!(painted_text(&expanded, &source), Some(origin));
    assert!(painted_text(&expanded, "Compiler output example").is_some());
    Ok(())
}

#[cfg(feature = "luau")]
fn rust_panel(
    ctx: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(850.0, 530.0),
            )),
            events,
            ..Default::default()
        },
        |ui| editor.script_editor_panel(ui),
    )
}

#[cfg(feature = "luau")]
fn painted_text(output: &egui::FullOutput, text: &str) -> Option<(egui::Rect, egui::Rect)> {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some((
                shape.galley.rect.translate(shape.pos.to_vec2()),
                clipped.clip_rect,
            )),
            _ => None,
        })
}

#[test]
#[ignore = "requires Cargo and the wasm32-unknown-unknown Rust target"]
fn project_rust_editor_build_attach_play_and_rebuild() -> Result<()> {
    use zeph_render::script_properties::{ScriptAssetKind, ScriptPropertyKind, ScriptValue};

    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::write(
        root.join("assets/texture/checker.zasset"),
        include_bytes!("../../../../../projects/showcase/assets/texture/checker.zasset"),
    )?;
    fs::write(root.join("project.json"), PROJECT)?;
    let ctx = egui::Context::default();
    let (document, session) = Document::load(&root)?;
    let mut editor = Editor::new(&ctx, None, document, session, &root);
    editor.set_rust_state_directory(Some(temp.path().join("state")));
    editor.refresh_entities(Some("actor"));

    editor.create_entity_rust_script("motion", true)?;
    assert!(editor.script_editor.take_focus_request());
    let id = AssetId::parse("plugin/motion")?;
    let (source, original) = editor.assets.read_script(&id)?;
    assert!(source.ends_with("source/rust/motion/src/lib.rs"));
    assert!(!editor.assets.rust_plugin_destination(&id)?.exists());
    editor.start_rust_build(&id, true)?;
    let completed = finish(&mut editor, &ctx)?;
    ensure!(!completed.failed, "{}\n{}", completed.status, completed.log);
    println!("{}", completed.log);
    let first = displacement(&mut editor)?;
    assert!((first - 0.1).abs() < 0.001, "starter displacement {first}");
    let live_bytes = zeph_asset::load_wasm_plugin(&root, &id)?;
    let record = editor.rust_component("lab", "actor").unwrap();
    assert_eq!(
        record
            .fields()
            .get("source")
            .and_then(serde_json::Value::as_str),
        Some("plugin/motion")
    );

    let faster = original.replace("direction * 0.02", "direction * 0.04");
    assert_ne!(original, faster);
    editor
        .assets
        .save_script(&id, &source, &original, &faster)?;
    editor.start_rust_build(&id, true)?;
    let completed = finish(&mut editor, &ctx)?;
    ensure!(!completed.failed, "{}\n{}", completed.status, completed.log);
    let rebuilt = displacement(&mut editor)?;
    assert!(
        (rebuilt - 0.2).abs() < 0.001,
        "rebuilt displacement {rebuilt}"
    );
    let rebuilt_bytes = zeph_asset::load_wasm_plugin(&root, &id)?;
    assert_ne!(live_bytes, rebuilt_bytes);

    let declarations = r#"//@property {"name":"rate","type":"number","default":0.03}
//@property {"name":"enabled","type":"toggle","default":true}
//@property {"name":"count","type":"integer","default":16777217}
//@property {"name":"text","type":"string","default":"café"}
//@property {"name":"offset","type":"vector3","default":[0,0,1]}
//@property {"name":"target","type":"entity","default":null}
//@property {"name":"icon","type":"asset","asset_kind":"texture","default":null}
"#;
    let guarded_move = r#"let mut text = [0u8; 1024];
        if !read_enabled() || read_count() != 16_777_217
            || read_text(&mut text) != Some("café")
        {
            return;
        }
        let mut target = [0u8; 64];
        let target_scale = match read_target(&mut target) {
            None => 1.0,
            Some("actor") => 2.0,
            _ => return,
        };
        let mut icon = [0u8; 255];
        let icon_scale = match read_icon(&mut icon) {
            None => 1.0,
            Some("texture/checker") => 3.0,
            _ => return,
        };
        let x = position(SELF_ACTOR, 0)
            + direction * read_rate() * read_offset()[2] * target_scale * icon_scale;"#;
    let mut configured = format!(
        "{declarations}{}",
        faster.replace(
            "let x = position(SELF_ACTOR, 0) + direction * 0.04;",
            guarded_move
        )
    );
    for property in [
        "rate", "enabled", "count", "text", "offset", "target", "icon",
    ] {
        let helper = crate::editor::script_editor::rust_property_reader(&configured, property)?;
        configured.push('\n');
        configured.push_str(&helper);
    }
    editor
        .assets
        .save_script(&id, &source, &faster, &configured)?;
    editor.start_rust_build(&id, true)?;
    let completed = finish(&mut editor, &ctx)?;
    ensure!(!completed.failed, "{}\n{}", completed.status, completed.log);
    let configured_bytes = zeph_asset::load_wasm_plugin(&root, &id)?;
    let schema = zeph_render::rust_script_properties(&configured_bytes)?;
    assert_eq!(schema.fields().len(), 7);
    let icon = schema.fields().last().unwrap();
    assert_eq!(icon.kind, ScriptPropertyKind::Asset);
    assert_eq!(icon.asset_kind, Some(ScriptAssetKind::Texture));
    let configured_default = displacement(&mut editor)?;
    assert!(
        (configured_default - 0.15).abs() < 0.001,
        "configured {configured_default}"
    );
    editor.apply_edit(EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec!["actor".into()],
        property: EntityPropertyEdit::Component {
            component: WASM_SCRIPT_ID.into(),
            property: zeph_render::script_properties::override_key(&id, "rate"),
            value: Some(ComponentValue::Number(0.06)),
        },
    })?;
    editor.change_play(play::Command::Start)?;
    let configured_override = displacement(&mut editor)?;
    assert!(
        (configured_override - 0.3).abs() < 0.001,
        "override {configured_override}"
    );
    editor.apply_edit(EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec!["actor".into()],
        property: EntityPropertyEdit::Component {
            component: WASM_SCRIPT_ID.into(),
            property: zeph_render::script_properties::override_key(&id, "target"),
            value: Some(ComponentValue::Script(ScriptValue::Entity(Some(
                "actor".into(),
            )))),
        },
    })?;
    editor.change_play(play::Command::Start)?;
    let configured_target = displacement(&mut editor)?;
    assert!(
        (configured_target - 0.6).abs() < 0.001,
        "entity override {configured_target}"
    );
    editor.apply_edit(EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec!["actor".into()],
        property: EntityPropertyEdit::Component {
            component: WASM_SCRIPT_ID.into(),
            property: zeph_render::script_properties::override_key(&id, "icon"),
            value: Some(ComponentValue::Script(ScriptValue::Asset(Some(
                AssetId::parse("texture/checker")?,
            )))),
        },
    })?;
    editor.change_play(play::Command::Start)?;
    let configured_asset = displacement(&mut editor)?;
    assert!(
        (configured_asset - 1.8).abs() < 0.001,
        "asset override {configured_asset}"
    );
    assert_eq!(configured_bytes, zeph_asset::load_wasm_plugin(&root, &id)?);

    let broken = source.with_file_name("broken.rs");
    let invalid = "// café\r\n    compile_error!(\"intentional rebuild test\");\r\n";
    fs::write(&broken, invalid)?;
    let other = "/* λ */ compile_error!(\"second module error\");\n";
    fs::write(source.with_file_name("other.rs"), other)?;
    editor.assets.save_script(
        &id,
        &source,
        &configured,
        &format!("{configured}\nmod broken;\nmod other;\n"),
    )?;
    editor.start_rust_build(&id, true)?;
    let failed = finish(&mut editor, &ctx)?;
    assert!(
        failed.failed && failed.log.contains("intentional rebuild test"),
        "{}",
        failed.log
    );
    let location = failed
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.relative == Path::new("broken.rs"))
        .context("Missing compiler span in sibling module")?
        .clone();
    assert!(location.label.ends_with(":2:5"), "{}", location.label);
    let diagnostic = &failed.diagnostics[0];
    assert!(
        failed
            .status
            .ends_with(&format!("{} ({})", diagnostic.message, diagnostic.label)),
        "{}",
        failed.status
    );
    assert_eq!(location.message.as_ref(), "intentional rebuild test");
    let second = failed
        .diagnostics
        .iter()
        .find(|d| d.relative == Path::new("other.rs"))
        .context("Missing second compiler location")?;
    assert_eq!(second.message.as_ref(), "second module error");
    assert_eq!(second.byte, other.find("compile_error").unwrap());
    assert!(second.label.ends_with(":1:9"), "{}", second.label);
    assert!(failed.log.contains("Cargo failed"));
    assert_eq!(location.byte, invalid.find("compile_error").unwrap());
    editor
        .script_editor
        .open_rust_diagnostic(&editor.assets, id.clone(), &location)?;
    fs::write(&broken, "// different source\n")?;
    assert!(
        editor
            .script_editor
            .open_rust_diagnostic(&editor.assets, id.clone(), &location)
            .unwrap_err()
            .to_string()
            .contains("Source changed")
    );
    assert!(!editor.play.active());
    assert_eq!(configured_bytes, zeph_asset::load_wasm_plugin(&root, &id)?);
    editor.change_play(play::Command::Start)?;
    let recovered = displacement(&mut editor)?;
    assert!((recovered - configured_asset).abs() < 0.001);
    println!(
        "Built from Editor: {first:.3}; after rebuild: {rebuilt:.3}; typed defaults: {configured_default:.3}; rate override: {configured_override:.3}; entity override: {configured_target:.3}; asset override: {configured_asset:.3}; after rejected rebuild: {recovered:.3}"
    );
    Ok(())
}

fn finish<'a>(editor: &'a mut Editor, ctx: &egui::Context) -> Result<&'a Completed> {
    let deadline = Instant::now() + Duration::from_secs(125);
    while editor.project_rust.running.is_some() {
        editor.poll_rust_build(ctx);
        ensure!(Instant::now() < deadline, "Rust editor build timed out");
        thread::sleep(Duration::from_millis(15));
    }
    editor
        .project_rust
        .completed
        .as_ref()
        .context("Missing Rust build report")
}

fn displacement(editor: &mut Editor) -> Result<f32> {
    editor.change_play(play::Command::Pause)?;
    editor.change_play(play::Command::Advance { ticks: 5 })?;
    let play = editor
        .play
        .session
        .as_ref()
        .context("Missing Play session")?;
    assert!(play.renderer.entity_wasm_fault("actor").is_none());
    let (_, translation) = play
        .renderer
        .authored_translations()
        .next()
        .context("Missing actor")?;
    editor.change_play(play::Command::Stop)?;
    Ok(translation[0])
}
