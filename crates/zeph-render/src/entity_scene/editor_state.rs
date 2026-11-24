use std::collections::HashSet;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::EntityScene;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EntityEditorState {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl EntityScene {
    pub fn editor_state(&self, id: &str) -> EntityEditorState {
        self.editor_states.get(id).copied().unwrap_or_default()
    }

    pub(crate) fn set_editor_state(&mut self, id: String, state: EntityEditorState) {
        if state == EntityEditorState::default() {
            self.editor_states.remove(&id);
        } else {
            self.editor_states.insert(id, state);
        }
    }

    pub(crate) fn retain_editor_states(&mut self) {
        if self.editor_states.is_empty() {
            return;
        }
        let ids: HashSet<_> = self
            .entities
            .iter()
            .map(|entity| entity.id.as_str())
            .collect();
        self.editor_states.retain(|id, state| {
            ids.contains(id.as_str()) && *state != EntityEditorState::default()
        });
    }

    pub(crate) fn editor_hidden_ids(&self) -> Result<HashSet<&str>> {
        let mut hidden = HashSet::new();
        if self.editor_states.values().any(|state| state.hidden) {
            let (order, parents) = self.layout()?;
            for index in order {
                let entity = &self.entities[index];
                if self.editor_state(&entity.id).hidden
                    || parents[index]
                        .is_some_and(|parent| hidden.contains(self.entities[parent].id.as_str()))
                {
                    hidden.insert(entity.id.as_str());
                }
            }
        }
        Ok(hidden)
    }
}
