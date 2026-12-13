use std::path::Path;

use anyhow::Result;
use eframe::egui::{Modifiers, PointerButton, Pos2, RawInput};
use zeph_render::{EditorAxisView, editing::EditSession};

use super::*;

const SCENE: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"main",
    "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
}"#;

fn frame(
    editor: &mut Editor,
    context: &egui::Context,
    events: Vec<Event>,
) -> (egui::FullOutput, bool) {
    let mut blocked = false;
    let output = context.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(430.0, 330.0))),
            events,
            ..Default::default()
        },
        |ui| {
            let response = ui.allocate_response(vec2(390.0, 300.0), egui::Sense::click_and_drag());
            blocked = editor.viewport_orientation(ui, &response);
            if !blocked {
                editor.interact_in_viewport(ui, &response).unwrap();
            }
        },
    );
    (output, blocked)
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn target(output: &egui::FullOutput, label: &str) -> Pos2 {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing orientation target {label}"))
}

#[test]
fn orientation_overlay_dispatches_all_axes_and_projection_without_a_scene_edit() -> Result<()> {
    let context = egui::Context::default();
    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    let manifest = editor.session.manifest_json()?;
    let camera_start = editor.editor_camera().unwrap();
    frame(&mut editor, &context, vec![]);
    let click = |editor: &mut Editor, label| {
        let (output, _) = frame(editor, &context, vec![]);
        let pos = target(&output, label);
        for pressed in [true, false] {
            assert!(
                frame(
                    editor,
                    &context,
                    vec![
                        Event::PointerMoved(pos),
                        button(pos, PointerButton::Primary, pressed)
                    ],
                )
                .1
            );
        }
    };
    for (label, axis) in [
        ("+X", EditorAxisView::Right),
        ("-X", EditorAxisView::Left),
        ("+Y", EditorAxisView::Top),
        ("-Y", EditorAxisView::Bottom),
        ("+Z", EditorAxisView::Front),
        ("-Z", EditorAxisView::Back),
    ] {
        click(&mut editor, label);
        let camera = editor.editor_camera().unwrap();
        assert_eq!(camera.axis_view(), Some(axis));
        assert_eq!(camera.target(), camera_start.target());
        assert_eq!(camera.distance(), camera_start.distance());
    }
    editor.navigate(CameraCommand::Pan {
        delta: [130.0, -57.0],
    })?;
    let moved = editor.editor_camera().unwrap();
    assert_ne!(moved.target(), [0.0; 3]);
    click(&mut editor, "Center on Origin");
    let centered = editor.editor_camera().unwrap();
    assert_eq!(centered.target(), [0.0; 3]);
    assert_eq!(centered.axis_view(), moved.axis_view());
    assert_eq!(centered.distance(), moved.distance());
    click(&mut editor, "Orthographic");
    let camera = editor.editor_camera().unwrap();
    assert_eq!(camera.projection(), EditorProjection::Perspective);
    assert_eq!(camera.axis_view(), None);
    assert_eq!(editor.session.manifest_json()?, manifest);
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn orientation_overlay_owns_a_press_until_release_outside_and_blocks_camera_capture() -> Result<()>
{
    let context = egui::Context::default();
    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    let camera = editor.editor_camera();
    frame(&mut editor, &context, vec![]);
    let (output, _) = frame(&mut editor, &context, vec![]);
    let on_overlay = target(&output, "+Y");
    let on_scene = Pos2::new(110.0, 210.0);
    for (events, should_block) in [
        (
            vec![
                Event::PointerMoved(on_overlay),
                button(on_overlay, PointerButton::Secondary, true),
            ],
            true,
        ),
        (vec![Event::PointerMoved(on_scene)], true),
        (
            vec![button(on_scene, PointerButton::Secondary, false)],
            true,
        ),
        (vec![Event::PointerMoved(on_scene)], false),
    ] {
        assert_eq!(frame(&mut editor, &context, events).1, should_block);
        assert!(!editor.navigation.capturing());
        assert_eq!(editor.editor_camera(), camera);
    }
    Ok(())
}

#[test]
fn orientation_overlay_fits_the_image_without_taking_toolbar_space() {
    let scene = Rect::from_min_size(Pos2::new(12.0, 40.0), vec2(180.0, 145.0));
    let widget = widget_bounds(scene).unwrap();
    assert!(scene.contains_rect(widget));
    assert_eq!(widget.right(), scene.right() - MARGIN);
    assert_eq!(widget.top(), scene.top() + MARGIN);
    assert!(widget_bounds(Rect::from_min_size(scene.min, vec2(75.0, 145.0))).is_none());
}

#[test]
fn orientation_avoids_the_visible_hud_and_camera_monitor() -> Result<()> {
    use super::super::hud::painted_rects;
    let mut hud = zeph_ui::Ui::new(zeph_ui::Document::from_json(
        br#"{"schema_version":3,"nodes":[
          {"id":2,"kind":{"type":"panel"},"style":"container","layout":{"anchor":["stretch","stretch"]}},
          {"id":1,"parent":2,"layer":"hud","layout":{"anchor":["end","start"],"offset":[-20,20],
           "size":[112,42]},"kind":{"type":"button","intent":"back"},"text":"Pause"}
        ]}"#,
    )?)?;
    let size = vec2(960.0, 600.0);
    hud.layout(size.into(), 1.0, [0.0; 4])?;
    for scale in [0.5, 0.825, 1.0] {
        let image = Rect::from_min_size(Pos2::new(267.0, 194.0), size * scale);
        let pause = Rect::from_min_size(
            image.min + vec2(828.0, 20.0) * scale,
            vec2(112.0, 42.0) * scale,
        );
        let normal = widget_bounds(image).unwrap();
        assert!(normal.intersects(pause));
        let occupied = painted_rects(Some(&hud), image, size);
        let clear = place_widget(image, occupied.clone(), None).unwrap();
        assert!(image.contains_rect(clear) && !clear.intersects(pause));
        let alternate = place_widget(image, occupied, Some(clear)).unwrap();
        assert!(image.contains_rect(alternate));
        assert!(!alternate.intersects(clear) && !alternate.intersects(pause));
        assert_eq!(
            place_widget(image, painted_rects(None, image, size), None),
            Some(normal)
        );
    }
    hud.set_hidden(1, true)?;
    let image = Rect::from_min_size(Pos2::ZERO, size);
    assert_eq!(
        place_widget(image, painted_rects(Some(&hud), image, size), None),
        widget_bounds(image)
    );
    let mut filled = hud.document().clone();
    filled.nodes[0].style.clear();
    hud.replace_document(filled)?;
    hud.layout(size.into(), 1.0, [0.0; 4])?;
    assert!(place_widget(image, painted_rects(Some(&hud), image, size), None).is_none());
    Ok(())
}

