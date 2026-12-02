use std::{path::Path, time::Duration};

use zeph_render::{SceneRenderer, TerrainLayer, editing::EditSession};

use super::*;
use crate::preview::SIZE;

const EMPTY: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"main",
    "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
}"#;

fn fixture() -> Result<(Editor, SceneRenderer, egui::Context, Rect)> {
    let mut editor = Editor::from_session(EditSession::read_manifest(EMPTY)?, Path::new("."), None);
    assert!(editor.terrain().is_none());
    editor.add_terrain(true)?;
    assert!(editor.terrain_tools.enabled);
    editor.session.mark_saved()?;
    let project = editor.session.project();
    let mut renderer = SceneRenderer::authored(project, 0)?;
    renderer.frame_at_current_pose_with_camera(
        project,
        SIZE,
        Duration::ZERO,
        &editor.editor_camera().unwrap(),
    )?;
    let ctx = egui::Context::default();
    let rect = frame(&mut editor, &renderer, &ctx, vec![])?;
    Ok((editor, renderer, ctx, rect))
}

fn frame(
    editor: &mut Editor,
    renderer: &SceneRenderer,
    ctx: &egui::Context,
    events: Vec<Event>,
) -> Result<Rect> {
    let mut result = Ok(Rect::NOTHING);
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(520.0, 340.0))),
            focused: true,
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let response =
                    ui.allocate_response(egui::vec2(480.0, 300.0), egui::Sense::click_and_drag());
                result = if editor.terrain_brush_available(ui, &response) {
                    editor
                        .update_terrain_brush(ui, &response, |_, point| {
                            renderer.terrain_hit(SIZE, render_pixel(response.rect, point)?)
                        })
                        .map(|()| response.rect)
                } else {
                    Ok(response.rect)
                };
            });
        },
    );
    result
}

fn point(renderer: &SceneRenderer, rect: Rect, x: f32, z: f32) -> Pos2 {
    let projection = renderer.authored_pick_frame(SIZE).unwrap().view();
    let [x, y] = projection.project([x, 0.0, z]).unwrap();
    egui::pos2(
        rect.left() + x as f32 * rect.width() / SIZE.width as f32,
        rect.top() + y as f32 * rect.height() / SIZE.height as f32,
    )
}

fn button(pos: Pos2, pressed: bool) -> Event {
    button_with(pos, pressed, egui::Modifiers::NONE)
}

fn button_with(pos: Pos2, pressed: bool, modifiers: egui::Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }
}

fn key(key: Key, pressed: bool, modifiers: egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

#[test]
fn terrain_brush_previews_a_held_stroke_and_undoes_it_in_one_step() -> Result<()> {
    let (mut editor, renderer, ctx, rect) = fixture()?;
    let start = point(&renderer, rect, -2.0, 0.0);
    let end = point(&renderer, rect, 2.0, 0.0);
    let original = editor.session.manifest_json()?;
    let camera = editor.editor_camera();
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![Event::PointerMoved(start), button(start, true)],
    )?;
    assert!(editor.has_gesture());
    assert!(!editor.session.is_dirty());
    assert!(
        editor
            .terrain()
            .unwrap()
            .surface_height([-2.0, 0.0])
            .unwrap()
            > 0.4
    );
    assert_eq!(editor.terrain_stroke_camera(), camera);
    frame(&mut editor, &renderer, &ctx, vec![button(end, false)])?;
    let terrain = editor.terrain().unwrap();
    for x in [-2.0, 0.0, 2.0] {
        assert!(terrain.surface_height([x, 0.0]).unwrap() > 0.3);
    }
    assert!(editor.session.is_dirty());
    assert!(!editor.has_gesture());
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.is_dirty());
    assert_eq!(editor.session.manifest_json()?, original);
    editor.apply_edit(EditCommand::Redo {})?;
    assert!(editor.session.is_dirty());
    assert!(
        editor
            .terrain()
            .unwrap()
            .surface_height([0.0, 0.0])
            .unwrap()
            > 0.3
    );
    Ok(())
}

