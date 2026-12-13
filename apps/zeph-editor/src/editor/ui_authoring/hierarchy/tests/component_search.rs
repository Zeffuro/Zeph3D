use super::*;

#[test]
fn runtime_ui_hierarchy_searches_component_names_in_each_document() -> Result<()> {
    let scene = |id: &str, document: &str| {
        json!({
            "id": id, "title": id, "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": []},
            "runtime_ui": {"document": document, "font": "texture/canvas-font"}
        })
    };
    let manifest = json!({
        "version": 1, "title": "Component search", "default_scene": "source",
        "scenes": [
            scene("source", "ui/source"),
            scene("courtyard", "ui/courtyard-labels"),
            scene("independent", "ui/independent")
        ],
        "runtime_ui_overrides": {
            "ui/source": {"schema_version": 3, "nodes": [
                {"id": 49, "layer": "hud", "kind": {"type": "panel"}, "text": "Source parent"},
                {"id": 50, "parent": 49, "kind": {"type": "panel"}, "text": "Card"},
                {"id": 51, "parent": 50, "kind": {"type": "label"}, "text": "Source caption"},
                {"id": 52, "parent": 49, "kind": {"type": "label"}, "text": "Source sibling"}
            ]},
            "ui/courtyard-labels": {"schema_version": 3, "nodes": [
                {"id": 49, "layer": "pause", "kind": {"type": "panel"}, "text": "Pause parent"},
                {"id": 52, "parent": 49, "kind": {"type": "panel"}, "text": "Other widget"}
            ]},
            "ui/independent": {"schema_version": 3, "nodes": [
                {"id": 50, "kind": {"type": "label"}, "text": "Independent"}
            ]}
        }
    });
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let source = AssetId::parse("ui/source")?;
    let courtyard = AssetId::parse("ui/courtyard-labels")?;
    session.execute(EditCommand::EditRuntimeUi {
        document: source,
        operation: RuntimeUiEdit::DefineComponent {
            name: "pause-label".into(),
            widget: 50,
        },
    })?;
    session.execute(EditCommand::EditRuntimeUi {
        document: courtyard.clone(),
        operation: RuntimeUiEdit::InsertComponent {
            name: "pause-label".into(),
            page: Layer::Pause,
            parent: Some(49),
        },
    })?;
    let member = session
        .project()
        .runtime_ui(&courtyard)
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.text == "Source caption")
        .unwrap()
        .id;
    session.execute(EditCommand::EditRuntimeUi {
        document: courtyard,
        operation: RuntimeUiEdit::SetText {
            widget: member,
            text: "Scene override".into(),
        },
    })?;
    let saved = session.manifest_json()?;
    let session = EditSession::read_manifest(saved.as_slice())?;
    let revision = session.revision();
    let authoring = Authoring::default();
    let ctx = egui::Context::default();
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        for (scene, page, parent, caption) in [
            ("source", Layer::Hud, "Source parent", "Source caption"),
            ("courtyard", Layer::Pause, "Pause parent", "Scene override"),
        ] {
            let mut widgets = for_authoring_scene(&session, scene, &[], &authoring, None, false)
                .expect("scene UI document");
            widgets.rebuild(ui, "");
            widgets.set_all_collapsed(ui, true);
            widgets.rebuild(ui, "  AUSE-LAB  ");
            assert!(matches!(
                widgets.rows.as_slice(),
                [TreeRow { kind: RowKind::Document, depth: 0 },
                 TreeRow { kind: RowKind::Page(actual_page), depth: 1 },
                 TreeRow { kind: RowKind::Widget(actual_parent), depth: 2 },
                 TreeRow { kind: RowKind::Widget(root), depth: 3 },
                 TreeRow { kind: RowKind::Widget(member), depth: 4 }]
                if *actual_page == page && actual_parent.text == parent
                    && root.text == "Card" && member.text == caption
            ));
        }
        let mut widgets = for_authoring_scene(&session, "courtyard", &[], &authoring, None, false)
            .expect("courtyard scene UI document");
        widgets.rebuild(ui, "");
        widgets.set_all_collapsed(ui, true);
        for filter in ["pause", "label"] {
            widgets.rebuild(ui, filter);
            assert!(
                widgets
                    .rows
                    .iter()
                    .filter_map(|row| match row.kind {
                        RowKind::Widget(node) => Some(node.text.as_str()),
                        _ => None,
                    })
                    .eq(["Pause parent", "Card", "Scene override"])
            );
        }
        widgets.set_all_collapsed(ui, false);
        widgets.rebuild(ui, "label");
        assert!(widgets.rows.iter().any(|row| {
            matches!(row.kind, RowKind::Widget(node) if node.text == "Other widget")
        }));
        let mut widgets =
            for_authoring_scene(&session, "independent", &[], &authoring, None, false)
                .expect("independent scene UI document");
        widgets.rebuild(ui, "pause-label");
        assert!(widgets.rows.is_empty());
    });
    assert_eq!(session.revision(), revision);
    assert!(!session.is_dirty());
    assert!(!session.can_undo());
    Ok(())
}
