use std::path::Path;

use glam::{Mat4, Vec3};
use zeph_render::EntityTransform;
use zeph_render::editing::{EditCommand, EditSession};

use super::*;

mod axis_scale;
mod framing;
mod grid_spacing;
mod indexed_motion_bench;
mod play_toolbar;
mod scale_bench;

const MANIFEST: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"parent","name":"Parent","transform":{"translation":[2,0,0.5],"rotation_degrees":[0,0,90],"scale":[2,3,1]}},
            {"id":"child","name":"Child","parent":"parent","transform":{"translation":[1,0,0]},"visual":{"type":"cube"}},
            {"id":"peer","name":"Peer","transform":{"translation":[-2,0,0.5]},"visual":{"type":"cube"}},
            {"id":"far","name":"Far","transform":{"translation":[999999.5,0,0]}}
        ]}}]
}"#;

fn fixture() -> Result<Editor> {
    Ok(Editor::from_session(
        EditSession::read_manifest(MANIFEST)?,
        Path::new("."),
        None,
    ))
}

fn select(editor: &mut Editor, ids: &[&str]) {
    let scene = scene_entities(&editor.session, &editor.selected).unwrap();
    for (index, id) in ids.iter().enumerate() {
        assert!(
            editor
                .entities
                .select_entity(&editor.selected, scene, Some(id), index != 0)
        );
    }
}

fn authored(editor: &Editor, id: &str) -> EntityTransform {
    scene_entities(&editor.session, &editor.selected)
        .unwrap()
        .entities
        .iter()
        .find(|entity| entity.id == id)
        .unwrap()
        .transform
}

fn world(editor: &Editor, id: &str) -> Mat4 {
    scene_entities(&editor.session, &editor.selected)
        .unwrap()
        .world_transforms(id)
        .unwrap()
        .unwrap()
        .world
}

fn near(a: Vec3, b: Vec3) {
    assert!((a - b).length() < 1e-5, "{a:?} differs from {b:?}");
}

#[test]
fn maps_only_the_fitted_image_to_render_pixels() {
    let rect = Rect::from_min_size(egui::pos2(150.0, 94.0), egui::vec2(480.0, 300.0));
    assert_eq!(render_pixel(rect, rect.center()), Some([480.0, 300.0]));
    assert_eq!(render_pixel(rect, rect.min), Some([0.0, 0.0]));
    assert_eq!(render_pixel(rect, rect.max), None);
    assert_eq!(render_pixel(rect, egui::pos2(300.0, 45.0)), None);
    assert_eq!(render_pixel(rect, egui::pos2(145.0, 100.0)), None);
}

#[test]
fn narrow_viewport_grid_toggle_keeps_the_document_clean() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::read_manifest(MANIFEST)?, root.path(), None);
    let context = egui::Context::default();
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(180.0, 360.0));
    let render = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_toolbar(ui);
            },
        )
    };
    let grid_position = |output: &egui::FullOutput| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Grid" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
    };
    let grid = grid_position(&render(&mut editor, Vec::new())).context("Missing Grid control")?;
    assert!(screen.contains(grid) && grid.y < 32.0);
    assert!(editor.extensions.current().construction_grid);
    render(
        &mut editor,
        vec![egui::Event::PointerMoved(grid), button(grid, true)],
    );
    render(&mut editor, vec![button(grid, false)]);
    assert!(!editor.extensions.current().construction_grid);
    assert_eq!(editor.session.revision(), 0);
    assert!(!editor.session.is_dirty());
    assert!(!editor.session.can_undo());

    editor.reset_workspace_preferences()?;
    assert!(editor.extensions.current().construction_grid);
    editor.set_motion_vectors(true);
    assert!(grid_position(&render(&mut editor, Vec::new())).is_none());
    Ok(())
}

