use serde_json::{Value, json};
use zeph_ui::{
    Intent, Layer, LayerPolicy, Layout, Navigation, Node, Setting, TextEffects, TextOutline,
    TextStyle, Widget,
};

use super::*;

mod grid;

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

fn session_with_ui(document: Value) -> Result<EditSession> {
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "title": "UI Example", "default_scene": "first",
        "scenes": [{
            "id": "first", "title": "First", "background": [0, 0, 0],
            "geometry": {"type": "input_workshop"},
            "runtime_ui": {"document": "ui/first", "font": "texture/canvas-font"}
        }],
        "runtime_ui_overrides": {"ui/first": document}
    }))?;
    EditSession::read_manifest(manifest.as_slice())
}

#[test]
fn runtime_ui_shortcut_and_its_action_survive_input_map_edits() -> Result<()> {
    use zeph_input::{ActionMap, ActionName};

    let mut session = session_with_ui(json!({
        "schema_version": 3,
        "nodes": [{"id": 1, "layer": "pause", "kind": {"type": "button", "intent": "resume"}}]
    }))?;
    let document = AssetId::parse("ui/first")?;
    let action = ActionName::new("resume_game")?;
    let mut node = session.project().runtime_ui(&document).unwrap().nodes[0].clone();
    node.menu_action = Some(Box::new(action));
    let set_shortcut = edit(&document, RuntimeUiEdit::SetWidget { node });
    assert!(session.execute(set_shortcut.clone()).is_err());

    let mut map = ActionMap::default();
    map.named_actions.push(action);
    session.execute(EditCommand::SetInputMap { map })?;
    session.execute(set_shortcut)?;
    assert!(
        session
            .execute(EditCommand::SetInputMap {
                map: ActionMap::default(),
            })
            .is_err()
    );
    assert_eq!(
        session.project().runtime_ui(&document).unwrap().nodes[0]
            .menu_action
            .as_deref(),
        Some(&action)
    );
    assert_eq!(session.project().input_map().named_actions, [action]);
    Ok(())
}

#[test]
fn runtime_ui_reference_resolution_is_an_undoable_document_edit() -> Result<()> {
    let mut session = session_with_ui(json!({"schema_version": 3, "nodes": []}))?;
    let id = AssetId::parse("ui/first")?;
    let command = |resolution| edit(&id, RuntimeUiEdit::SetReferenceResolution { resolution });
    let resolution = Some([1920, 1080]);
    assert!(session.execute(command(Some([0, 1080]))).is_err());
    assert!(!session.can_undo());
    assert!(
        session
            .execute_for_scene(command(resolution), "first")?
            .runtime_ui
    );
    assert!(
        !session
            .execute_for_scene(command(resolution), "first")?
            .runtime_ui
    );
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(
        reopened
            .project()
            .runtime_ui(&id)
            .unwrap()
            .reference_resolution,
        resolution
    );

    session.execute(EditCommand::Undo {})?;
    assert_eq!(
        session
            .project()
            .runtime_ui(&id)
            .unwrap()
            .reference_resolution,
        None
    );
    session.execute(EditCommand::Redo {})?;
    assert_eq!(
        session
            .project()
            .runtime_ui(&id)
            .unwrap()
            .reference_resolution,
        resolution
    );
    assert!(
        session
            .execute_for_scene(command(None), "first")?
            .runtime_ui
    );
    assert_eq!(
        session
            .project()
            .runtime_ui(&id)
            .unwrap()
            .reference_resolution,
        None
    );
    Ok(())
}

