use anyhow::Result;

use super::*;
use crate::{Direction, Layer};

fn inventory() -> Result<Ui> {
    let document = Document::from_json(
        br#"{
            "schema_version": 3,
            "startup_layer": "inventory",
            "layers": [{"layer": "inventory", "focus": 1}],
            "nodes": [{"id": 1, "layer": "inventory",
                "kind": {"type": "item_list", "rows": 2, "variable": "game/inventory",
                    "selection": "selected", "filter": "game/search"},
                "layout": {"size": [240, 120]}}]
        }"#,
    )?;
    let mut ui = Ui::new(document)?;
    ui.set_layer(Layer::named("inventory")?);
    ui.layout([640.0, 480.0], 1.0, [0.0; 4])?;
    Ok(ui)
}

fn records(entries: &[(&str, &str)]) -> Result<GameplayItems> {
    GameplayItems::try_from(
        entries
            .iter()
            .map(|&(id, label)| GameplayItem {
                id: id.into(),
                label: label.into(),
                icon: None,
            })
            .collect::<Vec<_>>(),
    )
    .map_err(anyhow::Error::msg)
}

#[test]
fn item_list_filter_keeps_selection_hidden_and_cancels_stale_row_press() -> Result<()> {
    let mut ui = inventory()?;
    let items = records(&[
        ("oak", "Oak"),
        ("apple", "Red Apple"),
        ("red-herring", "Pine"),
        ("cherry", "red cherry"),
        ("berry", "RED Berry"),
        ("cedar", "Cedar"),
        ("plum", "Red Plum"),
    ])?;
    let selection = Some("red-herring");
    ui.set_gameplay_items_filtered(1, &items, selection, None);
    ui.navigate(Direction::Down);
    ui.navigate(Direction::Down);
    let row = ui.item_rows(1).unwrap().row_bounds(1).center();
    assert_eq!(ui.row_at(1, row), Some(2));
    ui.pointer_down(5, row);
    assert!(ui.captures(5));

    ui.set_gameplay_items_filtered(1, &items, selection, Some("  ReD  "));
    assert!(!ui.captures(5));
    ui.pointer_up(5, row);
    assert!(ui.item_selections.is_empty());
    let filtered = ui.item_rows(1).unwrap();
    assert_eq!((filtered.total, filtered.first, filtered.active), (4, 0, 0));
    assert_eq!(filtered.selected, None);
    let ids = (0..filtered.total)
        .map(|index| ui.data_item(1, index).unwrap().id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["apple", "cherry", "berry", "plum"]);

    let revision = ui.paint_revision();
    ui.set_gameplay_items_filtered(1, &items, selection, Some("red"));
    assert_eq!(ui.paint_revision(), revision);
    ui.set_gameplay_items_filtered(1, &items, selection, Some("matches nothing"));
    let empty = ui.item_rows(1).unwrap();
    assert_eq!(empty.total, 0);
    assert!(empty.visible.is_empty());
    assert!(empty.scrollbar(ui.scale()).is_none());
    assert!(ui.row_at(1, row).is_none());
    assert!(!ui.scroll_choices(row, 2.0));
    ui.activate();
    assert!(ui.item_selections.is_empty());

    ui.set_gameplay_items_filtered(1, &items, selection, Some("   "));
    let cleared = ui.item_rows(1).unwrap();
    assert_eq!((cleared.total, cleared.selected), (7, Some(2)));
    assert_eq!(ui.focus(), Some(1));
    assert!(ui.item_selections.is_empty());
    Ok(())
}

#[test]
fn item_list_filter_tracks_active_and_first_ids_across_data_refresh() -> Result<()> {
    let mut ui = inventory()?;
    let mut items = records(&[
        ("zero", "Plain Zero"),
        ("one", "Plain One"),
        ("two", "Match Two"),
        ("three", "Match Three"),
        ("four", "Match Four"),
        ("five", "Plain Five"),
        ("six", "Match Six"),
        ("seven", "Plain Seven"),
        ("eight", "Plain Eight"),
        ("nine", "Match Nine"),
    ])?;
    ui.set_gameplay_items(1, &items, Some(""));
    let point = ui.item_rows(1).unwrap().row_bounds(0).center();
    assert!(ui.scroll_choices(point, 3.0));
    ui.navigate(Direction::Down);
    ui.set_gameplay_items_filtered(1, &items, Some(""), Some("match"));
    let filtered = ui.item_rows(1).unwrap();
    assert_eq!((filtered.total, filtered.first, filtered.active), (5, 1, 2));
    assert_eq!(filtered.visible[0].id, "three");
    assert_eq!(filtered.visible[1].id, "four");
    ui.activate();
    assert_eq!(ui.item_selections.pop(), Some((1, "four".into())));

    let mut renamed = items.as_slice().to_vec();
    renamed[4].label = "Plain Four".into();
    items = GameplayItems::try_from(renamed).map_err(anyhow::Error::msg)?;
    ui.set_gameplay_items_filtered(1, &items, Some("four"), Some("match"));
    let filtered = ui.item_rows(1).unwrap();
    assert_eq!((filtered.total, filtered.first, filtered.active), (4, 1, 1));
    assert_eq!(filtered.visible[0].id, "three");
    assert_eq!(filtered.selected, None);
    assert!(ui.item_selections.is_empty());

    let thumb = filtered.scrollbar(ui.scale()).unwrap().thumb.center();
    ui.pointer_down(7, thumb);
    assert!(ui.captures(7));
    ui.set_gameplay_items_filtered(1, &items, Some("four"), Some("three"));
    assert!(!ui.captures(7));
    ui.pointer_up(7, [thumb[0], thumb[1] + 30.0]);
    assert!(ui.item_selections.is_empty());
    assert!(ui.item_rows(1).unwrap().scrollbar(ui.scale()).is_none());
    ui.set_gameplay_items(1, &items, Some("four"));
    assert_eq!(ui.item_rows(1).unwrap().selected, Some(4));
    Ok(())
}

#[test]
fn item_list_filter_binding_round_trips_and_uses_shared_matcher() -> Result<()> {
    let ui = inventory()?;
    let document = ui.document();
    let json = serde_json::to_value(document)?;
    assert_eq!(json["nodes"][0]["kind"]["filter"], "game/search");
    assert_eq!(
        Document::from_json(&serde_json::to_vec(document)?)?,
        *document
    );
    let mut malformed = document.clone();
    let Widget::ItemList { filter, .. } = &mut malformed.nodes[0].kind else {
        unreachable!();
    };
    *filter = Some("Bad Name".into());
    assert!(Ui::new(malformed).is_err());
    let legacy = Document::from_json(
        br#"{"schema_version": 3, "nodes": [{"id": 1, "kind": {"type": "item_list", "rows": 2}}]}"#,
    )?;
    assert!(
        serde_json::to_value(&legacy)?["nodes"][0]["kind"]
            .get("filter")
            .is_none()
    );
    assert!(item_matches_filter("Étagère haute", "  ÉTAGÈRE  "));
    assert!(item_matches_filter("Key", " K "));
    assert!(item_matches_filter("Any label", "  "));
    assert!(!item_matches_filter("Pine", "red"));
    Ok(())
}