#[test]
fn viewport_toolbar_leaves_room_for_the_scene_preview() -> Result<()> {
    let mut editor = fixture()?;
    for (width, height, expected) in [
        (780.0, 575.0, "Editor camera"),
        (640.0, 360.0, "Editor camera"),
        (640.0, 250.0, "Viewport tools"),
        (620.0, 360.0, "Viewport tools"),
        (450.0, 250.0, "Viewport tools"),
        (450.0, 190.0, "Viewport tools"),
        (420.0, 160.0, "Viewport tools"),
        (366.0, 250.0, "Viewport tools"),
        (264.0, 145.0, "Viewport tools"),
    ] {
        let context = egui::Context::default();
        crate::editor::theme::configure(&context, crate::editor::theme::Palette::default());
        let pane = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, height));
        let mut available = Rect::NOTHING;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(pane),
                ..Default::default()
            },
            |ui| {
                editor.viewport_toolbar(ui);
                ui.add_space(6.0);
                available = ui.available_rect_before_wrap().intersect(ui.clip_rect());
            },
        );
        assert!(
            available.height() >= 64.0,
            "Viewport toolbar left only {} points for the scene in a {width} by {height} pane",
            available.height()
        );
        assert!(
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == expected
                    && shape.clip_rect.contains(text.visual_bounding_rect().center()))
            }),
            "Missing visible {expected} in a {width} by {height} pane"
        );
    }
    Ok(())
}

#[test]
fn compact_viewport_tools_keep_display_choices_reachable() -> Result<()> {
    let mut editor = fixture()?;
    let context = egui::Context::default();
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(440.0, 380.0));
    let render = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(264.0);
                editor.viewport_toolbar(ui);
            },
        )
    };
    let label_position = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let center = text.visual_bounding_rect().center();
                shape.clip_rect.contains(center).then_some(center)
            }
            _ => None,
        })
    };
    for label in ["Viewport tools", "Scene color", "ASCII color", "Close"] {
        let output = render(&mut editor, Vec::new());
        let position = label_position(&output, label).with_context(|| {
            format!("Missing visible {label} control in compact viewport tools")
        })?;
        render(
            &mut editor,
            vec![egui::Event::PointerMoved(position), button(position, true)],
        );
        render(&mut editor, vec![button(position, false)]);
    }
    assert_eq!(
        editor.viewport_ascii_source(),
        Some(zeph_rhi::ascii::Source::Color)
    );
    assert!(!editor.viewport_tools.compact_toolbar_open);
    assert_eq!(editor.session.revision(), 0);
    assert!(!editor.session.is_dirty());
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn terrain_creation_toolbar_follows_the_active_scene() -> Result<()> {
    let mut editor = fixture()?;
    editor.apply_edit(EditCommand::CreateScene2d {
        id: "flat".into(),
        title: "Flat".into(),
    })?;
    let context = egui::Context::default();
    let offers_creation = |editor: &mut Editor| {
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            editor.transform_controls(ui);
        });
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Add terrain")
        })
    };

    editor.select("flat".into());
    assert!(!offers_creation(&mut editor));
    editor.select("workshop".into());
    assert!(offers_creation(&mut editor));
    editor.select("flat".into());
    assert!(!offers_creation(&mut editor));
    assert!(editor.terrain().is_none());
    Ok(())
}