#[test]
fn linked_runtime_ui_keeps_one_document_and_scene_local_startup_pages() -> Result<()> {
    let geometry = json!({"type":"entities","entities":[]});
    let manifest = serde_json::to_vec(&json!({
        "version":1,"title":"Linked UI","default_scene":"source",
        "scenes":[
            {"id":"source","title":"Source","background":[0,0,0],"geometry":geometry,
             "runtime_ui":{"document":"ui/common","font":"texture/canvas-font"}},
            {"id":"target","title":"Target","background":[0,0,0],"geometry":geometry}
        ],
        "runtime_ui_overrides":{"ui/common":{"schema_version":3,"startup_layer":"menu",
            "layers":[{"layer":"menu"},{"layer":"credits"}],
            "nodes":[{"id":1,"layer":"menu","kind":{"type":"label"},"text":"Menu"},
                     {"id":2,"layer":"credits","kind":{"type":"label"},"text":"Credits"}]}}
    }))?;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let id = AssetId::parse("ui/common")?;
    let credits = Layer::named("credits")?;
    let attach = EditCommand::LinkRuntimeUi {
        scene: "target".into(),
        source_scene: "source".into(),
    };
    let set = EditCommand::SetRuntimeUiStartupPage {
        scene: "target".into(),
        page: Some(credits),
    };
    assert!(session.execute_for_scene(attach, "target")?.runtime_ui);
    assert_eq!(session.project().runtime_ui_asset_ids().count(), 1);
    assert_eq!(session.project().scenes[1].runtime_ui_id(), Some(&id));
    session.execute(EditCommand::Undo {})?;
    assert!(session.project().scenes[1].runtime_ui_id().is_none());
    assert!(session.project().runtime_ui(&id).is_some());
    session.execute(EditCommand::Redo {})?;
    assert!(session.execute_for_scene(set.clone(), "target")?.runtime_ui);
    let revision = session.revision();
    assert!(!session.execute_for_scene(set, "target")?.runtime_ui);
    assert_eq!(session.revision(), revision);
    assert!(
        session
            .execute(edit(&id, RuntimeUiEdit::DeletePage { page: credits }))
            .is_err()
    );
    assert_eq!(session.revision(), revision);
    assert!(
        session
            .execute_for_scene(
                edit(
                    &id,
                    RuntimeUiEdit::SetText {
                        widget: 2,
                        text: "Shared credits".into()
                    }
                ),
                "target"
            )?
            .runtime_ui
    );
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    let project = reopened.project();
    assert_eq!(project.scenes[0].runtime_ui_startup_page(), None);
    assert_eq!(project.scenes[1].runtime_ui_startup_page(), Some(credits));
    assert_eq!(
        project.runtime_ui(&id).unwrap().nodes[1].text,
        "Shared credits"
    );
    Ok(())
}