#[test]
fn terrain_paint_stroke_previews_undoes_and_erases_without_sculpting() -> Result<()> {
    let (mut editor, renderer, ctx, rect) = fixture()?;
    let mut terrain = editor.terrain().unwrap().clone();
    terrain.layers.push(TerrainLayer::new(
        "Path".into(),
        [0.4, 0.25, 0.1],
        0.85,
        terrain.heights.len(),
    ));
    editor.apply_edit(EditCommand::SetTerrain {
        scene: "main".into(),
        terrain: Some(terrain.clone()),
    })?;
    editor.session.mark_saved()?;
    editor.set_terrain_paint(true)?;
    let revision = editor.session.revision();
    let start = point(&renderer, rect, -2.0, 0.0);
    let end = point(&renderer, rect, 2.0, 0.0);
    frame(&mut editor, &renderer, &ctx, vec![button(start, true)])?;
    assert!(editor.has_gesture() && !editor.session.is_dirty());
    assert!(
        editor.terrain().unwrap().layers[0]
            .weights
            .iter()
            .any(|&value| value > 0.5)
    );
    frame(&mut editor, &renderer, &ctx, vec![button(end, false)])?;
    let painted = editor.terrain().unwrap().clone();
    assert_eq!(painted.heights, terrain.heights);
    assert!(painted.layers[0].weights[8 * 17 + 8] > 0.5);
    assert_eq!(editor.session.revision(), revision + 1);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.terrain(), Some(&terrain));
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(editor.terrain(), Some(&painted));

    editor.set_terrain_paint(true)?;
    let at = point(&renderer, rect, 0.0, 0.0);
    let press = button_with(at, true, egui::Modifiers::SHIFT);
    frame(&mut editor, &renderer, &ctx, vec![press.clone()])?;
    assert!(editor.terrain().unwrap().layers[0].weights[8 * 17 + 8] < 0.4);
    frame(&mut editor, &renderer, &ctx, vec![Event::PointerGone])?;
    assert_eq!(editor.terrain(), Some(&painted));
    frame(&mut editor, &renderer, &ctx, vec![press, button(at, false)])?;
    assert!(editor.terrain().unwrap().layers[0].weights[8 * 17 + 8] < 0.4);
    assert_eq!(editor.terrain().unwrap().heights, terrain.heights);
    Ok(())
}

