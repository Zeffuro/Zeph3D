use super::*;

fn footer(
    ctx: &egui::Context,
    editor: &mut Editor,
    asset: &AssetId,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(350.0, 360.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            ui.add_space(300.0);
            editor.rust_build_status(ui, asset, "src/lib.rs");
        },
    )
}

fn click(ctx: &egui::Context, editor: &mut Editor, asset: &AssetId, label: &str) -> Result<()> {
    let panel = footer(ctx, editor, asset, vec![]);
    let (rect, clip) = painted_text(&panel, label).with_context(|| format!("Missing {label}"))?;
    assert!(clip.contains_rect(rect), "{label} clipped at {rect:?}");
    let pos = rect.center();
    for pressed in [true, false] {
        footer(
            ctx,
            editor,
            asset,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    Ok(())
}

#[test]
fn compiler_locations_cycle_across_modules_and_reject_stale_targets() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("project.json"), PROJECT)?;
    let ctx = egui::Context::default();
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::new(&ctx, None, document, session, root);
    editor.refresh_entities(Some("actor"));
    editor.create_entity_rust_script("motion", true)?;
    let asset = AssetId::parse("plugin/motion")?;
    let src = source_path(root, &asset)?;
    let mut diagnostics = Vec::new();
    for (name, token) in [("alpha.rs", "first"), ("beta.rs", "second")] {
        let text = format!("pub fn run() {{ /* café */ {token}(); }}\n");
        fs::write(src.with_file_name(name), &text)?;
        diagnostics.push(Diagnostic {
            is_warning: false,
            relative: name.into(),
            source_hash: blake3::hash(text.as_bytes()),
            byte: text.find(token).unwrap(),
            label: format!("src/{name}:1:27"),
            message: format!("missing {token}").into(),
        });
    }
    editor.project_rust.completed = Some(Completed {
        asset: asset.clone(),
        status: "Build failed".into(),
        failed: true,
        log: "Details".into(),
        diagnostics,
        last_location: None,
        output_page: None,
    });
    let selected = |editor: &Editor| {
        editor
            .project_rust
            .completed
            .as_ref()
            .unwrap()
            .last_location
    };
    for (button, index) in [("Next", 0), ("Next", 1), ("Next", 0), ("Prev", 1)] {
        click(&ctx, &mut editor, &asset, button)?;
        assert_eq!(selected(&editor), Some(index));
        assert!(editor.script_editor.take_focus_request());
    }
    click(&ctx, &mut editor, &asset, "Build Output")?;
    let panel = footer(&ctx, &mut editor, &asset, vec![]);
    for message in ["missing first", "missing second"] {
        let (rect, clip) = painted_text(&panel, message).context("Missing compiler message")?;
        assert!(clip.contains_rect(rect), "{message} clipped at {rect:?}");
        assert!(panel.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(text) if text.galley.text() == message && !text.galley.elided
        )));
    }
    click(&ctx, &mut editor, &asset, "src/alpha.rs:1:27")?;
    assert_eq!(selected(&editor), Some(0));
    assert!(editor.script_editor.take_focus_request());
    fs::write(src.with_file_name("beta.rs"), "// externally changed")?;
    click(&ctx, &mut editor, &asset, "Next")?;
    assert_eq!(selected(&editor), Some(0));
    assert!(!editor.script_editor.take_focus_request());
    assert!(
        editor
            .error
            .as_deref()
            .is_some_and(|s| s.contains("Source changed"))
    );
    editor.open_rust_build_location(&asset, 0);
    assert!(editor.error.is_none());
    editor.error = Some("Unrelated failure".into());
    editor.open_rust_build_location(&asset, 0);
    assert_eq!(editor.error.as_deref(), Some("Unrelated failure"));
    editor.rust_build_error(&asset, anyhow::anyhow!("Cargo unavailable"));
    assert_eq!(selected(&editor), None);
    let panel = footer(&ctx, &mut editor, &asset, vec![]);
    assert!(painted_text(&panel, "Next").is_none());
    Ok(())
}

