use super::*;

#[test]
fn scene_switch_finishes_the_current_script_name_before_leaving_the_widget() -> Result<()> {
    use crate::editor::{actions::OPEN_LAST_PLAYED_SCENE, play::Command};

    let mut panel = WidgetPanel::new(5)?;
    panel.inspector = true;
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    panel.editor.document = Some(Document::load(&project)?.0);
    panel.editor.activate_scene_tab("cube".into())?;
    panel.editor.change_play(Command::Start)?;
    panel.editor.change_play(Command::Stop)?;
    panel.editor.activate_scene_tab("title-screen".into())?;
    panel.click("Search properties");
    panel.replace_text("script name");
    panel.click("e.g. health-bar");
    panel.replace_text("Invalid Name");
    assert!(
        panel
            .editor
            .start_action(OPEN_LAST_PLAYED_SCENE, &panel.context)
            .is_err()
    );
    assert_eq!(panel.editor.selected, "title-screen");
    panel.click("Invalid Name");
    panel.replace_text("return-to-game");
    panel
        .editor
        .start_action(OPEN_LAST_PLAYED_SCENE, &panel.context)?;
    assert_eq!(panel.editor.selected, "cube");
    panel.editor.activate_scene_tab("title-screen".into())?;
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["script_widget_name"],
        "return-to-game"
    );
    panel.undo()?;
    assert!(panel.editor.inspect_ui_authoring()?["script_widget_name"].is_null());
    Ok(())
}
