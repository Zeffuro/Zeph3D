use serde_json::{Value, json};
use zeph_ui::{Intent, Layer, Node, Widget, WidgetId};

use super::*;

fn fixture() -> Result<EditSession> {
    let scene = |id: &str| {
        json!({
            "id": id, "title": id, "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": []},
            "runtime_ui": {"document": format!("ui/{id}"), "font": "texture/canvas-font"}
        })
    };
    let manifest = json!({
        "version": 1, "title": "Linked UI", "default_scene": "source",
        "scenes": [scene("source"), scene("first"), scene("second")],
        "runtime_ui_overrides": {
            "ui/source": {"schema_version": 3, "layers": [{"layer": "details"}],
            "text_styles": {"caption":{"font_size":24}}, "nodes": [
                {"id": 50, "kind":{"type":"panel"}, "layout":{"size":[200, 80]}},
                {"id": 51, "parent":50, "kind":{"type":"button","intent":"back"}, "text":"Original", "text_style":"caption"}
            ]},
            "ui/first": {"schema_version": 3, "text_styles": {"caption":{"font_size":24}}, "nodes":[]},
            "ui/second": {"schema_version": 3, "nodes":[{"id":1,"kind":{"type":"label"},"text":"Independent"}]}
        }
    });
    EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

fn edit(document: &AssetId, operation: RuntimeUiEdit) -> EditCommand {
    EditCommand::EditRuntimeUi {
        document: document.clone(),
        operation,
    }
}

fn text(document: &AssetId, widget: WidgetId, text: &str) -> EditCommand {
    edit(
        document,
        RuntimeUiEdit::SetText {
            widget,
            text: text.into(),
        },
    )
}

fn node<'a>(session: &'a EditSession, doc: &AssetId, id: WidgetId) -> &'a Node {
    session
        .project()
        .runtime_ui(doc)
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.id == id)
        .unwrap()
}

#[test]
fn linked_component_propagates_to_two_documents_and_preserves_overrides_through_reopen()
-> Result<()> {
    let mut session = fixture()?;
    let [source, first, second] =
        ["ui/source", "ui/first", "ui/second"].map(|id| AssetId::parse(id).unwrap());
    let insert = |destination: &AssetId| {
        edit(
            destination,
            RuntimeUiEdit::InsertComponent {
                name: "status-card".into(),
                page: Layer::Hud,
                parent: None,
            },
        )
    };
    session.execute(edit(
        &source,
        RuntimeUiEdit::DefineComponent {
            name: "status-card".into(),
            widget: 50,
        },
    ))?;
    session.execute(insert(&first))?;
    session.execute(insert(&second))?;
    session.execute(insert(&source))?;
    session.execute(text(&first, 2, "Local"))?;

    let mut first_root = node(&session, &first, 1).clone();
    first_root.layout.size = None;
    session.execute(edit(&first, RuntimeUiEdit::SetWidget { node: first_root }))?;
    assert!(
        session
            .execute_for_scene(text(&source, 51, "Local"), "second")?
            .runtime_ui
    );
    assert!(
        session
            .project()
            .linked_ui_widget(&first, 2)
            .unwrap()
            .overridden
    );
    assert!(
        !session
            .project()
            .linked_ui_widget(&second, 3)
            .unwrap()
            .overridden
    );
    assert!(
        session
            .execute_for_scene(text(&source, 51, "New source"), "second")?
            .runtime_ui
    );
    assert_eq!(node(&session, &first, 2).text, "Local");
    assert_eq!(node(&session, &second, 3).text, "New source");

    let mut layout = node(&session, &source, 50).layout;
    layout.size = Some([100.0, 60.0]);
    layout.gap = 4.0;
    session.execute(edit(
        &source,
        RuntimeUiEdit::SetLayout { widget: 50, layout },
    ))?;
    assert_eq!(node(&session, &first, 1).layout.size, None);
    assert_eq!(node(&session, &first, 1).layout.gap, 4.0);
    assert_eq!(node(&session, &second, 2).layout.size, Some([100.0, 60.0]));

    let mut invalid = node(&session, &source, 51).clone();
    invalid.kind = Widget::Button {
        intent: Intent::OpenPage {
            page: Layer::named("details")?,
        },
    };
    let before = session.manifest_json()?;
    let revision = session.revision();
    assert!(
        session
            .execute(edit(&source, RuntimeUiEdit::SetWidget { node: invalid }))
            .is_err()
    );
    assert!(
        session
            .execute(edit(&source, RuntimeUiEdit::DeleteWidget { widget: 51 }))
            .is_err()
    );
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);

    session.execute(edit(
        &source,
        RuntimeUiEdit::DeleteTextStyle {
            name: "caption".into(),
        },
    ))?;
    assert_eq!(node(&session, &second, 3).font_size, Some(24.0));
    session.execute(edit(
        &first,
        RuntimeUiEdit::ResetComponentWidget { widget: 2 },
    ))?;
    assert_eq!(node(&session, &first, 2).text, "New source");
    assert!(
        !session
            .project()
            .linked_ui_widget(&first, 2)
            .unwrap()
            .overridden
    );
    assert!(
        session
            .project()
            .linked_ui_widget(&first, 1)
            .unwrap()
            .overridden
    );
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "first")?
            .runtime_ui
    );
    assert_eq!(node(&session, &first, 2).text, "Local");
    assert!(
        session
            .project()
            .linked_ui_widget(&first, 2)
            .unwrap()
            .overridden
    );
    session.execute(EditCommand::Redo {})?;
    let saved = session.manifest_json()?;
    let mut reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(
        reopened.project().linked_ui_component(&first, 2),
        Some(("status-card", 1))
    );
    assert_eq!(node(&reopened, &first, 2).text, "New source");
    assert_eq!(node(&reopened, &first, 1).layout.size, None);
    reopened.execute(edit(
        &first,
        RuntimeUiEdit::MakeComponentIndependent { widget: 1 },
    ))?;
    reopened.execute(text(&source, 51, "Third source"))?;
    assert_eq!(node(&reopened, &first, 2).text, "New source");
    assert_eq!(node(&reopened, &second, 3).text, "Third source");
    Ok(())
}

#[test]
fn linked_component_keeps_unattached_source_until_definition_is_removed() -> Result<()> {
    let manifest: Value = json!({
        "version": 1, "title": "Default UI", "default_scene": "stage",
        "scenes": [{"id":"stage", "title":"Stage", "background":[0,0,0], "geometry":{"type":"entities","entities":[]}}],
        "default_runtime_ui": {"document":"ui/source", "font":"texture/canvas-font"},
        "runtime_ui_overrides": {"ui/source":{"schema_version":3,"nodes":[{"id":1,"kind":{"type":"label"},"text":"SOURCE"}]}}
    });
    let source = AssetId::parse("ui/source")?;
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    session.execute(edit(
        &source,
        RuntimeUiEdit::DefineComponent {
            name: "caption".into(),
            widget: 1,
        },
    ))?;
    session.execute(EditCommand::SetDefaultRuntimeUi { source_scene: None })?;
    assert!(
        session
            .project()
            .runtime_ui_asset_ids()
            .any(|id| id == &source)
    );
    EditSession::read_manifest(session.manifest_json()?.as_slice())?;
    session.execute(edit(
        &source,
        RuntimeUiEdit::RemoveComponentSource { widget: 1 },
    ))?;
    let reopened = EditSession::read_manifest(session.manifest_json()?.as_slice())?;
    assert!(reopened.project().runtime_ui(&source).is_none());
    Ok(())
}
