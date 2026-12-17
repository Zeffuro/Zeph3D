use std::path::Path;

use anyhow::Context;
use egui::{Pos2, Rect};
use zeph_render::editing::EditSession;

use super::*;
use crate::editor::{PreviewRestart, play::Command, theme};

fn fixture() -> Result<Editor> {
    let manifest: &[u8] = br#"{
        "version":1,"title":"Diagnostics","default_scene":"lit",
        "scenes":[
            {"id":"lit","title":"Lit room","background":[0,0,0],
             "geometry":{"type":"entities","entities":[
                {"id":"box","name":"Box","visual":{"type":"cube"}}
             ]},"hdr":{}},
            {"id":"basic","title":"Simple","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]}}
        ]
    }"#;
    Ok(Editor::from_session(
        EditSession::read_manifest(manifest)?,
        Path::new("."),
        None,
    ))
}

#[test]
fn diagnostic_choices_preserve_work_and_replace_only_the_preview() -> Result<()> {
    let mut editor = fixture()?;
    editor.restart_preview = None;
    editor.set_temporal_aa(true);
    let initial = serde_json::to_value(editor.session.inspect())?;
    for &mode in SURFACES.iter().chain(LIGHTS).chain(COLOR) {
        editor.preview_pending = false;
        editor.choose_view(Lighting(mode))?;
        assert_eq!(editor.lighting_preview, Some(mode));
        assert!(editor.preview_pending && !editor.motion_vectors);
    }
    editor.choose_view(Motion)?;
    assert!(editor.lighting_preview.is_none() && editor.motion_vectors);
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    editor.choose_view(Lighting(Normals))?;
    assert!(!editor.motion_vectors);
    editor.session.begin_transaction()?;
    assert!(editor.choose_view(Motion).is_err());
    assert_eq!(editor.lighting_preview, Some(Normals));
    editor.session.cancel_transaction()?;
    editor.set_motion_vectors(true);
    editor.choose_view(Scene)?;
    assert!(editor.lighting_preview.is_none() && !editor.motion_vectors);
    assert!(editor.temporal_aa);
    assert_eq!(serde_json::to_value(editor.session.inspect())?, initial);
    assert!(!editor.session.can_undo() && !editor.session.is_dirty());
    Ok(())
}

#[test]
fn unavailable_diagnostics_leave_the_camera_and_existing_request_alone() -> Result<()> {
    let mut editor = fixture()?;
    editor.choose_view(Lighting(Bloom))?;
    editor.select("basic".into());
    assert!(editor.lighting_preview.is_none());
    editor.choose_view(Motion)?;
    assert!(editor.choose_view(Lighting(Shadow)).is_err());
    assert!(editor.motion_vectors);
    let ascii = Some(zeph_rhi::ascii::Source::Depth);
    editor.set_ascii_source(ascii)?;
    assert!(editor.choose_view(Motion).is_err());
    editor.choose_view(Scene)?;
    assert_eq!(editor.viewport_ascii_source(), ascii);
    assert!(!editor.motion_vectors);
    editor.set_ascii_source(None)?;
    editor.change_play(Command::Start)?;
    assert!(editor.choose_view(Motion).is_err());
    editor.change_play(Command::Stop)?;
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn compact_and_wide_toolbars_reach_and_clear_the_same_diagnostic() -> Result<()> {
    for width in [264.0_f32, 640.0, 870.0] {
        let mut editor = fixture()?;
        let ctx = egui::Context::default();
        theme::configure(&ctx, theme::Palette::default());
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(width.max(450.0), 720.0));
        let render = |editor: &mut Editor, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    editor.viewport_toolbar(ui);
                },
            )
        };
        let click = |editor: &mut Editor, label: &str| -> Result<()> {
            let _ = render(editor, Vec::new());
            let frame = render(editor, Vec::new());
            let pos = frame
                .shapes
                .iter()
                .find_map(|s| {
                    if let egui::Shape::Text(t) = &s.shape
                        && t.galley.text() == label
                        && s.clip_rect
                            .intersect(screen)
                            .contains_rect(t.visual_bounding_rect())
                    {
                        return Some(t.visual_bounding_rect().center());
                    }
                    None
                })
                .with_context(|| format!("Missing or clipped {label} at {width}"))?;
            for pressed in [true, false] {
                let _ = render(
                    editor,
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
        };
        click(&mut editor, "Views")?;
        click(&mut editor, "Lit")?;
        assert_eq!(editor.lighting_preview, Some(Lit));
        click(&mut editor, "Views")?;
        click(&mut editor, "World normals")?;
        assert_eq!(editor.lighting_preview, Some(Normals));
        click(&mut editor, "World normals ×")?;
        assert!(editor.lighting_preview.is_none());
        click(&mut editor, "Views")?;
        click(&mut editor, "Motion vectors")?;
        assert!(editor.motion_vectors);
        click(&mut editor, "Views")?;
        click(&mut editor, "Scene default")?;
        assert!(!editor.motion_vectors && !editor.session.is_dirty());
    }
    Ok(())
}