#[test]
fn mixed_diagnostics_reveal_the_last_location_and_allow_scrolling_away() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("project.json"), PROJECT)?;
    let ctx = egui::Context::default();
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::new(&ctx, None, document, session, root);
    editor.refresh_entities(Some("actor"));
    editor.create_entity_rust_script("motion", true)?;
    let asset = AssetId::parse("plugin/motion")?;
    editor.project_rust.completed = Some(batch(root, &asset, 2, 16)?);
    let visible = |editor: &mut Editor, label| {
        let panel = footer(&ctx, editor, &asset, vec![]);
        painted_text(&panel, label).is_some_and(|(rect, clip)| clip.contains_rect(rect))
    };
    click(&ctx, &mut editor, &asset, "Build Output")?;
    assert!(visible(&mut editor, "Error"));
    assert!(!visible(&mut editor, "Message 16"));
    click(&ctx, &mut editor, &asset, "Log")?;
    assert!(visible(&mut editor, "End of compiler output"));
    click(&ctx, &mut editor, &asset, "src/batch.rs:16:1")?;
    assert!(editor.script_editor.take_focus_request());
    click(&ctx, &mut editor, &asset, "Next")?;
    click(&ctx, &mut editor, &asset, "Build Output")?;
    assert!(visible(&mut editor, "Message 1"));
    click(&ctx, &mut editor, &asset, "src/batch.rs:1:1")?;
    click(&ctx, &mut editor, &asset, "Prev")?;
    click(&ctx, &mut editor, &asset, "Build Output")?;
    assert!(visible(&mut editor, "Message 16"));
    let panel = footer(&ctx, &mut editor, &asset, vec![]);
    let (row, _) = painted_text(&panel, "Message 16").context("Last warning")?;
    footer(
        &ctx,
        &mut editor,
        &asset,
        vec![
            egui::Event::PointerMoved(row.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 250.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    for _ in 0..30 {
        footer(&ctx, &mut editor, &asset, vec![]);
    }
    assert!(visible(&mut editor, "Message 1"));
    assert!(!visible(&mut editor, "Message 16"));
    click(&ctx, &mut editor, &asset, "Log")?;
    click(&ctx, &mut editor, &asset, "Errors (2)")?;
    assert!(visible(&mut editor, "Message 1"));
    assert!(!visible(&mut editor, "Message 16"));
    assert!(visible(&mut editor, "16/16"));
    click(&ctx, &mut editor, &asset, "Warnings (14)")?;
    assert!(visible(&mut editor, "Warning"));
    assert!(!visible(&mut editor, "Message 1"));
    click(&ctx, &mut editor, &asset, "src/batch.rs:3:1")?;
    assert!(visible(&mut editor, "3/16"));
    Ok(())
}

fn batch(root: &Path, asset: &AssetId, errors: usize, count: usize) -> Result<Completed> {
    let src = source_path(root, asset)?.with_file_name("batch.rs");
    let text = "sample();\n".repeat(count);
    fs::write(&src, &text)?;
    let diagnostics = (0..count)
        .map(|index| Diagnostic {
            is_warning: index >= errors,
            relative: "batch.rs".into(),
            source_hash: blake3::hash(text.as_bytes()),
            byte: index * "sample();\n".len(),
            label: format!("src/batch.rs:{}:1", index + 1),
            message: format!("Message {}", index + 1).into(),
        })
        .collect();
    Ok(Completed {
        asset: asset.clone(),
        status: "Build failed".into(),
        failed: true,
        log: "End of compiler output".into(),
        diagnostics,
        last_location: None,
        output_page: None,
    })
}

#[test]
fn compiler_pages_reach_late_errors_and_reset_when_an_open_result_changes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("project.json"), PROJECT)?;
    let ctx = egui::Context::default();
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::new(&ctx, None, document, session, root);
    editor.refresh_entities(Some("actor"));
    editor.create_entity_rust_script("motion", true)?;
    let asset = AssetId::parse("plugin/motion")?;
    editor.project_rust.completed = Some(batch(root, &asset, 34, 74)?);
    let visible = |editor: &mut Editor, label| {
        let panel = footer(&ctx, editor, &asset, vec![]);
        painted_text(&panel, label).is_some_and(|(rect, clip)| clip.contains_rect(rect))
    };
    click(&ctx, &mut editor, &asset, "Build Output")?;
    assert!(visible(&mut editor, "1–32 of 74"));
    click(&ctx, &mut editor, &asset, "Next page")?;
    assert!(visible(&mut editor, "33–64 of 74"));
    click(&ctx, &mut editor, &asset, "src/batch.rs:33:1")?;
    assert!(editor.script_editor.take_focus_request());
    assert!(visible(&mut editor, "33/74"));
    click(&ctx, &mut editor, &asset, "Prev")?;
    assert!(visible(&mut editor, "32/74"));
    click(&ctx, &mut editor, &asset, "Build Output")?;
    assert!(visible(&mut editor, "Message 32"));
    click(&ctx, &mut editor, &asset, "Warnings (40)")?;
    assert!(visible(&mut editor, "Message 35"));
    assert!(!visible(&mut editor, "Message 33"));
    click(&ctx, &mut editor, &asset, "Next page")?;
    assert!(visible(&mut editor, "65–74 of 74"));
    click(&ctx, &mut editor, &asset, "Prev page")?;
    assert!(visible(&mut editor, "Message 33"));
    click(&ctx, &mut editor, &asset, "Errors (34)")?;
    assert!(visible(&mut editor, "Message 1"));
    click(&ctx, &mut editor, &asset, "Next page")?;
    click(&ctx, &mut editor, &asset, "Log")?;
    assert!(visible(&mut editor, "End of compiler output"));
    editor.project_rust.completed = None;
    for _ in 0..3 {
        let pending = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(350.0, 360.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.add_space(300.0);
                editor.rust_build_footer(ui, &asset, "src/lib.rs", true);
            },
        );
        assert!(painted_text(&pending, "Building plugin/motion…").is_some());
        assert!(painted_text(&pending, "Message 33").is_none());
    }
    editor.project_rust.completed = Some(batch(root, &asset, 2, 48)?);
    assert!(visible(&mut editor, "1–32 of 48"));
    assert!(visible(&mut editor, "Message 1"));
    assert!(visible(&mut editor, "Message 6"));
    assert!(visible(&mut editor, "–/48"));
    assert!(!visible(&mut editor, "Message 33"));
    Ok(())
}
