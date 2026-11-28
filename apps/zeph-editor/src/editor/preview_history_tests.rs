use zeph_asset::AssetId;
use zeph_render::editing::RuntimeUiEdit;

use super::*;

#[test]
fn history_refreshes_an_attached_ui_only_when_its_document_changes() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&root)?, &root, None);
    editor.select("title-screen".to_owned());
    editor.restart_preview = None;
    let document = AssetId::parse("ui/title-screen")?;
    let (active, _) = ui_authoring::document_for_scene(&editor.session, &editor.selected).unwrap();
    assert_eq!(active, &document);

    for edit in [
        EditCommand::SetProjectTitle {
            title: "Renamed showcase".into(),
        },
        EditCommand::Undo {},
        EditCommand::Redo {},
    ] {
        editor.apply_edit(edit)?;
        assert!(editor.restart_preview.is_none());
    }

    for edit in [
        EditCommand::EditRuntimeUi {
            document,
            operation: RuntimeUiEdit::SetText {
                widget: 3,
                text: "Test workshop".into(),
            },
        },
        EditCommand::Undo {},
        EditCommand::Redo {},
    ] {
        editor.apply_edit(edit)?;
        assert!(matches!(
            editor.restart_preview.take(),
            Some(PreviewRestart::PreserveTick)
        ));
    }
    Ok(())
}