#[test]
fn inspector_request_follows_a_valid_viewport_pick_even_when_reselecting() -> Result<()> {
    let mut editor = fixture()?;
    select(&mut editor, &["child"]);
    assert!(!editor.viewport_tools.inspector_requested_by_pick);
    editor.select_viewport_entity(Some("child"), false);
    assert!(std::mem::take(
        &mut editor.viewport_tools.inspector_requested_by_pick
    ));
    assert_eq!(editor.entities.selected(), Some("child"));

    editor.select_viewport_entity(Some("missing"), false);
    assert!(!editor.viewport_tools.inspector_requested_by_pick);
    editor.select_viewport_entity(Some("child"), true);
    assert!(editor.entities.selected().is_none());
    assert!(!editor.viewport_tools.inspector_requested_by_pick);
    editor.select_viewport_entity(Some("peer"), false);
    editor.select_viewport_entity(None, false);
    assert!(editor.entities.selected().is_none());
    assert!(!editor.viewport_tools.inspector_requested_by_pick);
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn world_move_converts_through_parent_and_snaps_selected_roots() -> Result<()> {
    let mut editor = fixture()?;
    select(&mut editor, &["child"]);
    let starting = world(&editor, "child").w_axis.truncate();
    let child = authored(&editor, "child");
    let operation = TransformOperation::Translate {
        delta: [0.30, 0.0, 0.0],
    };
    assert!(editor.apply_selection_transform(operation)?);
    near(
        world(&editor, "child").w_axis.truncate(),
        starting + Vec3::X * 0.30,
    );
    assert_eq!(
        authored(&editor, "child").rotation_degrees,
        child.rotation_degrees
    );
    assert_eq!(authored(&editor, "child").scale, child.scale);
    editor.apply_edit(EditCommand::Undo {})?;
    let original = editor.session.manifest_json()?;
    select(&mut editor, &["parent", "child", "peer"]);
    editor.set_transform_settings(TransformSettings {
        pivot: TransformPivot::Median,
        snap: SnapSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    })?;
    for _ in 0..2 {
        assert!(
            editor.apply_selection_transform(TransformOperation::Translate {
                delta: [0.37, 0.12, 0.0]
            })?
        );
    }
    assert_eq!(authored(&editor, "parent").translation, [2.5, 0.0, 0.5]);
    assert_eq!(authored(&editor, "peer").translation, [-1.5, 0.0, 0.5]);
    assert_eq!(authored(&editor, "child"), child);
    near(
        world(&editor, "child").w_axis.truncate(),
        starting + Vec3::X * 0.5,
    );
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, "parent").translation, [2.25, 0.0, 0.5]);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn active_descendant_pivot_and_local_scale_preserve_authored_components() -> Result<()> {
    let mut editor = fixture()?;
    select(&mut editor, &["parent", "child"]);
    let child = authored(&editor, "child");
    let pivot = world(&editor, "child").w_axis.truncate();
    editor.set_transform_settings(TransformSettings {
        snap: SnapSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    })?;
    assert!(
        editor.apply_selection_transform(TransformOperation::Rotate {
            axis: 2,
            degrees: 88.0
        })?
    );
    assert_eq!(authored(&editor, "child"), child);
    near(world(&editor, "child").w_axis.truncate(), pivot);
    near(
        world(&editor, "parent").w_axis.truncate(),
        Vec3::new(4.0, 2.0, 0.5),
    );
    assert_eq!(authored(&editor, "parent").scale, [2.0, 3.0, 1.0]);
    assert!(
        !editor.apply_selection_transform(TransformOperation::Rotate {
            axis: 2,
            degrees: 360.0
        })?
    );
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.can_undo());

    select(&mut editor, &["parent"]);
    let before = authored(&editor, "parent");
    editor.set_transform_settings(TransformSettings {
        space: TransformSpace::Local,
        ..editor.transform_settings()
    })?;
    assert!(editor.apply_selection_transform(TransformOperation::Scale {
        factors: [1.47, 1.0, 1.0]
    })?);
    let scaled = authored(&editor, "parent");
    assert_eq!(scaled.rotation_degrees, before.rotation_degrees);
    assert_eq!(scaled.translation, before.translation);
    assert_eq!(scaled.scale, [3.0, 3.0, 1.0]);
    Ok(())
}

