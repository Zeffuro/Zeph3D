use std::path::Path;

use zeph_render::editing::EditSession;

use super::*;

#[test]
fn animation_playback_scene_selects_clips_directly_and_records_one_speed_gesture() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&path)?, &path, None);
    editor.selected = "gltf-signal-arm".into();
    let scene = editor.animation_scene().unwrap();
    let asset = editor
        .session
        .project()
        .animation_asset(scene.skin_id().unwrap())
        .unwrap();
    let original = editor.animation_playback().unwrap();
    let alternative = usize::from(original.clip == 0);
    let original_name = clip_label(asset, usize::from(original.clip));
    let alternative_name = clip_label(asset, alternative);
    let revision = editor.session.revision();
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, events| {
        ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.animation_settings(ui),
        )
    };
    let click = |editor: &mut Editor, label| {
        let output = draw(editor, Vec::new());
        let pos = labels(&output)
            .filter_map(|(text, position)| (text == label).then_some(position))
            .last()
            .unwrap_or_else(|| panic!("Cannot locate {label}"));
        draw(
            editor,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw(editor, vec![primary(pos, false)]);
    };
    click(&mut editor, original_name.as_str());
    click(&mut editor, alternative_name.as_str());
    let selected = editor.animation_playback().unwrap();
    assert_eq!(usize::from(selected.clip), alternative);
    assert_eq!(editor.session.revision(), revision + 1);

    let output = draw(&mut editor, Vec::new());
    let label = labels(&output)
        .find_map(|(text, position)| (text == "Speed").then_some(position))
        .unwrap();
    let speed = labels(&output)
        .find_map(|(text, position)| {
            ((position.y - label.y).abs() < 5.0
                && position.x > label.x
                && text.trim_end_matches('×').trim().parse::<f32>().ok() == Some(selected.speed))
            .then_some(position)
        })
        .expect("speed field");
    draw(
        &mut editor,
        vec![egui::Event::PointerMoved(speed), primary(speed, true)],
    );
    for offset in [25.0, 45.0] {
        draw(
            &mut editor,
            vec![egui::Event::PointerMoved(speed + egui::vec2(offset, 0.0))],
        );
        assert_eq!(editor.session.revision(), revision + 1);
    }
    draw(
        &mut editor,
        vec![primary(speed + egui::vec2(45.0, 0.0), false)],
    );
    assert_eq!(editor.session.revision(), revision + 2);
    assert_ne!(editor.animation_playback().unwrap().speed, selected.speed);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.animation_playback(), Some(selected));
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.animation_playback(), Some(original));
    Ok(())
}

#[test]
fn animation_playback_search_selects_the_clipped_last_index_and_clears_blend() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let session = EditSession::load(&path)?;
    let source = session
        .project()
        .animation_asset(&AssetId::parse("anim/gltf-signal-arm")?)
        .unwrap();
    let asset = SkinAsset::new(
        source.joints().to_vec(),
        vec![source.clips()[0].clone(); 77],
        source.vertices().to_vec(),
        source.indices().to_vec(),
        source.material(),
    )?;
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let mut current = AnimationPlayback::default();
    let mut draft = current;
    let mut frame = |events| {
        ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(520.0, 360.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                if let Some(playback) = edit_playback(ui, &asset, current, &mut draft, false) {
                    current = playback;
                }
            },
        )
    };
    let click = |frame: &mut dyn FnMut(Vec<egui::Event>) -> egui::FullOutput, label| {
        let output = frame(Vec::new());
        let pos = labels(&output)
            .find_map(|(text, position)| (text == label).then_some(position))
            .unwrap_or_else(|| panic!("Cannot locate {label}"));
        frame(vec![egui::Event::PointerMoved(pos), primary(pos, true)]);
        frame(vec![primary(pos, false)]);
    };
    click(&mut frame, "Clip 1");
    let output = frame(Vec::new());
    assert!(labels(&output).any(|(text, _)| text == "Find clip"));
    assert!(!labels(&output).any(|(text, _)| text == "Clip 77"));
    let output = frame(vec![egui::Event::Text(" no such clip".into())]);
    assert!(labels(&output).any(|(text, _)| text == "No matching clips"));
    frame(vec![key(egui::Key::Escape, true)]);
    frame(vec![key(egui::Key::Escape, false)]);
    click(&mut frame, "Clip 1");
    frame(Vec::new());
    frame(vec![egui::Event::Text(" cLiP 77 ".into())]);
    click(&mut frame, "Clip 77");
    let output = frame(Vec::new());
    assert_eq!(
        labels(&output)
            .filter(|(text, _)| *text == "Clip 77")
            .count(),
        1,
        "click selects the original row index and closes the popup"
    );
    click(&mut frame, "None");
    frame(Vec::new());
    frame(vec![egui::Event::Text("clip 7".into())]);
    frame(vec![key(egui::Key::ArrowDown, true)]);
    frame(vec![key(egui::Key::ArrowDown, false)]);
    frame(vec![key(egui::Key::Enter, true)]);
    frame(vec![key(egui::Key::Enter, false)]);
    let output = frame(Vec::new());
    assert!(labels(&output).any(|(text, _)| text == "Clip 70"));

    click(&mut frame, "Clip 70");
    frame(Vec::new());
    frame(vec![egui::Event::Text("none".into())]);
    frame(vec![key(egui::Key::Enter, true)]);
    frame(vec![key(egui::Key::Enter, false)]);
    assert_eq!(
        current,
        AnimationPlayback {
            clip: 76,
            ..Default::default()
        }
    );
    Ok(())
}

fn key(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn labels(output: &egui::FullOutput) -> impl Iterator<Item = (&str, egui::Pos2)> {
    output.shapes.iter().filter_map(|clipped| {
        let egui::Shape::Text(text) = &clipped.shape else {
            return None;
        };
        let position = text.visual_bounding_rect().center();
        clipped
            .clip_rect
            .contains(position)
            .then_some((text.galley.text(), position))
    })
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}
