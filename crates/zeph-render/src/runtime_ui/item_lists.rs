use std::{collections::BTreeMap, sync::LazyLock};

use anyhow::{Result, ensure};
use zeph_scene::Runtime;
use zeph_ui::{Document, Widget, WidgetId, item_matches_filter, menu::Menu};

use crate::{GameplayItems, GameplayValue, GameplayValueAction};

mod icons;

pub(crate) struct AuthoredBinding<'a> {
    pub widget: WidgetId,
    items: Option<&'a str>,
    selection: Option<&'a str>,
    filter: Option<&'a str>,
}

impl<'a> AuthoredBinding<'a> {
    pub(crate) fn variables(&self) -> impl Iterator<Item = &'a str> {
        [self.items, self.selection, self.filter]
            .into_iter()
            .flatten()
    }
}

pub(crate) fn bindings(document: &Document) -> impl Iterator<Item = AuthoredBinding<'_>> {
    document.nodes.iter().filter_map(|node| match &node.kind {
        Widget::ItemList {
            variable,
            selection,
            filter,
            ..
        } => Some(AuthoredBinding {
            widget: node.id,
            items: variable.as_deref(),
            selection: selection.as_deref(),
            filter: filter.as_deref(),
        }),
        _ => None,
    })
}

pub(crate) fn validate(
    document: &Document,
    values: &BTreeMap<String, GameplayValue>,
) -> Result<()> {
    for binding in bindings(document) {
        let id = binding.widget;
        if let Some(variable) = binding.items {
            ensure!(
                matches!(values.get(variable), Some(GameplayValue::Items(_))),
                "Item list widget {id} requires an Item list variable named {variable:?}"
            );
        }
        if let Some(selection) = binding.selection {
            ensure!(
                matches!(values.get(selection), Some(GameplayValue::Text(_))),
                "Item list widget {id} requires a Text variable named {selection:?} for selection"
            );
        }
        if let Some(filter) = binding.filter {
            ensure!(
                matches!(values.get(filter), Some(GameplayValue::Text(_))),
                "Item list widget {id} requires a Text variable named {filter:?} for filtering"
            );
        }
    }
    Ok(())
}

pub(super) struct Bindings(Vec<Binding>);

struct Binding {
    widget: WidgetId,
    variable: String,
    selection: Option<String>,
    filter: Option<String>,
}