#[test]
fn rejects_shear_invalid_scale_and_manifest_limit_without_partial_changes() -> Result<()> {
    let mut editor = fixture()?;
    let original = editor.session.manifest_json()?;
    select(&mut editor, &["peer", "child"]);
    let error = editor
        .apply_selection_transform(TransformOperation::Rotate {
            axis: 2,
            degrees: 35.0,
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("shear"));
    for factor in [-1.0, 0.0, f32::NAN] {
        assert!(
            editor
                .apply_selection_transform(TransformOperation::Scale {
                    factors: [factor; 3]
                })
                .is_err()
        );
    }
    let settings = editor.transform_settings();
    assert!(
        editor
            .set_transform_settings(TransformSettings {
                snap: SnapSettings {
                    enabled: true,
                    scale: -1.0,
                    ..Default::default()
                },
                ..settings
            })
            .is_err()
    );
    assert_eq!(editor.transform_settings(), settings);
    editor.set_transform_settings(TransformSettings {
        snap: SnapSettings {
            enabled: true,
            scale: 1.0,
            ..Default::default()
        },
        ..settings
    })?;
    assert!(
        editor
            .apply_selection_transform(TransformOperation::Scale { factors: [0.25; 3] })
            .is_err()
    );
    select(&mut editor, &["peer", "far"]);
    let error = editor
        .apply_selection_transform(TransformOperation::Translate {
            delta: [1.0, 0.0, 0.0],
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("out-of-range"));
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.has_active_transaction());
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn mirrored_entity_keeps_its_scale_signs_across_gizmo_edits() -> Result<()> {
    let mut editor = fixture()?;
    let mut transform = authored(&editor, "peer");
    transform.scale = [-1.0, -2.0, -3.0];
    editor.apply_edit(EditCommand::SetEntityTransform {
        scene: "workshop".into(),
        entity: "peer".into(),
        transform,
    })?;
    select(&mut editor, &["peer"]);
    let initial = world(&editor, "peer");
    assert!(
        editor.apply_selection_transform(TransformOperation::Translate {
            delta: [0.0, 0.25, 0.0]
        })?
    );
    assert!(editor.apply_selection_transform(TransformOperation::Scale {
        factors: [2.0, 1.0, 1.0]
    })?);
    assert!(
        editor.apply_selection_transform(TransformOperation::Rotate {
            axis: 2,
            degrees: 90.0
        })?
    );
    assert_eq!(authored(&editor, "peer").scale, [-2.0, -2.0, -3.0]);
    assert!(world(&editor, "peer").determinant() < 0.0);
    near(world(&editor, "peer").x_axis.truncate(), -2.0 * Vec3::Y);
    for _ in 0..3 {
        editor.apply_edit(EditCommand::Undo {})?;
    }
    assert_eq!(authored(&editor, "peer"), transform);
    assert_eq!(world(&editor, "peer"), initial);
    Ok(())
}

#[test]
fn singular_parent_is_rejected_by_target_resolution() -> Result<()> {
    let editor = fixture()?;
    let scene = scene_entities(&editor.session, &editor.selected).unwrap();
    let mut scene = scene.clone();
    scene.entities[0].transform.scale[0] = 0.0;
    let result = transform::Target::new(
        &scene,
        "child",
        &["child".into()],
        TransformSettings::default(),
    );
    assert!(result.is_err());
    Ok(())
}

#[test]
fn escape_cancels_the_edit_gesture_and_restores_exact_data() -> Result<()> {
    let (mut editor, context, center) = scale_gesture()?;
    editor.restart_preview = None;
    editor.preview_pending = false;
    let original = editor.session.manifest_json()?;
    press_and_scale(&mut editor, &context, center)?;
    assert_ne!(editor.session.manifest_json()?, original);
    assert!(editor.has_gesture());
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    editor.preview_pending = false;
    drive_tool(
        &mut editor,
        &context,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    )?;
    assert!(!editor.has_gesture());
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    assert!(editor.preview_pending);
    assert!(matches!(
        editor.restart_preview,
        Some(PreviewRestart::PreserveTick)
    ));
    Ok(())
}

#[test]
fn transient_viewport_focus_loss_cancels_drag_before_button_release() -> Result<()> {
    let (mut editor, context, center) = scale_gesture()?;
    let original = editor.session.manifest_json()?;
    let moved = press_and_scale(&mut editor, &context, center)?;
    assert!(editor.has_gesture());
    assert_ne!(editor.session.manifest_json()?, original);

    drive_tool(
        &mut editor,
        &context,
        vec![
            egui::Event::WindowFocused(false),
            egui::Event::WindowFocused(true),
            button(moved, false),
        ],
    )?;

    assert!(!editor.has_gesture());
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn pointer_release_commits_one_snapped_median_scale_and_no_op_click_has_no_history() -> Result<()> {
    let (mut editor, context, center) = scale_gesture()?;
    let original = editor.session.manifest_json()?;
    drive_tool(&mut editor, &context, vec![button(center, true)])?;
    drive_tool(&mut editor, &context, vec![button(center, false)])?;
    assert!(!editor.session.can_undo());
    let moved = press_and_scale(&mut editor, &context, center)?;
    assert!(!editor.session.is_dirty());
    drive_tool(&mut editor, &context, vec![button(moved, false)])?;
    assert!(!editor.has_gesture());
    assert!(editor.session.is_dirty());
    assert_eq!(authored(&editor, "parent").translation, [3.0, 0.0, 0.5]);
    assert_eq!(authored(&editor, "parent").scale, [3.0, 4.5, 1.5]);
    assert_eq!(authored(&editor, "peer").translation, [-3.0, 0.0, 0.5]);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn invalid_pointer_preview_cancels_all_roots() -> Result<()> {
    let (mut editor, context, center) = scale_gesture()?;
    let original = editor.session.manifest_json()?;
    press_and_scale(&mut editor, &context, center)?;
    let bad_point = center + egui::vec2(-60.0, 60.0);
    let error = drive_tool(
        &mut editor,
        &context,
        vec![egui::Event::PointerMoved(bad_point)],
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("positive"));
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    assert!(!editor.has_gesture());
    Ok(())
}

#[test]
fn move_drag_displays_local_translation_before_release() -> Result<()> {
    let mut editor = move_fixture()?;
    let viewport = egui::Context::default();
    let center = drive_tool(&mut editor, &viewport, Vec::new())?;
    drive_tool(
        &mut editor,
        &viewport,
        vec![egui::Event::PointerMoved(center), button(center, true)],
    )?;
    let moved = center + egui::vec2(25.0, 0.0);
    drive_tool(
        &mut editor,
        &viewport,
        vec![egui::Event::PointerMoved(moved)],
    )?;
    assert!(editor.has_gesture());
    assert!(!editor.session.is_dirty());
    assert!(!editor.session.can_undo());
    assert_eq!(authored(&editor, "beacon").translation, [0.25, 0.0, 0.0]);

    fn contains_text(shape: &egui::Shape, value: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text() == value,
            egui::Shape::Vec(children) => children.iter().any(|shape| contains_text(shape, value)),
            _ => false,
        }
    }

    let inspector = egui::Context::default();
    let output = inspector.run_ui(egui::RawInput::default(), |ui| editor.inspector(ui));
    assert!(
        output
            .shapes
            .iter()
            .any(|shape| contains_text(&shape.shape, "0.25"))
    );

    let (rect, release) = drive_tool_frame(
        &mut editor,
        &viewport,
        vec![button(moved, false)],
        Mat4::IDENTITY,
    )?;
    let committed_pivot = rect.center() + egui::vec2(rect.width() * 0.125, 0.0);
    assert!(release.shapes.iter().any(|shape| matches!(
        &shape.shape,
        egui::Shape::LineSegment { points, .. }
            if points[0].distance(committed_pivot) < 0.01 && points[1].x - points[0].x > 20.0
    )));
    assert!(editor.session.is_dirty());
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, "beacon").translation, [0.0; 3]);
    assert!(!editor.session.can_undo());
    Ok(())
}

fn move_fixture() -> Result<Editor> {
    let manifest = br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"beacon","name":"Beacon","visual":{"type":"cube"}}
            ]}}]
    }"#;
    let mut editor = Editor::from_session(
        EditSession::read_manifest(&manifest[..])?,
        Path::new("."),
        None,
    );
    select(&mut editor, &["beacon"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Move,
        snap: SnapSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    })?;
    Ok(editor)
}

