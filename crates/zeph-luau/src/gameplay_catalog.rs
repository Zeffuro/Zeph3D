use mlua::{Lua, Table};
use zeph_gameplay::GameplayCatalog;

#[derive(Default)]
pub(super) struct CatalogSnapshot(Option<(GameplayCatalog, Table)>);

impl CatalogSnapshot {
    pub(super) fn table(
        &mut self,
        lua: &Lua,
        catalog: Option<&GameplayCatalog>,
    ) -> mlua::Result<Option<Table>> {
        let Some(catalog) = catalog.filter(|catalog| !catalog.is_empty()) else {
            self.0 = None;
            return Ok(None);
        };
        if let Some((previous, table)) = &self.0
            && previous == catalog
        {
            return Ok(Some(table.clone()));
        }
        let table = lua.create_table_with_capacity(0, 3)?;
        let items = catalog.clone();
        let quests = catalog.clone();
        let dialogues = catalog.clone();
        table.raw_set(
            "item",
            lua.create_function(move |lua, id: String| {
                let Some(item) = items.items().get(&id) else {
                    return Ok(None);
                };
                let row = lua.create_table_with_capacity(0, 3)?;
                row.raw_set("id", id)?;
                row.raw_set("name", item.name.as_str())?;
                row.raw_set("description", item.description.as_str())?;
                row.set_readonly(true);
                Ok(Some(row))
            })?,
        )?;
        table.raw_set(
            "quest",
            lua.create_function(move |lua, id: String| {
                let Some(quest) = quests.quests().get(&id) else {
                    return Ok(None);
                };
                let stages = lua.create_table_with_capacity(quest.stages.len(), 0)?;
                for (index, stage) in quest.stages.iter().enumerate() {
                    let row = lua.create_table_with_capacity(0, 4)?;
                    row.raw_set("id", stage.id.as_str())?;
                    row.raw_set("objective", stage.objective.as_str())?;
                    row.raw_set("signal", stage.signal.as_str())?;
                    row.raw_set("required_item", stage.required_item.as_deref())?;
                    row.set_readonly(true);
                    stages.raw_set(index + 1, row)?;
                }
                stages.set_readonly(true);
                let row = lua.create_table_with_capacity(0, 6)?;
                row.raw_set("id", id)?;
                row.raw_set("title", quest.title.as_str())?;
                row.raw_set("objective", quest.objective.as_str())?;
                row.raw_set("required_item", quest.required_item.as_deref())?;
                row.raw_set("dialogue", quest.dialogue.as_deref())?;
                row.raw_set("stages", stages)?;
                row.set_readonly(true);
                Ok(Some(row))
            })?,
        )?;
        table.raw_set(
            "dialogue",
            lua.create_function(move |lua, id: String| {
                let Some(dialogue) = dialogues.dialogues().get(&id) else {
                    return Ok(None);
                };
                let choices = lua.create_table_with_capacity(dialogue.choices.len(), 0)?;
                for (index, choice) in dialogue.choices.iter().enumerate() {
                    let row = lua.create_table_with_capacity(0, 3)?;
                    row.raw_set("id", choice.id.as_str())?;
                    row.raw_set("label", choice.label.as_str())?;
                    row.raw_set("next", choice.next.as_str())?;
                    row.set_readonly(true);
                    choices.raw_set(index + 1, row)?;
                }
                choices.set_readonly(true);
                let row = lua.create_table_with_capacity(0, 5)?;
                row.raw_set("id", id)?;
                row.raw_set("speaker", dialogue.speaker.as_str())?;
                row.raw_set("text", dialogue.text.as_str())?;
                row.raw_set("next", dialogue.next.as_deref())?;
                row.raw_set("choices", choices)?;
                row.set_readonly(true);
                Ok(Some(row))
            })?,
        )?;
        table.set_readonly(true);
        self.0 = Some((catalog.clone(), table.clone()));
        Ok(Some(table))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_gameplay::{
        CatalogDialogue, CatalogDialogueChoice, CatalogDraft, CatalogItem, MAX_CATALOG_RECORDS,
    };

    #[test]
    fn catalog_is_lazy_and_records_are_read_only() -> mlua::Result<()> {
        let draft = CatalogDraft {
            items: (0..MAX_CATALOG_RECORDS)
                .map(|index| {
                    let id = format!("item-{index}");
                    let item = CatalogItem {
                        name: id.clone(),
                        description: format!("{index} {}", "data ".repeat(100)),
                    };
                    (id, item)
                })
                .collect(),
            ..CatalogDraft::default()
        };
        let catalog = GameplayCatalog::try_from(draft).unwrap();
        let lua = Lua::new_with(mlua::StdLib::MATH, mlua::LuaOptions::default())?;
        lua.set_memory_limit(lua.used_memory() + 128 * 1024)?;
        let mut snapshots = CatalogSnapshot::default();
        let table = snapshots.table(&lua, Some(&catalog))?.unwrap();
        let reused = snapshots.table(&lua, Some(&catalog))?.unwrap();
        assert_eq!(table.to_pointer(), reused.to_pointer());
        lua.globals().raw_set("catalog", table)?;
        let name: String = lua.load("return catalog.item('item-4095').name").eval()?;
        assert_eq!(name, "item-4095");
        assert!(
            lua.load("return catalog.item('missing') == nil")
                .eval::<bool>()?
        );
        assert!(
            lua.load("catalog.item('item-4095').name = 'new'")
                .exec()
                .is_err()
        );
        assert!(lua.load("catalog.item = nil").exec().is_err());
        assert!(snapshots.table(&lua, None)?.is_none());
        Ok(())
    }

    #[test]
    fn quest_stages_preserve_order_and_are_read_only() -> mlua::Result<()> {
        let mut draft: CatalogDraft = serde_json::from_str(
            r#"{
                "items": {"fuse": {"name": "Ceramic fuse"}},
                "quests": {
                    "relay": {
                        "title": "Restore the relay",
                        "objective": "Bring the relay online",
                        "stages": [
                            {
                                "id": "power",
                                "objective": "Fit the fuse",
                                "signal": "fuse-fitted",
                                "required_item": "fuse"
                            },
                            {
                                "id": "align",
                                "objective": "Align the dish",
                                "signal": "dish-aligned"
                            }
                        ]
                    },
                    "legacy": {
                        "title": "Old instructions",
                        "objective": "Find a spare fuse",
                        "required_item": "fuse"
                    }
                }
            }"#,
        )
        .unwrap();
        let quest = draft.quests["relay"].clone();
        draft.quests.extend(
            (3..MAX_CATALOG_RECORDS).map(|index| (format!("relay-{index}"), quest.clone())),
        );
        let catalog = GameplayCatalog::try_from(draft).unwrap();
        let lua = Lua::new_with(mlua::StdLib::MATH, mlua::LuaOptions::default())?;
        lua.set_memory_limit(lua.used_memory() + 128 * 1024)?;
        let table = CatalogSnapshot::default().table(&lua, Some(&catalog))?;
        lua.globals().raw_set("catalog", table)?;
        lua.load(
            r#"
                local quest = catalog.quest('relay')
                local stages = quest.stages
                assert(quest.title == 'Restore the relay' and quest.objective == 'Bring the relay online')
                assert(#stages == 2 and stages[0] == nil and stages[3] == nil)
                assert(stages[1].id == 'power' and stages[1].objective == 'Fit the fuse')
                assert(stages[1].signal == 'fuse-fitted' and stages[1].required_item == 'fuse')
                assert(stages[2].id == 'align' and stages[2].objective == 'Align the dish')
                assert(stages[2].signal == 'dish-aligned' and stages[2].required_item == nil)
                local legacy = catalog.quest('legacy')
                assert(legacy.required_item == 'fuse' and #legacy.stages == 0)
            "#,
        )
        .exec()?;
        for source in [
            "catalog.quest('relay').stages = nil",
            "catalog.quest('relay').stages[1] = nil",
            "catalog.quest('relay').stages[1].objective = 'Changed'",
            "catalog.quest('legacy').stages[1] = {}",
        ] {
            let write = lua.load(source).into_function()?;
            assert!(write.call::<()>(()).is_err());
        }
        Ok(())
    }

    #[test]
    fn dialogue_choices_preserve_order_and_are_read_only() -> mlua::Result<()> {
        let mut draft = CatalogDraft {
            dialogues: [
                (
                    "briefing".into(),
                    CatalogDialogue {
                        speaker: "Operator".into(),
                        text: "Which channel?".into(),
                        choices: vec![
                            CatalogDialogueChoice {
                                id: "west".into(),
                                label: "West channel".into(),
                                next: "legacy".into(),
                            },
                            CatalogDialogueChoice {
                                id: "east".into(),
                                label: "East channel".into(),
                                next: "briefing".into(),
                            },
                        ],
                        next: None,
                    },
                ),
                (
                    "legacy".into(),
                    CatalogDialogue {
                        speaker: "Operator".into(),
                        text: "Channel open".into(),
                        next: Some("briefing".into()),
                        choices: Vec::new(),
                    },
                ),
            ]
            .into(),
            ..CatalogDraft::default()
        };
        draft
            .dialogues
            .extend((2..MAX_CATALOG_RECORDS).map(|index| {
                (
                    format!("briefing-{index}"),
                    CatalogDialogue {
                        speaker: "Operator".into(),
                        text: format!("Channel {index}"),
                        choices: vec![CatalogDialogueChoice {
                            id: format!("return-{index}"),
                            label: "Return to briefing".into(),
                            next: "briefing".into(),
                        }],
                        next: None,
                    },
                )
            }));
        let catalog = GameplayCatalog::try_from(draft).unwrap();
        let lua = Lua::new_with(mlua::StdLib::MATH, mlua::LuaOptions::default())?;
        lua.set_memory_limit(lua.used_memory() + 128 * 1024)?;
        let table = CatalogSnapshot::default().table(&lua, Some(&catalog))?;
        lua.globals().raw_set("catalog", table)?;
        lua.load(
            r#"
                local briefing = catalog.dialogue('briefing')
                local choices = briefing.choices
                assert(briefing.next == nil)
                assert(#choices == 2 and choices[0] == nil and choices[3] == nil)
                assert(choices[1].id == 'west' and choices[1].label == 'West channel')
                assert(choices[1].next == 'legacy')
                assert(choices[2].id == 'east' and choices[2].label == 'East channel')
                assert(choices[2].next == 'briefing')
                local legacy = catalog.dialogue(choices[1].next)
                assert(legacy.next == 'briefing' and #legacy.choices == 0)
            "#,
        )
        .exec()?;
        let choices: Table = lua
            .load("return catalog.dialogue('briefing').choices")
            .eval()?;
        let first: Table = choices.raw_get(1)?;
        let empty: Table = lua
            .load("return catalog.dialogue('legacy').choices")
            .eval()?;
        assert!(choices.is_readonly() && first.is_readonly() && empty.is_readonly());
        for source in [
            "catalog.dialogue('briefing').choices[1] = nil",
            "catalog.dialogue('briefing').choices[1].label = 'Changed'",
            "catalog.dialogue('legacy').choices[1] = {}",
        ] {
            let write = lua.load(source).into_function()?;
            assert!(write.call::<()>(()).is_err());
        }
        Ok(())
    }
}