#[test]
fn terrain_brush_miss_and_pointer_loss_leave_the_revision_unchanged() -> Result<()> {
    let (mut editor, renderer, ctx, rect) = fixture()?;
    editor.set_terrain_brush(true, None, Some(-0.5))?;
    let original = editor.session.manifest_json()?;
    let miss = rect.left_top() + egui::vec2(4.0, 4.0);
    assert!(
        renderer
            .terrain_hit(SIZE, render_pixel(rect, miss).unwrap())
            .is_none()
    );
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![
            Event::PointerMoved(miss),
            button(miss, true),
            button(miss, false),
        ],
    )?;
    assert!(!editor.has_gesture());
    assert_eq!(editor.session.manifest_json()?, original);

    let hit = point(&renderer, rect, 0.0, 0.0);
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![Event::PointerMoved(hit), button(hit, true)],
    )?;
    assert!(
        editor
            .terrain()
            .unwrap()
            .surface_height([0.0, 0.0])
            .unwrap()
            < -0.4
    );
    frame(&mut editor, &renderer, &ctx, vec![Event::PointerGone])?;
    assert!(!editor.has_gesture());
    assert!(!editor.session.has_active_transaction());
    assert!(!editor.session.is_dirty());
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn terrain_brush_shift_lowers_the_whole_stroke_without_changing_the_default() -> Result<()> {
    let (mut editor, renderer, ctx, rect) = fixture()?;
    let start = point(&renderer, rect, -2.0, 0.0);
    let end = point(&renderer, rect, 2.0, 0.0);
    let original = editor.session.manifest_json()?;
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![
            Event::PointerMoved(start),
            button_with(start, true, egui::Modifiers::SHIFT),
        ],
    )?;
    frame(&mut editor, &renderer, &ctx, vec![button(end, false)])?;
    for x in [-2.0, 0.0, 2.0] {
        assert!(editor.terrain().unwrap().surface_height([x, 0.0]).unwrap() < -0.3);
    }
    assert!(editor.terrain_brush([0.0; 2]).amount > 0.0);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn terrain_brush_adjustment_does_not_sculpt_and_cancels_on_pointer_loss() -> Result<()> {
    let (mut editor, renderer, ctx, rect) = fixture()?;
    let at = point(&renderer, rect, 0.0, 0.0);
    let right = at + egui::vec2(80.0, 0.0);
    let before = editor.session.manifest_json()?;
    let original = editor.terrain_brush([0.0; 2]);
    let modifiers = egui::Modifiers::NONE;
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![
            Event::PointerMoved(at),
            key(Key::B, true, modifiers),
            button(at, true),
            Event::PointerMoved(right),
        ],
    )?;
    assert!(editor.has_gesture());
    assert!(!editor.session.has_active_transaction());
    assert!((editor.terrain_brush([0.0; 2]).radius - original.radius - 2.0).abs() < 0.0001);
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![Event::PointerGone, key(Key::B, false, modifiers)],
    )?;
    assert!(!editor.has_gesture());
    assert_eq!(editor.terrain_brush([0.0; 2]).radius, original.radius);
    assert_eq!(editor.session.manifest_json()?, before);
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn terrain_brush_strength_drag_keeps_the_lower_default_and_no_undo_entry() -> Result<()> {
    let (mut editor, renderer, ctx, rect) = fixture()?;
    editor.set_terrain_brush(true, None, Some(-0.5))?;
    let at = point(&renderer, rect, 0.0, 0.0);
    let right = at + egui::vec2(80.0, 0.0);
    let before = editor.session.manifest_json()?;
    let revision = editor.session.revision();
    let modifiers = egui::Modifiers::SHIFT;
    frame(
        &mut editor,
        &renderer,
        &ctx,
        vec![
            Event::PointerMoved(at),
            key(Key::B, true, modifiers),
            button_with(at, true, modifiers),
            key(Key::B, false, modifiers),
            button(right, false),
        ],
    )?;
    assert!(!editor.has_gesture());
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, before);
    assert!((editor.terrain_brush([0.0; 2]).amount + 2.5).abs() < 0.0001);
    Ok(())
}

#[test]
fn terrain_brush_adjustment_restores_radius_on_focus_loss_and_escape() -> Result<()> {
    let modifiers = egui::Modifiers::NONE;
    for (cancel, still_enabled) in [
        (Event::WindowFocused(false), true),
        (key(Key::Escape, true, modifiers), false),
    ] {
        let (mut editor, renderer, ctx, rect) = fixture()?;
        let at = rect.center();
        let original = editor.terrain_brush([0.0; 2]).radius;
        frame(
            &mut editor,
            &renderer,
            &ctx,
            vec![
                Event::PointerMoved(at),
                key(Key::B, true, modifiers),
                button(at, true),
                Event::PointerMoved(at + egui::vec2(80.0, 0.0)),
            ],
        )?;
        assert!(editor.terrain_brush([0.0; 2]).radius > original);
        frame(&mut editor, &renderer, &ctx, vec![cancel])?;
        assert!(!editor.has_gesture());
        assert_eq!(editor.terrain_tools.enabled, still_enabled);
        assert_eq!(editor.terrain_brush([0.0; 2]).radius, original);
        assert!(!editor.session.is_dirty());
    }
    Ok(())
}