#[test]
fn orientation_center_orbits_and_releases_without_editing_the_scene() -> Result<()> {
    let context = egui::Context::default();
    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    editor.navigate(CameraCommand::Orthographic)?;
    let before = editor.editor_camera().unwrap();
    let manifest = editor.session.manifest_json()?;
    frame(&mut editor, &context, vec![]);
    let (output, _) = frame(&mut editor, &context, vec![]);
    let center = target(&output, "Orthographic") - vec2(0.0, 54.0);
    let outside = center + vec2(-126.0, 32.0);
    assert!(
        frame(
            &mut editor,
            &context,
            vec![
                Event::PointerMoved(center),
                button(center, PointerButton::Primary, true),
            ]
        )
        .1
    );
    assert!(editor.navigation.capturing());
    assert!(frame(&mut editor, &context, vec![Event::PointerMoved(outside)]).1);
    let during = editor.editor_camera().unwrap();
    assert_ne!(before.yaw(), during.yaw());
    assert_ne!(before.pitch(), during.pitch());
    assert_eq!(before.target(), during.target());
    assert_eq!(before.distance(), during.distance());
    assert_eq!(during.projection(), EditorProjection::Orthographic);
    assert!(
        frame(
            &mut editor,
            &context,
            vec![button(outside, PointerButton::Primary, false)]
        )
        .1
    );
    assert!(!editor.navigation.capturing());
    assert_eq!(editor.session.manifest_json()?, manifest);
    assert!(!editor.session.is_dirty());
    Ok(())
}