impl Bindings {
    pub(super) fn from_document(document: &Document) -> Self {
        Self(
            bindings(document)
                .filter_map(|binding| {
                    Some(Binding {
                        widget: binding.widget,
                        variable: binding.items?.into(),
                        selection: binding.selection.map(str::to_owned),
                        filter: binding.filter.map(str::to_owned),
                    })
                })
                .collect(),
        )
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn sync(&self, menu: &mut Menu, values: Option<&BTreeMap<String, GameplayValue>>) {
        static EMPTY: LazyLock<GameplayItems> = LazyLock::new(GameplayItems::default);
        for binding in &self.0 {
            let items = match values.and_then(|values| values.get(&binding.variable)) {
                Some(GameplayValue::Items(items)) => items,
                _ => &EMPTY,
            };
            let text = |name| match values.and_then(|values| values.get(name)) {
                Some(GameplayValue::Text(text)) => text.as_str(),
                _ => "",
            };
            menu.set_gameplay_items_filtered(
                binding.widget,
                items,
                binding.selection.as_deref().map(text),
                binding.filter.as_deref().map(text),
            );
        }
    }

    pub(super) fn dispatch(&self, menu: &mut Menu, runtime: &mut Runtime) -> Result<bool> {
        let mut changed = false;
        for (widget, item) in menu.drain_item_selections() {
            let Some(binding) = self.0.iter().find(|binding| binding.widget == widget) else {
                continue;
            };
            let Some(selection) = &binding.selection else {
                continue;
            };
            let valid = runtime.gameplay_values().is_some_and(|values| {
                let query = binding
                    .filter
                    .as_ref()
                    .and_then(|name| match values.get(name) {
                        Some(GameplayValue::Text(query)) => Some(query.as_str()),
                        _ => None,
                    });
                matches!(values.get(&binding.variable), Some(GameplayValue::Items(list))
                    if list.as_slice().iter().any(|record| record.id == item
                        && query.is_none_or(|query| item_matches_filter(&record.label, query))))
            });
            if valid {
                runtime.apply_gameplay_action(
                    selection,
                    &GameplayValueAction::Set {
                        value: GameplayValue::Text(item),
                    },
                )?;
                changed = true;
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SceneRenderer,
        editing::{EditCommand, EditSession},
    };
    use zeph_ui::menu::{Command, PointerPhase};

    #[test]
    fn item_list_filter_checks_types_and_ignores_a_stale_row_activation() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Supply Cabinet","default_scene":"cabinet",
            "game_variables":{
                "inventory":{"items":[{"id":"rope","label":"Climbing Rope"},
                    {"id":"amber","label":"Amber Beacon"}]},
                "query":"","selection":""
            },
            "scenes":[{"id":"cabinet","title":"Cabinet","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]},
                "runtime_ui":{"document":"ui/cabinet","font":"texture/canvas-font",
                    "gameplay_actions":{"gameplay/narrow":{"variable":"game/query",
                        "action":{"type":"set","value":"BEACON"}}}}}],
            "runtime_ui_overrides":{"ui/cabinet":{"schema_version":3,"startup_layer":"cabinet",
                "layers":[{"layer":"cabinet","focus":1}],
                "nodes":[
                    {"id":1,"layer":"cabinet","kind":{"type":"item_list","rows":2,
                        "variable":"game/inventory","selection":"game/selection","filter":"game/query"},
                        "layout":{"size":[180,80]}},
                    {"id":2,"layer":"cabinet","kind":{"type":"button",
                        "intent":{"host_action":{"id":"gameplay/narrow"}}},"text":"Beacons",
                        "layout":{"size":[100,40],"offset":[200,0]}}
                ]}}
        }"#;
        let mut session = EditSession::read_manifest(manifest.as_slice())?;
        let baseline = session.manifest_json()?;
        let document = session
            .project()
            .runtime_ui(&zeph_asset::AssetId::parse("ui/cabinet")?)
            .unwrap();
        let mut values = session.project().gameplay_variables_for(None).into_owned();
        values.insert("game/query".into(), GameplayValue::Toggle(false));
        assert!(
            validate(document, &values)
                .unwrap_err()
                .to_string()
                .contains("for filtering")
        );
        assert!(
            session
                .execute(EditCommand::SetGameVariable {
                    name: "query".into(),
                    value: None,
                })
                .is_err()
        );
        assert_eq!(session.manifest_json()?, baseline);

        let mut scene = SceneRenderer::new(session.project(), 0)?;
        let menu = scene.menu_mut().unwrap();
        menu.layout([640.0, 480.0], [0.0; 4])?;
        assert_eq!(menu.ui().item_rows(1).unwrap().total, 2);
        let click = |menu: &mut Menu, position| -> Result<()> {
            for phase in [PointerPhase::Down, PointerPhase::Up] {
                menu.command(Command::Pointer {
                    id: 0,
                    phase,
                    position,
                })?;
            }
            Ok(())
        };
        click(menu, [24.0, 12.0])?;
        click(menu, [235.0, 18.0])?;
        assert!(scene.dispatch_gameplay_ui_actions()?);
        {
            let values = scene.gameplay_values().unwrap();
            assert_eq!(values["game/query"], GameplayValue::Text("BEACON".into()));
            assert_eq!(values["game/selection"], GameplayValue::Text(String::new()));
        }

        let menu = scene.menu_mut().unwrap();
        assert_eq!(menu.ui().item_rows(1).unwrap().total, 1);
        click(menu, [24.0, 12.0])?;
        assert!(scene.dispatch_gameplay_ui_actions()?);
        assert_eq!(
            scene.gameplay_values().unwrap()["game/selection"],
            GameplayValue::Text("amber".into())
        );
        Ok(())
    }
}
