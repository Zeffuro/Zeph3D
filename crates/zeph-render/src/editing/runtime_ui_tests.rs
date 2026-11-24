use zeph_ui::{Layer, Layout, Navigation, Node, Setting, Widget};

use super::*;

fn showcase() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

fn edit(document: &AssetId, operation: RuntimeUiEdit) -> EditCommand {
    EditCommand::EditRuntimeUi {
        document: document.clone(),
        operation,
    }
}

fn text(document: &AssetId, text: &str) -> EditCommand {
    edit(
        document,
        RuntimeUiEdit::SetText {
            widget: 3,
            text: text.into(),
        },
    )
}

#[test]
fn runtime_ui_typed_edit_round_trips_and_restores_each_revision() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let id = AssetId::parse("ui/workshop")?;
    let initial = session.manifest_json()?;
    let command = serde_json::from_str(
        r#"{"command":"edit_runtime_ui","document":"ui/workshop","operation":{"operation":"set_text","widget":3,"text":"AUTHORED HUD"}}"#,
    )?;
    session.execute(command)?;
    let edited = session.manifest_json()?;
    let mut reopened = EditSession::read_manifest(edited.as_slice())?;
    assert_eq!(reopened.manifest_json()?, edited);
    assert_eq!(
        reopened.project().runtime_ui(&id),
        session.project().runtime_ui(&id)
    );
    assert_eq!(
        reopened.project().runtime_ui(&id).unwrap().nodes[2].text,
        "AUTHORED HUD"
    );
    reopened.execute(text(&id, "REOPENED HUD"))?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(
        session
            .project()
            .runtime_ui_source_ids()
            .any(|ui| ui == &id)
    );
    session.execute(text(&id, "INPUT LAB"))?;
    assert!(!session.is_dirty());
    assert!(session.can_redo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, edited);
    assert!(session.project().asset_ids().any(|ui| ui == &id));
    assert!(
        !session
            .project()
            .runtime_ui_source_ids()
            .any(|ui| ui == &id)
    );
    let mut recovered = EditSession::load(&showcase())?;
    recovered.restore_manifest(&showcase(), edited.as_slice())?;
    assert_eq!(recovered.manifest_json()?, edited);
    assert!(recovered.is_dirty());
    assert!(!recovered.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_layout_changes_preserve_signed_zero() -> Result<()> {
    let id = AssetId::parse("ui/workshop")?;
    let mut session = EditSession::load(&showcase())?;
    let before = session.manifest_json()?;
    let mut layout = session.project().runtime_ui(&id).unwrap().nodes[2].layout;
    layout.gap = -0.0;
    let command = edit(&id, RuntimeUiEdit::SetLayout { widget: 3, layout });
    session.execute(command.clone())?;
    let after = session.manifest_json()?;
    assert_ne!(before, after);
    let revision = session.revision();
    session.execute(command)?;
    assert_eq!(session.revision(), revision);
    let reopened = EditSession::read_manifest(after.as_slice())?;
    let gap = reopened.project().runtime_ui(&id).unwrap().nodes[2]
        .layout
        .gap;
    assert_eq!(gap.to_bits(), (-0.0_f32).to_bits());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn invalid_runtime_ui_preview_preserves_the_prior_candidate() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let id = AssetId::parse("ui/workshop")?;
    let initial = session.manifest_json()?;
    session.begin_transaction()?;
    session.preview_transaction([text(&id, "VISIBLE PREVIEW")])?;
    let prior = session.manifest_json()?;
    let rejected = [
        edit(&id, RuntimeUiEdit::DeleteWidget { widget: 99 }),
        edit(
            &id,
            RuntimeUiEdit::Reparent {
                widget: 1,
                parent: Some(2),
                layer: None,
            },
        ),
        edit(
            &id,
            RuntimeUiEdit::SetLayout {
                widget: 3,
                layout: Layout {
                    gap: f32::NAN,
                    ..Layout::default()
                },
            },
        ),
        edit(
            &id,
            RuntimeUiEdit::AddWidget {
                node: Node {
                    id: 99,
                    layer: Some(Layer::Settings),
                    kind: Widget::Slider {
                        setting: Setting::MasterVolume,
                        min: 0.0,
                        max: 1.0,
                        step: 0.1,
                        value: 1.0,
                    },
                    ..Node::default()
                },
            },
        ),
        text(&id, "non-ASCII: ✗"),
        text(&AssetId::parse("ui/missing")?, "UNREFERENCED"),
    ];
    for rejected in rejected {
        assert!(
            session
                .preview_transaction([text(&id, "CANDIDATE"), rejected])
                .is_err()
        );
        assert_eq!(session.manifest_json()?, prior);
    }
    let oversized = (100..103).map(|widget| {
        edit(
            &id,
            RuntimeUiEdit::AddWidget {
                node: Node {
                    id: widget,
                    kind: Widget::Label,
                    text: "X".repeat(256),
                    ..Node::default()
                },
            },
        )
    });
    let error = session.preview_transaction(oversized).unwrap_err();
    assert!(format!("{error:#}").contains("exceed the vertex submission limit"));
    assert_eq!(session.manifest_json()?, prior);
    session.preview_transaction([text(&id, "CANDIDATE"), text(&id, "INPUT LAB")])?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_transactions_scope_repeated_widget_ids_to_their_documents() -> Result<()> {
    let mut session = EditSession::read_manifest(
        br#"{
            "version":1,"title":"UI Example","default_scene":"first",
            "scenes":[
                {"id":"first","title":"First","background":[0,0,0],
                 "geometry":{"type":"input_workshop"},"runtime_ui":{"document":"ui/first","font":"texture/canvas-font"}},
                {"id":"second","title":"Second","background":[0,0,0],
                 "geometry":{"type":"input_workshop"},"runtime_ui":{"document":"ui/second","font":"texture/canvas-font"}}
            ],
            "runtime_ui_overrides":{
                "ui/first":{"schema_version":1,"nodes":[{"id":3,"kind":{"type":"label"},"text":"First"}]},
                "ui/second":{"schema_version":1,"nodes":[{"id":3,"kind":{"type":"label"},"text":"Second"}]}
            }
        }"#.as_slice(),
    )?;
    let first = AssetId::parse("ui/first")?;
    let second = AssetId::parse("ui/second")?;
    let before = session.manifest_json()?;
    session.begin_transaction()?;
    session.preview_transaction([
        text(&first, "First draft"),
        text(&second, "New second"),
        text(&first, "New first"),
    ])?;
    assert!(session.commit_transaction()?);
    for (id, expected) in [(first, "New first"), (second, "New second")] {
        assert_eq!(
            session.project().runtime_ui(&id).unwrap().nodes[0].text,
            expected
        );
    }
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn configuring_then_clearing_automatic_focus_is_one_noop_transaction() -> Result<()> {
    let mut session = EditSession::read_manifest(br#"{
        "version":1,"title":"UI Example","default_scene":"first",
        "scenes":[{"id":"first","title":"First","background":[0,0,0],"geometry":{"type":"input_workshop"},
            "runtime_ui":{"document":"ui/first","font":"texture/canvas-font"}}],
        "runtime_ui_overrides":{"ui/first":{"schema_version":1,
            "nodes":[{"id":1,"kind":{"type":"button","intent":"pause"}}]}}
    }"#.as_slice())?;
    let id = AssetId::parse("ui/first")?;
    let before = session.manifest_json()?;
    session.begin_transaction()?;
    session.preview_transaction([Some(1), None].map(|focus| {
        edit(
            &id,
            RuntimeUiEdit::SetLayerFocus {
                layer: Layer::Hud,
                focus,
            },
        )
    }))?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_subtree_edits_clear_deleted_focus_without_losing_undo() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let id = AssetId::parse("ui/workshop")?;
    let mut button = session.project().runtime_ui(&id).unwrap().nodes[9].clone();
    assert_eq!(button.id, 15);
    button.text = "OPTIONS".into();
    button.navigation = Navigation {
        up: Some(14),
        ..Navigation::default()
    };
    session.execute(edit(&id, RuntimeUiEdit::SetWidget { node: button }))?;
    let before = session.manifest_json()?;
    let set_focus = |focus| {
        edit(
            &id,
            RuntimeUiEdit::SetLayerFocus {
                layer: Layer::Pause,
                focus,
            },
        )
    };
    assert!(session.execute(set_focus(Some(5))).is_err());
    session.begin_transaction()?;
    session.preview_transaction([set_focus(None), set_focus(Some(14))])?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, before);
    session.begin_transaction()?;
    session.preview_transaction([
        edit(&id, RuntimeUiEdit::DeleteWidget { widget: 14 }),
        edit(&id, RuntimeUiEdit::DeleteWidget { widget: 2 }),
    ])?;
    assert!(session.commit_transaction()?);
    let document = session.project().runtime_ui(&id).unwrap();
    assert!(
        !document
            .nodes
            .iter()
            .any(|node| [2, 3, 4, 14].contains(&node.id))
    );
    assert_eq!(
        document
            .nodes
            .iter()
            .find(|node| node.id == 15)
            .unwrap()
            .navigation
            .up,
        None
    );
    assert_eq!(
        document
            .layers
            .iter()
            .find(|layer| layer.layer == Layer::Pause)
            .unwrap()
            .focus,
        None
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}