#[test]
fn linked_runtime_ui_rejects_missing_scene_caption_binding_before_commit() -> Result<()> {
    let manifest = serde_json::to_vec(&json!({
        "version":1,"title":"Linked HUD","default_scene":"source",
        "scenes":[
            {"id":"source","title":"Source","background":[0,0,0],
             "geometry":{"type":"entities","entities":[],"gameplay_values":{"health":5}},
             "runtime_ui":{"document":"ui/common","font":"texture/canvas-font",
                 "gameplay_labels":[{"widget":1,"variable":"health","prefix":"HP "}]}},
            {"id":"target","title":"Target","background":[0,0,0],"geometry":{"type":"entities","entities":[]}}
        ],
        "runtime_ui_overrides":{"ui/common":{"schema_version":1,
            "nodes":[{"id":1,"kind":{"type":"label"},"text":"HP"}]}}
    }))?;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let before = session.manifest_json()?;
    let error = session
        .execute(EditCommand::LinkRuntimeUi {
            scene: "target".into(),
            source_scene: "source".into(),
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("health"));
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn shared_typography_edits_and_unlinks_keep_page_widgets_consistent() -> Result<()> {
    let mut session = session_with_ui(json!({
        "schema_version": 3,
        "startup_layer": "title",
        "layers": [{"layer":"title"},{"layer":"credits"}],
        "nodes": [
            {"id":1,"layer":"title","kind":{"type":"label"},"text":"Title","font_size":24},
            {"id":2,"layer":"credits","kind":{"type":"label"},"text":"Credits"}
        ]
    }))?;
    let id = AssetId::parse("ui/first")?;
    let name = "heading".to_owned();
    let read = |session: &EditSession| session.project().runtime_ui(&id).unwrap().clone();
    let apply = |session: &mut EditSession, operation| session.execute(edit(&id, operation));
    apply(
        &mut session,
        RuntimeUiEdit::CreateTextStyle {
            name: name.clone(),
            widget: 1,
        },
    )?;
    let doc = read(&session);
    assert_eq!(doc.text_styles[&name].font_size, Some(24.0));
    assert_eq!(doc.nodes[0].font_size, None);
    let mut credits = doc.nodes[1].clone();
    credits.link_text_style(name.clone());
    apply(&mut session, RuntimeUiEdit::SetWidget { node: credits })?;

    let set = |font_size| RuntimeUiEdit::SetTextStyle {
        name: name.clone(),
        typography: Box::new(TextStyle {
            font_size: Some(font_size),
            text_effects: TextEffects {
                outline: Some(TextOutline::default()),
                ..Default::default()
            },
            ..Default::default()
        }),
    };
    let linked = read(&session);
    assert!(apply(&mut session, set(500.0)).is_err());
    assert_eq!(read(&session), linked);
    apply(&mut session, set(38.0))?;
    let edited = read(&session);
    let ui = zeph_ui::Ui::new(edited.clone())?;
    for node in &ui.document().nodes {
        assert_eq!(node.font_size, Some(38.0));
        assert!(node.text_effects.outline.is_some());
    }
    assert_eq!(edited.nodes, linked.nodes);

    apply(
        &mut session,
        RuntimeUiEdit::DeleteTextStyle { name: name.clone() },
    )?;
    let local = read(&session);
    assert!(local.text_styles.is_empty());
    assert_eq!(local.nodes, ui.document().nodes);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(read(&session), edited);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(read(&session), local);
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(read(&reopened), local);
    Ok(())
}

#[test]
fn duplicate_page_preserves_order_and_remaps_references_in_one_edit() -> Result<()> {
    let mut session = session_with_ui(json!({
        "schema_version": 3,
        "startup_layer": "source",
        "layers": [
            {"layer": "source", "focus": u32::MAX, "policy": {"capture_pointer": true}},
            {"layer": "other"}
        ],
        "nodes": [
            {"id": 10, "layer": "source", "kind": {"type": "panel"}},
            {"id": 1, "kind": {"type": "label"}, "text": "HUD"},
            {"id": u32::MAX, "parent": 14, "text": "Open",
                "kind": {"type": "button", "intent": {"open_page": {"page": "source"}}},
                "navigation": {"up": 13, "down": 9, "left": 9, "right": 13}},
            {"id": 14, "parent": 10, "layer": "source", "kind": {"type": "panel"}},
            {"id": 13, "parent": 14, "layer": "source", "text": "Other",
                "kind": {"type": "button", "intent": {"open_page": {"page": "other"}}}},
            {"id": 70, "layer": "pause", "kind": {"type": "button",
                "intent": {"open_page": {"page": "source"}}}},
            {"id": 9, "layer": "source", "kind": {"type": "button", "intent": "back"},
                "navigation": {"up": u32::MAX}}
        ]
    }))?;
    let id = AssetId::parse("ui/first")?;
    let source = Layer::named("source")?;
    let page = Layer::named("copy")?;
    let other = Layer::named("other")?;
    let original = session.project().runtime_ui(&id).unwrap().clone();
    let before = session.manifest_json()?;

    for (source, page) in [
        (Layer::Pause, page),
        (Layer::named("missing")?, page),
        (source, Layer::Settings),
        (source, source),
        (source, other),
    ] {
        assert!(
            session
                .execute(edit(&id, RuntimeUiEdit::DuplicatePage { source, page }))
                .is_err()
        );
        assert_eq!(session.manifest_json()?, before);
        assert!(!session.can_undo());
    }

    let operation = serde_json::from_value(json!({
        "operation": "duplicate_page", "source": "source", "page": "copy"
    }))?;
    session.execute(edit(&id, operation))?;
    let document = session.project().runtime_ui(&id).unwrap();
    assert_eq!(document.startup_layer, source);
    assert_eq!(
        document.named_pages().collect::<Vec<_>>(),
        [source, other, page]
    );
    assert_eq!(document.layers[..original.layers.len()], original.layers);
    assert_eq!(document.nodes[..original.nodes.len()], original.nodes);
    let [panel, self_link, inner, external, back] = &document.nodes[original.nodes.len()..] else {
        panic!("expected five copied widgets");
    };
    assert_eq!(
        [panel.id, self_link.id, inner.id, external.id, back.id],
        [2, 3, 4, 5, 6]
    );
    assert_eq!((panel.parent, panel.layer), (None, Some(page)));
    assert_eq!((inner.parent, inner.layer), (Some(panel.id), Some(page)));
    assert_eq!((self_link.parent, self_link.layer), (Some(inner.id), None));
    assert_eq!(
        (external.parent, external.layer),
        (Some(inner.id), Some(page))
    );
    assert_eq!((back.parent, back.layer), (None, Some(page)));
    assert_eq!(self_link.text, "Open");
    assert_eq!(
        self_link.kind,
        Widget::Button {
            intent: Intent::OpenPage { page }
        }
    );
    assert_eq!(
        external.kind,
        Widget::Button {
            intent: Intent::OpenPage { page: other }
        }
    );
    assert_eq!(
        back.kind,
        Widget::Button {
            intent: Intent::Back
        }
    );
    assert_eq!(
        self_link.navigation,
        Navigation {
            up: Some(external.id),
            down: Some(back.id),
            left: Some(back.id),
            right: Some(external.id),
        }
    );
    assert_eq!(back.navigation.up, Some(self_link.id));
    let config = document.layer_config(page).unwrap();
    assert_eq!(config.focus, Some(self_link.id));
    assert_eq!(config.policy, original.layer_config(source).unwrap().policy);

    let after = session.manifest_json()?;
    assert_eq!(
        EditSession::read_manifest(after.as_slice())?.manifest_json()?,
        after
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.can_undo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, after);
    Ok(())
}

#[test]
fn duplicate_page_respects_document_budgets_without_recording_history() -> Result<()> {
    let id = AssetId::parse("ui/first")?;
    let source = Layer::named("source")?;
    let page = Layer::named("copy")?;
    let full_pages: Vec<_> = (1..zeph_ui::MAX_PAGES)
        .map(|index| json!({"layer": format!("page-{index}")}))
        .chain([json!({"layer": source})])
        .collect();
    let full_widgets: Vec<_> = (1..zeph_ui::MAX_NODES)
        .map(|index| json!({"id": index + 1, "kind": {"type": "label"}}))
        .chain([json!({"id": 1, "kind": {"type": "panel"}, "layer": source})])
        .collect();
    for (layers, nodes, expected_error) in [
        (full_pages, Vec::new(), "too many page definitions"),
        (
            vec![json!({"layer": source})],
            full_widgets,
            "too many widgets",
        ),
    ] {
        let mut session = session_with_ui(json!({
            "schema_version": 3, "layers": layers, "nodes": nodes
        }))?;
        let before = session.manifest_json()?;
        let error = session
            .execute(edit(&id, RuntimeUiEdit::DuplicatePage { source, page }))
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected_error));
        assert_eq!(session.manifest_json()?, before);
        assert!(!session.can_undo());
    }
    Ok(())
}

