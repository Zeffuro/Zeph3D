use super::*;
use crate::editor::theme;

#[test]
fn scene_controls_wrap_without_widening_the_image_past_the_dock() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::read_manifest(MANIFEST)?, root.path(), None);
    for (moving, reduced, diagnostic) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (true, false, true),
    ] {
        editor.set_workspace_preview_options(reduced, false, true)?;
        editor.set_move_tool(moving, false)?;
        editor.lighting_preview = diagnostic.then_some(zeph_render::LightingView::AmbientOcclusion);
        for width in [
            791.0, 640.0, 680.0, 720.0, 760.0, 780.0, 800.0, 840.0, 960.0,
        ] {
            let ctx = egui::Context::default();
            theme::configure(&ctx, theme::Palette::default());
            let pane = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 460.0));
            let mut scene = Rect::NOTHING;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(pane),
                    ..Default::default()
                },
                |ui| {
                    editor.viewport_toolbar(ui);
                    ui.add_space(6.0);
                    scene = ui.available_rect_before_wrap();
                },
            );
            assert!(
                pane.contains_rect(scene),
                "Scene {scene:?} escaped {pane:?} with Move {moving}"
            );
            let quality = if reduced {
                "AA Off (reduced preview)"
            } else {
                "AA Off"
            };
            let mut labels = vec!["Views", "Add terrain", quality, "Preview", "Play"];
            if diagnostic {
                labels.push("Ambient occlusion ×");
            }
            if moving {
                labels.extend(["Active pivot", "Snap off"]);
            }
            for label in labels {
                assert!(
                    output.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(text)
                            if text.galley.text() == label
                            && shape.clip_rect.intersect(pane).contains_rect(text.visual_bounding_rect()))
                    }),
                    "Clipped {label} at {width} with Move {moving}"
                );
            }
        }
    }
    assert!(!editor.session.is_dirty());
    Ok(())
}
