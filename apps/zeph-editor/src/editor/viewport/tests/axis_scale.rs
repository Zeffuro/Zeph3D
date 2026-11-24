use glam::DMat3;
use zeph_render::EntityEditorState;

use super::*;

#[test]
fn side_marker_world_scale_handles_preview_all_three_local_components() -> Result<()> {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&project)?, &project, None);
    let scene = "editor-visibility-workshop";
    let id = "side-marker";
    editor.activate_scene_tab(scene.into())?;
    editor.apply_edit(EditCommand::SetEntityEditorState {
        scene: scene.into(),
        entity: "hidden-assembly".into(),
        state: EntityEditorState::default(),
    })?;
    select(&mut editor, &[id]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Scale,
        snap: SnapSettings {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    })?;

    let original = editor.session.manifest_json()?;
    let revision = editor.session.revision();
    let transform = authored(&editor, id);
    let world_before = world(&editor, id);
    let position = world_before.w_axis.truncate();
    let camera = Mat4::look_at_rh(position + Vec3::new(4.0, 3.0, 6.0), position, Vec3::Y);
    let clip = Mat4::orthographic_rh(-3.0, 3.0, -3.0, 3.0, 0.1, 100.0) * camera;
    let context = egui::Context::default();

    for axis in 0..3 {
        let mut factors = [1.0; 3];
        factors[axis] = 1.5;
        let error = editor
            .apply_selection_transform(TransformOperation::Scale { factors })
            .unwrap_err();
        assert!(format!("{error:#}").contains("local shear"));
        assert_eq!(editor.session.manifest_json()?, original);

        let rect = drive_tool_with_clip(&mut editor, &context, Vec::new(), clip)?;
        let target = &editor.viewport_tools.target.as_ref().unwrap().authored;
        assert!(target.uses_local_scale_gizmo());
        let overlay = gizmo::View::new(rect, clip.to_cols_array_2d())
            .overlay(target.pivot, target.gizmo_basis(), TransformTool::Scale)
            .unwrap();
        let (start, direction) = overlay.axis_target(axis).with_context(|| {
            format!("side marker scale axis {axis} should be visible and distinct")
        })?;
        let end = start + direction * 0.47;
        drive_tool_with_clip(
            &mut editor,
            &context,
            vec![egui::Event::PointerMoved(start), button(start, true)],
            clip,
        )?;
        drive_tool_with_clip(
            &mut editor,
            &context,
            vec![egui::Event::PointerMoved(end)],
            clip,
        )?;
        assert!(editor.has_gesture());
        assert_eq!(editor.session.revision(), revision);
        let mut expected = transform;
        expected.scale[axis] *= factors[axis];
        assert_eq!(authored(&editor, id), expected);
        let world_after = world(&editor, id);
        near(world_after.w_axis.truncate(), position);
        for (index, factor) in factors.into_iter().enumerate() {
            near(
                world_after.col(index).truncate(),
                world_before.col(index).truncate() * factor,
            );
        }

        drive_tool_with_clip(&mut editor, &context, vec![button(end, false)], clip)?;
        assert!(!editor.has_gesture());
        assert_eq!(editor.session.revision(), revision + axis as u64 + 1);
        assert_eq!(authored(&editor, id), expected);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.revision(), revision);
        assert_eq!(editor.session.manifest_json()?, original);
    }
    Ok(())
}

#[test]
fn local_scale_preserves_rendered_axes_and_signs_under_a_nonuniform_parent() -> Result<()> {
    let mut editor = fixture()?;
    let mut transform = authored(&editor, "child");
    transform.rotation_degrees = [12.0, 24.0, -36.0];
    transform.scale = [-0.5, 1.25, 2.0];
    editor.apply_edit(EditCommand::SetEntityTransform {
        scene: "workshop".into(),
        entity: "child".into(),
        transform,
    })?;
    select(&mut editor, &["child"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Scale,
        space: TransformSpace::Local,
        ..Default::default()
    })?;
    let before = world(&editor, "child");
    let target = editor.selection_target()?.authored;
    for axis in 0..3 {
        near(
            target.gizmo_basis().col(axis).as_vec3(),
            before.col(axis).truncate().normalize() * transform.scale[axis].signum(),
        );
    }
    assert!(editor.apply_selection_transform(TransformOperation::Scale {
        factors: [2.0, 1.0, 0.5],
    })?);
    transform.scale = [-1.0, 1.25, 1.0];
    assert_eq!(authored(&editor, "child"), transform);
    let after = world(&editor, "child");
    near(after.x_axis.truncate(), before.x_axis.truncate() * 2.0);
    near(after.y_axis.truncate(), before.y_axis.truncate());
    near(after.z_axis.truncate(), before.z_axis.truncate() * 0.5);
    near(after.w_axis.truncate(), before.w_axis.truncate());
    Ok(())
}

#[test]
fn axis_aligned_scale_gizmo_keeps_its_world_axis_mapping() -> Result<()> {
    let mut editor = fixture()?;
    select(&mut editor, &["parent"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Scale,
        ..Default::default()
    })?;
    let target = editor.selection_target()?;
    assert!(!target.authored.uses_local_scale_gizmo());
    assert_eq!(target.authored.gizmo_basis(), DMat3::IDENTITY);
    let edit = target.authored.prepare_gizmo(
        TransformOperation::Scale {
            factors: [2.0, 1.0, 1.0],
        },
        target.settings.snap,
    )?;
    let commands = target.authored.commands(&target.scene, edit)?;
    let [EditCommand::SetEntityTransform { transform, .. }] = commands.as_slice() else {
        panic!("expected one scale edit");
    };
    assert_eq!(transform.scale, [2.0, 6.0, 1.0]);
    Ok(())
}

#[test]
fn local_axis_fallback_scales_the_selected_root_around_its_active_descendant() -> Result<()> {
    let mut editor = fixture()?;
    let mut parent = authored(&editor, "parent");
    parent.rotation_degrees = [0.0, 0.0, 35.0];
    editor.apply_edit(EditCommand::SetEntityTransform {
        scene: "workshop".into(),
        entity: "parent".into(),
        transform: parent,
    })?;
    select(&mut editor, &["parent", "child"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Scale,
        ..Default::default()
    })?;
    let child = authored(&editor, "child");
    let before = world(&editor, "child");
    let target = editor.selection_target()?;
    assert!(target.authored.uses_local_scale_gizmo());
    let edit = target.authored.prepare_gizmo(
        TransformOperation::Scale {
            factors: [1.5, 1.0, 1.0],
        },
        target.settings.snap,
    )?;
    let commands = target.authored.commands(&target.scene, edit)?;
    assert_eq!(commands.len(), 1);
    editor.apply_edit(commands.into_iter().next().unwrap())?;
    assert_eq!(authored(&editor, "child"), child);
    assert_eq!(authored(&editor, "parent").scale, [3.0, 3.0, 1.0]);
    near(
        world(&editor, "child").w_axis.truncate(),
        before.w_axis.truncate(),
    );
    Ok(())
}
