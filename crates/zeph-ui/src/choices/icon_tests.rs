use anyhow::Result;
use serde_json::json;
use zeph_asset::AssetId;
use zeph_gameplay::{MAX_GAMEPLAY_ITEMS, MAX_GAMEPLAY_ITEMS_JSON_BYTES};

use super::*;
use crate::Layer;

#[test]
fn item_list_icons_round_trip_with_legacy_defaults_and_canonical_texture_ids() -> Result<()> {
    let legacy_items = json!({"items": [{"id": "potion", "label": "Potion"}]});
    let items: GameplayItems = serde_json::from_value(legacy_items.clone())?;
    assert_eq!(items.as_slice()[0].icon, None);
    assert_eq!(serde_json::to_value(items)?, legacy_items);
    let longest = format!("texture/{}", "a".repeat(247));
    let too_long = format!("{longest}a");
    let candidates = [
        "texture/items/potion-1",
        "texture/a_2",
        &longest,
        &too_long,
        "mesh/items/potion",
        "texture",
        "texture/",
        "texture//potion",
        "texture/../potion",
        "texture/Items/potion",
        "texture/items/potion.png",
        "texture/items/prn",
        "texture/com0/potion",
        "texture/lpt9/potion",
        "texture\\items\\potion",
    ];
    for icon in candidates {
        let expected = icon.starts_with("texture/") && AssetId::parse(icon).is_ok();
        let encoded = json!({"items": [{"id": "potion", "label": "Potion", "icon": icon}]});
        let result = serde_json::from_value::<GameplayItems>(encoded.clone());
        assert_eq!(result.is_ok(), expected, "texture ID {icon:?}");
        if expected {
            assert_eq!(serde_json::to_value(result?)?, encoded);
        }
    }

    let mut document = Document::from_json(
        br#"{"schema_version":3,"nodes":[{"id":1,"kind":{"type":"item_list","rows":2}}]}"#,
    )?;
    assert!(
        serde_json::to_value(&document)?["nodes"][0]["kind"]
            .get("show_icons")
            .is_none()
    );
    let Widget::ItemList { show_icons, .. } = &mut document.nodes[0].kind else {
        unreachable!();
    };
    assert!(!*show_icons);
    *show_icons = true;
    let encoded = serde_json::to_vec(&document)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&encoded)?["nodes"][0]["kind"]["show_icons"],
        true
    );
    assert_eq!(Document::from_json(&encoded)?, document);
    Ok(())
}

#[test]
fn item_list_icons_respect_existing_gameplay_json_byte_limit() -> Result<()> {
    let mut records = (0..MAX_GAMEPLAY_ITEMS)
        .map(|index| GameplayItem {
            id: format!("i{index:04}"),
            label: "\"\\".repeat(32),
            icon: Some(format!("texture/{}", "a".repeat(84))),
        })
        .collect::<Vec<_>>();
    let icon = records.last_mut().unwrap().icon.as_mut().unwrap();
    icon.truncate(81);
    let items = GameplayItems::try_from(records.clone()).map_err(anyhow::Error::msg)?;
    let bytes = serde_json::to_vec(&items)?;
    assert_eq!(bytes.len(), MAX_GAMEPLAY_ITEMS_JSON_BYTES);
    assert_eq!(serde_json::from_slice::<GameplayItems>(&bytes)?, items);

    records.last_mut().unwrap().icon.as_mut().unwrap().push('a');
    let error = GameplayItems::try_from(records).unwrap_err();
    assert_eq!(error, "item list exceeds the 1 MiB JSON limit");
    Ok(())
}

#[test]
fn item_list_icons_stay_with_filtered_and_reordered_ids() -> Result<()> {
    let document = Document::from_json(
        br#"{
            "schema_version": 3,
            "startup_layer": "inventory",
            "layers": [{"layer": "inventory", "focus": 1}],
            "nodes": [{"id": 1, "layer": "inventory", "kind": {"type": "item_list",
                "rows": 2, "variable": "items", "selection": "selected", "filter": "query",
                "show_icons": true}}]
        }"#,
    )?;
    let mut ui = Ui::new(document)?;
    ui.set_layer(Layer::named("inventory")?);
    ui.layout([640.0, 480.0], 1.0, [0.0; 4])?;
    let input = br#"{"items":[
        {"id":"prism","label":"Glass Prism","icon":"texture/items/prism"},
        {"id":"rope","label":"Climbing Rope"},
        {"id":"shard","label":"Glass Shard","icon":"texture/items/shard"}
    ]}"#;
    let items = serde_json::from_slice::<GameplayItems>(input)?;
    ui.set_gameplay_items_filtered(1, &items, Some("shard"), Some("glass"));
    let visible_icons = |ui: &Ui| {
        ui.item_rows(1)
            .unwrap()
            .visible
            .iter()
            .map(|item| item.icon.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        visible_icons(&ui),
        [
            Some("texture/items/prism".into()),
            Some("texture/items/shard".into()),
        ]
    );
    assert_eq!(ui.item_rows(1).unwrap().selected, Some(1));
    let mut records = items.as_slice().to_vec();
    records.reverse();
    records[0].icon = None;
    let reordered = GameplayItems::try_from(records).map_err(anyhow::Error::msg)?;
    let revision = ui.paint_revision();
    ui.set_gameplay_items_filtered(1, &reordered, Some("shard"), Some("glass"));
    assert_ne!(ui.paint_revision(), revision);
    assert_eq!(
        visible_icons(&ui),
        [None, Some("texture/items/prism".into())]
    );
    assert_eq!(ui.item_rows(1).unwrap().selected, Some(0));
    assert!(ui.item_selections.is_empty());
    Ok(())
}
