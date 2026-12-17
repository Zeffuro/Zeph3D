use std::path::Path;

use anyhow::{Context, Result};
use eframe::egui;
use zeph_render::{
    SceneRenderer, SunPreview,
    editing::{EditCommand, EditSession},
};

use super::{Editor, LightingDraft};
use crate::editor::{
    actions::{REDO, UNDO},
    play::Command,
};

fn workshop() -> Result<Editor> {
    let source = br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "hdr":{"exposure_ev":0.5,"environment":"courtyard",
                "sun_direction":[0.1342,0.996,-0.175],"environment_intensity":0.33333,
                "shadow_cascades":{"split_depth":8,"blend_width":3,"far_depth":30},
                "bloom":{"threshold":1.0,"intensity":0.3}},
            "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]}}]
        }"#;
    Ok(Editor::from_session(
        EditSession::read_manifest(&source[..])?,
        Path::new("."),
        None,
    ))
}

fn panel(ctx: &egui::Context, editor: &mut Editor, events: Vec<egui::Event>) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(254.0, 590.0),
            )),
            events,
            ..Default::default()
        },
        |ui| editor.scene_hdr_settings(ui),
    )
}

fn press(ctx: &egui::Context, editor: &mut Editor, text: &str) -> Result<()> {
    let out = panel(ctx, editor, vec![]);
    let pos = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                assert!(s.clip_rect.contains_rect(rect), "{text} at {rect:?}");
                Some(rect.center())
            }
            _ => None,
        })
        .with_context(|| format!("Missing {text}"))?;
    for pressed in [true, false] {
        panel(
            ctx,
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
}

#[test]
fn lighting_workbench_compares_applies_and_undoes_one_edit() -> Result<()> {
    let mut editor = workshop()?;
    let ctx = egui::Context::default();
    let original = editor.session.manifest_json()?;
    let initial = editor.hdr().unwrap().clone();
    let mut renderer = SceneRenderer::new(editor.session.project(), 0)?;
    let base = editor.viewport_sun().unwrap();
    assert!(!renderer.set_sun_preview(base));
    editor.preview_pending = false;
    press(&ctx, &mut editor, "Day")?;
    let day = editor.viewport_sun().unwrap();
    assert!(editor.preview_pending && renderer.set_sun_preview(day));
    assert!(!renderer.set_sun_preview(day));
    press(&ctx, &mut editor, "Night")?;
    let night = editor.viewport_sun().unwrap();
    assert!(renderer.set_sun_preview(night));
    press(&ctx, &mut editor, "Show original")?;
    assert_eq!(editor.viewport_sun(), Some(base));
    assert!(renderer.set_sun_preview(base));
    press(&ctx, &mut editor, "Apply HDR settings")?;
    assert_eq!(editor.session.manifest_json()?, original);
    press(&ctx, &mut editor, "Show original")?;
    assert_eq!(editor.viewport_sun(), Some(night));
    press(&ctx, &mut editor, "Single map")?;
    let single = editor.viewport_sun().unwrap();
    assert_ne!(night, single);
    assert!(!editor.session.can_undo() && !editor.session.is_dirty());
    assert_eq!(editor.session.manifest_json()?, original);
    press(&ctx, &mut editor, "Apply HDR settings")?;
    let edited = editor.hdr().unwrap().clone();
    assert_eq!(edited.exposure_ev, initial.exposure_ev);
    assert_eq!(edited.environment, initial.environment);
    assert_eq!(edited.sun_direction, Some([0.42, 0.65, -0.63]));
    assert_eq!(edited.sun_intensity, 0.18);
    assert_eq!(edited.environment_intensity, 0.22);
    assert_eq!(edited.bloom, initial.bloom);
    let shadow = edited.shadow_cascades.unwrap();
    assert!(!shadow.enabled);
    assert_eq!(shadow.split_depth, 8.0);
    assert_eq!(editor.viewport_sun(), Some(single));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    assert_eq!(editor.viewport_sun(), Some(base));
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.hdr(), Some(&edited));
    assert_eq!(editor.viewport_sun(), Some(single));
    Ok(())
}

#[test]
fn lighting_workbench_preserves_each_look_until_revert_and_isolates_play() -> Result<()> {
    let mut editor = workshop()?;
    let ctx = egui::Context::default();
    let current = editor.hdr().unwrap().clone();
    let original = editor.session.manifest_json()?;
    let initial = editor.viewport_sun();
    press(&ctx, &mut editor, "Day")?;
    let study = editor.hdr_draft.value(
        &editor.selected,
        editor.session.revision(),
        || unreachable!(),
    );
    study.settings.environment_intensity = 0.36;
    study.settings.sun_intensity = 7.25;
    let adjusted = editor.viewport_sun();
    press(&ctx, &mut editor, "Night")?;
    assert_ne!(editor.viewport_sun(), adjusted);
    press(&ctx, &mut editor, "Day")?;
    assert_eq!(editor.viewport_sun(), adjusted);
    press(&ctx, &mut editor, "Custom")?;
    assert_eq!(editor.viewport_sun(), initial);
    press(&ctx, &mut editor, "Revert changes")?;
    press(&ctx, &mut editor, "Day")?;
    assert_ne!(editor.viewport_sun(), adjusted);
    let preview = editor.viewport_sun();
    editor.change_play(Command::Start)?;
    assert_eq!(editor.viewport_sun(), None);
    assert_eq!(editor.hdr(), Some(&current));
    editor.change_play(Command::Stop)?;
    assert_eq!(editor.viewport_sun(), preview);
    press(&ctx, &mut editor, "Revert changes")?;
    assert_eq!(editor.viewport_sun(), initial);
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn lighting_workbench_rejects_invalid_preview_and_stale_revision() -> Result<()> {
    let mut editor = workshop()?;
    let current = editor.hdr().unwrap().clone();
    let base = editor.viewport_sun();
    let draft = editor
        .hdr_draft
        .value(&editor.selected, editor.session.revision(), || {
            LightingDraft::new(&current)
        });
    draft.settings.sun_intensity = 8.0;
    draft.settings.sun_direction = Some([0.0; 3]);
    assert!(SunPreview::from_hdr(&draft.settings).is_none());
    assert_eq!(editor.viewport_sun(), base);
    let draft = editor.hdr_draft.value(
        &editor.selected,
        editor.session.revision(),
        || unreachable!(),
    );
    draft.settings.sun_direction = Some([1.0, 0.0, 0.0]);
    assert_ne!(editor.viewport_sun(), base);
    editor.apply_edit(EditCommand::SetProjectTitle {
        title: "Changed".into(),
    })?;
    assert_eq!(editor.viewport_sun(), base);
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.viewport_sun(), base);
    assert_eq!(editor.hdr(), Some(&current));
    Ok(())
}

#[test]
fn lighting_workbench_does_not_quantize_unedited_angles_or_sky_fill() -> Result<()> {
    let mut editor = workshop()?;
    let ctx = egui::Context::default();
    let original = editor.hdr().unwrap().clone();
    editor.preview_pending = false;
    for _ in 0..4 {
        panel(&ctx, &mut editor, vec![]);
        assert_eq!(
            editor.hdr_draft.for_scene("workshop").unwrap().settings,
            original
        );
        assert!(!editor.preview_pending);
    }
    press(&ctx, &mut editor, "Day")?;
    panel(&ctx, &mut editor, vec![]);
    let day = &editor.hdr_draft.for_scene("workshop").unwrap().settings;
    assert_eq!(day.sun_direction, Some([-0.84, 0.49, 0.23]));
    assert_eq!(day.environment_intensity, 1.0);
    Ok(())
}
