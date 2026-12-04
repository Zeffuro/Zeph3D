use super::*;

#[test]
fn responsive_grid_typed_edit_preserves_widget_ids_and_history() -> Result<()> {
    let document = AssetId::parse("ui/first")?;
    let mut session = session_with_ui(json!({
        "schema_version": 3,
        "nodes": [
            {"id": 8, "layer": "hud", "kind": {"type": "panel"},
                "layout": {"flow": "grid", "columns": 2, "gap": 10.0}},
            {"id": 21, "parent": 8, "kind": {"type": "label"}, "text": "FIRST"},
            {"id": 13, "parent": 8, "kind": {"type": "label"}, "text": "SECOND"}
        ]
    }))?;
    let typed_edit = |width| -> Result<_> {
        Ok(serde_json::from_value::<EditCommand>(json!({
            "command": "edit_runtime_ui", "document": "ui/first",
            "operation": {"operation": "set_layout", "widget": 8, "layout": {
                "flow": "grid", "columns": 2, "gap": 10.0,
                "min_cell_width": width, "column_gap": 17.0, "row_gap": 9.0
            }}
        }))?)
    };
    let initial = session.manifest_json()?;
    session.begin_transaction()?;
    session.preview_transaction([typed_edit(144.0)?])?;
    let preview = session.manifest_json()?;
    assert!(session.preview_transaction([typed_edit(0.0)?]).is_err());
    assert_eq!(session.manifest_json()?, preview);
    assert!(session.commit_transaction()?);
    let saved = session.manifest_json()?;
    assert_eq!(saved, preview);

    let fresh = EditSession::read_manifest(saved.as_slice())?;
    let grid = &fresh.project().runtime_ui(&document).unwrap().nodes;
    assert_eq!(grid[0].layout.min_cell_width, Some(144.0));
    assert_eq!(grid[0].layout.columns, 2);
    assert_eq!(grid[0].layout.column_gap, Some(17.0));
    assert_eq!(grid[0].layout.row_gap, Some(9.0));
    assert!(grid.iter().map(|node| (node.id, node.parent)).eq([
        (8, None),
        (21, Some(8)),
        (13, Some(8))
    ]));

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}
