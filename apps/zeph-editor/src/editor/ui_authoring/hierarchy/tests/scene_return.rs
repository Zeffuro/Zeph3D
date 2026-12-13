use anyhow::Result;
use eframe::egui;

use super::{
    Editor, Layer, RuntimeUiEdit, attached_document, primary, shared_ui_editor, text_center,
};
use crate::editor::{
    actions::{OPEN_LAST_PLAYED_SCENE, REDO, UNDO},
    play::Command,
};

fn click(ctx: &egui::Context, editor: &mut Editor, label: &str) {
    let mut draw = |events| {
        ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(425.0, 545.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.hierarchy(ui);
            },
        )
    };
    let pos = text_center(&draw(Vec::new()), label);
    draw(vec![egui::Event::PointerMoved(pos), primary(pos, true)]);
    draw(vec![primary(pos, false)]);
}

fn select_pause_label(ctx: &egui::Context, editor: &mut Editor) {
    for label in ["UI Document", "Pause", "Continue the trail"] {
        click(ctx, editor, label);
    }
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
}

#[test]
fn runtime_ui_open_last_played_scene_preserves_each_selection_and_shared_edit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let ctx = egui::Context::default();
    editor.activate_scene_tab("courtyard".into())?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Stop)?;
    editor.activate_scene_tab("garden".into())?;
    select_pause_label(&ctx, &mut editor);
    let original = editor.session.manifest_json()?;
    let selected = editor.selected_ui_widget().unwrap().clone();
    editor.apply_ui_panel_edit(
        selected.document,
        RuntimeUiEdit::SetText {
            widget: 2,
            text: "Keep going".into(),
        },
    )?;
    let edited = editor.session.manifest_json()?;
    let revision = editor.session.revision();

    editor.invoke_action(OPEN_LAST_PLAYED_SCENE, None)?;
    assert_eq!(editor.selected, "courtyard");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Hud);
    assert!(editor.selected_ui_widget().is_none());
    click(&ctx, &mut editor, "HUD");
    click(&ctx, &mut editor, "Find the lantern");
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 1);

    editor.activate_scene_tab("garden".into())?;
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
    let (_, _, document) = attached_document(&editor.session, "garden").unwrap();
    assert_eq!(
        document.nodes.iter().find(|n| n.id == 2).unwrap().text,
        "Keep going"
    );
    assert!(editor.session.is_dirty());
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, edited);

    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    editor.invoke_action(OPEN_LAST_PLAYED_SCENE, None)?;
    assert_eq!(editor.selected, "courtyard");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Hud);
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 1);
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.session.manifest_json()?, edited);
    assert!(editor.session.is_dirty());
    Ok(())
}

#[test]
fn runtime_ui_scene_return_skips_a_shared_widget_deleted_in_another_scene() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    select_pause_label(&egui::Context::default(), &mut editor);
    let selected = editor.selected_ui_widget().unwrap().clone();
    editor.activate_scene_tab("courtyard".into())?;
    editor.apply_ui_panel_edit(selected.document, RuntimeUiEdit::DeleteWidget { widget: 2 })?;
    editor.activate_scene_tab("garden".into())?;
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert!(editor.selected_ui_widget().is_none());
    let (_, _, document) = attached_document(&editor.session, "garden").unwrap();
    assert!(!document.nodes.iter().any(|node| node.id == 2));
    Ok(())
}

