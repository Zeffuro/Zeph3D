use super::*;
use crate::editor::{play::Command, theme};

#[test]
fn compact_play_toolbar_keeps_display_and_transport_inside_the_viewport() -> Result<()> {
    let manifest = std::str::from_utf8(MANIFEST)?.replace("Workshop", "Lantern Courtyard");
    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(
        EditSession::read_manifest(manifest.as_bytes())?,
        root.path(),
        None,
    );
    editor.change_play(Command::Start)?;

    let ctx = egui::Context::default();
    theme::configure(&ctx, theme::Palette::default());
    let pane = Rect::from_min_size(Pos2::ZERO, egui::vec2(264.0, 120.0));
    let render = |editor: &mut Editor, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(pane),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_toolbar(ui);
            },
        )
    };

    let running = render(&mut editor, Vec::new());
    for label in ["Pause", "Step", "Stop", "Scene color"] {
        visible_label(&running, label)
            .with_context(|| format!("Clipped running control: {label}"))?;
    }
    editor.change_play(Command::Pause)?;
    let paused = render(&mut editor, Vec::new());
    for label in ["Resume", "Step", "Stop", "Scene color", "Apply Positions"] {
        visible_label(&paused, label)
            .with_context(|| format!("Clipped paused control: {label}"))?;
    }
    let display = visible_label(&paused, "Scene color").context("Display control")?;
    let stop = visible_label(&paused, "Stop").context("Stop control")?;
    assert!(display.y > stop.y, "Display did not start a separate row");
    let wide = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(702.0, 360.0))),
            ..Default::default()
        },
        |ui| {
            editor.viewport_toolbar(ui);
        },
    );
    let resume = visible_label(&wide, "Resume").context("Wide Resume")?;
    let apply = visible_label(&wide, "Apply Positions").context("Wide Apply Positions")?;
    assert!(
        (resume.y - apply.y).abs() < 2.0,
        "Wide paused controls wrapped"
    );
    render(&mut editor, Vec::new());
    let click = |editor: &mut Editor, point| {
        render(
            editor,
            vec![egui::Event::PointerMoved(point), button(point, true)],
        );
        render(editor, vec![button(point, false)]);
        render(editor, Vec::new())
    };
    let choices = click(&mut editor, display);
    let ascii = visible_label(&choices, "ASCII color").context("Visible ASCII color choice")?;
    click(&mut editor, ascii);
    assert_eq!(
        editor.viewport_ascii_source(),
        Some(zeph_rhi::ascii::Source::Color)
    );
    editor.change_play(Command::Stop)?;
    assert!(!editor.session.is_dirty());
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn first_game_click_keeps_the_pause_button_under_the_pointer() -> Result<()> {
    for (width, height, header_width) in [
        (248.0, 144.0, 470.0),
        (346.0, 278.0, 625.0),
        (680.0, 320.0, 960.0),
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = EditSession::load_manifest(&path.join("paper-grove-trail.project.json"))?;
        let mut editor = Editor::from_session(project, &path, None);
        let ctx = egui::Context::default();
        theme::configure(&ctx, theme::Palette::default());
        let frame = |editor: &mut Editor, events| -> Result<_> {
            let mut result = Ok(egui::Rect::NOTHING);
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(header_width, height + 100.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal_wrapped(|ui| editor.project_header(ui, false));
                    let pane =
                        Rect::from_min_size(ui.next_widget_position(), egui::vec2(width, height));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                        if editor.play.active() {
                            editor.viewport_toolbar(ui);
                        }
                        ui.add_space(6.0);
                        let available = ui.available_rect_before_wrap();
                        let extent = editor.preview_extent();
                        let size = egui::vec2(extent.width as f32, extent.height as f32);
                        let scale = (available.width() / size.x).min(available.height() / size.y);
                        let rect = Rect::from_center_size(available.center(), size * scale);
                        let view = editor.viewport_image_response(ui, rect);
                        result = if editor.play.active() {
                            editor.game_view_input(ui, &view).map(|()| rect)
                        } else {
                            editor.interact_navigation(ui, &view).map(|_| rect)
                        };
                    });
                },
            );
            Ok((result?, output))
        };
        frame(&mut editor, Vec::new())?;
        editor.change_play(Command::Start)?;
        editor.play.session.as_mut().unwrap().tick = 999;
        let (initial, before) = frame(&mut editor, Vec::new())?;
        assert!(
            visible_label(&before, "Click game view").is_some()
                || visible_label(&before, "Click the game view to control it.").is_some()
        );
        assert!(!editor.game_input_captured(&ctx));
        let pause = initial.lerp_inside(egui::vec2(0.92, 0.07));
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(pause), button(pause, true)],
        )?;
        assert!(editor.game_input_captured(&ctx));
        editor.play.session.as_mut().unwrap().tick += 1;
        let (held, active) = frame(&mut editor, Vec::new())?;
        assert_eq!(held, initial, "Game image moved in a {width}-point pane");
        assert!(visible_label(&active, "Game input on").is_some());
        assert!(visible_label(&active, "Focused viewport").is_none());
        editor.play.session.as_mut().unwrap().tick = u32::MAX;
        assert_eq!(frame(&mut editor, Vec::new())?.0, initial);
        frame(&mut editor, vec![button(pause, false)])?;
        assert_eq!(editor.inspect_runtime_ui()?["state"]["layer"], "pause");
        editor.change_play(Command::Stop)?;
        assert!(!editor.session.is_dirty());
    }
    Ok(())
}

fn visible_label(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            let bounds = text.visual_bounding_rect();
            shape
                .clip_rect
                .contains_rect(bounds)
                .then_some(bounds.center())
        }
        _ => None,
    })
}
