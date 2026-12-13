use super::*;
use crate::editor::theme;

fn bounds(output: &egui::FullOutput, label: &str) -> Result<Rect> {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let rect = text.visual_bounding_rect();
                shape.clip_rect.contains_rect(rect).then_some(rect)
            }
            _ => None,
        })
        .with_context(|| format!("Missing or clipped {label}"))
}

#[test]
fn grid_spacing_fits_beside_the_checkbox_above_the_scene() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::read_manifest(MANIFEST)?, root.path(), None);
    for (width, height) in [(264.0, 145.0), (450.0, 190.0), (790.0, 460.0)] {
        let ctx = egui::Context::default();
        theme::configure(&ctx, theme::Palette::default());
        let mut scene = Rect::NOTHING;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, height))),
                ..Default::default()
            },
            |ui| {
                let readout = editor.viewport_toolbar(ui).expect("Grid control");
                ui.add_space(6.0);
                scene = ui.available_rect_before_wrap().intersect(ui.clip_rect());
                readout.show(ui, "16 units".into());
                assert_eq!(
                    scene,
                    ui.available_rect_before_wrap().intersect(ui.clip_rect())
                );
            },
        );
        let grid = bounds(&output, "Grid")?;
        let tick = bounds(&output, "Tick 0")?;
        let spacing = bounds(&output, "16 units")?;
        assert!(grid.center().y < 32.0 && (grid.center().y - tick.center().y).abs() < 4.0);
        assert!(
            grid.right() < spacing.left() && spacing.right() < tick.left(),
            "Overlapping grid spacing in a {width}-point pane"
        );
        assert!((spacing.center().y - grid.center().y).abs() < 4.0);
        assert!(scene.height() >= 64.0 && scene.top() > spacing.bottom());
        bounds(&output, "Play")?;
    }
    Ok(())
}

#[test]
fn grid_spacing_changes_leave_play_and_the_scene_stationary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::read_manifest(MANIFEST)?, root.path(), None);
    for width in [180.0, 264.0, 366.0, 640.0, 790.0] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::configure(&ctx, theme::Palette::default());
        let frame = |editor: &mut Editor, label: Option<&str>| -> Result<_> {
            editor.set_workspace_construction_grid(label.is_some())?;
            let mut scene = Rect::NOTHING;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 360.0))),
                    ..Default::default()
                },
                |ui| {
                    let readout = editor.viewport_toolbar(ui).expect("Grid control");
                    ui.add_space(6.0);
                    scene = ui.available_rect_before_wrap();
                    if let Some(text) = label {
                        readout.show(ui, text.into());
                    }
                },
            );
            let tree = output.platform_output.accesskit_update.as_ref().unwrap();
            let mut labels = tree
                .nodes
                .iter()
                .filter_map(|(_, node)| node.value()?.strip_prefix("Grid spacing "));
            assert_eq!(labels.next(), label);
            assert!(labels.next().is_none());
            Ok((bounds(&output, "Grid")?, bounds(&output, "Play")?, scene))
        };
        let initial = frame(&mut editor, Some("1 m"))?;
        for label in [Some("0.001 units"), Some("3.4028235e38 units"), None] {
            assert_eq!(frame(&mut editor, label)?, initial);
        }
    }
    assert!(!editor.session.is_dirty());
    assert!(!editor.session.can_undo());
    Ok(())
}