#[test]
fn open_last_played_scene_preserves_unfinished_widget_input() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let ctx = egui::Context::default();
    editor.activate_scene_tab("courtyard".into())?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Stop)?;
    editor.activate_scene_tab("garden".into())?;
    select_pause_label(&ctx, &mut editor);
    let original = editor.session.manifest_json()?;
    let draft = editor.ui_authoring.draft.as_mut().unwrap();
    draft.value.text = "Still editing".into();
    draft.named_action = Some("Bad Signal".into());
    assert!(editor.start_action(OPEN_LAST_PLAYED_SCENE, &ctx).is_err());
    assert!(editor.invoke_action(OPEN_LAST_PLAYED_SCENE, None).is_err());
    assert!(editor.close_scene_tab("garden").is_err());
    assert!(
        editor
            .select_console_entity(crate::editor::profiler::LogLocation {
                scene: "garden".into(),
                entity: "scenery".into(),
            })
            .is_err()
    );
    assert_eq!(editor.selected, "garden");
    let draft = editor.ui_authoring.draft.as_mut().unwrap();
    assert_eq!(draft.named_action.as_deref(), Some("Bad Signal"));
    assert_eq!(draft.value.text, "Still editing");
    draft.named_action = None;
    assert!(editor.invoke_action(OPEN_LAST_PLAYED_SCENE, None).is_err());
    assert_eq!(editor.session.manifest_json()?, original);
    editor.start_action(OPEN_LAST_PLAYED_SCENE, &ctx)?;
    assert_eq!(editor.selected, "courtyard");
    editor.activate_scene_tab("garden".into())?;
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
    assert_eq!(
        editor.ui_authoring.draft.as_ref().unwrap().original.text,
        "Still editing"
    );
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn returning_to_a_scene_does_not_select_a_reused_widget_id() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    select_pause_label(&egui::Context::default(), &mut editor);
    let id = editor.selected_ui_widget().unwrap().document.clone();
    let mut node = editor.ui_authoring.draft.as_ref().unwrap().original.clone();
    editor.activate_scene_tab("courtyard".into())?;
    editor.apply_ui_panel_edit(id.clone(), RuntimeUiEdit::DeleteWidget { widget: 2 })?;
    node.text = "New label".into();
    editor.apply_ui_panel_edit(id, RuntimeUiEdit::AddWidget { node })?;
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
    editor.activate_scene_tab("garden".into())?;
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert!(editor.selected_ui_widget().is_none());
    Ok(())
}

#[test]
fn explicit_page_selection_survives_scene_return_until_the_tab_closes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let ctx = egui::Context::default();
    click(&ctx, &mut editor, "UI Document");
    click(&ctx, &mut editor, "Pause");
    for _ in 0..2 {
        editor.activate_scene_tab("courtyard".into())?;
        assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Hud);
        editor.activate_scene_tab("garden".into())?;
        assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
        assert!(editor.selected_ui_widget().is_none());
    }
    editor.close_scene_tab("garden")?;
    editor.activate_scene_tab("garden".into())?;
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Hud);
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn active_entity_beats_an_old_widget_when_returning_from_another_scene() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    select_pause_label(&egui::Context::default(), &mut editor);
    editor.set_ui_preview(None)?;
    let scene = crate::editor::scene_entities(&editor.session, "garden").unwrap();
    assert!(
        editor
            .entities
            .select_entity("garden", scene, Some("scenery"), false)
    );
    editor.activate_scene_tab("courtyard".into())?;
    editor.activate_scene_tab("garden".into())?;
    assert_eq!(editor.entities.selected(), Some("scenery"));
    assert!(editor.selected_ui_widget().is_none());
    Ok(())
}

#[test]
fn follow_live_scene_and_stop_keep_the_authored_pause_selection() -> Result<()> {
    use crate::editor::actions::FOLLOW_LIVE_SCENE;

    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    select_pause_label(&egui::Context::default(), &mut editor);
    let initial = editor.session.manifest_json()?;
    let selection = editor.selected_ui_widget().cloned();
    editor.change_play(Command::Start)?;
    for _ in 0..2 {
        editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
        assert_eq!(editor.selected_ui_widget(), selection.as_ref());
    }
    editor.change_play(Command::Stop)?;
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert_eq!(editor.selected_ui_widget(), selection.as_ref());
    assert_eq!(editor.session.manifest_json()?, initial);
    assert!(!editor.session.can_undo());
    Ok(())
}