#[test]
fn deferred_move_schedules_one_scene_refresh_on_release_or_cancel() -> Result<()> {
    for release in [true, false] {
        let mut editor = move_fixture()?;
        let viewport = egui::Context::default();
        let center = drive_tool(&mut editor, &viewport, Vec::new())?;
        drive_tool(&mut editor, &viewport, vec![button(center, true)])?;
        let first = center + egui::vec2(25.0, 0.0);
        drive_tool(
            &mut editor,
            &viewport,
            vec![egui::Event::PointerMoved(first)],
        )?;
        editor.viewport_tools.gesture.as_mut().unwrap().preview = GesturePreview::GuideOnly {
            indexed_move: false,
        };
        editor.preview_pending = false;
        editor.restart_preview = None;
        let last = center + egui::vec2(50.0, 0.0);
        drive_tool(
            &mut editor,
            &viewport,
            vec![egui::Event::PointerMoved(last)],
        )?;
        assert_eq!(authored(&editor, "beacon").translation, [0.5, 0.0, 0.0]);
        assert!(!editor.session.can_undo());
        assert!(!editor.preview_pending);
        assert!(editor.restart_preview.is_none());

        if release {
            drive_tool(&mut editor, &viewport, vec![button(last, false)])?;
            assert!(editor.session.can_undo());
        } else {
            editor.cancel_viewport_gesture();
            assert_eq!(authored(&editor, "beacon").translation, [0.0; 3]);
            assert!(!editor.session.can_undo());
        }
        assert!(editor.preview_pending);
        assert!(matches!(
            editor.restart_preview,
            Some(PreviewRestart::PreserveTick)
        ));
    }
    Ok(())
}

