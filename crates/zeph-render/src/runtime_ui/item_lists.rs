use std::{collections::BTreeMap, sync::LazyLock};

use anyhow::{Result, ensure};
use zeph_scene::Runtime;
use zeph_ui::{Document, Widget, WidgetId, menu::Menu};

use crate::{GameplayItems, GameplayValue, GameplayValueAction};

pub(crate) fn bindings(
    document: &Document,
) -> impl Iterator<Item = (WidgetId, Option<&str>, Option<&str>)> {
    document.nodes.iter().filter_map(|node| match &node.kind {
        Widget::ItemList {
            variable,
            selection,
            ..
        } => Some((node.id, variable.as_deref(), selection.as_deref())),
        _ => None,
    })
}

pub(crate) fn validate(
    document: &Document,
    values: &BTreeMap<String, GameplayValue>,
) -> Result<()> {
    for (id, variable, selection) in bindings(document) {
        if let Some(variable) = variable {
            ensure!(
                matches!(values.get(variable), Some(GameplayValue::Items(_))),
                "Item list widget {id} requires an Item list variable named {variable:?}"
            );
        }
        if let Some(selection) = selection {
            ensure!(
                matches!(values.get(selection), Some(GameplayValue::Text(_))),
                "Item list widget {id} requires a Text variable named {selection:?} for selection"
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
}

impl Bindings {
    pub(super) fn from_document(document: &Document) -> Self {
        Self(
            bindings(document)
                .filter_map(|(widget, variable, selection)| {
                    Some(Binding {
                        widget,
                        variable: variable?.into(),
                        selection: selection.map(str::to_owned),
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
            let selection = binding.selection.as_ref().map(|name| {
                match values.and_then(|values| values.get(name)) {
                    Some(GameplayValue::Text(text)) => text.as_str(),
                    _ => "",
                }
            });
            menu.set_gameplay_items(binding.widget, items, selection);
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
                matches!(values.get(&binding.variable), Some(GameplayValue::Items(list))
                    if list.as_slice().iter().any(|record| record.id == item))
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