#[test]
fn named_page_edits_round_trip_and_guard_navigation_targets() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let id = AssetId::parse("ui/title-screen")?;
    let page = Layer::named("credits")?;
    let apply = |session: &mut EditSession, operation| session.execute(edit(&id, operation));
    apply(&mut session, RuntimeUiEdit::AddPage { page })?;
    let empty = session.manifest_json()?;
    assert!(apply(&mut session, RuntimeUiEdit::AddPage { page }).is_err());
    assert_eq!(session.manifest_json()?, empty);
    apply(
        &mut session,
        RuntimeUiEdit::SetPagePolicy {
            page,
            policy: LayerPolicy {
                capture_pointer: true,
                ..LayerPolicy::default()
            },
        },
    )?;
    apply(
        &mut session,
        RuntimeUiEdit::AddWidget {
            node: Node {
                id: 100,
                layer: Some(page),
                kind: Widget::Button {
                    intent: Intent::HostAction {
                        id: AssetId::parse("scene/quit")?,
                    },
                },
                ..Node::default()
            },
        },
    )?;
    apply(
        &mut session,
        RuntimeUiEdit::SetLayerFocus {
            layer: page,
            focus: Some(100),
        },
    )?;
    apply(
        &mut session,
        RuntimeUiEdit::AddWidget {
            node: Node {
                id: 101,
                layer: Some(Layer::Pause),
                kind: Widget::Button {
                    intent: Intent::OpenPage { page },
                },
                ..Node::default()
            },
        },
    )?;
    let linked = session.manifest_json()?;
    assert!(apply(&mut session, RuntimeUiEdit::DeletePage { page }).is_err());
    assert_eq!(session.manifest_json()?, linked);
    let reopened = EditSession::read_manifest(linked.as_slice())?;
    assert_eq!(reopened.manifest_json()?, linked);
    let document = reopened.project().runtime_ui(&id).unwrap();
    assert_eq!(document.named_pages().collect::<Vec<_>>(), [page]);
    assert_eq!(document.layer_config(page).unwrap().focus, Some(100));

    apply(&mut session, RuntimeUiEdit::DeleteWidget { widget: 101 })?;
    apply(&mut session, RuntimeUiEdit::DeletePage { page })?;
    assert!(!session.project().runtime_ui(&id).unwrap().has_layer(page));
    session.execute(EditCommand::Undo {})?;
    assert!(session.project().runtime_ui(&id).unwrap().has_layer(page));
    Ok(())
}