#[test]
fn guide_only_scale_updates_the_document_and_defers_the_preview() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::read_manifest(MANIFEST)?, root.path(), None);
    editor.set_workspace_preview_options(false, true, true)?;
    editor.restart_preview = None;
    editor.preview_pending = false;
    select(&mut editor, &["parent", "peer"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Scale,
        pivot: TransformPivot::Median,
        snap: SnapSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    })?;
    let original = editor.session.manifest_json()?;
    let viewport = egui::Context::default();
    let center = drive_tool(&mut editor, &viewport, Vec::new())?;
    let moved = press_and_scale(&mut editor, &viewport, center)?;
    assert!(!editor.preview_pending);
    assert!(editor.restart_preview.is_none());
    assert!(!editor.session.can_undo());
    assert_eq!(authored(&editor, "parent").scale, [3.0, 4.5, 1.5]);

    drive_tool(&mut editor, &viewport, vec![button(moved, false)])?;
    assert!(editor.preview_pending);
    assert!(matches!(
        editor.restart_preview,
        Some(PreviewRestart::PreserveTick)
    ));
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    Ok(())
}

fn scale_gesture() -> Result<(Editor, egui::Context, Pos2)> {
    let mut editor = fixture()?;
    select(&mut editor, &["parent", "peer"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Scale,
        pivot: TransformPivot::Median,
        snap: SnapSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    })?;
    let context = egui::Context::default();
    let center = drive_tool(&mut editor, &context, Vec::new())?;
    Ok((editor, context, center))
}

fn press_and_scale(editor: &mut Editor, context: &egui::Context, center: Pos2) -> Result<Pos2> {
    drive_tool(
        editor,
        context,
        vec![egui::Event::PointerMoved(center), button(center, true)],
    )?;
    let moved = center + egui::vec2(23.0, -23.0);
    drive_tool(editor, context, vec![egui::Event::PointerMoved(moved)])?;
    Ok(moved)
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn drive_tool(
    editor: &mut Editor,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> Result<Pos2> {
    drive_tool_with_clip(editor, context, events, Mat4::IDENTITY).map(|rect| rect.center())
}

fn drive_tool_with_clip(
    editor: &mut Editor,
    context: &egui::Context,
    events: Vec<egui::Event>,
    clip: Mat4,
) -> Result<Rect> {
    drive_tool_frame(editor, context, events, clip).map(|(rect, _)| rect)
}

fn drive_tool_frame(
    editor: &mut Editor,
    context: &egui::Context,
    events: Vec<egui::Event>,
    clip: Mat4,
) -> Result<(Rect, egui::FullOutput)> {
    let input = egui::RawInput {
        focused: true,
        events,
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(240.0, 240.0))),
        ..Default::default()
    };
    let mut result = Ok(Rect::NOTHING);
    let output = context.run_ui(input, |ui| {
        let response =
            ui.allocate_response(egui::vec2(200.0, 200.0), egui::Sense::click_and_drag());
        let view = gizmo::View::new(response.rect, clip.to_cols_array_2d());
        let interaction = if editor.has_gesture() {
            editor.update_gesture(ui, &response, view)
        } else {
            editor
                .refresh_transform_target()
                .and_then(|()| editor.interact_with_tool(ui, &response, view))
                .map(|_| ())
        };
        if interaction.is_err() {
            editor.cancel_gesture();
        }
        result = interaction.map(|()| response.rect);
    });
    result.map(|rect| (rect, output))
}