#[test]
fn title_action_stays_bound_when_renamed_and_rejects_missing_scenes() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let id = AssetId::parse("ui/title-screen")?;
    session.execute(edit(
        &id,
        RuntimeUiEdit::SetText {
            widget: 4,
            text: "Build a signal".into(),
        },
    ))?;
    let manifest = session.manifest_json()?;
    let reopened = EditSession::read_manifest(manifest.as_slice())?;
    let document = reopened.project().runtime_ui(&id).unwrap();
    assert_eq!(document.startup_layer, Layer::Pause);
    let node = document.nodes.iter().find(|node| node.id == 4).unwrap();
    assert_eq!(node.text, "Build a signal");
    assert_eq!(
        node.kind,
        Widget::Button {
            intent: zeph_ui::Intent::HostAction {
                id: AssetId::parse("scene/start/player-settings")?,
            },
        }
    );

    let mut invalid = document.clone();
    invalid
        .nodes
        .iter_mut()
        .find(|node| node.id == 4)
        .unwrap()
        .kind = Widget::Button {
        intent: zeph_ui::Intent::HostAction {
            id: AssetId::parse("scene/start/missing-scene")?,
        },
    };
    let error = reopened
        .project()
        .validate_scene_ui(&id, &invalid)
        .unwrap_err();
    assert!(format!("{error:#}").contains("missing-scene"));
    Ok(())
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
    assert!(format!("{error:#}").contains("runtime UI exceeds the vertex submission limit"));
    assert_eq!(session.manifest_json()?, prior);
    session.preview_transaction([text(&id, "CANDIDATE"), text(&id, "INPUT LAB")])?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn linked_hud_and_full_streamed_world_keep_independent_budgets() -> Result<()> {
    let world = (0..113)
        .map(|index| {
            json!({
                "id":format!("cube-{index}"),"name":format!("Cube {index}"),"visual":{"type":"cube"}
            })
        })
        .collect::<Vec<_>>();
    let document = AssetId::parse("ui/shared")?;
    let manifest = serde_json::to_vec(&json!({
        "version":1,"title":"Full world with HUD","default_scene":"menu",
        "scenes":[
            {"id":"menu","title":"Menu","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]},
             "runtime_ui":{"document":document,"font":"texture/canvas-font"}},
            {"id":"world","title":"World","background":[0,0,0],
             "geometry":{"type":"entities","entities":world}}
        ],
        "runtime_ui_overrides":{"ui/shared":{"schema_version":3,"nodes":[
            {"id":1,"kind":{"type":"label"},"text":"WORLD AND HUD ARE VISIBLE","layout":{"size":[300,32]}}
        ]}}
    }))?;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    session.execute(EditCommand::LinkRuntimeUi {
        scene: "world".into(),
        source_scene: "menu".into(),
    })?;
    let project = session.project();
    let mut scene = crate::SceneRenderer::new(project, 1)?;
    let texture = zeph_rhi::TextureSlots::default().insert(());
    let size = zeph_rhi::Extent {
        width: 640,
        height: 480,
    };
    scene
        .frame_at_current_pose(project, size, std::time::Duration::ZERO)?
        .with_frame(Some(texture), |frame| {
            frame.validate()?;
            assert!(frame.visibility.is_none());
            let overlay = frame
                .draws
                .iter()
                .filter(|draw| draw.is_screen_overlay())
                .map(|draw| draw.vertex_count as usize)
                .sum::<usize>();
            assert!(overlay > 0);
            assert_eq!(
                frame.vertices.len() - overlay,
                113 * crate::geometry::CUBE_VERTICES
            );
            assert!(frame.vertices.len() > zeph_rhi::MAX_VERTICES);
            Ok(())
        })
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
